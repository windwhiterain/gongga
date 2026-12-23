# client/main.rs — the daemon's pipe front-end

`gongga-client` is the process a front-end starts. It reads `UiIntent` JSON lines
from stdin and writes `RenderMessage` JSON lines through one writer task. The
writer owns the pipe; the client loop never waits for a slow front-end.

`PipeFrontend` implements `Frontend` and `WindowFacts`. Its `Frame` remembers only
what the last layout drew, each pane's height and accepted commands. Its document
map holds the whole text of live markdown answers so a delta can replace the
derived rows rather than append to them.

`PipeSink` turns `Sink` calls into wire messages. Finished interval changes stay
whole: `insert_page` and `replace` forward their `PastRow` objects, with markdown
bodies fitted once at the window's reported width. `Insert.before` and `Trim`'s
closed interval are canonical transcript coordinates chosen by the client.

The front-end reports viewport ordinals and pane geometry. It does not report
which transcript rows it holds and does not ask for a page.

See `client-render-wire.md` and `client-lib.md`.
