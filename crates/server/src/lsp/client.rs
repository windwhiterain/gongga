//! One language server: its handshake, and the stream one caller owns until its answer.
//!
//! See `docs/notes/server-lsp.md`.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use lsp_types::InitializeResult;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use crate::space::Space;
use crate::store::{ChannelRow, Store};
use crate::tools::channel::Where;

use super::rows::ServerRow;
use super::wire;

/// The floor on a look at `out`, the same one a channel's wait has.
pub(crate) const LOOK: Duration = Duration::from_millis(25);

/// A graceful stop has its own clock; after it the relay's kill is the last word.
const STOP: Duration = Duration::from_secs(10);

/// One live language server, addressed by its row.
pub(crate) struct Server {
    pub row: ServerRow,
    pub channel: ChannelRow,
    pub place: Arc<Where>,
    /// The machine the project is on: every document is read there, never here.
    pub space: Space,
    pub language_id: String,
    store: Store,
    stream: Mutex<Stream>,
    next_id: AtomicI64,
}

/// The stream one caller owns at a time.
///
/// # Invariant
///
/// `cursor` is what has been parsed and belongs to the row; `read` is what has been
/// taken from `out` into a possibly split frame. A successor keeps the first and reads
/// the rest again, so no frame is lost and none is handed over twice.
struct Stream {
    store: Store,
    channel: i64,
    place: Where,
    cursor: u64,
    read: u64,
    buffer: Vec<u8>,
}

impl Stream {
    fn of(store: Store, channel: &ChannelRow, place: Where) -> Self {
        Self {
            store,
            channel: channel.id,
            place,
            cursor: channel.upto,
            read: channel.upto,
            buffer: Vec::new(),
        }
    }

    async fn send(&mut self, message: &Value) -> Result<(), String> {
        let encoded = relay::base64::encode(&wire::encode(message));
        self.place.append("in", &format!("input {encoded}\n")).await
    }

    /// The next whole message, or the program's end.
    async fn next(&mut self) -> Result<Option<Value>, String> {
        loop {
            if let Some((used, message)) =
                wire::take(&self.buffer).map_err(|error| error.to_string())?
            {
                self.buffer.drain(..used);
                self.cursor += used as u64;
                self.store
                    .set_channel_upto(self.channel, self.cursor)
                    .map_err(|error| error.to_string())?;
                return Ok(Some(message));
            }
            let fresh = self.place.read_from("out", self.read).await?;
            if !fresh.is_empty() {
                self.read += fresh.len() as u64;
                self.buffer.extend(fresh);
                continue;
            }
            if self
                .place
                .status()
                .await
                .and_then(|status| status.exit)
                .is_some()
            {
                return Ok(None);
            }
            sleep(LOOK).await;
        }
    }
}

impl Server {
    /// An adopted server: its handshake's answer is in the row, so no second `initialize`.
    pub fn of(
        row: ServerRow,
        channel: ChannelRow,
        place: Where,
        store: Store,
        space: Space,
        language_id: String,
    ) -> Arc<Self> {
        let place = Arc::new(place);
        Arc::new(Self {
            row,
            stream: Mutex::new(Stream::of(store.clone(), &channel, (*place).clone())),
            channel,
            place,
            space,
            language_id,
            store,
            next_id: AtomicI64::new(1),
        })
    }

    /// A stop reads no document: the project's space is not consulted on this path.
    pub fn for_stop(row: ServerRow, channel: ChannelRow, place: Where, store: Store) -> Arc<Self> {
        Self::of(row, channel, place, store, Space::local(), String::new())
    }

    /// The server's protocol answer for one method, after every document it names is
    /// made what the disk holds.
    pub async fn ask(
        &self,
        method: &str,
        params: Value,
        documents: &[(String, String)],
    ) -> Result<Value, String> {
        let mut stream = self.stream.lock().await;
        for (uri, path) in documents {
            self.sync_locked(&mut stream, uri, path).await?;
        }
        self.request_locked(&mut stream, method, params).await
    }

