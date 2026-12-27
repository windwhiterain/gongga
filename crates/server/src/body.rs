//! The request body: the stored items, read in order. See `docs/notes/server-body.md`.
//!
//! # Invariant
//!
//! A row is copied as stored; the values resolved while writing are a attachment's provider
//! file id and, after an explicit provider refusal, encrypted reasoning that this
//! endpoint cannot accept. See `docs/notes/server-body.md`.

use std::collections::VecDeque;
use std::io::Error as IoError;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use crate::llm::Face;
use crate::multimodal::{MediaRef, files::Files};
use crate::transcript::Transcript;

/// A request's head: the bytes up to and including its item array's `[`, and whether
/// that array already holds an item.
///
/// # Invariant
///
/// The head never ends with a comma: an array no row extends must still parse, so the
/// separator before the first row is this body's, written exactly when the head wrote
/// an item. See `docs/notes/server-body.md`.
#[derive(Debug, Clone, Default)]
pub struct Head {
    bytes: Vec<u8>,
    wrote: bool,
}

impl Head {
    /// A head whose item array is still empty.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            wrote: false,
        }
    }

    /// Appends one item to the array, with the comma that separates it from the last.
    pub fn item(&mut self, item: &str) {
        if self.wrote {
            self.bytes.push(b',');
        }
        self.wrote = true;
        self.bytes.extend_from_slice(item.as_bytes());
    }

    /// How many bytes the head is, which is what the probe records.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// The bytes, and whether an item was written.
    pub fn into_parts(self) -> (Vec<u8>, bool) {
        (self.bytes, self.wrote)
    }
}

/// A model request's body, assembled once from the stored rows.
pub struct RequestBody {
    /// Which shape the rows are written in: Responses is copied, the others converted.
    face: Face,
    /// Whether Responses rows carry their database index for the memory adapter.
    memory_mask: bool,
    /// Whether this endpoint accepted encrypted reasoning on the preceding attempt.
    encrypted_reasoning: bool,
    /// The object up to and including `"input":[`.
    head: Option<Vec<u8>>,
    rows: Option<Transcript>,
    /// What this request knows about the files behind its attachments.
    files: Files,
    /// Encoded items queued by the last row read.
    ready: VecDeque<Vec<u8>>,
    tail: Option<Vec<u8>>,
    /// An item has been written, so the next needs a separator before it.
    wrote: bool,
    /// How many bytes go on the wire, counted once they are.
    counter: Arc<AtomicUsize>,
    /// The newest message, held back on the anthropic face.
    ///
    /// # Invariant
    ///
    /// The cache breakpoint belongs to the message before the newest one -- the part
    /// of the transcript a provider has already been sent -- so the newest is always
    /// held until another arrives, or until the body ends.
    held: Option<String>,
    /// Adjacent calls held until their tool outputs arrive.
    ///
    /// # Invariant
    ///
    /// One assistant turn carries all of a step's calls: Chat Completions in one
    /// `tool_calls` array, Anthropic in one content array. Separate assistant messages
    /// would put a later call before an earlier call's tool output.
    calls: Option<Value>,
    /// Tool results held until their outputs arrive: the message immediately after
    /// the assistant that holds their calls.
    ///
    /// # Invariant
    ///
    /// On the Anthropic face every `tool_use` in an assistant message must have its
    /// `tool_result` in the message immediately after it. One row per call therefore
    /// becomes one user message per step, not one user message per result. See
    /// `docs/notes/server-anthropic.md`.
    results: Option<Value>,
    /// The assistant message Chat Completions is building for one turn.
    assistant: Option<Value>,
}

impl RequestBody {
    pub fn new(
        face: Face,
        head: Head,
        rows: Transcript,
        files: Files,
        counter: Arc<AtomicUsize>,
        memory_mask: bool,
        encrypted_reasoning: bool,
    ) -> Self {
        let (bytes, wrote) = head.into_parts();
        Self {
            face,
            memory_mask,
            encrypted_reasoning,
            head: Some(bytes),
            rows: Some(rows),
            files,
            ready: VecDeque::new(),
            tail: Some(b"]}".to_vec()),
            wrote,
            counter,
            held: None,
            calls: None,
            results: None,
            assistant: None,
        }
    }

