# tui/pipe.rs — the window as a pipe host

A-3 of `DESIGN.md` §1. `gongga-tui` is now a front-end of the `gongga-client`
process: it no longer runs `runtime::run` itself.

## The two ends

`pipe::run` finds `gongga-client` beside its own executable (a bundle extracts
both together), passes the connection flags plus `--parent <ui pid>`, and pipes
stdin, stdout and stderr. stdin carries one `UiIntent` per line, stdout one
`RenderMessage` per line, and stderr goes to `<client-home>/client.log` so a
diagnostic never lands in the alternate screen.

One spawned task owns stdout and pushes decoded frames into an unbounded
channel. The main loop `select!`s over three things: `Tui::next_event()` (the
keyboard), the frame channel, and `closing::asked()` (the console going away).
Closing stdin is the window leaving; an ended stdout is the client leaving.
Neither polls the other's pid.

Nothing is asked *after* the `select!`: `next_event` is a long-running future
that only returns when it has something to say, so a check at the loop's end runs
only when a key or a frame has already made it return. Asking for words belongs
inside it, at the head of its own loop, which every key and every frame passes
through. That is where `Complete` and `Room` are produced (2026-11-10).

## Drawing is still `TuiSink`

`run.rs::apply_frame` turns the 12 drawing frames back into `Sink` calls on
`TuiSink`, so a line is drawn exactly once, in the same order. The 6 control frames are not drawings and land on the window's own
view state:

| frame | the window does |
| --- | --- |
| `Draft` | `restore_input` |
| `Server` | `set_server_text` (the header's own / not own label) |
| `Repoint` | `drop_windows` |
| `Vocabulary` | answer with one `Complete` intent |
| `Completion` | `set_completion` (the client's candidates, for the line they name) |
| `StickySession` | `set_sticky_session` |

`RenderMessage::StickySession` has no `Sink` method in this front-end, so it is
handled here rather than by `apply_frame`'s drawing half.

## Replacing the window

An `Evolve` frame ends the event loop without drawing another frame. The TUI closes
the old client's stdin, waits for it, restores the terminal, and starts the staged TUI
with inherited standard streams. The predecessor remains as a supervisor until the
successor exits, so the shell and console host do not return early. Draft text and
cursor position are carried in the environment and restored before the successor
waits for input.

## What the window no longer keeps

`Tui::for_pipe` uses an empty `Completer`, sets `asks_client`, and takes
`Panes::new()` (no `Cache`). A changed input line asks `UiIntent::Complete`; the
client's `SharedCompleter` answers with `Completion`, so command syntax never
crosses to the UI. A pane whose height changed reports it once as `UiIntent::Room`,
which is the only writer behind the client's page size. `Tui::refresh_completion`
closes the popup instead of rebuilding it locally: with no words of its own, a
local rebuild would throw away the answer the client just sent.
The client records the session list itself, in `PipeFrontend::send(Layout)`.

A pipe window keeps its render objects in memory. The client owns the transcript
copy and the index interval; the front-end owns only object order, integer drawing
positions and pane geometry. `Panes::views` reports viewport ordinals and
`Panes::rooms` reports pane height. There is no local row ledger or page-request
latch.

`Screen::server_text` is the header's only source of the own / not own words; the
client spells them, so the TUI needs no local `Server` value. The same-process
loop that once computed them here is gone (2026-11-10), together with `Tui`'s
`Frontend` / `WindowFacts` / `WindowView` impls, `run.rs::interactive`, and the
`TuiSink` overrides for the five cursor methods (`Sink`'s empty defaults suffice).

## Deliberate limits

- The pipe is the only entry point. `GONGGA_TUI_IN_PROCESS`, `run.rs::interactive`
  and the three trait impls it needed were deleted on 2026-11-10; so were the
  `Tui` fields and methods that only that path used, and `crates/tui/src/roster.rs`
  (a one-line re-export after A-2).
- A-4 is done (2026-11-10, verdict 甲). `Entry`'s fold state and a `Ledger`
  without `pages` remain in the TUI; the disk cache, `Record::Seal`, replay,
  seeding and eviction chains are gone. The client's journal only records
  stamp / floor. See `DESIGN.md` §1, "A-4", for the deleted list and the
  before/after frame comparison.
- A malformed stdout frame is skipped: the UI has no journal to record it in,
  and writing to the terminal would corrupt the screen.

## Verification

`tui_live.py` window-state and wheel scenarios pass with the default pipe mode,
and `<client-home>/client.log` proves the child was started.
`client_state_selftest.sh` and `multi_client_selftest.sh` still pass.
After A-4 the same custom draw script was run once on the pre-A-4 build and once
on the slimmed build: the final 30-row terminal grids were identical.
Machine-readable records: `.dev/verify/<sha>-a3.json`,
`.dev/verify/<sha>-multi-client.json`, `.dev/verify/<sha>-a4-step2.json`.

## The clock branch — one frame no event caused (2026-11-19, repaired 2026-12-08)

A running call's duration changes with no event behind it, so the loop waits on a
third thing beside the window's input and the client's frames: a 100ms deadline,
disabled unless `Tui::is_running`. Shorter than the tenth of a second the duration
prints, so no number is drawn late; and gone entirely when nothing runs, so an idle
window is the event-driven loop it was.

The deadline belongs to the loop, not to a turn of it: `sleep(CLOCK)` made fresh on
every turn is pushed back by whatever else the loop waited for, so while frames arrive
more often than one every 100ms the clock branch never fires. Measured on a tool that
printed for 3.5s: the row read `⠧ 1.0s` for the whole burst and jumped to `⠋ 4.3s` when
the output stopped — the spinner standing still exactly while the operator watches it.
`sleep_until(next_tick)` with the deadline re-armed when the tick fires is what keeps
the row moving under any arrival rate; a deadline left in the past by an idle window
fires at once when a call opens, which is a frame the stream needed anyway.

The branch calls `tui.tick()` and then `tui.draw()`, and `draw` already returns early
when nothing is dirty: a tick that changed no word paints nothing even though it ran.
