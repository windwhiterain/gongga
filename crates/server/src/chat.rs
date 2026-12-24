//! The `openai-completions` face. See `docs/notes/server-llm.md`.
//!
//! # Invariant
//!
//! Nothing here is stored: a row keeps the shape it was appended in, and this module
//! reads it on the way out.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use protocol::ResponsePart;

use crate::llm::{Field, LlmEvent, Outbox, SseEvent, Usage};

/// The last segment of the URL this face appends to a provider's base.
pub const PATH: &str = "/chat/completions";

/// The request up to and including `"messages":[`.
#[allow(clippy::too_many_arguments)]
pub fn head(
    model: &str,
    max_tokens: u32,
    instructions: &str,
    tools: &[Value],
    effort: Option<&str>,
    temperature: Option<f32>,
    session_key: Option<&str>,
    cache_tier: Option<&str>,
    planning: (crate::anthropic::Framing, Option<&str>),
    parameters: Option<&str>,
    card: Option<&str>,
) -> Vec<u8> {
    let (framing, plan) = planning;
    let mut body = json!({
        "model": model,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    if max_tokens > 0 {
        body["max_tokens"] = json!(max_tokens);
    }
    if let Some(tier) = cache_tier {
        body["prompt_cache_options"] = json!({"mode": "implicit", "ttl": tier});
    }
    if let Some(session_key) = session_key {
        body["prompt_cache_key"] = json!(session_key);
    }
    if let Some(effort) = effort {
        body["reasoning_effort"] = json!(effort);
    }
    if let Some(temperature) = temperature {
        body["temperature"] = json!(temperature);
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.iter().map(tool_from_stored).collect());
    }

    let mut messages = Vec::new();
    if !instructions.is_empty() {
        messages.push(message("system", instructions));
    }
    if let Some(parameters) = parameters.filter(|text| !text.is_empty()) {
        messages.push(message("user", parameters));
    }
    if !framing.opening.is_empty() {
        messages.push(message("user", &framing.opening));
    }
    if !framing.separator.is_empty() && plan.is_some() {
        messages.push(message("assistant", &framing.separator));
    }
    if let Some(plan) = plan {
        let bridge = if framing.separator.is_empty() {
            "."
        } else {
            &framing.separator
        };
        for turn in crate::llm::split_plan(plan, bridge, crate::llm::PLAN_CHUNK_CHARS) {
            match turn {
                crate::llm::PlanTurn::User(text) => messages.push(message("user", text)),
                crate::llm::PlanTurn::Assistant(text) => messages.push(message("assistant", text)),
            }
        }
    }
    if let Some(card) = card.filter(|card| !card.is_empty()) {
        messages.push(message("user", card));
    }

    let mut head = body.to_string();
    head.pop();
    head.push_str(",\"messages\":[");
    for (index, message) in messages.iter().enumerate() {
        if index > 0 {
            head.push(',');
        }
        head.push_str(&message.to_string());
    }
    if !messages.is_empty() {
        head.push(',');
    }
    head.into_bytes()
}

/// One tool, in this face's spelling: Chat Completions nests it under `function`.
pub fn tool(name: &str, description: &str, parameters: &Value) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": parameters,
        },
    })
}

pub(crate) fn tool_from_stored(stored: &Value) -> Value {
    if stored.get("function").is_some() {
        return stored.clone();
    }
    let Some(name) = stored.get("name").and_then(Value::as_str) else {
        return stored.clone();
    };
    let parameters = stored.get("parameters").cloned().unwrap_or(Value::Null);
    tool(
        name,
        stored["description"].as_str().unwrap_or_default(),
        &parameters,
    )
}

fn message(role: &str, content: &str) -> Value {
    json!({"role": role, "content": content})
}