    /// Queues one stored row in the shape this request is sent in.
    ///
    /// # Invariant
    ///
    /// A row that cannot be expressed stops the body here: SPEC's "everything must
    /// store and send" is a promise about the request, and a transcript that quietly
    /// lost a row would be sent anyway.
    fn push(&mut self, item: String, index: i64) -> Result<(), IoError> {
        match self.face {
            Face::Responses => {
                if self.memory_mask || !self.encrypted_reasoning {
                    if let Ok(mut value) = serde_json::from_str::<Value>(&item) {
                        if !self.encrypted_reasoning
                            && value.get("type").and_then(Value::as_str) == Some("reasoning")
                            && let Some(object) = value.as_object_mut()
                        {
                            object.remove("encrypted_content");
                        }
                        if self.memory_mask {
                            value["gongga_index"] = Value::from(index);
                        }
                        self.emit(value.to_string());
                    } else {
                        self.emit(item);
                    }
                } else {
                    self.emit(item);
                }
            }
            Face::ChatCompletions => {
                let stored = serde_json::from_str::<Value>(&item)
                    .map_err(|e| IoError::other(format!("a stored row is not JSON: {e}")))?;
                let message = crate::chat::item(&stored).map_err(IoError::other)?;
                if message.get("role").and_then(Value::as_str) == Some("assistant") {
                    self.merge_assistant(message);
                    return Ok(());
                }
                if let Some(assistant) = self.assistant.take() {
                    self.emit(finish_assistant(assistant).to_string());
                }
                self.emit(message.to_string());
            }
            Face::Anthropic => {
                let stored = serde_json::from_str::<Value>(&item)
                    .map_err(|e| IoError::other(format!("a stored row is not JSON: {e}")))?;
                let message = crate::anthropic::item(&stored).map_err(IoError::other)?;
                // One assistant message holds a step's blocks in the order they came:
                // a call, and the server tool that ran beside it.
                if stored.get("type").and_then(Value::as_str) == Some("function_call")
                    || stored.get("native").is_some()
                {
                    // A new call ends the prior result group, or a later assistant would precede an earlier result.
                    if let Some(results) = self.results.take() {
                        self.hold(results);
                    }
                    self.group_call(message, "content");
                    return Ok(());
                }
                if stored.get("type").and_then(Value::as_str) == Some("function_call_output") {
                    // The calls leave first; their results follow in one user message,
                    // even when the store wrote one row per call.
                    if let Some(calls) = self.calls.take() {
                        self.hold(calls);
                    }
                    self.group_result(message);
                    return Ok(());
                }
                for message in self
                    .calls
                    .take()
                    .into_iter()
                    .chain(self.results.take())
                    .chain(Some(message))
                {
                    self.hold(message);
                }
            }
        }
        Ok(())
    }

