//! The desktop's render-wire state.
//!
//! Contract: `crates/client/src/render_wire.rs`; the client owns transcript semantics.

use client::complete::Completion;
use client::render_wire::{PastRow, RenderMessage};

pub enum Effect {
    None,
    Completion(Completion),
    Draft(String),
}

#[derive(Clone)]
pub struct Entry {
    pub key: String,
    pub window: String,
    pub kind: String,
    pub tag: String,
    pub text: String,
}

pub struct Model {
    pub entries: Vec<Entry>,
    pub sessions: Vec<client::Listed>,
    pub shown: Vec<String>,
    pub command: String,
    pub quota: Vec<client::QuotaRow>,
    pub status: String,
    pub server: String,
    pub sticky: Option<String>,
    pub ended: Option<String>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            sessions: Vec::new(),
            shown: Vec::new(),
            command: String::new(),
            quota: Vec::new(),
            status: "starting".to_string(),
            server: String::new(),
            sticky: None,
            ended: None,
        }
    }
}

impl Model {
    pub fn apply(&mut self, line: &str) -> Effect {
        let Ok(frame) = serde_json::from_str::<RenderMessage>(line) else {
            return Effect::None;
        };
        self.apply_frame(frame)
    }

    fn apply_frame(&mut self, frame: RenderMessage) -> Effect {
        match frame {
            RenderMessage::Status { text } => self.status = text,
            RenderMessage::Note { text, .. } => self.status = text,
            RenderMessage::Server { label, ours } => {
                self.server = label.unwrap_or_else(|| {
                    if ours {
                        "this desktop's server".to_string()
                    } else {
                        "connected server".to_string()
                    }
                });
            }
            RenderMessage::Stopped { session, failed } => {
                self.status = if failed {
                    format!("{session} failed")
                } else {
                    format!("{session} stopped")
                };
            }
            RenderMessage::Layout { layout } => {
                self.sessions = layout.listed;
                self.shown = layout.shown;
                self.command = layout.command;
                self.quota = layout.quota;
            }
            RenderMessage::Line { window, kind, text } => self.entries.push(Entry {
                key: String::new(),
                window,
                kind: format!("{kind:?}"),
                tag: String::new(),
                text,
            }),
            RenderMessage::Stream {
                window,
                key,
                kind,
                prefix,
                text,
                done,
            } => {
                if let Some(entry) = self.find(&key) {
                    if entry.tag != prefix && done {
                        entry.tag = prefix;
                    }
                    entry.text.push_str(&text);
                    entry.kind = format!("{kind:?}");
                } else if !text.trim().is_empty() || !prefix.is_empty() {
                    self.entries.push(Entry {
                        key,
                        window,
                        kind: format!("{kind:?}"),
                        tag: prefix,
                        text,
                    });
                }
            }
            RenderMessage::Document {
                window,
                key,
                kind,
                tag,
                rows,
                ..
            } => {
                let text = document_text(&rows);
                if let Some(entry) = self.find(&key) {
                    entry.window = window;
                    entry.kind = format!("{kind:?}");
                    entry.tag = tag;
                    entry.text = text;
                } else {
                    self.entries.push(Entry {
                        key,
                        window,
                        kind: format!("{kind:?}"),
                        tag,
                        text,
                    });
                }
            }
            RenderMessage::ToolCall {
                window, key, head, ..
            } => {
                let label = if head.description.is_empty() {
                    head.name
                } else {
                    format!("{} · {}", head.name, head.description)
                };
                if let Some(entry) = self.find(&key) {
                    entry.window = window;
                    entry.tag = label;
                    entry.kind = "ToolCall".to_string();
                } else {
                    self.entries.push(Entry {
                        key,
                        window,
                        kind: "ToolCall".to_string(),
                        tag: label,
                        text: String::new(),
                    });
                }
            }
            RenderMessage::Relabel { key, tag, kind, .. } => {
                if let Some(entry) = self.find(&key) {
                    entry.tag = tag;
                    entry.kind = format!("{kind:?}");
                }
            }
            RenderMessage::Rewrite { key, text, .. } => {
                if let Some(entry) = self.find(&key) {
                    entry.text = text;
                }
            }
            RenderMessage::Older { window, rows, .. } => {
                let past = Self::past_entries(&window, &rows);
                let position = self.window_anchor(&window, 0);
                self.entries.splice(position..position, past);
            }
            RenderMessage::Newer { window, rows, at } => {
                let past = Self::past_entries(&window, &rows);
                let position = self.window_anchor(&window, at);
                self.entries.splice(position..position, past);
            }
            RenderMessage::Forget { window } | RenderMessage::Clear { window } => {
                self.entries.retain(|entry| entry.window != window);
            }
            RenderMessage::StickySession { name } => self.sticky = name,
            RenderMessage::Replace { window, rows } => {
                self.entries.retain(|entry| entry.window != window);
                self.entries.extend(Self::past_entries(&window, &rows));
            }
            RenderMessage::Drop {
                window,
                first,
                last,
            } => {
                let positions: Vec<usize> = self
                    .entries
                    .iter()
                    .enumerate()
                    .filter_map(|(index, entry)| (entry.window == window).then_some(index))
                    .collect();
                let remove: Vec<usize> = positions
                    .into_iter()
                    .skip(first)
                    .take(last.saturating_sub(first).saturating_add(1))
                    .collect();
                for index in remove.into_iter().rev() {
                    self.entries.remove(index);
                }
            }
            RenderMessage::Repoint { .. } => self.entries.clear(),
            RenderMessage::Evolve { build, .. } => {
                self.ended = Some(format!(
                    "UI evolution to build {build} needs the TUI front-end; restart this desktop window"
                ));
            }
            RenderMessage::Draft { text } => return Effect::Draft(text),
            RenderMessage::Render { .. } => {}
            RenderMessage::Vocabulary { .. } => {}
            RenderMessage::Completion {
                line,
                cursor,
                start,
                end,
                subject,
                items,
            } => {
                return Effect::Completion(Completion {
                    line,
                    cursor,
                    start,
                    end,
                    subject,
                    items,
                    selected: 0,
                });
            }
        }
        Effect::None
    }