/// A stored row, as this face sends it.
///
/// # Invariant
///
/// Every row reaches the request: a shape this face has no block for is rendered as
/// what it said, and a row that cannot be read fails instead of vanishing. A row's parts
/// keep their modality; a picture is never a sentence naming itself. See
/// `docs/notes/server-llm.md`.
pub fn item(stored: &Value) -> Result<Value, String> {
    match stored.get("type").and_then(Value::as_str) {
        Some("function_call") => {
            let arguments = stored["arguments"].as_str().unwrap_or("{}");
            Ok(json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": stored["call_id"].as_str().unwrap_or_default(),
                    "type": "function",
                    "function": {
                        "name": stored["name"].as_str().unwrap_or_default(),
                        "arguments": arguments,
                    },
                }],
            }))
        }
        Some("function_call_output") => Ok(json!({
            "role": "tool",
            "tool_call_id": stored["call_id"].as_str().unwrap_or_default(),
            "content": tool_content(&stored["output"])?,
        })),
        Some("reasoning") => Ok(json!({
            "role": "assistant",
            "content": null,
            "reasoning_content": summary_of(stored)
        })),
        Some("thinking") | Some("redacted_thinking") => Ok(json!({
            "role": "assistant",
            "content": null,
            "reasoning_content": stored["thinking"]
                .as_str()
                .or_else(|| stored["text"].as_str())
                .unwrap_or_default()
        })),
        Some(other) => Ok(message(
            "assistant",
            &format!(
                "used {}{}",
                crate::store::activity_name(other),
                crate::store::activity_detail(stored)
            ),
        )),
        None => {
            let role = stored["role"]
                .as_str()
                .ok_or_else(|| "a row with neither a type nor a role".to_string())?;
            let content = stored
                .get("content")
                .ok_or_else(|| format!("a {role} row with no content"))?;
            Ok(json!({"role": role, "content": content_of(content)?}))
        }
    }
}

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
    if let Some(text) = stored["text"]
        .as_str()
        .or_else(|| stored["thinking"].as_str())
    {
        return text.to_string();
    }
    stored["content"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// What a tool result's `output` says on this face: its text, or the parts it names.
///
/// # Invariant
///
/// An attachment the body resolved reaches the model as its own part, never as a
/// placeholder sentence; a value this face cannot express fails the request.
fn tool_content(output: &Value) -> Result<Value, String> {
    match output {
        Value::Null => Ok(Value::String(String::new())),
        Value::String(text) => Ok(Value::String(text.clone())),
        Value::Array(parts) => {
            let converted = parts
                .iter()
                .map(content_part)
                .collect::<Result<Vec<_>, _>>()?;
            if converted.is_empty() {
                return Err("a tool result with no content".to_string());
            }
            Ok(Value::Array(converted))
        }
        other => Err(format!(
            "a tool result's output is neither text nor parts: {other}"
        )),
    }
}

fn content_of(content: &Value) -> Result<Value, String> {
    match content {
        Value::String(text) => Ok(Value::String(text.clone())),
        Value::Array(parts) => {
            let converted = parts
                .iter()
                .map(content_part)
                .collect::<Result<Vec<_>, _>>()?;
            if converted.is_empty() {
                return Err("a message with no content".to_string());
            }
            Ok(Value::Array(converted))
        }
        _ => Err("a message whose content is neither text nor parts".to_string()),
    }
}

/// One stored part as this face's own content part.
///
/// # Invariant
///
/// A part keeps its modality: text is a text part and a picture is the `image_url` this
/// face reads, never a placeholder sentence. A part this face has no form for fails the
/// request instead of being stringified into it. See `docs/notes/server-llm.md`.
fn content_part(part: &Value) -> Result<Value, String> {
    match part.get("type").and_then(Value::as_str) {
        Some("text" | "input_text" | "output_text") => Ok(json!({
            "type": "text",
            "text": part["text"].as_str().unwrap_or_default(),
        })),
        Some("image_url" | "input_audio" | "video_url") => Ok(part.clone()),
        Some("image") => {
            let source = &part["source"];
            let media_type = source["media_type"].as_str().unwrap_or("image/png");
            let data = source["data"].as_str().unwrap_or_default();
            Ok(json!({
                "type": "image_url",
                "image_url": {"url": format!("data:{media_type};base64,{data}")},
            }))
        }
        Some("input_image") => part["image_url"]
            .as_str()
            .map(|url| json!({"type": "image_url", "image_url": {"url": url}}))
            .ok_or_else(|| format!("an input_image part with no url: {part}")),
        Some(other) => Err(format!("a content part this face cannot send: {other}")),
        None => Err(format!("a content part with no type: {part}")),
    }
}

/// The usage block this face reports, in the shape the rest of the server reads.
pub fn usage(raw: &Value) -> Option<Usage> {
    let input = raw["prompt_tokens"].as_u64()?;
    Some(Usage {
        input_tokens: Some(input),
        gongga_unmasked_input_tokens: None,
        gongga_memory_tokens: Vec::new(),
        output_tokens: raw["completion_tokens"].as_u64(),
        total_tokens: raw["total_tokens"].as_u64(),
        input_tokens_details: Some(crate::llm::InputTokens {
            cached_tokens: raw["prompt_tokens_details"]["cached_tokens"].as_u64(),
            cache_write_tokens: None,
        }),
    })
}

/// Whether this event ends a response.
pub fn completes(name: &str) -> bool {
    name == "[DONE]"
}

#[derive(Default)]
struct Part {
    id: String,
    text: String,
}

#[derive(Default)]
struct Tool {
    id: String,
    name: String,
    arguments: String,
    item_id: String,
    started: bool,
    called: bool,
}

/// Filters thinking markers, buffering a partial trailing marker.
#[derive(Default)]
struct ContentFilter {
    pending: String,
}

impl ContentFilter {
    fn push(&mut self, text: &str) -> String {
        self.pending.push_str(text);
        self.drain(false)
    }

    fn finish(&mut self) -> String {
        self.drain(true)
    }

    fn drain(&mut self, final_chunk: bool) -> String {
        let mut out = String::new();
        let mut at = 0;
        while at < self.pending.len() {
            let rest = &self.pending[at..];
            if rest.starts_with('<') {
                if let Some(len) = complete_think_tag(rest) {
                    at += len;
                    continue;
                }
                if !final_chunk && partial_think_tag(rest) {
                    break;
                }
            }
            let ch = rest.chars().next().expect("a nonempty string");
            out.push(ch);
            at += ch.len_utf8();
        }
        self.pending = self.pending[at..].to_string();
        out
    }
}

fn complete_think_tag(text: &str) -> Option<usize> {
    if text.starts_with("<think>") {
        return Some("<think>".len());
    }
    if text.starts_with("</think>") {
        return Some("</think>".len());
    }
    for prefix in ["<think_", "</think_"] {
        if let Some(rest) = text.strip_prefix(prefix)
            && rest.len() >= 9
            && rest.as_bytes()[8] == b'>'
            && rest.as_bytes()[..8].iter().all(u8::is_ascii_hexdigit)
        {
            return Some(prefix.len() + 9);
        }
    }
    None
}

fn partial_think_tag(text: &str) -> bool {
    if "<think>".starts_with(text) || "</think>".starts_with(text) {
        return true;
    }
    for prefix in ["<think_", "</think_"] {
        if prefix.starts_with(text) {
            return true;
        }
        if let Some(rest) = text.strip_prefix(prefix) {
            return rest.len() <= 8 && rest.bytes().all(|byte| byte.is_ascii_hexdigit());
        }
    }
    false
}

fn strip_think_tags(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with('<')
            && let Some(len) = complete_think_tag(rest)
        {
            at += len;
            continue;
        }
        let ch = rest.chars().next().expect("a nonempty string");
        out.push(ch);
        at += ch.len_utf8();
    }
    out
}