    /// Merges one assistant-side message into the Chat Completions turn being built.
    fn merge_assistant(&mut self, message: Value) {
        let Some(pending) = self.assistant.as_mut() else {
            self.assistant = Some(message);
            return;
        };
        if let Some(content) = message
            .get("content")
            .filter(|content| !content.is_null())
            .cloned()
        {
            match pending.get_mut("content") {
                Some(existing) if !existing.is_null() => merge_content(existing, content),
                _ => pending["content"] = content,
            }
        }
        if let Some(text) = message
            .get("reasoning_content")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            let joined = match pending.get("reasoning_content").and_then(Value::as_str) {
                Some(existing) if !existing.is_empty() => format!("{existing}\n{text}"),
                _ => text.to_string(),
            };
            pending["reasoning_content"] = json!(joined);
        }
        if let Some(calls) = message.get("tool_calls").and_then(Value::as_array).cloned() {
            match pending.get_mut("tool_calls").and_then(Value::as_array_mut) {
                Some(existing) => existing.extend(calls),
                None => pending["tool_calls"] = Value::Array(calls),
            }
        }
    }

    /// Queues the item held back, without a breakpoint: it is the last one.
    fn flush_held(&mut self) {
        if let Some(held) = self.held.take() {
            self.emit(held);
        }
        if let Some(calls) = self.calls.take() {
            self.emit(calls.to_string());
        }
        if let Some(results) = self.results.take() {
            self.emit(results.to_string());
        }
        if let Some(assistant) = self.assistant.take() {
            self.emit(finish_assistant(assistant).to_string());
        }
    }

    /// Adds one tool result to the user message being grouped for this face.
    fn group_result(&mut self, message: Value) {
        if let Some(results) = self
            .results
            .as_mut()
            .and_then(|held| held["content"].as_array_mut())
        {
            if let Some(incoming) = message["content"].as_array() {
                results.extend(incoming.iter().cloned());
            }
        } else {
            self.results = Some(message);
        }
    }

    /// Holds the newest message back so the next one can carry the cache breakpoint.
    fn hold(&mut self, message: Value) {
        if let Some(previous) = self.held.replace(message.to_string())
            && let Ok(mut previous) = serde_json::from_str::<Value>(&previous)
        {
            crate::anthropic::breakpoint(&mut previous);
            self.emit(previous.to_string());
        }
    }

    /// Adds one call to the assistant message being grouped for this face.
    fn group_call(&mut self, message: Value, content: &str) {
        if let Some(calls) = self
            .calls
            .as_mut()
            .and_then(|held| held[content].as_array_mut())
        {
            if let Some(incoming) = message[content].as_array() {
                calls.extend(incoming.iter().cloned());
            }
        } else {
            self.calls = Some(message);
        }
    }

    /// Queues one item, with the comma that separates it from the last.
    fn emit(&mut self, bytes: String) {
        if self.wrote {
            self.ready.push_back(b",".to_vec());
        }
        self.wrote = true;
        self.ready.push_back(bytes.into_bytes());
    }

    /// The next item queued, or says the body is over.
    fn step(&mut self) -> Step {
        if let Some(head) = self.head.take() {
            self.ready.push_back(head);
            return Step::Ready(true);
        }
        if let Some(rows) = self.rows.as_mut() {
            match rows.next() {
                Some(Err(e)) => return Step::Failed(IoError::other(e)),
                Some(Ok(Stored {
                    index,
                    item,
                    attachments,
                })) => {
                    if attachments.is_empty() {
                        if let Err(e) = self.push(item, index) {
                            return Step::Failed(e);
                        }
                        return Step::Ready(true);
                    }
                    // The one value resolved while writing: the provider's file per attachment.
                    return Step::Resolving((index, item, attachments));
                }
                None => {
                    self.rows = None;
                    self.flush_held();
                    return Step::Ready(true);
                }
            }
        }
        if let Some(tail) = self.tail.take() {
            self.ready.push_back(tail);
            return Step::Ready(true);
        }
        Step::Ready(false)
    }
}

/// How the body is sent: assembled whole, then written once with a stated length.
///
/// # Invariant
///
/// Assemble the whole body before sending and state its length, selecting `Content-Length` over chunked encoding. One buffer costs the request's size but avoids a second copy; an aggregate query preallocates it. See `docs/notes/server-body.md`.
impl RequestBody {
    /// Assembles the whole body by walking the window once.
    ///
    /// # Invariant
    ///
    /// The bytes are the ones a piecewise send produced -- same order, same punctuation --
    /// so a provider's cached prefix is unchanged. What moved is how they travel, never
    /// what they are.
    pub async fn assemble(mut self) -> Result<Body, IoError> {
        // One query fills the window and sizes the buffer, avoiding per-row queries and reallocation.
        let (row_bytes, row_count) = match self.rows.as_mut() {
            Some(walk) => walk.load().map_err(IoError::other)?,
            None => (0, 0),
        };
        // The head's buffer becomes the body. `reserve` extends it in place, so both are never copied into separate allocations.
        let mut body = self.head.take().unwrap_or_default();
        let tail = self.tail.take().unwrap_or_default();
        // A separator per row, and room for the annotation the memory adapter adds.
        let allowance = row_count.saturating_mul(2).saturating_add(4096);
        body.reserve(
            row_bytes
                .saturating_add(allowance)
                .saturating_add(tail.len()),
        );
        loop {
            match self.step() {
                Step::Ready(true) => {
                    self.drain(&mut body);
                }
                Step::Ready(false) => break,
                Step::Failed(e) => return Err(e),
                Step::Resolving((index, item, attachments)) => {
                    let text = resolved(self.files.clone(), self.face, item, attachments).await;
                    self.push(text, index).map_err(IoError::other)?;
                    self.drain(&mut body);
                }
            }
        }
        body.extend_from_slice(&tail);
        self.counter.fetch_add(body.len(), Ordering::Relaxed);
        Ok(Body { bytes: body })
    }

