# client/main.rs — the pipe front-end

## What this file is

`gongga-client` is the child process a UI starts. It has one stdin pipe carrying
`UiIntent` JSON Lines, one stdout pipe carrying `RenderMessage` JSON Lines, and
the SPEC reliable-UDP link to a server. It links its own library's
`runtime::run`; the loop, the poll cadence and the command layer are not
reimplemented here.

This is step ⑤ of `DESIGN.md` §1. Steps ⑥ (TUI spawns this binary) and ⑦ (bundle
payload) are not done, so this program is not on the operator's path yet.

## The shape

```text
UI (parent)                gongga-client (child)                  server
  |  {"intent":"submit",...}   |                                     |
  |--------------------------->|                                     |
  |                           |  PipeFrontend::next_event            |
  |                           |    -> FrontendEvent::Intent          |
  |                           |  runtime::run                        |
  |                           |    -> Sink methods -> PipeSink       |
  |                           |    -> WireSink -> RenderMessage      |
  |                           |    -> CursorMessage (eaten here)     |
  |                           |  writer task -> stdout               |  UDP
  |  {"type":"line",...}      |------------------------------------->|
  |<--------------------------|                                     |
```

`PipeSink` exists because `Frontend::sink()` returns `Box<dyn Sink + '_>` and the
loop calls it many times per iteration. The runtime holds one `Sink` across a whole
wire burst (`BURST`), so one `WireSink` collects that burst and drains in `Drop`:
adjacent `Document` snapshots for one key collapse to the latest, and an identical
`Relabel` immediately following a terminal empty-text `Stream` is omitted (both
front-ends already applied the label and seal on that `Stream`). Assistant bodies
travel as `Document` alone: both pipe front-ends ignore `Stream` for `Assistant`.
A non-final Assistant delta does not parse or send a `Document` on every call:
`answer` keeps the accumulated text, emits immediately on the body's first
snapshot and on `done`, and otherwise marks the key dirty with a due instant of
last paint + `DOC_PAINT_INTERVAL` (50 ms). The `next_event` timer flushes due
dirty keys from the newest text, between sink lifetimes and on the same `out`
queue, so intermediate bodies paint at most once per interval per body while a
paused stream still gets its latest text drawn.
Cursor frames are consumed by `client::frame::Frame`, and the stdout writer merges
queued lines up to `BURST_BYTES` into one `write_all` and one `flush` per batch.
Nothing in the library knows the pipe exists. See `client-frame.md`.

## Decisions worth keeping

- **Unbounded channel, one writer task.** `Sink` is synchronous `&mut`, so it can
  never await a write. A bounded `try_send` would have to drop a frame when full
  or block the loop; both break "do not silently lose a frame". The writer task
  only does `write_all` + `flush`. The UI must keep draining stdout (hard point 3).
- **`--parent` is the UI's pid, hidden in `Args`.** A UI passes it in argv; the
  binary hands it to `runtime::run` as `owner_pid`, and `run` passes it to
  `spawn()` instead of `std::process::id()`. `whose_server` compares the greeting's
  owner against the same pid, so a handover is still recognised. When the UI does
  not pass it (running the binary by hand), it falls back to this process's id.
- **stdin EOF is the parent dying.** The OS closes the parent's pipe handles, the
  child's `lines()` returns `None`, and `FrontendEvent::Closed` ends the loop.
  `closing()` is `pending()`; `Quit` is the operator's own way out. No pid polling,
  no second signal.
- **Bad input is said, not dropped.** A line that is not a `UiIntent` produces a
  `Note{kind: Error}` frame and reading continues. Empty lines are skipped.
- **No TTY probing.** This binary *is* protocol mode; a command in argv is
  rejected rather than silently ignored. `gongga-cli` keeps the one-shot mode.
- **stderr.** Only `send()` writes there, on a JSON encode failure. `start()` gives
  the spawned server its own log file, so the protocol stream stays clean. A UI
  should redirect this child's stderr to a file, not pipe it and never read it.
