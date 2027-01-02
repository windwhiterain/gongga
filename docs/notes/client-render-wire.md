# client/render_wire.rs — the pipe between client and front-end

The wire has two halves.

## Client to front-end: drawings and interval changes

`RenderMessage::Line` and `Stream` draw one live item or grow the item under `key`.
`Document` replaces a derived markdown body and carries each fenced code block's
unwrapped source with the opening fence's row, so a front-end can offer a copy
action without parsing markdown or copying display wraps. Layout, status,
completion and sticky session are front-end state, not transcript rows.

A finished run changes as whole objects:

| Message | Interval change |
| --- | --- |
| `Replace { rows }` | the run is exactly these objects, oldest first |
| `Insert { rows, before }` | insert a client-ordered page before transcript index `before` |
| `Trim { lo, hi }` | keep only indexed objects in the closed interval `[lo, hi]` |

`PastRow` is one finished render object: a structured call, a line, or a block.
Every variant carries its transcript `index`, and so does every drawing frame --
`Line`, `Stream`, `Document` and `ToolCall` each name the row they are written as,
zero for a live object with no row yet. A front-end therefore places an object
once, at its own index, with no stamp frame to pair it with. The client orders,
deduplicates, and anchors every page; the front-end only inserts before `before`.
Index-zero live objects are newer than a finished page and stay after it. A markdown block carries the same `code_blocks` metadata
as a live `Document`, refitted with its rows when the pane width changes. The
client owns the index interval; the front-end owns only the object's integer
drawing position and its order in the run.

`Choices` is what a form offers: every model the server could run on with the thinking
levels that model takes, the model a session gets when none is named, and the
directories a new session could work in (`cwds`, spelled as `new_session`'s
`config.workspace.cwd` takes one, its first entry where a session stating none starts).
It answers `UiIntent::Choices`, so a page asks for it when its form opens; the frame
is whole every time, never a delta, for the reason `Event::Models` is.

## Front-end to client: geometry and gestures

`UiIntent::Viewport` reports `(window, first, last, follows)`: the first and last
objects the pane's viewport shows, counted in the run, and whether its bottom is
the run's end. It is sent when those ordinals move by a page or `follows` turns,
never per frame. The client maps ordinals to indices by adding the interval's
first row.

`Room` and `Columns` report the pane's shape. `Submit`, `Operate`, `Complete` and
`Quit` are gestures. `Choices` asks for the new-session roster, and `NewSession` is
that form's one gesture: a name, the model and thinking level it chose, the directory
it works in (`None` is the server's own), and the skills its first message states.
The gesture names skills, never a message -- `@skill(...)`
is the harness's spelling and the client writes it -- and the context message is
written only once the server accepted the session, so a taken name writes into no
session at all. `FetchPath` asks for one chunk of a machine-qualified file so
the TUI or Desktop can fetch a remote path before opening a local snapshot;
`PathChunk` answers that one request outside the transcript and is consumed by
either front-end's shared `client::link::SnapshotFetcher` (`docs/notes/tui-links.md`).
There is no `Landed`, `Insert` or `Trim` intent: the drawing does not know a row
number and does not decide what to fetch. `DocumentSpan.target` carries a Markdown
link's destination on both its label and its printed address.

`CursorMessage` has only `Settled`: an accepted command is the one cursor answer
the front-end applies to its sticky state.

A frame carries its own row, so no control frame says which row comes next: the
index cannot be lost between the frame that made an object and the one that placed
it. See `client-lib.md` and `tui-log.md`.