/// Step 5 content reasoning may end with `</think_<hash>>`.
fn split_think_output(text: &str) -> (String, String) {
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with("</think")
            && let Some(len) = complete_think_tag(rest)
        {
            let before = strip_think_tags(&text[..at]);
            if !before.trim().is_empty() {
                return (before, strip_think_tags(&rest[len..]));
            }
            break;
        }
        let ch = rest.chars().next().expect("a nonempty string");
        at += ch.len_utf8();
    }
    (String::new(), strip_think_tags(text))
}

/// What a stream of this face adds up to, kept between events.
#[derive(Default)]
pub struct Stream {
    id: String,
    serial: u64,
    reasoning: Option<Part>,
    output: Option<Part>,
    output_raw: String,
    content: ContentFilter,
    tools: BTreeMap<u64, Tool>,
    usage: Option<Usage>,
    finish_reason: Option<String>,
    completed: bool,
    failed: bool,
}

impl Stream {
    fn item_id(&mut self, kind: &str) -> String {
        self.serial += 1;
        format!("{}:{kind}:{}", self.id, self.serial)
    }

    /// Closes an explicit reasoning part before the answer's first row is reserved.
    async fn close_reasoning(
        &mut self,
        out: &mut Outbox<'_>,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<LlmEvent>> {
        let Some(part) = self.reasoning.take() else {
            return Ok(());
        };
        Self::send_reasoning(part, out).await
    }

