//! The `anthropic-messages` face. See `docs/notes/server-anthropic.md`.
//!
//! # Invariant
//!
//! Nothing here is stored: a row keeps the shape it was appended in, and this module
//! reads it on the way out.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use protocol::ResponsePart;

use crate::llm::{LlmEvent, Outbox, SseEvent, Usage};

/// The last word of the URL: what this face appends to a provider's base.
pub const PATH: &str = "/v1/messages";

/// The constant messages that keep the plan off the first one: both are required, so
/// every request opens the same way.
#[derive(Debug, Clone, Default)]
pub struct Framing {
    pub opening: String,
    pub separator: String,
}

/// The request up to and including `"messages":[`.
///
/// # Invariant
///
/// Two breakpoints and no more: the system text, which every request of a directory
/// sends byte for byte, and the message before the newest one, which a turn extends.
///
/// The plan is a message and the prose is the system prompt: a plan inside the system
/// text would change the whole head with the first message.
pub fn head(
    model: &str,
    max_tokens: u32,
    instructions: &str,
    tools: &[Value],
    effort: Option<&str>,
    temperature: Option<f32>,
    planning: (Framing, Option<&str>),
    parameters: Option<&str>,
    card: Option<&str>,
) -> crate::body::Head {
    let (framing, plan) = planning;
    let mut body = json!({
        "model": model,
        "max_tokens": max_tokens,
        "stream": true,
    });
    if !instructions.is_empty() {
        body["system"] = json!([{
            "type": "text",
            "text": instructions,
            "cache_control": {"type": "ephemeral"},
        }]);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    if let Some(effort) = effort {
        // The roster's per-model spelling for this face: `output_config.effort`.
        body["output_config"] = json!({ "effort": effort });
    }
    if let Some(temperature) = temperature {
        body["temperature"] = json!(temperature);
    }
    let mut prefix = body.to_string();
    prefix.pop();
    prefix.push_str(",\"messages\":[");
    let mut head = crate::body::Head::new(prefix.into_bytes());
    // The shared-argument section opens the messages: it follows the tool block.
    if let Some(parameters) = parameters.filter(|text| !text.is_empty()) {
        head.item(
            &json!({"role": "user", "content": [{"type": "text", "text": parameters}]}).to_string(),
        );
    }
    if !framing.opening.is_empty() {
        head.item(
            &json!({"role": "user", "content": [{"type": "text", "text": framing.opening}]})
                .to_string(),
        );
    }
    if !framing.separator.is_empty() && plan.is_some() {
        head.item(
            &json!({"role": "assistant", "content": [{"type": "text", "text": framing.separator}]})
                .to_string(),
        );
    }
    if let Some(plan) = plan.filter(|plan| !plan.is_empty()) {
        head.item(
            &json!({"role": "user", "content": [{"type": "text", "text": plan}]}).to_string(),
        );
    }
    if let Some(card) = card.filter(|card| !card.is_empty()) {
        head.item(
            &json!({"role": "user", "content": [{"type": "text", "text": card}]}).to_string(),
        );
    }
    head
}

/// One tool, in this face's spelling: `input_schema` where Responses says `parameters`.
pub fn tool(name: &str, description: &str, parameters: &Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "input_schema": parameters,
    })
}

/// Marks the end of the cacheable prefix: what a request may reuse next time.
pub fn breakpoint(message: &mut Value) {
    let Some(blocks) = message["content"].as_array_mut() else {
        return;
    };
    if let Some(last) = blocks.last_mut() {
        last["cache_control"] = json!({"type": "ephemeral"});
    }
}

