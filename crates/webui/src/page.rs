//! The page this host serves: a handful of files, carried in the program.
//!
//! See `docs/notes/webui-page.md`.

/// One file the browser asks for, and the type it is read as.
pub struct Asset {
    pub kind: &'static str,
    pub body: &'static str,
}

/// The file a URL names, or `None` when the page does not carry it.
///
/// # Invariant
///
/// The page is embedded, not read from disk: a host shipped beside a checkout would
/// serve whatever happened to be in the tree. See `docs/notes/webui-page.md`.
pub fn asset(path: &str) -> Option<Asset> {
    let (kind, body) = match path {
        "/" | "/index.html" => (
            "text/html; charset=utf-8",
            include_str!("../web/index.html"),
        ),
        "/style.css" => ("text/css; charset=utf-8", include_str!("../web/style.css")),
        "/app.js" => (
            "text/javascript; charset=utf-8",
            include_str!("../web/app.js"),
        ),
        _ => return None,
    };
    Some(Asset { kind, body })
}
