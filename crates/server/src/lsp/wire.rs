//! LSP's frames, carried as the bytes a channel's command file writes.
//!
//! See `docs/notes/server-lsp.md`.

use serde_json::{Value, json};

/// One message, with the byte count of the UTF-8 JSON that follows its headers.
pub(crate) fn encode(message: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(message).expect("a JSON value always serializes");
    let mut framed = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    framed.extend(body);
    framed
}

/// The first whole frame in `bytes`, and the length of the text it consumed.
///
/// # Invariant
///
/// A frame is exactly its declared length. A header without its whole body is a split
/// frame, not a malformed one, and a body with other bytes after it is another frame.
pub(crate) fn take(bytes: &[u8]) -> anyhow::Result<Option<(usize, Value)>> {
    let Some((body, header)) = header_end(bytes) else {
        return Ok(None);
    };
    let length = header
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .ok_or_else(|| anyhow::anyhow!("a language server's frame has no Content-Length"))?;
    if bytes.len() < body + length {
        return Ok(None);
    }
    let message = serde_json::from_slice(&bytes[body..body + length])
        .map_err(|error| anyhow::anyhow!("a language server's frame is not JSON: {error}"))?;
    Ok(Some((body + length, message)))
}

fn header_end(bytes: &[u8]) -> Option<(usize, &str)> {
    let crlf = bytes
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .map(|at| (at, 4));
    let lf = bytes
        .windows(2)
        .position(|part| part == b"\n\n")
        .map(|at| (at, 2));
    let (at, separator) = match (crlf, lf) {
        (Some(crlf), Some(lf)) => {
            if crlf.0 <= lf.0 {
                crlf
            } else {
                lf
            }
        }
        (Some(found), None) | (None, Some(found)) => found,
        (None, None) => return None,
    };
    let end = at + separator;
    Some((end, std::str::from_utf8(&bytes[..at]).ok()?))
}

/// The documents a request names, in the order the params state them.
///
/// # Invariant
///
/// One list for `textDocument` and the list form `textDocuments`: whichever a method
/// uses, every document it asks about is made what the disk holds before the request.
pub(crate) fn document_uris(params: &Value) -> Vec<String> {
    let mut uris = Vec::new();
    if let Some(uri) = params
        .get("textDocument")
        .and_then(|document| document.get("uri"))
        .and_then(Value::as_str)
    {
        uris.push(uri.to_string());
    }
    if let Some(documents) = params.get("textDocuments").and_then(Value::as_array) {
        for document in documents {
            if let Some(uri) = document.get("uri").and_then(Value::as_str) {
                uris.push(uri.to_string());
            }
        }
    }
    uris
}

/// Spells one document's URI the same way everywhere in a request.
pub(crate) fn replace_uri(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::String(text) if text == from => *text = to.to_string(),
        Value::Array(items) => {
            for item in items {
                replace_uri(item, from, to);
            }
        }
        Value::Object(table) => {
            for item in table.values_mut() {
                replace_uri(item, from, to);
            }
        }
        _ => {}
    }
}

/// A notification's params are an object when it has them, and absent when it has none.
pub(crate) fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

/// A request, whose id is the stream's own and is never reused.
pub(crate) fn request(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}