- **`serde_json` escapes newlines inside strings**, so a `Submit` holding whole
  paragraphs and a `Note` echoing it back are each exactly one frame.

## Hidden sessions stay in the copy, not on the render pipe

`Client` applies every server event to its SQLite state copy. `PipeFrontend::send`
then declines per-session render frames for windows the current `Layout` does not
show. Control frames, the command window, and explicit `Forget`/`Clear` cleanup
still cross the pipe.

The filter is after `WireSink` has updated the front-end's own stream and document
state, so no text is lost from the client. When a session is shown again, the
normal interval refill sends its stored rows as `Replace`/`Insert` frames.
This keeps a TUI with hundreds of sessions from serializing and painting events
nobody has asked to see.

## Evolution keeps the same pipes

`RenderMessage::Evolve` is a local control frame, not a server wire message. For a
client-only handoff the successor inherits the predecessor's stdin/stdout/stderr and
the predecessor becomes a supervisor. For a UI handoff the client sends the frame and
exits normally; the TUI restores the terminal before starting the successor window.
The server request itself arrives as an `evolve` event-log record and is filtered by
the client's original `--parent`.

## Terminal text is data

`PipeSink` strips terminal control sequences before text reaches a renderer.
Ratatui drops an ESC grapheme but would draw the rest of a raw ANSI sequence as
literal cells, so an external copy carried fragments such as `[31m`. The stripper
keeps printable text, newlines and tabs, and one parser lives for each streaming
block because an escape may cross any number of deltas. Historical pages and tool
heads take the same boundary; literal bracket text without an ESC is unchanged.

## What is still owed (the skeleton's edges)

| gap | today | where it goes |
| --- | --- | --- |
| `WindowFacts` | `Frame` answers from `CursorMessage`, the frame's `Layout` and the disk `Cache`; stamps and floors survive a restart | `Log::landed`'s `Record::Seal` rewrite (A-4) is not needed for a refill |
| `room_of` | the pipe front-end never calls `note_room`, so it answers 1 | a viewport report from the UI, or a client-side fold (A-4) |
| `known_list` / `repoint` | `Roster` and `Frame` are built from `client_home` + `endpoint`; `Layout` writes the list, `Forget` clears the journal and its files, `repoint` re-points both and sends `Repoint` | — |
| completion vocabulary | `Vocabulary { version }` on a real `paths_version` change; `Complete` intent is answered by `Completion` from the client's own completer | — |
| server ownership | `Server { label, ours }` on every `set_server`, spelled from `Server::label` | — |
| `restore_input` | `Draft { text }` puts the unsent line back in the input | — |

None of these adds a second protocol: they are variants of `RenderMessage` plus a
local journal. All four control-frame gaps are now closed and the TUI speaks the
pipe by default (A-3, 2026-11-09); what remains is the A-4 fold-state split and
the multi-client L3. See `tui-pipe.md`.

## Verification (real process, 2026-11-08)

Built with `CARGO_TARGET_DIR` local to `.worktrees/client-split`. Every run used a
throwaway home under `.dev/pipe-smoke`, `--client_only`, an explicit `--parent`,
and separate stdout/stderr captures. No server was started.

| input | exit | stdout | stderr |
| --- | --- | --- | --- |
| `{"intent":"quit"}` | 0 | 4 frames (`layout`, `status` x2) | empty |
| empty stdin (EOF) | 0 | 4 frames | empty |
| submit, bad line, older, quit | 0 | 9 frames, incl. `unreadable intent` note | empty |
| `{"intent":"submit","line":"/get_trajectory\nsecond line"}` , quit | 0 | 9 frames; the echoed line is one frame | empty |

Every stdout line parsed as JSON in Python; the frame with `\n` in its text stayed
a single line. Machine-readable record: `.dev/verify/<sha>-pipe.json`.

## Verification after A-2 (2026-11-09)

