# webui/page.rs

Three files — `index.html`, `style.css`, `app.js` — all `include_str!`-ed into the host.

## asset()

The page is carried in the binary, not read from disk: a host that shipped beside a
checkout would serve whatever happened to be in the tree, and a rebuilt page must be the
page served. `/` and `/index.html` are the same file, so either spelling of the printed
address works.