    fn find(&mut self, key: &str) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.key == key)
    }

    fn past_entries(window: &str, rows: &[PastRow]) -> Vec<Entry> {
        rows.iter()
            .map(|row| {
                let mut entry = past_entry(row);
                entry.window = window.to_string();
                entry
            })
            .collect()
    }

    fn window_anchor(&self, window: &str, at: usize) -> usize {
        let mut seen = 0;
        self.entries
            .iter()
            .position(|entry| {
                if entry.window != window {
                    return false;
                }
                if seen == at {
                    return true;
                }
                seen += 1;
                false
            })
            .unwrap_or(self.entries.len())
    }
}

fn document_text(rows: &[Vec<client::render_wire::DocumentSpan>]) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|span| span.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn past_entry(row: &PastRow) -> Entry {
    match row {
        PastRow::Line { kind, text } => Entry {
            key: String::new(),
            window: String::new(),
            kind: format!("{kind:?}"),
            tag: String::new(),
            text: text.clone(),
        },
        PastRow::Call { key, head, .. } => Entry {
            key: key.clone(),
            window: String::new(),
            kind: "ToolCall".to_string(),
            tag: if head.description.is_empty() {
                head.name.clone()
            } else {
                format!("{} · {}", head.name, head.description)
            },
            text: String::new(),
        },
        PastRow::Block {
            key,
            kind,
            tag,
            text,
            rows,
            ..
        } => Entry {
            key: key.clone(),
            window: String::new(),
            kind: format!("{kind:?}"),
            tag: tag.clone(),
            text: if rows.is_empty() {
                text.clone()
            } else {
                document_text(rows)
            },
        },
    }
}