`client/frame.rs` and `client/window_roster.rs` each carry `#[cfg(test)]`
cases that write under a throwaway root, drop the value, then read the same
numbers back in a fresh `Frame` / `Roster`. `repoint` is checked to forget
the old endpoint's stamp. The real-process table above was re-run after A-2 with
the same results; an empty `Layout` writes no roster file, which is
`Roster::know`'s intended no-op. Machine-readable record:
`.dev/verify/<sha>-journal2.json`.

## Verification of the control frames (2026-11-09)

`render_wire.rs` carries `#[cfg(test)]` cases that round-trip all five new frames
and decode a `Complete` intent. A real process under a throwaway home produced
`completion` (twice, one with a cursor inside a UTF-8 character, clamped safely),
`draft` (offline submit), `repoint` and `server` (`/connect_server`) frames, all
`exit=0` with empty stderr. `vocabulary` is covered by the round-trip test: an
offline run never changes `paths_version`. Record:
`.dev/verify/<sha>-frames.json`.

**Isolate `client_home` in every real-process run.** It comes from
`--client-home` / `GONGGA_CLIENT_HOME`, *not* `--home` / `GONGGA_HOME`. One early
run used only `--home` and therefore read the operator's real
`~/.gongga-client/roster`, then wrote the normalised offline statuses back to it.
That is what a TUI start does too, but a verification must never touch it. Pass
both `--home`, `--client-home`, `GONGGA_HOME` and `GONGGA_CLIENT_HOME` pointing
at the throwaway directory.

## A frame is queued, never sent around the queue (2026-11-15)

Every drawing frame travels in the sink's `WireSink` and is written when the sink is
dropped, in the order the rows were handled. The answer's `Document` used to be built
and sent immediately by `PipeFrontend::emit_document`, and that one exception was
enough to lose a whole answer: the fill's `Clear` was still queued behind it, so the
document was drawn and then wiped, and the window showed the turn without its output.
`answer` and `rewritten` now answer with the frame and the sink queues it after the
row's own `Stream` (non-final Assistant snapshots answer with nothing and go to
`dirty_docs`). The timer in `next_event` only fires when no `PipeSink` is alive —
every sink is dropped before the loop awaits input again — so a timer snapshot is
appended to `out` after all earlier sink frames and before any later `Clear`.
Pending dirty keys for a window or key are also dropped whenever the state they
stated is superseded: `drop_answer` (key reused by another kind), `drop_window`
(`Clear`/`Forget`), `trim`, whole-window `replace`, `rewrite`/`replace_stream` (the
fresh `Document` is already queued in that burst), `refit` (`Columns` restates all
keys), and `page_rows` for the rows a page just wrote. `Relabel` updates the held
tag so a later deferred snapshot carries the new label, and `emit_document`
checks `shows` before parsing so hidden windows never pay for a parse.

Measured on the live harness: a session hidden and shown again went from "five rows,
no answer" to `total = 17, blocks = 6` -- every row of the turn, in row order.

## Rows stay on the client side

The front-end receives finished render objects and canonical interval operations.
Changes cross as `Replace`, `Insert` and `Trim`; the front-end answers with viewport
ordinals in its own run. Every drawing frame carries its own transcript row. See
`client-render-wire.md`.

## Streaming document paint cadence (2027-01-02)

A real-process A/B against one disposable server and fake LLM (200 markdown
sections, ~60 KB answer, 4 ms between SSE pieces; old client from `cc29bbe1`
versus this build, both at width 80, both exit 0 with empty stderr):

- old client: 144 `Document` frames for the streaming key (143 non-final),
  ~5.49 MB of window frames on the pipe, ~0.22 s client CPU during the turn.
- this client: 18 `Document` frames (17 non-final timer snapshots plus the final
  `done` snapshot), ~0.93 MB of window frames, ~0.0 s client CPU during the turn.
- The final `Document` `rows` and `code_blocks` were byte-identical between the
  two clients, and neither sent an Assistant `Stream` frame.