/// One server tool call as a row: the summary this server reads, plus the blocks this
/// face sends back.
///
/// # Invariant
///
/// `native` is what arrived, byte for byte: the read page is encrypted in the result's `signature`, so rebuilding it from prose loses it. The summary follows the result's content, not the tool's name. `status` reads `error` when the result carries an error, so a refused search cannot look empty. See `docs/notes/server-anthropic.md`.
fn server_tool_item(server: &Value, result: &Value) -> Value {
    let tool_use_id = result["tool_use_id"].as_str().unwrap_or_default();
    let id = server["id"].as_str().unwrap_or(tool_use_id);
    let content = &result["content"];
    let url = content["url"]
        .as_str()
        .or_else(|| server["input"]["url"].as_str())
        .unwrap_or_default();
    let mut item = match content {
        // Search results. Each carries the page's location; an error entry carries none and is not a source.
        Value::Array(items) => json!({
            "type": "web_search_call",
            "id": id,
            "action": {
                "type": "search",
                "query": server["input"]["query"],
                "sources": items
                    .iter()
                    .filter(|item| item["url"].is_string())
                    .map(|item| json!({
                        "title": item["title"],
                        "url": item["url"],
                        "snippet": item["snippet"],
                    }))
                    .collect::<Vec<_>>(),
            },
        }),
        // One read page. Its text rides in `signature`, not the block: this is a reader's view, not a later request's content.
        Value::Object(_) => json!({
            "type": "web_fetch_call",
            "id": id,
            "action": { "type": "open_page", "url": url },
            "page": {
                "url": url,
                "title": content["content"]["title"].as_str().unwrap_or("(untitled)"),
                "content": content["content"]["source"]["data"].as_str().unwrap_or_default(),
            },
        }),
        _ => json!({ "type": "server_tool_call", "id": id }),
    };
    if let Some(object) = item.as_object_mut() {
        let status = if is_error_result(result) {
            "error"
        } else {
            "completed"
        };
        object.insert("status".to_string(), json!(status));
        object.insert(
            "native".to_string(),
            json!({
                "tool_use": {
                    "type": "server_tool_use",
                    "id": server["id"],
                    "name": server["name"],
                    "input": server["input"],
                },
                "result": result,
            }),
        );
    }
    item
}

/// Whether a server tool result failed. The standard puts the error in the payload under a `*_error` name.
fn is_error_result(result: &Value) -> bool {
    let named_error = |value: &Value| {
        value["type"]
            .as_str()
            .is_some_and(|kind| kind.ends_with("_error"))
    };
    named_error(&result["content"])
        || result["content"]
            .as_array()
            .is_some_and(|items| items.iter().any(named_error))
}

/// A stored row, as this face sends it.
///
/// # Invariant
///
/// Every row reaches the request: SPEC's "everything must store and send" is not a
/// promise about the rows this face likes. A part keeps its modality, and a shape this
/// face has no block for fails the request rather than flattening into prose. See
/// `docs/notes/server-anthropic.md`.
pub fn item(stored: &Value) -> Result<Value, String> {
    match stored.get("type").and_then(Value::as_str) {
        Some("function_call") => {
            let arguments = stored
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}");
            let input = serde_json::from_str::<Value>(arguments)
                .unwrap_or_else(|_| json!({ "arguments": arguments }));
            Ok(json!({
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": stored.get("call_id").and_then(Value::as_str).unwrap_or_default(),
                    "name": stored.get("name").and_then(Value::as_str).unwrap_or_default(),
                    "input": input,
                }],
            }))
        }
        Some("function_call_output") => Ok(json!({
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": stored.get("call_id").and_then(Value::as_str).unwrap_or_default(),
                "content": tool_result_content(stored.get("output"))?,
            }],
        })),
        // This face's own thought, replayed byte for byte: a tool loop is not accepted
        // without the block that led to the call.
        Some("thinking") | Some("redacted_thinking") => Ok(assistant(vec![stored.clone()])),
        // Another face's thought has no block here, so it travels as prose.
        Some("reasoning") => Ok(assistant(vec![json!({
            "type": "text",
            "text": summary_of(stored),
        })])),
        // Send this face's server tool result as the blocks it arrived in. Prose would lose the page encrypted in `signature`.
        _ if stored
            .get("native")
            .and_then(|native| native.get("result"))
            .is_some() =>
        {
            let native = &stored["native"];
            let mut blocks: Vec<Value> = Vec::new();
            if let Some(use_block) = native.get("tool_use") {
                blocks.push(use_block.clone());
            }
            if let Some(result) = native.get("result") {
                blocks.push(result.clone());
            }
            Ok(assistant(blocks))
        }
        // A provider-side tool item has no block here either: it is what the provider
        // did, and this face is told it in prose.
        Some(other) => Ok(assistant(vec![json!({
            "type": "text",
            "text": format!(
                "used {}{}",
                crate::store::activity_name(other),
                crate::store::activity_detail(stored)
            ),
        })])),
        None => {
            let role = stored
                .get("role")
                .and_then(Value::as_str)
                .ok_or_else(|| "a row with neither a type nor a role".to_string())?;
            let Some(content) = stored.get("content") else {
                return Err(format!("a {role} row with no content"));
            };
            let blocks = blocks_of(content)?;
            if blocks.is_empty() {
                return Err(format!("a {role} row with no content"));
            }
            Ok(json!({ "role": role, "content": blocks }))
        }
    }
}

