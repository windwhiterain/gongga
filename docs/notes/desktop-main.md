# desktop/main.rs

## The native window

`crates/desktop` (`gongga-desktop`) is the Rune front-end. It is a workspace member
but not a default member, and `gongga-bundle` carries it only with the `desktop`
feature. The default build therefore keeps the TUI path and does not compile Rune.

The window starts one `gongga-client` through `client::child`, speaks the same
`RenderMessage` / `UiIntent` JSON Lines as the TUI, and owns no server state. There
is no HTTP server, WebSocket, browser page or WebAssembly target.

`args.rs` accepts the client's connection flags plus `--instance`. Rune consumes its
own tooling flags before the application reads `rune::extra_args()`. The desktop
handles `--help` before Rune so the client flags, including `--client_only`, are
visible. A plain
headless snapshot starts no client; an explicit home, client home or server is the
caller's statement that the run owns the client it starts.

`model.rs` is the drawing's copy of render-wire state. The client remains the owner
of the transcript journal, paging, completion and session semantics. The TUI is the
reference for behaviour that has not yet gained a native control.

Ctrl+Q and the Quit button send `UiIntent::Quit`; closing the window drops the
intent channel, closes the client's stdin and waits for the child. A client that
ends first leaves the window open with its reason, so a refused key or protocol is
visible instead of closing the only screen that could explain it.

Session rows send `SelectSession` with the client resolving plain, toggle and range
gestures from the visible list. Right-click makes a session sticky; Delete removes
it. The transcript splits by `Layout.shown`, and Older/Newer send a measured
`Viewport`. Pane height and monospace advance are read from Rune's layout and reported
as `Room` and `Columns` only when they change.

Completion requests carry the draft's UTF-8 byte cursor. A response is applied only
when its line and cursor still match, through the client's own `Completion::apply`.
Physical Tab, Up, Down and Escape are intercepted before text editing; scripted
logical keys remain Rune's input path. Tool calls fold by key, entries can be copied,
and the sidebar draws the published quota rows.