    async fn send_reasoning(
        part: Part,
        out: &mut Outbox<'_>,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<LlmEvent>> {
        let item = json!({
            "type": "reasoning",
            "summary": [],
            "content": [{"type": "reasoning_text", "text": part.text}],
            "encrypted_content": null,
            "status": "completed",
        });
        out.send(LlmEvent::Reasoning {
            item_id: part.id.clone(),
            item,
            summary: part.text.clone(),
        })
        .await?;
        out.send(LlmEvent::PartDone {
            part: ResponsePart::Reasoning,
            item_id: part.id,
        })
        .await
    }

    /// Feeds one event and hands back what the rest of the server should hear.
    pub async fn handle(
        &mut self,
        event: SseEvent,
        out: &mut Outbox<'_>,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<LlmEvent>> {
        let d = &event.data;
        if event.name == "[DONE]" {
            return self.finish(out).await;
        }
        if d.get("error").is_some() {
            self.failed = true;
            out.send(LlmEvent::Failed {
                message: d["error"]["message"]
                    .as_str()
                    .or_else(|| d["message"].as_str())
                    .unwrap_or("the provider reported an error")
                    .to_string(),
                retryable: crate::llm::error_retryable(d),
                quota: crate::llm::error_exhausted(d),
            })
            .await?;
            return Ok(());
        }
        if self.id.is_empty()
            && let Some(id) = d["id"].as_str()
        {
            self.id = id.to_string();
        }
        if let Some(raw) = d.get("usage") {
            self.usage = usage(raw);
        }
        let Some(choices) = d["choices"].as_array() else {
            return Ok(());
        };
        for choice in choices {
            if let Some(reason) = choice["finish_reason"]
                .as_str()
                .filter(|reason| !reason.is_empty())
            {
                self.finish_reason = Some(reason.to_string());
            }
            let delta = &choice["delta"];
            let reasoning = delta["reasoning_content"]
                .as_str()
                .or_else(|| delta["reasoning"].as_str())
                .unwrap_or_default();
            if !reasoning.is_empty() {
                let item_id = if let Some(part) = &self.reasoning {
                    part.id.clone()
                } else {
                    let item_id = self.item_id("reasoning");
                    self.reasoning = Some(Part {
                        id: item_id.clone(),
                        text: String::new(),
                    });
                    out.send(LlmEvent::PartStart {
                        part: ResponsePart::Reasoning,
                        item_id: item_id.clone(),
                        call_id: None,
                    })
                    .await?;
                    item_id
                };
                if let Some(part) = self.reasoning.as_mut() {
                    part.text.push_str(reasoning);
                }
                out.send(LlmEvent::Delta {
                    part: ResponsePart::Reasoning,
                    item_id,
                    text: reasoning.to_string(),
                    field: Some(Field::ReasoningText),
                })
                .await?;
            }
            let content = delta["content"].as_str().unwrap_or_default();
            if !content.is_empty() {
                // Chat has no reasoning done event. The first answer delta is that boundary; announce this row before the next streams.
                if self.output_raw.is_empty() {
                    self.close_reasoning(out).await?;
                }
                self.output_raw.push_str(content);
                let content = self.content.push(content);
                if !content.is_empty() {
                    let item_id = if let Some(part) = &self.output {
                        part.id.clone()
                    } else {
                        let item_id = self.item_id("output");
                        self.output = Some(Part {
                            id: item_id.clone(),
                            text: String::new(),
                        });
                        out.send(LlmEvent::PartStart {
                            part: ResponsePart::Output,
                            item_id: item_id.clone(),
                            call_id: None,
                        })
                        .await?;
                        item_id
                    };
                    if let Some(part) = self.output.as_mut() {
                        part.text.push_str(&content);
                    }
                    out.send(LlmEvent::Delta {
                        part: ResponsePart::Output,
                        item_id,
                        text: content,
                        field: Some(Field::OutputText),
                    })
                    .await?;
                }
            }
            if let Some(server_calls) = delta["server_tool_calls"].as_array() {
                for group in server_calls {
                    let Some(calls) = group["calls"].as_array() else {
                        continue;
                    };
                    for call in calls {
                        let item_id = self.item_id("server_tool");
                        let name = call["type"].as_str().unwrap_or("tool");
                        let mut action = call["action"].clone();
                        if let Some(sources) = call.get("sources") {
                            action["sources"] = sources.clone();
                        }
                        let item_type = if name.contains("search") {
                            "web_search_call"
                        } else if name.contains("read") || name.contains("fetch") {
                            "web_fetch_call"
                        } else {
                            name
                        };
                        let item = json!({
                            "type": item_type,
                            "id": call["id"],
                            "status": call["status"],
                            "kind": call["kind"],
                            "action": action
                        });
                        let status = call["status"].as_str().unwrap_or("completed");
                        out.send(LlmEvent::PartStart {
                            part: ResponsePart::Activity,
                            item_id: item_id.clone(),
                            call_id: None,
                        })
                        .await?;
                        out.send(LlmEvent::Delta {
                            part: ResponsePart::Activity,
                            item_id: item_id.clone(),
                            text: format!("{name} ({status})"),
                            field: None,
                        })
                        .await?;
                        out.send(LlmEvent::BuiltinCall {
                            item_id: item_id.clone(),
                            item,
                            replayable: true,
                        })
                        .await?;
                        out.send(LlmEvent::PartDone {
                            part: ResponsePart::Activity,
                            item_id,
                        })
                        .await?;
                    }
                }
            }
            if let Some(annotations) = delta["annotations"].as_array() {
                for annotation in annotations {
                    if annotation["type"] != "url_citation" {
                        continue;
                    }
                    let citation = &annotation["url_citation"];
                    if let Some(url) = citation["url"].as_str() {
                        out.send(LlmEvent::Citation {
                            item_id: self.item_id("citation"),
                            title: citation["title"].as_str().unwrap_or_default().to_string(),
                            url: url.to_string(),
                        })
                        .await?;
                    }
                }
            }
            let Some(tool_calls) = delta["tool_calls"].as_array() else {
                continue;
            };
            for (position, call) in tool_calls.iter().enumerate() {
                let index = call["index"].as_u64().unwrap_or(position as u64);
                let needs_start = !self.tools.get(&index).is_some_and(|tool| tool.started);
                let new_item = needs_start.then(|| self.item_id("tool"));
                let tool = self.tools.entry(index).or_default();
                if let Some(id) = call["id"].as_str().filter(|id| !id.is_empty()) {
                    tool.id = id.to_string();
                }
                if let Some(name) = call["function"]["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                {
                    if tool.name.is_empty() {
                        tool.name = name.to_string();
                    } else if tool.name != name {
                        tool.name.push_str(name);
                    }
                }
                if let Some(item_id) = new_item {
                    tool.item_id = item_id.clone();
                    tool.started = true;
                    let call_id = if tool.id.is_empty() {
                        item_id.clone()
                    } else {
                        tool.id.clone()
                    };
                    out.send(LlmEvent::PartStart {
                        part: ResponsePart::ToolCall,
                        item_id: item_id.clone(),
                        call_id: Some(call_id),
                    })
                    .await?;
                    out.send(LlmEvent::Delta {
                        part: ResponsePart::ToolCall,
                        item_id,
                        text: format!(
                            "{}(",
                            if tool.name.is_empty() {
                                "?"
                            } else {
                                &tool.name
                            }
                        ),
                        field: None,
                    })
                    .await?;
                }
                let arguments = call["function"]["arguments"].as_str().unwrap_or_default();
                if !arguments.is_empty() {
                    tool.arguments.push_str(arguments);
                    out.send(LlmEvent::Delta {
                        part: ResponsePart::ToolCall,
                        item_id: tool.item_id.clone(),
                        text: arguments.to_string(),
                        field: None,
                    })
                    .await?;
                }
            }
        }
        Ok(())
    }

