//! Where a value's text draws a path. See `docs/notes/protocol-message.md`.

use serde_json::Value;

use crate::argtype;
use crate::message::PathMark;

/// The marks of paths printed inside JSON text: each path's own token, as it is drawn.
///
/// # Invariant
///
/// The range covers the token's inside only -- the quotes are JSON's, not the path's --
/// and `path` is the decoded value, because a JSON token spells `C:\\x` where the path
/// is `C:\x`. Every occurrence of the token is marked: one value holds one path.
pub fn json_path_marks(text: &str, paths: &[String]) -> Vec<PathMark> {
    let mut marks: Vec<PathMark> = Vec::new();
    for path in paths {
        if path.is_empty() {
            continue;
        }
        let token = Value::String(path.clone()).to_string();
        let inside = token.len() - 2;
        let mut from = 0usize;
        while let Some(at) = text[from..].find(&token) {
            let start = from + at + 1;
            marks.push(PathMark {
                start,
                end: start + inside,
                path: path.clone(),
            });
            from += at + token.len();
        }
    }
    marks.sort_by_key(|mark| mark.start);
    marks
}

/// The paths a JSON object holds, read off the type of each key it names.
///
/// # Invariant
///
/// By the declared type alone: a `path` key gives its string, a `list[path]` key gives
/// each string of its array, and every other key gives nothing. `type_of` answers the
/// type a key is declared as, or `None` for a key nobody declared.
pub fn typed_paths(value: &Value, type_of: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let Some(table) = value.as_object() else {
        return Vec::new();
    };
    let mut paths: Vec<String> = Vec::new();
    for (key, given) in table {
        let Some(kind) = type_of(key) else {
            continue;
        };
        if argtype::is_path(&kind) {
            if let Some(path) = given.as_str() {
                paths.push(path.to_string());
            }
            continue;
        }
        if argtype::is_path_list(&kind)
            && let Some(items) = given.as_array()
        {
            paths.extend(items.iter().filter_map(Value::as_str).map(str::to_string));
        }
    }
    paths
}