    /// Diagnostics, pulled or published, after the document is synced under the stream lock.
    pub async fn diagnostics(&self, uri: &str, path: &str) -> Result<Value, String> {
        if self
            .row
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.pointer("/diagnosticProvider").is_some())
        {
            return self
                .ask(
                    "textDocument/diagnostic",
                    json!({"textDocument": {"uri": uri}}),
                    &[(uri.to_string(), path.to_string())],
                )
                .await;
        }
        let mut stream = self.stream.lock().await;
        let version = self.sync_locked(&mut stream, uri, path).await?;
        if let Some((published, diagnostics)) = self
            .store
            .lsp_diagnostics(self.row.id, uri)
            .map_err(|error| error.to_string())?
            && published >= version
        {
            return Ok(diagnostics);
        }
        loop {
            let Some(message) = stream.next().await? else {
                return Err(ended_locked(&mut stream).await);
            };
            if message.get("method").and_then(Value::as_str)
                == Some("textDocument/publishDiagnostics")
                && message.pointer("/params/uri").and_then(Value::as_str) == Some(uri)
            {
                let published = message
                    .pointer("/params/version")
                    .and_then(Value::as_i64)
                    .unwrap_or(version);
                let diagnostics = message
                    .pointer("/params/diagnostics")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                self.store
                    .set_lsp_diagnostics(self.row.id, uri, Some(published), &diagnostics)
                    .map_err(|error| error.to_string())?;
                if published >= version {
                    return Ok(diagnostics);
                }
            }
        }
    }

    async fn sync_locked(&self, stream: &mut Stream, uri: &str, path: &str) -> Result<i64, String> {
        let bytes = self
            .space
            .read_bytes(path)
            .await
            .ok_or_else(|| format!("cannot read {path:?} on {}", self.row.root))?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let known = stream
            .store
            .lsp_document(self.row.id, uri)
            .map_err(|error| error.to_string())?;
        if let Some((version, held)) = &known
            && held == &digest
        {
            return Ok(*version);
        }
        let version = known.as_ref().map(|(version, _)| version + 1).unwrap_or(1);
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
        let message = match known {
            None => wire::notification(
                "textDocument/didOpen",
                json!({"textDocument": {
                    "uri": uri, "languageId": self.language_id, "version": version, "text": text
                }}),
            ),
            Some(_) => wire::notification(
                "textDocument/didChange",
                json!({
                    "textDocument": {"uri": uri, "version": version},
                    "contentChanges": [{"text": text}]
                }),
            ),
        };
        stream.send(&message).await?;
        stream
            .store
            .set_lsp_document(self.row.id, uri, version, &digest)
            .map_err(|error| error.to_string())?;
        Ok(version)
    }

    async fn request_locked(
        &self,
        stream: &mut Stream,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        stream.send(&wire::request(id, method, params)).await?;
        loop {
            let Some(message) = stream.next().await? else {
                return Err(ended_locked(stream).await);
            };
            if message.get("id").and_then(Value::as_i64) == Some(id) {
                if let Some(error) = message.get("error") {
                    let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
                    let words = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the server refused");
                    return Err(format!("{}: {words} (code {code})", self.row.server));
                }
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
            self.notification_locked(stream, &message).await?;
        }
    }

    async fn notification_locked(
        &self,
        stream: &mut Stream,
        message: &Value,
    ) -> Result<(), String> {
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            if method == "textDocument/publishDiagnostics" {
                let uri = message
                    .pointer("/params/uri")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let version = message.pointer("/params/version").and_then(Value::as_i64);
                let diagnostics = message
                    .pointer("/params/diagnostics")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                stream
                    .store
                    .set_lsp_diagnostics(self.row.id, uri, version, &diagnostics)
                    .map_err(|error| error.to_string())?;
            } else if message.get("id").is_some() {
                let id = message.get("id").cloned().unwrap_or(Value::Null);
                stream
                    .send(&json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": -32601, "message": "this client asks for no server requests"
                    }}))
                    .await?;
            }
        }
        Ok(())
    }

    /// The handshake's answer, before a `Server` row exists to keep it.
    pub async fn initialize(
        channel: ChannelRow,
        place: Where,
        store: Store,
        root: String,
    ) -> Result<Value, String> {
        let mut stream = Stream::of(store, &channel, place);
        let uri = file_uri(&root)?;
        let params = json!({
            "processId": null,
            "rootUri": uri,
            "workspaceFolders": [{"uri": uri, "name": "project"}],
            "clientInfo": {"name": "gongga", "version": protocol::version_line()},
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "workspace": {"workspaceFolders": true},
                "textDocument": {
                    "synchronization": {"openClose": true, "change": 1, "save": false},
                    "definition": {"linkSupport": true},
                    "references": {},
                    "hover": {"contentFormat": ["markdown", "plaintext"]},
                    "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                    "diagnostic": {"relatedDocumentSupport": true},
                    "rename": {"prepareSupport": true}
                }
            }
        });
        stream.send(&wire::request(0, "initialize", params)).await?;
        loop {
            let Some(message) = stream.next().await? else {
                return Err(format!(
                    "the language server ended before it answered initialize: {}",
                    stderr(&mut stream).await
                ));
            };
            if message.get("id").and_then(Value::as_i64) == Some(0) {
                if let Some(error) = message.get("error") {
                    return Err(format!("initialize was refused: {error}"));
                }
                let result = message.get("result").cloned().unwrap_or(Value::Null);
                let answered: InitializeResult = serde_json::from_value(result.clone())
                    .map_err(|error| format!("initialize's answer cannot be read: {error}"))?;
                stream
                    .send(&wire::notification("initialized", json!({})))
                    .await?;
                return Ok(serde_json::to_value(answered.capabilities)
                    .map_err(|error| error.to_string())?);
            }
        }
    }

    /// A stop: the protocol's goodbye first, then the channel's kill if it is needed.
    pub async fn stop(&self) -> Result<(), String> {
        let deadline = Instant::now() + STOP;
        let _ = tokio::time::timeout(STOP, self.ask("shutdown", Value::Null, &[])).await;
        let goodbye = wire::notification("exit", Value::Null);
        let encoded = relay::base64::encode(&wire::encode(&goodbye));
        self.place
            .append("in", &format!("input {encoded}\n"))
            .await?;
        loop {
            if self
                .place
                .status()
                .await
                .and_then(|status| status.exit)
                .is_some()
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                self.place.append("in", "kill\n").await?;
                return Ok(());
            }
            sleep(LOOK).await;
        }
    }
}