    /// Moves everything queued onto the body.
    fn drain(&mut self, body: &mut Vec<u8>) {
        for chunk in self.ready.drain(..) {
            body.extend_from_slice(&chunk);
        }
    }
}

/// A whole request body, held once and sent once.
pub struct Body {
    bytes: Vec<u8>,
}

impl Body {
    /// A complete request body that is not assembled from stored rows.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// How many bytes go on the wire.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.bytes
    }
}

/// What one turn of [`RequestBody::step`] produced.
enum Step {
    /// A chunk was queued, or the body is over.
    Ready(bool),
    /// This row carries attachments, and the files behind them have to be found first.
    Resolving((i64, String, Vec<MediaRef>)),
    Failed(IoError),
}

/// A resolution in progress: owned, because a `Pending` poll cannot lend `self` out.
type Next = std::pin::Pin<Box<dyn std::future::Future<Output = String> + Send>>;

/// Joins two content values of the same Chat Completions assistant turn.
fn merge_content(existing: &mut Value, incoming: Value) {
    match (existing, incoming) {
        (Value::String(a), Value::String(b)) => a.push_str(&b),
        (Value::Array(a), Value::Array(b)) => a.extend(b),
        (existing, incoming) => {
            let old = std::mem::replace(existing, Value::Null);
            let mut parts = Vec::new();
            for value in [old, incoming] {
                match value {
                    Value::String(text) => parts.push(json!({"type": "text", "text": text})),
                    Value::Array(items) => parts.extend(items),
                    other => parts.push(other),
                }
            }
            *existing = Value::Array(parts);
        }
    }
}

/// Finishes a Chat assistant message: empty content without calls, null with calls.
fn finish_assistant(mut message: Value) -> Value {
    if message.get("content").is_none_or(Value::is_null) {
        if message.get("tool_calls").is_some() {
            message["content"] = Value::Null;
        } else {
            message["content"] = json!("");
        }
    }
    message
}

/// One stored row as a request reads it: the item, and the attachments it named.
pub struct Stored {
    pub index: i64,
    pub item: String,
    pub attachments: Vec<MediaRef>,
}

/// The stored item, with its attachments named as the files the provider holds.
///
/// # Invariant
///
/// The field an attachment rides in is the one its kind keeps text in -- `content` for a
/// message, `output` for a result -- and the text is what the reader wrote. A row whose
/// stored item does not parse is sent as stored: a broken row is not this module's to
/// fix, and least of all on the way to a cache.
async fn resolved(
    mut files: Files,
    face: Face,
    item: String,
    attachments: Vec<MediaRef>,
) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(&item) else {
        return item;
    };
    let field = match value.get("type").and_then(Value::as_str) {
        Some("function_call_output") => "output",
        _ => "content",
    };
    let Some(text) = value.get(field).and_then(Value::as_str).map(str::to_string) else {
        return item;
    };
    // One text block either way; the attachments differ by face.
    let (kind, mut parts) = match face {
        Face::Responses => ("input_text", Vec::new()),
        Face::ChatCompletions => ("text", Vec::new()),
        Face::Anthropic => ("text", Vec::new()),
    };
    parts.insert(0, serde_json::json!({"type": kind, "text": text}));
    for attachment in &attachments {
        parts.push(match face {
            Face::Responses => files.part(attachment).await,
            Face::ChatCompletions => files.chat_part(attachment).await,
            Face::Anthropic => files.base64_part(attachment).await,
        });
    }
    value[field] = Value::Array(parts);
    value.to_string()
}