    /// Closes every open part and reports the completed response.
    pub async fn finish(
        &mut self,
        out: &mut Outbox<'_>,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<LlmEvent>> {
        if self.completed || self.failed {
            return Ok(());
        }
        self.completed = true;
        self.close_reasoning(out).await?;
        let tail = self.content.finish();
        if !tail.is_empty() {
            if let Some(part) = self.output.as_mut() {
                part.text.push_str(&tail);
            } else {
                self.output = Some(Part {
                    id: self.item_id("output"),
                    text: tail,
                });
            }
        }
        let (reasoning_text, output_text) =
            split_think_output(&std::mem::take(&mut self.output_raw));
        let mut reasoning = self.reasoning.take();
        let mut output = self.output.take();
        let mut output_id_reused = false;
        if !reasoning_text.is_empty() {
            if let Some(part) = reasoning.as_mut() {
                part.text.push_str(&reasoning_text);
            } else {
                let id = output
                    .as_ref()
                    .map(|part| part.id.clone())
                    .unwrap_or_else(|| self.item_id("reasoning"));
                output_id_reused = output.as_ref().is_some_and(|part| part.id == id);
                reasoning = Some(Part {
                    id,
                    text: reasoning_text,
                });
            }
        }
        if let Some(part) = output.as_mut() {
            part.text = output_text;
            if part.text.is_empty() {
                output = None;
            } else if output_id_reused {
                part.id = self.item_id("output");
            }
        } else if !output_text.is_empty() {
            output = Some(Part {
                id: self.item_id("output"),
                text: output_text,
            });
        }
        if let Some(part) = reasoning {
            Self::send_reasoning(part, out).await?;
        }
        if let Some(part) = output {
            out.send(LlmEvent::Output {
                item_id: part.id.clone(),
                text: part.text,
            })
            .await?;
            out.send(LlmEvent::PartDone {
                part: ResponsePart::Output,
                item_id: part.id,
            })
            .await?;
        }
        let incomplete = self.finish_reason.as_deref().is_some_and(|reason| {
            reason == "length" || (reason == "tool_calls" && self.tools.is_empty())
        });
        for (_, tool) in std::mem::take(&mut self.tools) {
            if tool.called {
                continue;
            }
            let item_id = if tool.item_id.is_empty() {
                self.item_id("tool")
            } else {
                tool.item_id.clone()
            };
            let call_id = if tool.id.is_empty() {
                item_id.clone()
            } else {
                tool.id.clone()
            };
            if tool.started {
                out.send(LlmEvent::Delta {
                    part: ResponsePart::ToolCall,
                    item_id: item_id.clone(),
                    text: ")".to_string(),
                    field: None,
                })
                .await?;
            } else {
                out.send(LlmEvent::PartStart {
                    part: ResponsePart::ToolCall,
                    item_id: item_id.clone(),
                    call_id: Some(call_id.clone()),
                })
                .await?;
                out.send(LlmEvent::Delta {
                    part: ResponsePart::ToolCall,
                    item_id: item_id.clone(),
                    text: format!("{}({})", tool.name, tool.arguments),
                    field: None,
                })
                .await?;
            }
            out.send(LlmEvent::ToolCall {
                item_id: item_id.clone(),
                call_id,
                name: tool.name,
                arguments: crate::llm::repair_arguments(&tool.arguments),
            })
            .await?;
            out.send(LlmEvent::PartDone {
                part: ResponsePart::ToolCall,
                item_id,
            })
            .await?;
        }
        out.complete(self.usage.take(), incomplete).await
    }
}
