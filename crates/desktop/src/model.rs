//! Desktop render-wire state, mirroring TUI's block machine. See client `render_wire`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use client::complete::Completion;
use client::evolve::UiEvolve;
use client::protocol::{self, Head};
use client::render_wire::{CodeBlock, DocumentSpan, PastRow, RenderMessage};
use client::{CALL_KEY, COMMAND_ROW_PREFIX, LineKind, RESULT_KEY};

/// SPEC's `RenderConfig` defaults before the client sends `Render`.
const DEFAULT_BLOCK_SIZE: usize = 8;
const DEFAULT_BOX_EDGE: usize = 2;

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub enum Effect {
    None,
    Draft(String),
    Completion(Completion),
    RefreshCompletion,
    /// The held interval changed, so cached viewport ordinals are invalid.
    ViewportInvalidated(String),
    PathChunk {
        request: u64,
        data: String,
        offset: u64,
        eof: bool,
        error: Option<String>,
    },
    Evolve(UiEvolve),
    BadFrame(String),
}

pub struct RunClock {
    pub window: String,
    pub started_ms: i64,
}

/// One object of a window's run: a line, a streaming or finished block, or a call.
///
/// # Invariant
///
/// `rows` is the parsed body a `Document` carries; `text` is the raw stream or plain
/// line body. `done` is the TUI's `sealed`: a foldable entry folds only once `done`.
/// `revision` increments on every visible mutation so `memo` rows stay valid.
#[derive(Clone)]
pub struct Entry {
    pub key: String,
    pub index: i64,
    pub kind: LineKind,
    pub tag: String,
    pub text: String,
    /// The paths this body's own text draws, where the server marked them.
    ///
    /// # Invariant
    ///
    /// Byte offsets into `text`, from the answer's last chunk: a result is one text
    /// and carries no fields.
    pub links: Vec<protocol::PathMark>,
    pub rows: Vec<Vec<DocumentSpan>>,
    pub code_blocks: Vec<CodeBlock>,
    pub head: Option<Head>,
    pub done: bool,
    pub document: bool,
    pub streamed: bool,
    pub started_at: i64,
    pub revision: u64,
}

impl Entry {
    fn line(kind: LineKind, text: String) -> Self {
        Self {
            key: String::new(),
            index: 0,
            kind,
            tag: String::new(),
            text,
            links: Vec::new(),
            rows: Vec::new(),
            code_blocks: Vec::new(),
            head: None,
            done: true,
            document: false,
            streamed: false,
            started_at: 0,
            revision: 0,
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    pub fn foldable(&self) -> bool {
        self.kind.folds() || self.head.is_some()
    }

    pub fn folded(&self) -> bool {
        self.done && self.foldable()
    }

    pub fn has_body(&self) -> bool {
        !self.rows.is_empty()
            || !self.text.trim().is_empty()
            || self
                .head
                .as_ref()
                .is_some_and(|head| !head.fields.is_empty())
    }

    pub fn copy_text(&self) -> String {
        if !self.rows.is_empty() {
            return self
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|span| span.text.as_str())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        if !self.text.is_empty() {
            return self.text.clone();
        }
        match &self.head {
            Some(head) => call_detail(head),
            None => self.tag.clone(),
        }
    }

    /// SPEC's folded summary rows, matching the TUI's `summary_rows` shapes.
    pub fn summary_rows(&self) -> Vec<String> {
        match self.kind {
            LineKind::Reasoning => {
                let first = first_line(&self.text);
                let last = last_line(&self.text);
                match (first, last) {
                    (Some(first), Some(last)) if first != last => {
                        vec![format!("{}{}", self.tag, first), format!("… {last}")]
                    }
                    (Some(first), _) => vec![format!("{}{}", self.tag, first)],
                    _ if !self.tag.trim().is_empty() => vec![self.tag.trim_end().to_string()],
                    _ => vec!["thinking…".to_string()],
                }
            }
            LineKind::Inject => match first_line(&self.text) {
                Some(first) => vec![first.to_string()],
                None => vec![String::new()],
            },
            LineKind::ToolOutput | LineKind::ToolError => {
                vec![self.tag.trim_end().to_string()]
            }
            _ => match &self.head {
                Some(head) => vec![head.summary()],
                None => match first_line(&self.text) {
                    Some(first) => vec![first.to_string()],
                    None => vec![self.tag.trim_end().to_string()],
                },
            },
        }
    }
}

/// One window's objects in transcript order, with O(1) key lookup and sealed keys.
pub struct Window {
    pub entries: Vec<Entry>,
    index: HashMap<String, usize>,
    completed: HashSet<String>,
}

impl Window {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
            completed: HashSet::new(),
        }
    }