async fn ended_locked(stream: &mut Stream) -> String {
    let status = stream.place.status().await;
    let printed = stream.place.read_from("err", 0).await.unwrap_or_default();
    let tail: String = String::from_utf8_lossy(&printed)
        .chars()
        .rev()
        .take(2000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    match status.and_then(|status| status.exit) {
        Some(exit) => format!("the language server ended with exit {exit}: {tail}"),
        None => format!("the language server is gone: {tail}"),
    }
}

async fn stderr(stream: &mut Stream) -> String {
    let printed = stream.place.read_from("err", 0).await.unwrap_or_default();
    String::from_utf8_lossy(&printed)
        .chars()
        .rev()
        .take(2000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// A directory as a file URI, in the spelling of the machine that holds it.
pub(crate) fn file_uri(path: &str) -> Result<String, String> {
    uri_for(path, true)
}

/// One document as a file URI, with the drive's colon escaped as `%3A`.
pub(crate) fn document_uri(path: &std::path::Path) -> Result<String, String> {
    uri_for(&path.to_string_lossy(), false)
}

/// The machine's path a document URI names, whether that machine is here or a peer.
pub(crate) fn path_of_uri(uri: &str) -> Result<String, String> {
    let url = url::Url::parse(uri).map_err(|error| format!("{uri}: {error}"))?;
    if url.scheme() != "file" {
        return Err(format!("{uri} is not a file URI"));
    }
    let decoded = percent_encoding::percent_decode_str(url.path()).decode_utf8_lossy();
    if let Some(rest) = decoded.strip_prefix('/')
        && is_drive(rest)
    {
        return Ok(rest.to_string());
    }
    Ok(decoded.into_owned())
}

fn uri_for(path: &str, directory: bool) -> Result<String, String> {
    let path = path
        .strip_prefix("\\\\?\\")
        .unwrap_or(path)
        .replace('\\', "/");
    let url = if path.starts_with('/') {
        url::Url::parse(&format!("file://{path}"))
    } else if is_drive(&path) {
        url::Url::parse(&format!("file:///{path}"))
    } else {
        return Err(format!("{path:?} is not an absolute path"));
    }
    .map_err(|error| format!("{path:?}: {error}"))?;
    let mut uri = encoded(url.to_string());
    if directory && !uri.ends_with('/') {
        uri.push('/');
    }
    Ok(uri)
}

fn is_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn encoded(uri: String) -> String {
    let Some(rest) = uri.strip_prefix("file:///") else {
        return uri;
    };
    let bytes = rest.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        return format!("file:///{}%3A/{}", bytes[0] as char, &rest[3..]);
    }
    uri
}