/// One assistant message holding these blocks.
fn assistant(blocks: Vec<Value>) -> Value {
    json!({ "role": "assistant", "content": blocks })
}

/// What a reasoning row says, in prose: the summary it carries, else its own text.
fn summary_of(stored: &Value) -> String {
    let parts = stored["summary"].as_array().cloned().unwrap_or_default();
    let text = parts
        .iter()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if !text.is_empty() {
        return text;
    }
    stored["text"]
        .as_str()
        .or_else(|| stored["thinking"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// What a tool result's `output` says on this face: its text, or the blocks its parts name.
///
/// # Invariant
///
/// An attachment the body resolved is the block of its own modality, so a picture a tool
/// returned reaches the model as a picture. A value this face cannot express fails the
/// request rather than being stringified into it. See `docs/notes/server-anthropic.md`.
fn tool_result_content(output: Option<&Value>) -> Result<Value, String> {
    match output {
        None | Some(Value::Null) => Ok(json!("")),
        Some(Value::String(text)) => Ok(json!(text)),
        Some(Value::Array(parts)) => Ok(json!(blocks(parts)?)),
        Some(other) => Err(format!(
            "a tool result's output is neither text nor parts: {other}"
        )),
    }
}

/// This face's content blocks for a stored `content` field, which may be text or parts.
fn blocks_of(content: &Value) -> Result<Vec<Value>, String> {
    match content {
        Value::String(text) => Ok(vec![json!({"type": "text", "text": text})]),
        Value::Array(parts) => blocks(parts),
        other => Err(format!(
            "a row's content is neither text nor parts: {other}"
        )),
    }
}

/// The blocks of a parts array.
fn blocks(parts: &[Value]) -> Result<Vec<Value>, String> {
    parts.iter().map(block).collect()
}

/// One stored part as the block of its own modality.
///
/// # Invariant
///
/// Text is a text block; an image or video keeps the `source` its attachment was
/// resolved to (`Files::base64_part` emits video blocks only for endpoints that accept
/// them). A part with no block here fails the request rather than being dropped.
/// See `docs/notes/server-anthropic.md`.
fn block(part: &Value) -> Result<Value, String> {
    match part.get("type").and_then(Value::as_str) {
        Some("input_text") | Some("output_text") | Some("text") => Ok(json!({
            "type": "text",
            "text": part.get("text").and_then(Value::as_str).unwrap_or_default(),
        })),
        Some("image" | "video") => match part.get("source") {
            Some(source) if source.is_object() => Ok(part.clone()),
            _ => Err(format!("a media part with no source: {part}")),
        },
        Some(other) => Err(format!("a content part this face cannot send: {other}")),
        None => Err(format!("a content part with no type: {part}")),
    }
}

/// The usage block this face reports, in the shape the rest of the server reads.
///
/// # Invariant
///
/// `input_tokens` here is the whole input, cached part included: this face reports the
/// two halves separately, and a measurement that counted only one would price the
/// request as if the other had never been sent.
pub fn usage(input: u64, cached: u64, output: u64, created: u64) -> Usage {
    Usage {
        input_tokens: Some(input.saturating_add(cached).saturating_add(created)),
        gongga_unmasked_input_tokens: None,
        gongga_memory_tokens: Vec::new(),
        output_tokens: Some(output),
        total_tokens: None,
        input_tokens_details: Some(crate::llm::InputTokens {
            cached_tokens: Some(cached),
            cache_write_tokens: Some(created),
        }),
    }
}

/// One block while it streams: what it is, and what it has said so far.
#[derive(Default)]
pub struct Block {
    id: String,
    name: String,
    text: String,
    json: String,
    signature: String,
    part: Option<ResponsePart>,
    native: Value,
}

/// What a stream of this face adds up to, kept between events.
#[derive(Default)]
pub struct Stream {
    /// The response this stream belongs to; every item it opens is named after it.
    prefix: String,
    blocks: HashMap<u64, Block>,
    server_tools: HashMap<String, Value>,
    input: u64,
    cached: u64,
    created: u64,
    output: u64,
}

/// Names responses that arrived without an id: counted, never reused.
static UNNAMED: AtomicU64 = AtomicU64::new(0);

impl Stream {
    /// The name of this response's block `index`.
    ///
    /// # Invariant
    ///
    /// An item's id names that item for as long as the session lives: the client names
    /// the block it draws after it, and a block whose name came back is appended to and
    /// keeps the ink it was born with. A block's `index` restarts at zero in every
    /// response, so the response has to be part of the name. See `docs/notes/server-anthropic.md`.
    fn item_id(&mut self, index: u64) -> String {
        if self.prefix.is_empty() {
            let unnamed = UNNAMED.fetch_add(1, Ordering::Relaxed);
            self.prefix = format!("response-{unnamed}");
        }
        format!("{}-{index}", self.prefix)
    }

    /// Feeds one event and hands back what the rest of the server should hear.
    pub async fn handle(
        &mut self,
        event: SseEvent,
        out: &mut Outbox<'_>,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<LlmEvent>> {
        let d = &event.data;
        match event.name.as_str() {
            "message_start" => {
                self.prefix = d["message"]["id"].as_str().unwrap_or_default().to_string();
                let usage = &d["message"]["usage"];
                self.input = usage["input_tokens"].as_u64().unwrap_or(0);
                self.cached = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
                self.created = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                self.output = usage["output_tokens"].as_u64().unwrap_or(0);
            }
            "content_block_start" => {
                let index = d["index"].as_u64().unwrap_or(0);
                let block = &d["content_block"];
                let kind = block["type"].as_str().unwrap_or_default().to_string();
                let mut open = Block {
                    id: block["id"].as_str().unwrap_or_default().to_string(),
                    name: block["name"].as_str().unwrap_or_default().to_string(),
                    native: block.clone(),
                    ..Block::default()
                };
                let item_id = self.item_id(index);
                match kind.as_str() {
                    "tool_use" => {
                        open.part = Some(ResponsePart::ToolCall);
                        out.send(LlmEvent::PartStart {
                            part: ResponsePart::ToolCall,
                            item_id: item_id.clone(),
                            call_id: Some(open.id.clone()),
                        })
                        .await?;
                        out.send(LlmEvent::Delta {
                            part: ResponsePart::ToolCall,
                            item_id,
                            text: format!("{}(", open.name),
                            field: None,
                        })
                        .await?;
                    }
                    "server_tool_use" => {
                        open.part = Some(ResponsePart::Activity);
                        out.send(LlmEvent::PartStart {
                            part: ResponsePart::Activity,
                            item_id: item_id.clone(),
                            call_id: None,
                        })
                        .await?;
                        out.send(LlmEvent::Delta {
                            part: ResponsePart::Activity,
                            item_id,
                            text: format!("{} (started)", open.name),
                            field: None,
                        })
                        .await?;
                    }
                    "web_search_tool_result" | "web_fetch_tool_result" => {
                        open.part = Some(ResponsePart::Activity);
                        out.send(LlmEvent::PartStart {
                            part: ResponsePart::Activity,
                            item_id: item_id.clone(),
                            call_id: None,
                        })
                        .await?;
                    }
                    "thinking" | "redacted_thinking" => {
                        open.part = Some(ResponsePart::Reasoning);
                        out.send(LlmEvent::PartStart {
                            part: ResponsePart::Reasoning,
                            item_id,
                            call_id: None,
                        })
                        .await?;
                    }
                    _ => {
                        open.part = Some(ResponsePart::Output);
                        out.send(LlmEvent::PartStart {
                            part: ResponsePart::Output,
                            item_id,
                            call_id: None,
                        })
                        .await?;
                    }
                }
                self.blocks.insert(index, open);
            }
            "content_block_delta" => {
                let index = d["index"].as_u64().unwrap_or(0);
                let delta = &d["delta"];
                let item_id = self.item_id(index);
                let Some(block) = self.blocks.get_mut(&index) else {
                    return Ok(());
                };
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let text = delta["text"].as_str().unwrap_or_default().to_string();
                        block.text.push_str(&text);
                        out.send(LlmEvent::Delta {
                            part: ResponsePart::Output,
                            item_id,
                            text,
                            field: Some(crate::llm::Field::OutputText),
                        })
                        .await?;
                    }
                    "thinking_delta" => {
                        let text = delta["thinking"].as_str().unwrap_or_default().to_string();
                        block.text.push_str(&text);
                        out.send(LlmEvent::Delta {
                            part: ResponsePart::Reasoning,
                            item_id,
                            text,
                            field: Some(crate::llm::Field::ReasoningText),
                        })
                        .await?;
                    }
                    "signature_delta" => {
                        block
                            .signature
                            .push_str(delta["signature"].as_str().unwrap_or_default());
                    }
                    "input_json_delta" => {
                        let partial = delta["partial_json"].as_str().unwrap_or_default();
                        block.json.push_str(partial);
                        // Invariant: argument bytes are model output; each non-empty piece moves the idle clock.
                        if block.part == Some(ResponsePart::ToolCall) && !partial.is_empty() {
                            out.send(LlmEvent::Delta {
                                part: ResponsePart::ToolCall,
                                item_id,
                                text: partial.to_string(),
                                field: None,
                            })
                            .await?;
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = d["index"].as_u64().unwrap_or(0);
                let Some(block) = self.blocks.remove(&index) else {
                    return Ok(());
                };
                let item_id = self.item_id(index);
                if block.native["type"] == "server_tool_use" {
                    let input = if block.json.trim().is_empty() {
                        block.native["input"].clone()
                    } else {
                        serde_json::from_str(&block.json)
                            .unwrap_or_else(|_| block.native["input"].clone())
                    };
                    self.server_tools.insert(
                        block.id.clone(),
                        json!({"id": block.id, "name": block.name, "input": input}),
                    );
                }
                // Pair results by `tool_use_id`, the standard's only link. Names decide nothing; leave unannounced uses alone.
                if let Some(tool_use_id) = block.native["tool_use_id"].as_str()
                    && let Some(server) = self.server_tools.remove(tool_use_id)
                {
                    out.send(LlmEvent::Delta {
                        part: ResponsePart::Activity,
                        item_id: item_id.clone(),
                        text: " (completed)".to_string(),
                        field: None,
                    })
                    .await?;
                    out.send(LlmEvent::BuiltinCall {
                        item_id: item_id.clone(),
                        item: server_tool_item(&server, &block.native),
                        replayable: true,
                    })
                    .await?;
                }
                match block.part {
                    Some(ResponsePart::ToolCall) => {
                        let arguments = if block.json.trim().is_empty() {
                            "{}".to_string()
                        } else {
                            crate::llm::repair_arguments(&block.json)
                        };
                        out.send(LlmEvent::Delta {
                            part: ResponsePart::ToolCall,
                            item_id: item_id.clone(),
                            text: ")".to_string(),
                            field: None,
                        })
                        .await?;
                        out.send(LlmEvent::ToolCall {
                            item_id: item_id.clone(),
                            call_id: block.id.clone(),
                            name: block.name.clone(),
                            arguments,
                        })
                        .await?;
                    }
                    Some(ResponsePart::Reasoning) => {
                        let item = json!({
                            "type": "thinking",
                            "thinking": block.text,
                            "signature": block.signature,
                        });
                        out.send(LlmEvent::Reasoning {
                            item_id: item_id.clone(),
                            item,
                            summary: block.text.clone(),
                        })
                        .await?;
                    }
                    Some(ResponsePart::Output) => {
                        out.send(LlmEvent::Output {
                            item_id: item_id.clone(),
                            text: block.text.clone(),
                        })
                        .await?;
                    }
                    _ => {}
                }
                if let Some(part) = block.part {
                    out.send(LlmEvent::PartDone { part, item_id }).await?;
                }
            }
            "message_delta" => {
                let usage = &d["usage"];
                if let Some(cached) = usage["cache_read_input_tokens"].as_u64() {
                    self.cached = cached;
                }
                if let Some(created) = usage["cache_creation_input_tokens"].as_u64() {
                    self.created = created;
                }
                if let Some(input) = usage["input_tokens"].as_u64() {
                    self.input = input;
                }
                if let Some(output) = usage["output_tokens"].as_u64() {
                    self.output = output;
                }
            }
            "message_stop" => {
                out.complete(
                    Some(usage(self.input, self.cached, self.output, self.created)),
                    false,
                )
                .await?;
            }
            "error" => {
                let message = d["error"]["message"]
                    .as_str()
                    .or_else(|| d["message"].as_str())
                    .unwrap_or("the provider reported an error");
                out.send(LlmEvent::Failed {
                    message: message.to_string(),
                    retryable: retryable(d),
                    quota: crate::llm::error_exhausted(d),
                })
                .await?;
            }
            _ => {}
        }
        Ok(())
    }
}

/// Whether this event ends a response.
pub fn completes(name: &str) -> bool {
    name == "message_stop"
}

/// Whether this event names a bad minute rather than a refusal.
///
/// # Invariant
///
/// This allowlist is the same decision `status_retryable` makes for a status line: only
/// an overloaded provider, a rate limit and an internal error are asked again. A type
/// this code has not heard of -- `invalid_request_error` among them -- ends the turn
/// with the provider's words. See `docs/notes/server-llm.md`.
pub fn retryable(d: &Value) -> bool {
    matches!(
        d["error"]["type"].as_str().unwrap_or_default(),
        "overloaded_error" | "rate_limit_error" | "api_error"
    )
}
