# desktop native window

## The native window

`crates/desktop` (`gongga-desktop`) is the Rune front-end. It is a workspace member
but not a default member, and `gongga-bundle` carries it only with the `desktop`
feature (`gongga desktop` in the bundle's `WORDS`). The default build therefore
keeps the TUI path and does not compile Rune.

The binary builds for the GUI subsystem on Windows and attaches the parent console
at startup. It answers `--help` (exit 0, client flags listed) and `--version` (exit 0,
`client::protocol::version_line()`) before parsing anything else, and returns exit 2
on a command-line error without opening a window. Rune consumes its own runner and
script flags before `args::parse(rune::extra_args())`; `args.rs` accepts the client's
connection flags plus `--instance` and refuses one-shot command words.

The window starts one `gongga-client` through `client::child` (found beside
`gongga-desktop`, so a bundle's payload directory has everything it needs), speaks
the same `RenderMessage` / `UiIntent` JSON Lines as the TUI, and owns no server
state. There is no HTTP server, WebSocket, browser page or WebAssembly target.

## Modules

- `state.rs`: window `State` — model, composer draft and cursor, the shared
  `client::CompletionSession`, fold-open overrides, sticky/pane state,
  `Room`/`Columns`/`Viewport` reporting and global key capture. `on_edit` of the
  composer is a pure accessor (`|s| &mut s.draft`). Because completion state lives
  in `client`, `poll` calls `completion.line_changed(text, cursor)` and sends
  `UiIntent::Complete` once per changed line or caret, so typing `/` and command
  arguments opens the same popup TUI shows without pressing Tab. The previous
  popup stays drawn until the new answer lands (no blank-frame blink), and only a
  popup matching the current line and caret (`is_open`) accepts keys or clicks. Tab on a closed
  popup asks and accepts the first candidate of that answer, then asks about the
  resulting line; Tab on an open popup accepts the highlighted candidate and asks
  about the resulting line. Only an answer matching both the current draft and
  caret is shown. `poll` syncs an external `Draft` frame only into an empty local
  draft, and reports an initial `Viewport` for every shown window absent from
  both `views` and `ranges` — including a window with zero entries, which has no
  virtual rows to fire `on_visible_rows`. `Replace`/`Insert`/`Trim` invalidate
  `views` but retain `ranges`, so polling cannot inject a stale `(0, 0, true)`
  before virtual rows report the new interval. `report_visible` counts only the
  indexed-history prefix and uses the one-past bottom when the viewport follows
  or reaches live index-zero entries. Client evolution clears `views`, `ranges`,
  `measurements`, and `follows` with the old model, so the successor client
  receives fresh geometry without a scroll.
- `session_list.rs`: sidebar over `client::tree` rows — 30px virtual row stride
  holding a 26px rounded pill inset by 6px on each side; each row puts a chevron
  (groups) or status glyph (plain sessions) in one shared 16px leading slot so
  depth-0 labels align, with `depth * 14` indent. Group labels are compact muted
  `small_medium`; non-session groups carry no status dot (dual group+session rows
  put their status glyph at the trailing edge). Shown session names use `text_base`;
  sticky rows use the `pressed` pill fill and `focus_selected`. Status marks keep
  TUI's shapes (`●` running, `…` wait, `○` stopped/idle, `✕` error) with colour only
  on running/wait/error. Selection gestures (`Plain`, Ctrl/Cmd `Toggle`, Shift/Alt
  `Range`), Enter/Delete keys, and right-click menus (sticky, toggle window, scroll
  to bottom, copy session name, delete session) stay on `session-{name}`.
- `transcript.rs`: one card per `Layout.shown` pane, laid out horizontally side by
  side. Foldable entries draw `Model` summary rows (TUI `summary_rows` shapes:
  reasoning first + last line, inject first line, tool tag, call summary, result
  mark and ticking clock). Fold open defaults to `!entry.folded()` (`done &&
  foldable()`). An unfolded call draws every `Head` field and its result body;
  `block_size` bounds inner height and `box_edge` adds horizontal inner margin in
  character advances (never capped). Non-head non-foldable rows draw `tag` before
  `text`, as TUI's `Entry::view_row` does, so command results never draw a bare `→`.
  All rows keep a horizontal inset from the pane border, panes share a quiet
  `border_muted` outline (no bright sticky ring), and virtual-row `memo` versions
  include `k.dark` so switching theme rebuilds rows with the active palette.
  Prose keeps its document spans, Markdown targets and bare URLs/paths (in prose,
  inline code, plain rows, fold summaries, and call fields) draw underlined in
  `info.fg` and open on press, fenced code draws as a syntax-highlighted `CodeView`
  card with a clean-source copy button, and a live answer appends an inline `▌`
  caret to its last row. A scrolled-up pane shows a bottom button that returns it
  to newest. Link press ownership in Rune prevents a summary link click from also
  toggling the fold (`docs/notes/tui-links.md`).
- `chrome.rs`: top bar (accent on the status dot only, muted status text, theme
  button labelled with the target theme), ended banner, command strip,
  horizontally wrapped quota strip, composer and faint 11-binding hotkey reminder
  in SPEC's vertical order (split, quota, command strip, composer, hotkeys). The
  completion popup is anchored above the composer in a portal overlay and lists
  every candidate in a scrolling box, scrolled into view on Up/Down.
- `ink.rs`: OpenCode theme (`rune-theme-opencode`) mapping from `LineKind` and
  document span classes to fonts and colours, plus `Span`/`rune::Link` ranges
  built from `client::link` pieces (`Link.id` is serialized `LinkTarget`). Body ink mirrors TUI `content_for`:
  user and assistant bodies use `text_base`, all other bodies use `text_muted`,
  and kind colour lives on the mark glyph; inline code uses `text_base` on a
  `layer_02` chip.
- `view.rs`: root tree. `measure-mono` (`"0000000000"` in mono font at `LINE_PX`)
  sits inside a `row()` so its laid-out width is ten monospace glyph advances, not
  the stretched width of the root column. `report_measurements` derives mono
  advance and line height from it and reports `Room` and `Columns` only for
  `Layout.shown` windows (matching TUI `Panes::rooms` and `Panes::columns`).

## Links and R3 on Desktop

Link scanning, machine resolution, `server_is_local`, `LinkCheck`, and the sequential
R3 `SnapshotFetcher` live in `client::link` and are shared with the TUI
(`docs/notes/tui-links.md`). Under existence verdict A, `entry_view` builds a
`LinkCheck` from the window's `Listed` row and local cwd; `OpenPath` candidates
must pass `path.exists()` at row build/refold time, while URLs and remote
`FetchPath` candidates stay allowed. `state::open_link` resolves a Rune link id against the
window session's `Listed.cwd`/`remote` and opens URLs through `tx.open_url` and
local paths through `tx.open_path` (status reported via `model.note`). Remote
paths send `FetchPath` through `state.send`; `Model::apply_frame` surfaces
`PathChunk` as `Effect::PathChunk` and `state::poll` feeds `state.link_fetcher`.
Each Desktop instance writes snapshots only under
`<cwd>/.dev/opened-links/desktop-links-<pid>-<nanos>/` and removes only that
directory on `Drop` or client pipe end. Link/R3 script checks are recorded in
`.dev/verify/<sha>-desktop-links.json` using real headless clicks, mock `#reply`
chunks, and Rune's recorded `open_url`/`open_path` requests.

## Exit and lifecycle

Ctrl+Q and the Quit button send `UiIntent::Quit` and drop the pipe; closing the
window drops the pipe's `Client` handle. The pipe owner closes the child's stdin
and awaits the child, so no `gongga-client` outlives its window. A client that ends
first leaves the window open with an ended banner carrying its exit reason, so a
refused key or protocol is visible instead of closing the only screen that could
explain it.

## Verification

Two scripts write `.dev/verify/<sha>-desktop-*.json` and end with one PASS/FAIL line:

- `scripts/desktop_selftest.sh` (Python driver `desktop_selftest.py`): stages
  `gongga-desktop.exe` and `gongga-mock-client.exe` (hardlinked, named
  `gongga-client.exe`) into a fresh worktree-local `.dev/desktop-selftest` run
  directory per scenario. It replays `scripts/desktop_mock_frames.txt` headlessly
  with scripted taps/keys and checks element-tree text, keys and geometry across 17
  checks: SPEC vertical chrome order, marks/results/quota/hotkeys, code card clean
  source and syntax spans, inline caret, ticking tool clock, click-to-unfold call
  fields and result body, group fold and PageUp bottom button, bottom-button return,
  physical Tab completion and follow-up popup, `Insert`/`Trim` canonical anchor
  order, `Draft` not overwriting non-empty composer, Shift+Up recall, Ctrl+V real
  clipboard paste once, and light theme toggle.
- `scripts/desktop_live_selftest.sh` (Python driver `desktop_live_selftest.py`):
  starts `scripts/fake_llm.py` and a real `gongga-server` in a temporary worktree
  home with explicit `GONGGA_KEY`, a kernel-allocated HTTP port and a local ship
  mirror whose `protocol` matches `crates/server/ship.toml`. Fifteen checks verify
  real turns, real SQLite rows and real windows: a live native window drives a turn
  whose `read` tool output (`DESKTOP_LIVE_READ_MARKER_42`) and markdown answer land
  in `messages`/`tool_calls`, captures the OS window via `PrintWindow`, exits 0 on
  Ctrl+Q and leaves zero child client processes. Headless runs with a real
  `gongga-client` child then check full-width markdown spans, the full user prompt,
  command result text, unfolded tool head fields and result marker, Ctrl+Click
  adding a second pane horizontally, and typing `/set_session` in the composer
  creating a real SQLite `sessions` row. Last screenshots stay in
  `.dev/desktop-live/last/`.