    fn reindex(&mut self) {
        self.index.clear();
        for (position, entry) in self.entries.iter().enumerate() {
            self.index.insert(entry.key.clone(), position);
        }
    }

    pub fn position(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.position(key).and_then(|at| self.entries.get(at))
    }

    fn remove_at(&mut self, at: usize) -> Option<Entry> {
        if at >= self.entries.len() {
            return None;
        }
        let removed = self.entries.remove(at);
        self.completed.insert(removed.key.clone());
        self.reindex();
        Some(removed)
    }
}

pub struct Model {
    pub windows: HashMap<String, Window>,
    pub sessions: Vec<client::Listed>,
    /// Every marked path, as the layout stated them; the list's pins derive from it.
    pub marks: Vec<String>,
    pub shown: Vec<String>,
    pub command: String,
    pub quota: Vec<client::QuotaRow>,
    pub status: String,
    pub status_kind: LineKind,
    pub server_label: Option<String>,
    pub server_ours: bool,
    pub sticky: Option<String>,
    pub block_size: usize,
    pub box_edge: usize,
    pub ended: Option<String>,
    pub unseen: BTreeSet<String>,
    pub clocks: HashMap<String, RunClock>,
    pub now_ms: i64,
    clock_bucket: i64,
    next_line_id: u64,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            windows: HashMap::new(),
            sessions: Vec::new(),
            marks: Vec::new(),
            shown: Vec::new(),
            command: String::new(),
            quota: Vec::new(),
            status: "starting".to_string(),
            status_kind: LineKind::System,
            server_label: None,
            server_ours: false,
            sticky: None,
            block_size: DEFAULT_BLOCK_SIZE,
            box_edge: DEFAULT_BOX_EDGE,
            ended: None,
            unseen: BTreeSet::new(),
            clocks: HashMap::new(),
            now_ms: wall_millis(),
            clock_bucket: -1,
            next_line_id: 0,
        }
    }
}

impl Model {
    pub fn entries(&self, window: &str) -> &[Entry] {
        self.windows
            .get(window)
            .map(|run| run.entries.as_slice())
            .unwrap_or(&[])
    }

    pub fn is_running(&self) -> bool {
        !self.clocks.is_empty()
    }

    pub fn tick(&mut self, now_ms: i64) -> bool {
        self.now_ms = now_ms;
        if self.clocks.is_empty() {
            return false;
        }
        let bucket = now_ms / 100;
        if bucket == self.clock_bucket {
            return false;
        }
        self.clock_bucket = bucket;
        true
    }

