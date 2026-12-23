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
| `Older { rows }` | prepend objects above the run |
| `Newer { rows, at }` | merge objects by transcript index; `at` is the secondary anchor |
| `Drop { first, last }` | remove whole objects from the run's front and back |

`PastRow` is one finished render object: a structured call, a line, or a block.
Every variant carries its transcript `index`. Live objects receive the same index
from a `Row { window, index }` stamp before their first frame. `Newer` merges by
index and never duplicates an index already in history; `at` is only the secondary
anchor for a row without index metadata. A markdown block carries the same `code_blocks` metadata
as a live `Document`, refitted with its rows when the pane width changes. The
client owns the index interval; the front-end owns only the object's integer
drawing position and its order in the run.

## Front-end to client: geometry and gestures

`UiIntent::Viewport` reports `(window, first, last, follows)`: the first and last
objects the pane's viewport shows, counted in the run, and whether its bottom is
the run's end. It is sent when those ordinals move by a page or `follows` turns,
never per frame. The client maps ordinals to indices by adding the interval's
first row.

`Room` and `Columns` report the pane's shape. `Submit`, `Operate`, `Complete` and
`Quit` are gestures. There is no `Landed`, `Older` or `Newer` intent: the drawing
does not know a row number and does not decide what to fetch.

`CursorMessage` has only `Settled`: an accepted command is the one cursor answer
the front-end applies to its sticky state.

`Row` is a control frame: it changes no content and only stamps the next live
object in its window. See `client-lib.md` and `tui-log.md`.