    pub fn spinner_glyph(&self) -> &'static str {
        let phase = ((self.now_ms / 100).rem_euclid(SPINNER.len() as i64)) as usize;
        SPINNER.get(phase).copied().unwrap_or("⠋")
    }

    pub fn clock_for(&self, result_key: &str) -> Option<&RunClock> {
        self.clocks.get(result_key)
    }

    pub fn note(&mut self, kind: LineKind, text: impl Into<String>) {
        self.status_kind = kind;
        self.status = text.into();
    }

    pub fn apply(&mut self, line: &str) -> Effect {
        match serde_json::from_str::<RenderMessage>(line) {
            Ok(frame) => self.apply_frame(frame),
            Err(error) => Effect::BadFrame(error.to_string()),
        }
    }

    fn next_key(&mut self) -> String {
        let key = format!("line-{}", self.next_line_id);
        self.next_line_id = self.next_line_id.saturating_add(1);
        key
    }

    fn stamp(&mut self, entry: &mut Entry) {
        if entry.key.is_empty() {
            entry.key = self.next_key();
        }
    }

    fn push_entry(&mut self, window: &str, mut entry: Entry) -> usize {
        self.stamp(&mut entry);
        let run = self.window_mut(window);
        let position = run.entries.len();
        run.index.insert(entry.key.clone(), position);
        run.entries.push(entry);
        position
    }

    fn window_mut(&mut self, window: &str) -> &mut Window {
        self.windows
            .entry(window.to_string())
            .or_insert_with(Window::new)
    }

    fn seal_entry(&mut self, window: &str, key: &str) {
        let ghost_result = self
            .windows
            .get(window)
            .and_then(|run| run.get(key))
            .is_some_and(|entry| {
                let command_result = key
                    .strip_prefix(RESULT_KEY)
                    .is_some_and(|row| row.starts_with(COMMAND_ROW_PREFIX));
                key.starts_with(RESULT_KEY)
                    && !matches!(entry.kind, LineKind::ToolOutput | LineKind::ToolError)
                    && !command_result
            });
        self.clocks.remove(key);
        if ghost_result {
            if let Some(run) = self.windows.get_mut(window)
                && let Some(at) = run.position(key)
            {
                run.remove_at(at);
            }
            return;
        }
        if let Some(run) = self.windows.get_mut(window) {
            if let Some(at) = run.position(key)
                && let Some(entry) = run.entries.get_mut(at)
            {
                if !entry.document {
                    let kept = entry.text.trim_end().len();
                    entry.text.truncate(kept);
                }
                entry.done = true;
                entry.bump();
            }
            run.completed.insert(key.to_string());
        }
    }

    fn stop_window_clocks(&mut self, window: &str) {
        self.clocks.retain(|_, clock| clock.window != window);
    }

    fn drop_window(&mut self, window: &str) {
        self.windows.remove(window);
        self.stop_window_clocks(window);
    }

    /// The insertion index before the client's canonical transcript anchor.
    ///
    /// # Invariant
    ///
    /// Index-zero live entries are newer than every finished page. The client
    /// supplies `before`; the Desktop never counts history objects to guess it.
    fn position_before(&self, window: &str, before: i64) -> usize {
        let Some(run) = self.windows.get(window) else {
            return 0;
        };
        run.entries
            .iter()
            .position(|entry| entry.index == 0 || entry.index >= before)
            .unwrap_or(run.entries.len())
    }

    fn insert_page(&mut self, window: &str, rows: &[PastRow], before: i64) {
        for row in rows {
            let key = match row {
                PastRow::Call { key, .. } | PastRow::Block { key, .. } => Some(key),
                PastRow::Line { .. } => None,
            };
            if let Some(key) = key
                && let Some(run) = self.windows.get(window)
                && let Some(at) = run.position(key)
                && !run.entries[at].done
            {
                self.windows
                    .get_mut(window)
                    .and_then(|run| run.remove_at(at));
            }
        }
        let existing: HashSet<i64> = self
            .windows
            .get(window)
            .map(|run| {
                run.entries
                    .iter()
                    .map(|entry| entry.index)
                    .filter(|index| *index > 0)
                    .collect()
            })
            .unwrap_or_default();
        let mut fresh: Vec<Entry> = Vec::new();
        let mut keys = Vec::new();
        for row in rows {
            let mut entry = past_entry(row);
            if entry.key.is_empty() {
                entry.key = format!("past-{}", self.next_line_id);
                self.next_line_id = self.next_line_id.saturating_add(1);
            }
            let duplicate = (entry.index > 0 && existing.contains(&entry.index))
                || self
                    .windows
                    .get(window)
                    .is_some_and(|run| run.index.contains_key(&entry.key))
                || keys.contains(&entry.key);
            if !duplicate {
                keys.push(entry.key.clone());
                fresh.push(entry);
            }
        }
        if fresh.is_empty() {
            return;
        }
        let position = self.position_before(window, before);
        let run = self.window_mut(window);
        let insert_at = position.min(run.entries.len());
        run.entries.splice(insert_at..insert_at, fresh);
        run.reindex();
        for key in keys {
            run.completed.insert(key);
        }
    }

    fn trim(&mut self, window: &str, lo: i64, hi: i64) {
        let mut gone: Vec<String> = Vec::new();
        if let Some(run) = self.windows.get_mut(window) {
            run.entries.retain(|entry| {
                if entry.index > 0 && (entry.index < lo || entry.index > hi) {
                    gone.push(entry.key.clone());
                    false
                } else {
                    true
                }
            });
            run.reindex();
        }
        for key in gone {
            self.clocks.remove(&key);
        }
    }

    fn apply_frame(&mut self, frame: RenderMessage) -> Effect {
        self.now_ms = wall_millis();
        match frame {
            RenderMessage::Status { text } => self.note(LineKind::System, text),
            RenderMessage::Note { kind, text } => self.note(kind, text),
            RenderMessage::Server { label, ours } => {
                self.server_label = label;
                self.server_ours = ours;
            }
            RenderMessage::Stopped { session, failed } => {
                self.stop_window_clocks(&session);
                if !self.shown.contains(&session) {
                    self.unseen.insert(session.clone());
                }
                if failed {
                    self.note(LineKind::Error, format!("{session} stopped with an error"));
                }
            }
            RenderMessage::Layout { layout } => {
                self.sessions = layout.listed;
                self.marks = layout.marks;
                // `shown` is the client's statement of the panes there are; a
                // sticky target no session holds is gone.
                self.shown = layout.shown;
                self.command = layout.command;
                self.quota = layout.quota;
                if let Some(sticky) = self.sticky.clone()
                    && !self.sessions.iter().any(|row| row.name == sticky)
                {
                    self.sticky = None;
                }
                self.unseen.retain(|name| !self.shown.contains(name));
            }
            RenderMessage::Render {
                block_size,
                box_edge,
                outline_width: _,
            } => {
                self.block_size = block_size;
                self.box_edge = box_edge;
            }
            // The desktop draws no outline pane; the nodes are the TUI's view.
            RenderMessage::Outline { .. } | RenderMessage::Jump { .. } => {}
            RenderMessage::Line {
                window,
                kind,
                text,
                index,
            } => {
                let mut entry = Entry::line(kind, text);
                entry.index = index;
                self.push_entry(&window, entry);
            }
            RenderMessage::Stream {
                window,
                key,
                kind,
                prefix,
                text,
                done,
                index,
                links,
            } => self.apply_stream(&window, &key, kind, &prefix, &text, done, index, &links),
            RenderMessage::Document {
                window,
                key,
                kind,
                tag,
                rows,
                code_blocks,
                done,
                index,
            } => self.apply_document(&window, &key, kind, tag, rows, code_blocks, done, index),
            RenderMessage::ToolCall {
                window,
                key,
                head,
                streamed,
                started_at,
                index,
            } => self.apply_tool_call(&window, &key, head, streamed, started_at, index),
            RenderMessage::Relabel {
                window,
                key,
                tag,
                kind,
            } => {
                self.clocks.remove(&key);
                if let Some(run) = self.windows.get_mut(&window)
                    && let Some(at) = run.position(&key)
                    && let Some(entry) = run.entries.get_mut(at)
                {
                    entry.tag = tag;
                    entry.kind = kind;
                    entry.bump();
                }
            }
            RenderMessage::Rewrite { window, key, text } => {
                if let Some(run) = self.windows.get_mut(&window)
                    && let Some(at) = run.position(&key)
                    && let Some(entry) = run.entries.get_mut(at)
                    && !entry.done
                    && entry.text != text
                {
                    entry.text = text;
                    entry.bump();
                }
            }
            RenderMessage::Insert {
                window,
                rows,
                before,
            } => {
                self.insert_page(&window, &rows, before);
                return Effect::ViewportInvalidated(window);
            }
            RenderMessage::Replace { window, rows } => {
                self.windows.remove(&window);
                self.stop_window_clocks(&window);
                self.insert_page(&window, &rows, 1);
                return Effect::ViewportInvalidated(window);
            }
            RenderMessage::Trim { window, lo, hi } => {
                self.trim(&window, lo, hi);
                return Effect::ViewportInvalidated(window);
            }
            RenderMessage::Forget { window } | RenderMessage::Clear { window } => {
                self.drop_window(&window);
            }
            RenderMessage::StickySession { name } => self.sticky = name,
            RenderMessage::Draft { text } => return Effect::Draft(text),
            RenderMessage::Repoint { .. } => {
                self.windows.clear();
                self.clocks.clear();
            }
            RenderMessage::Vocabulary { .. } => return Effect::RefreshCompletion,
            // The desktop types a command line: it draws no new-session form.
            RenderMessage::Choices { .. } => {}
            RenderMessage::EvolveReady { .. } => {}
            RenderMessage::Evolve {
                client,
                tui,
                server_bin,
                receipt,
                phase,
                server,
            } => {
                return Effect::Evolve(UiEvolve {
                    client,
                    tui,
                    server_bin,
                    receipt,
                    phase,
                    server,
                });
            }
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
            RenderMessage::PathChunk {
                request,
                data,
                offset,
                eof,
                error,
            } => {
                return Effect::PathChunk {
                    request,
                    data,
                    offset,
                    eof,
                    error,
                };
            }
        }
        Effect::None
    }

    fn apply_stream(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        text: &str,
        done: bool,
        index: i64,
        links: &[protocol::PathMark],
    ) {
        // Assistant bodies travel as `Document` rows; a second text copy would double them.
        if kind == LineKind::Assistant {
            return;
        }
        if self
            .windows
            .get(window)
            .is_some_and(|run| run.completed.contains(key))
        {
            return;
        }
        if done {
            self.clocks.remove(key);
        }
        let existing = self.windows.get(window).and_then(|run| run.position(key));
        if let Some(at) = existing {
            let old_tag = self
                .windows
                .get(window)
                .and_then(|run| run.entries.get(at))
                .map(|entry| entry.tag.clone())
                .unwrap_or_default();
            if !old_tag.is_empty() && old_tag != tag && !tag.is_empty() && !done {
                self.seal_entry(window, key);
                return;
            }
        }
        match (existing, text.is_empty() && done) {
            (Some(at), true) => {
                if let Some(run) = self.windows.get_mut(window)
                    && let Some(entry) = run.entries.get_mut(at)
                {
                    if !tag.is_empty() {
                        entry.tag = tag.to_string();
                    }
                    entry.kind = kind;
                    entry.bump();
                }
                self.seal_entry(window, key);
            }
            (Some(at), false) => {
                if let Some(run) = self.windows.get_mut(window)
                    && let Some(entry) = run.entries.get_mut(at)
                {
                    if index > 0 {
                        entry.index = index;
                    }
                    entry.text.push_str(text);
                    if done {
                        if !tag.is_empty() {
                            entry.tag = tag.to_string();
                        }
                        entry.kind = kind;
                        entry.links = links.to_vec();
                    }
                    entry.bump();
                }
                if done {
                    self.seal_entry(window, key);
                }
            }
            (None, _) if text.trim().is_empty() && tag.is_empty() => {}
            (None, _) => {
                let mut entry = Entry::line(kind, text.to_string());
                entry.key = key.to_string();
                entry.tag = tag.to_string();
                entry.index = index;
                entry.done = false;
                entry.streamed = true;
                entry.links = links.to_vec();
                self.push_entry(window, entry);
                if done {
                    self.seal_entry(window, key);
                }
            }
        }
    }

    fn apply_document(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        tag: String,
        rows: Vec<Vec<DocumentSpan>>,
        code_blocks: Vec<CodeBlock>,
        done: bool,
        index: i64,
    ) {
        let empty = rows
            .iter()
            .all(|row| row.iter().all(|span| span.text.is_empty()));
        if done && empty {
            let is_open = self
                .windows
                .get(window)
                .and_then(|run| run.get(key))
                .is_some_and(|entry| !entry.done);
            if is_open {
                self.seal_entry(window, key);
            }
            return;
        }
        let existing = self.windows.get(window).and_then(|run| run.position(key));
        if let Some(at) = existing {
            let allowed = self
                .windows
                .get(window)
                .and_then(|run| run.entries.get(at))
                .is_some_and(|entry| !entry.done || (entry.document && done));
            if !allowed {
                return;
            }
            if let Some(run) = self.windows.get_mut(window)
                && let Some(entry) = run.entries.get_mut(at)
            {
                entry.kind = kind;
                entry.tag = tag;
                entry.rows = rows;
                entry.code_blocks = code_blocks;
                entry.document = true;
                entry.done = done;
                entry.bump();
            }
            if done {
                self.window_mut(window).completed.insert(key.to_string());
            }
        } else {
            let mut entry = Entry::line(kind, String::new());
            entry.key = key.to_string();
            entry.tag = tag;
            entry.index = index;
            entry.rows = rows;
            entry.code_blocks = code_blocks;
            entry.document = true;
            entry.done = done;
            self.push_entry(window, entry);
            if done {
                self.window_mut(window).completed.insert(key.to_string());
            }
        }
    }

    fn apply_tool_call(
        &mut self,
        window: &str,
        key: &str,
        head: Head,
        streamed: bool,
        started_at: i64,
        index: i64,
    ) {
        if self
            .windows
            .get(window)
            .is_some_and(|run| run.completed.contains(key))
        {
            return;
        }
        let detail = call_detail(&head);
        let kind = LineKind::from_head(head.kind);
        let summary = head.summary();
        let existing = self.windows.get(window).and_then(|run| run.position(key));
        match existing {
            Some(at) => {
                if let Some(run) = self.windows.get_mut(window)
                    && let Some(entry) = run.entries.get_mut(at)
                {
                    entry.kind = kind;
                    entry.tag = summary;
                    entry.text = detail;
                    entry.rows.clear();
                    entry.head = Some(head);
                    entry.done = true;
                    entry.streamed = streamed;
                    entry.started_at = started_at;
                    entry.bump();
                }
                self.window_mut(window).completed.insert(key.to_string());
            }
            None => {
                let mut entry = Entry::line(kind, detail);
                entry.key = key.to_string();
                entry.tag = summary;
                entry.index = index;
                entry.head = Some(head);
                entry.streamed = streamed;
                entry.started_at = started_at;
                self.push_entry(window, entry);
                self.window_mut(window).completed.insert(key.to_string());
            }
        }
        if let Some(call_id) = key.strip_prefix(CALL_KEY)
            && !call_id.starts_with(COMMAND_ROW_PREFIX)
        {
            let result_key = format!("{RESULT_KEY}{call_id}");
            let started_ms = if started_at > 0 {
                started_at
            } else {
                self.now_ms
            };
            self.clocks.insert(
                result_key,
                RunClock {
                    window: window.to_string(),
                    started_ms,
                },
            );
        }
    }
}

pub fn wall_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|span| span.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn last_line(text: &str) -> Option<&str> {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
}

/// The TUI's structured call body, kept as canonical text for copy and fallback.
fn call_detail(call: &Head) -> String {
    let mut rows: Vec<String> = Vec::new();
    if !call.name.is_empty() {
        rows.push(format!("name: {}", call.name));
    }
    if !call.description.is_empty() {
        rows.push(format!("description: {}", call.description));
    }
    for field in &call.fields {
        let name = match field.label.is_empty() {
            true if call.name == "exec" => "args",
            true => "value",
            false => field.label.as_str(),
        };
        let mut lines = field.value.split('\n');
        rows.push(match lines.next() {
            None | Some("") => format!("{name}:"),
            Some(first) => format!("{name}: {first}"),
        });
        rows.extend(lines.map(str::to_string));
    }
    rows.join("\n")
}

fn past_entry(row: &PastRow) -> Entry {
    let mut entry = match row {
        PastRow::Line { kind, text, .. } => Entry::line(*kind, text.clone()),
        PastRow::Call {
            key,
            head,
            streamed,
            ..
        } => {
            let mut entry = Entry::line(LineKind::from_head(head.kind), call_detail(head));
            entry.key = key.clone();
            entry.tag = head.summary();
            entry.head = Some(head.clone());
            entry.streamed = *streamed;
            entry.done = true;
            entry
        }
        PastRow::Block {
            key,
            kind,
            tag,
            text,
            rows,
            code_blocks,
            ..
        } => {
            let mut entry = Entry::line(*kind, text.clone());
            entry.key = key.clone();
            entry.tag = tag.clone();
            entry.rows = rows.clone();
            entry.code_blocks = code_blocks.clone();
            entry.document = !rows.is_empty();
            entry.done = true;
            entry
        }
    };
    entry.index = row.index();
    entry
}
