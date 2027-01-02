//! `gongga-client`: the client process a UI starts, one pipe in and one out.
//!
//! See `docs/notes/client-pipe.md`.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use gongga_client::frame::Frame;
use gongga_client::render_wire::{
    Choices, CursorMessage, PastRow, RenderMessage, UiIntent, WireSink, decode_intent, encode_frame,
};
use gongga_client::runtime::{self, Frontend, FrontendEvent, Server};
use gongga_client::terminal_text::{TerminalText, terminal_text};
use gongga_client::window_refill::WindowFacts;
use gongga_client::window_roster::Roster;
use gongga_client::window_state::State;
use gongga_client::window_sync::WindowView;
use gongga_client::{COMMAND_WINDOW, Client, Layout, LineKind, Listed, Sink, protocol};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

/// The sentence this program answers `--help` with.
const ABOUT: &str = "Gongga client: JSON Lines from a UI, UDP to a server";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = gongga_client::parse_argv("gongga-client", ABOUT);
    if args.command.is_some() {
        anyhow::bail!("gongga-client speaks the pipe protocol; a command belongs to gongga-cli");
    }
    // The UI passes its own pid; the server follows that pid, not this one.
    let owner_pid = args.parent.unwrap_or_else(|| std::process::id());

    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    // One writer owns stdout: Sink is synchronous and must never await a pipe.
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(frame) = rx.recv().await {
            let mut batch = frame;
            // Batch queued frames up to BURST_BYTES per write; no frame is dropped.
            while batch.len() < runtime::BURST_BYTES {
                match rx.try_recv() {
                    Ok(next) => batch.push_str(&next),
                    Err(_) => break,
                }
            }
            if out.write_all(batch.as_bytes()).await.is_err() {
                break;
            }
            if out.flush().await.is_err() {
                break;
            }
        }
    });

    // Read stdin on one OS thread: async stdio costs a blocking-pool hop per read.
    let (line_tx, line_rx) = mpsc::unbounded_channel::<std::io::Result<String>>();
    std::thread::spawn(move || {
        let mut input = std::io::BufReader::new(std::io::stdin());
        loop {
            let mut line = String::new();
            match std::io::BufRead::read_line(&mut input, &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if line_tx.send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = line_tx.send(Err(e));
                    break;
                }
            }
        }
    });
    let result = runtime::run(&args, owner_pid, |_, root, endpoint| {
        // The frame keeps nothing across endpoints, and the copy is the client's.
        let frame = Frame::new();
        let roster = Roster::new(root, endpoint);
        Ok(Box::new(PipeFrontend::new(line_rx, tx, frame, roster)) as Box<dyn Frontend>)
    })
    .await;
    // The front-end drops its sender with the loop, so the writer drains and ends.
    let _ = writer.await;
    result
}

struct PipeFrontend {
    lines: mpsc::UnboundedReceiver<std::io::Result<String>>,
    out: mpsc::UnboundedSender<String>,
    frame: Frame,
    roster: Roster,
    server: Option<Server>,
    sticky: Option<String>,
    /// The windows the last layout drew: a change on either side has to be asked for again.
    shown: Vec<String>,
    /// The cap and margin last put on the wire, so a repeat costs no frame.
    render: Option<(usize, usize, usize)>,
    draft: bool,
    layout: Option<Layout>,
    status: Option<String>,
    /// Every answer on screen, by window and key: rows need the whole text, so it
    /// lives here, not in a replaceable front-end.
    answers: HashMap<String, HashMap<String, Answer>>,
    /// Non-final assistant bodies whose newest text has not been emitted yet, by due instant.
    dirty_docs: BTreeMap<(String, String), tokio::time::Instant>,
    /// One parser per streaming body: an escape may cross any number of deltas.
    streams: HashMap<String, HashMap<String, TerminalText>>,
    /// The columns each window's body is fitted to, as the pane last said.
    widths: HashMap<String, usize>,
}

/// One answer being written, and the last state of it a frame carried.
struct Answer {
    kind: LineKind,
    tag: String,
    text: String,
    done: bool,
    /// When this answer's last `Document` was emitted; `None` before the first one.
    painted_at: Option<tokio::time::Instant>,
    /// The transcript row this answer is written as; a refit restates the same one.
    ///
    /// # Invariant
    ///
    /// Kept here because a width change restates a body with no live event behind
    /// it: the row is what the front-end places the object by, and it can only come
    /// from the frame that wrote the body. See `docs/notes/client-render-wire.md`.
    index: i64,
}

fn terminal_head(head: &protocol::Head) -> protocol::Head {
    let mut head = head.clone();
    head.name = terminal_text(&head.name);
    head.description = terminal_text(&head.description);
    for field in &mut head.fields {
        field.label = terminal_text(&field.label);
        field.value = terminal_text(&field.value);
    }
    head
}

/// What a window is fitted to before its pane has said: a comfortable line.
const DEFAULT_COLUMNS: usize = 80;

/// How long a streaming body waits between intermediate document snapshots.
///
/// # Invariant
///
/// A `done` snapshot never waits for this interval; the first snapshot of a body
/// is also immediate, so only a body that already painted on screen coalesces.
const DOC_PAINT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

impl PipeFrontend {
    fn new(
        lines: mpsc::UnboundedReceiver<std::io::Result<String>>,
        out: mpsc::UnboundedSender<String>,
        frame: Frame,
        roster: Roster,
    ) -> Self {
        Self {
            lines,
            out,
            frame,
            roster,
            server: None,
            sticky: None,
            shown: Vec::new(),
            render: None,
            draft: false,
            layout: None,
            status: None,
            answers: HashMap::new(),
            dirty_docs: BTreeMap::new(),
            streams: HashMap::new(),
            widths: HashMap::new(),
        }
    }

    /// Adds one delta of an answer; non-final snapshots follow the paint cadence.
    ///
    /// # Invariant
    ///
    /// Only `LineKind::Assistant` accumulates, and a key reused by another kind
    /// drops both its text and any pending snapshot: a stale body must never be
    /// drawn where the new one belongs. A body that is not emitted here goes to
    /// `dirty_docs` and is emitted by the timer or a later final/interval delta.
    fn answer(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        delta: &str,
        done: bool,
        index: i64,
    ) -> Option<RenderMessage> {
        if kind != LineKind::Assistant {
            self.drop_answer(window, key);
            return None;
        }
        let now = tokio::time::Instant::now();
        let id = (window.to_string(), key.to_string());
        let deferred_due = {
            let entry = self
                .answers
                .entry(window.to_string())
                .or_default()
                .entry(key.to_string())
                .or_insert_with(|| Answer {
                    kind,
                    tag: tag.to_string(),
                    text: String::new(),
                    done,
                    index,
                    painted_at: None,
                });
            if index > 0 {
                entry.index = index;
            }
            entry.tag = tag.to_string();
            entry.text.push_str(delta);
            entry.done = done;
            if done
                || entry
                    .painted_at
                    .is_none_or(|at| now.duration_since(at) >= DOC_PAINT_INTERVAL)
            {
                entry.painted_at = Some(now);
                None
            } else {
                entry.painted_at.map(|at| at + DOC_PAINT_INTERVAL)
            }
        };
        if let Some(due) = deferred_due {
            self.dirty_docs.entry(id).or_insert(due);
            return None;
        }
        self.dirty_docs.remove(&id);
        self.document_of(window, key)
    }

    /// Replaces an answer's whole text: what a rewrite of a derived body means.
    fn rewritten(&mut self, window: &str, key: &str, text: &str) -> Option<RenderMessage> {
        let entry = self
            .answers
            .get_mut(window)
            .and_then(|held| held.get_mut(key))?;
        entry.text.clear();
        entry.text.push_str(text);
        entry.painted_at = Some(tokio::time::Instant::now());
        self.document_of(window, key)
    }

    /// A page's answers are fitted here: one body rule, and a width change restates it.
    fn page_rows(&mut self, window: &str, rows: &[PastRow]) -> Vec<PastRow> {
        let width = self.widths.get(window).copied().unwrap_or(DEFAULT_COLUMNS);
        rows.iter()
            .map(|row| match row {
                PastRow::Call {
                    index,
                    key,
                    head,
                    streamed,
                } => PastRow::Call {
                    index: *index,
                    key: key.clone(),
                    head: terminal_head(head),
                    streamed: *streamed,
                },
                PastRow::Line { index, kind, text } => PastRow::Line {
                    index: *index,
                    kind: *kind,
                    text: terminal_text(text),
                },
                PastRow::Block {
                    index,
                    key,
                    kind,
                    tag,
                    text,
                    rows: past_rows,
                    code_blocks: past_code_blocks,
                } => {
                    let tag = terminal_text(tag);
                    let text = terminal_text(text);
                    if *kind == LineKind::Assistant {
                        self.answers.entry(window.to_string()).or_default().insert(
                            key.clone(),
                            Answer {
                                kind: *kind,
                                tag: tag.clone(),
                                text: text.clone(),
                                done: true,
                                index: *index,
                                painted_at: Some(tokio::time::Instant::now()),
                            },
                        );
                        self.drop_dirty_key(window, key);
                        let document = gongga_client::document::parse(&text, width);
                        PastRow::Block {
                            index: *index,
                            key: key.clone(),
                            kind: *kind,
                            tag,
                            rows: document.rows,
                            code_blocks: document.code_blocks,
                            text,
                        }
                    } else {
                        PastRow::Block {
                            index: *index,
                            key: key.clone(),
                            kind: *kind,
                            tag,
                            rows: past_rows.to_vec(),
                            code_blocks: past_code_blocks.to_vec(),
                            text,
                        }
                    }
                }
            })
            .collect()
    }

    fn plain_stream(&mut self, window: &str, key: &str, text: &str, done: bool) -> String {
        let streams = self.streams.entry(window.to_string()).or_default();
        let plain = streams.entry(key.to_string()).or_default().push(text);
        if done {
            streams.remove(key);
            if streams.is_empty() {
                self.streams.remove(window);
            }
        }
        plain
    }

    fn drop_answer(&mut self, window: &str, key: &str) {
        if let Some(held) = self.answers.get_mut(window) {
            held.remove(key);
        }
        self.drop_dirty_key(window, key);
    }

    fn drop_window(&mut self, window: &str) {
        self.answers.remove(window);
        self.streams.remove(window);
        self.drop_dirty_window(window);
    }

    fn drop_dirty_key(&mut self, window: &str, key: &str) {
        self.dirty_docs
            .remove(&(window.to_string(), key.to_string()));
    }

    fn drop_dirty_window(&mut self, window: &str) {
        self.dirty_docs.retain(|(held, _), _| held != window);
    }

    fn next_dirty_deadline(&self) -> Option<tokio::time::Instant> {
        self.dirty_docs.values().min().copied()
    }

    /// Emits dirty snapshots whose due instant has come; `send` filters hidden windows.
    fn flush_due_documents(&mut self, now: tokio::time::Instant) {
        let due: Vec<(String, String)> = self
            .dirty_docs
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for (window, key) in due {
            self.drop_dirty_key(&window, &key);
            if let Some(entry) = self
                .answers
                .get_mut(&window)
                .and_then(|held| held.get_mut(&key))
            {
                entry.painted_at = Some(now);
            }
            self.emit_document(&window, &key);
        }
    }

    /// The columns a pane can draw: a width that changed re-states every body in it.
    fn refit(&mut self, window: &str, columns: usize) {
        if self.widths.insert(window.to_string(), columns.max(1)) == Some(columns.max(1)) {
            return;
        }
        let keys: Vec<String> = self
            .answers
            .get(window)
            .map(|held| held.keys().cloned().collect())
            .unwrap_or_default();
        for key in keys {
            self.emit_document(window, &key);
        }
    }

    /// Puts one body on the wire as the rows this window is fitted to.
    fn emit_document(&mut self, window: &str, key: &str) {
        if !self.shows(window) {
            return;
        }
        if let Some(message) = self.document_of(window, key) {
            self.send(message);
        }
    }

    /// The frame that states one answer as rows, for the caller to queue.
    ///
    /// # Invariant
    ///
    /// Built here and sent by whoever got it: a document that overtook the row's
    /// own frames would be drawn into a window that is about to be cleared. See
    /// `docs/notes/client-pipe.md`.
    fn document_of(&mut self, window: &str, key: &str) -> Option<RenderMessage> {
        let width = self.widths.get(window).copied().unwrap_or(DEFAULT_COLUMNS);
        let entry = self.answers.get(window).and_then(|held| held.get(key))?;
        let document = gongga_client::document::parse(&entry.text, width);
        Some(RenderMessage::Document {
            window: window.to_string(),
            key: key.to_string(),
            kind: entry.kind,
            tag: entry.tag.clone(),
            rows: document.rows,
            code_blocks: document.code_blocks,
            done: entry.done,
            index: entry.index,
        })
    }

    fn shows(&self, window: &str) -> bool {
        window == COMMAND_WINDOW || self.shown.iter().any(|name| name == window)
    }

    /// Sends one visible frame; hidden session drawings stay in the copy.
    fn send(&mut self, message: RenderMessage) {
        if let RenderMessage::Status { text } = &message {
            if self.status.as_ref() == Some(text) {
                return;
            }
            self.status = Some(text.clone());
        }
        if let RenderMessage::Layout { layout } = &message {
            if self.layout.as_ref() == Some(layout) {
                return;
            }
            self.layout = Some(layout.clone());
            // The windows this pipe draws: a leaving one gets no frame until shown again.
            self.shown = layout.shown.clone();
            // The list is a record of the past, written before any greeting.
            if let Err(e) = self.roster.know(&layout.listed) {
                eprintln!("client could not record the session list: {e}");
            }
        }
        if let RenderMessage::Forget { window } = &message {
            self.frame.forget(window);
        }
        if message.window().is_some_and(|window| !self.shows(window))
            && !matches!(
                message,
                RenderMessage::Forget { .. } | RenderMessage::Clear { .. }
            )
        {
            return;
        }
        match encode_frame(&message) {
            Ok(frame) => {
                let _ = self.out.send(frame);
            }
            Err(e) => eprintln!("client could not encode a frame: {e}"),
        }
    }

    /// Eats the cursor half: those answers are the client's, never the UI's.
    fn consume(&mut self, cursor: CursorMessage) {
        self.frame.consume(cursor);
    }

    fn note(&mut self, text: String) {
        self.send(RenderMessage::Note {
            kind: LineKind::Error,
            text,
        });
    }
}

impl WindowFacts for PipeFrontend {
    fn room_of(&self, window: &str) -> Option<usize> {
        self.frame.room_of(window)
    }
    fn note_room(&mut self, window: &str, rows: usize) {
        self.frame.note_room(window, rows);
    }
    // A width is this daemon's own bookkeeping: the rows it already sent are refitted.
    fn note_columns(&mut self, window: &str, columns: usize) {
        self.refit(window, columns);
    }
    // Only a real vocabulary change is a frame; the UI asks for candidates itself.
    fn refresh_completion(&mut self, version: u64) {
        self.send(RenderMessage::Vocabulary { version });
    }
}

impl WindowView for PipeFrontend {
    fn show_state(&mut self, state: &State) {
        let name = state.sticky().get("session").map(str::to_owned);
        if name != self.sticky {
            self.sticky = name.clone();
            self.send(RenderMessage::StickySession { name });
        }
        // `keep_rows` is the copy's decision: send a range, not a number for the drawing to apply.
        let render = (
            state.block_size().0,
            state.box_edge().0,
            state.outline_width().0,
        );
        if self.render != Some(render) {
            self.render = Some(render);
            self.send(RenderMessage::Render {
                block_size: render.0,
                box_edge: render.1,
                outline_width: render.2,
            });
        }
    }
    // A popup is the UI's own; only a vocabulary change crosses the pipe.
    fn refresh_completion(&mut self) {}
    fn refresh_lines(&mut self, client: &Client) {
        let mut sink = PipeSink::new(self);
        client.refresh(&mut sink);
    }
    fn take_settled(&mut self) -> Vec<(u64, bool)> {
        self.frame.take_settled()
    }
}

impl Frontend for PipeFrontend {
    fn next_event(&mut self) -> Pin<Box<dyn Future<Output = FrontendEvent> + Send + '_>> {
        Box::pin(async move {
            loop {
                let deadline = self.next_dirty_deadline();
                tokio::select! {
                    biased;
                    line = self.lines.recv() => match line {
                        Some(Ok(line)) if line.trim().is_empty() => continue,
                        Some(Ok(line)) => match decode_intent(&line) {
                            Ok(intent) => {
                                if matches!(&intent, UiIntent::Submit { .. }) {
                                    self.draft = false;
                                }
                                return FrontendEvent::Intent(intent);
                            }
                            // A bad line is news, not a silently dropped frame.
                            Err(e) => self.note(format!("unreadable intent: {e}")),
                        },
                        None => return FrontendEvent::Closed,
                        Some(Err(e)) => {
                            self.note(format!("the UI pipe ended: {e}"));
                            return FrontendEvent::Closed;
                        }
                    },
                    // Timer runs between sinks: after prior frames, before later clears.
                    _ = async move {
                        match deadline {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        self.flush_due_documents(tokio::time::Instant::now());
                    }
                }
            }
        })
    }

    // EOF on stdin is the UI going away; a Quit intent is the operator's.
    fn closing(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(std::future::pending())
    }
    fn sink(&mut self) -> Box<dyn Sink + '_> {
        Box::new(PipeSink::new(self))
    }
    // The roster is the client's own record of what a greeting replaced.
    fn known_list(&self) -> Vec<Listed> {
        self.roster.load()
    }
    fn show_completion(&mut self, completion: &gongga_client::Completion) {
        self.send(RenderMessage::Completion {
            line: completion.line.clone(),
            cursor: completion.cursor,
            start: completion.start,
            end: completion.end,
            subject: completion.subject.clone(),
            items: completion.items.clone(),
        });
    }
    fn show_choices(&mut self, choices: &Choices) {
        self.send(RenderMessage::Choices {
            models: choices.models.clone(),
            default_model: choices.default_model.clone(),
            cwds: choices.cwds.clone(),
        });
    }
    fn set_server(&mut self, server: Option<Server>) {
        self.server = server;
        self.send(RenderMessage::Server {
            label: server.map(|s| s.label()),
            ours: server.is_some_and(Server::is_ours),
        });
    }
    fn evolve(&mut self, request: &gongga_client::evolve::UiEvolve) {
        self.send(RenderMessage::Evolve {
            client: request.client.clone(),
            tui: request.tui.clone(),
            server_bin: request.server_bin.clone(),
            receipt: request.receipt.clone(),
            phase: request.phase.clone(),
            server: request.server,
        });
    }
    fn evolve_ready(&mut self, protocol: u32) {
        self.send(RenderMessage::EvolveReady { protocol });
    }
    fn repoint(&mut self, client_home: &Path, endpoint: &str) {
        self.roster.repoint(client_home, endpoint);
        self.layout = None;
        self.status = None;
        self.send(RenderMessage::Repoint {
            endpoint: endpoint.to_string(),
        });
    }
    fn restore_input(&mut self, text: &str) {
        self.draft = true;
        self.send(RenderMessage::Draft {
            text: text.to_string(),
        });
    }
    fn has_draft(&self) -> bool {
        self.draft
    }
    fn server_is_ours(&self) -> bool {
        self.server.is_some_and(Server::is_ours)
    }
    fn restore(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}

/// One call's worth of `Sink`, drained onto the pipe when it goes away.
struct PipeSink<'a> {
    front: &'a mut PipeFrontend,
    wire: WireSink,
}

impl<'a> PipeSink<'a> {
    fn new(front: &'a mut PipeFrontend) -> Self {
        Self {
            front,
            wire: WireSink::default(),
        }
    }
}

impl Drop for PipeSink<'_> {
    fn drop(&mut self) {
        // A Document snapshot supersedes the adjacent one for its key; a terminal Stream covers its Relabel.
        let frames = self.wire.take_render();
        let mut out = Vec::with_capacity(frames.len());
        for message in frames {
            match &message {
                RenderMessage::Document { window, key, .. } => {
                    if matches!(
                        out.last(),
                        Some(RenderMessage::Document { window: w, key: k, .. })
                            if w == window && k == key
                    ) {
                        if let Some(last) = out.last_mut() {
                            *last = message;
                        }
                        continue;
                    }
                }
                RenderMessage::Relabel {
                    window,
                    key,
                    tag,
                    kind,
                } => {
                    if matches!(
                        out.last(),
                        Some(RenderMessage::Stream {
                            window: w,
                            key: k,
                            kind: prev_kind,
                            prefix,
                            text,
                            done,
                            ..
                        }) if w == window
                            && k == key
                            && prev_kind == kind
                            && *done
                            && text.is_empty()
                            && prefix == tag
                    ) {
                        continue;
                    }
                }
                _ => {}
            }
            out.push(message);
        }
        for message in out {
            self.front.send(message);
        }
        for cursor in self.wire.take_cursor() {
            self.front.consume(cursor);
        }
    }
}

impl Sink for PipeSink<'_> {
    fn row(&mut self, window: &str, index: i64) {
        self.wire.set_row(window, index);
    }

    fn line(&mut self, window: &str, kind: LineKind, text: &str) {
        let text = terminal_text(text);
        // A user message is a transcript row replayed from `events()`. Recording it here too drew it twice.
        if matches!(
            kind,
            LineKind::Command | LineKind::Result | LineKind::System | LineKind::Error
        ) {}
        self.wire.line(window, kind, &text);
    }
    fn stream(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        done: bool,
    ) {
        let text = self.front.plain_stream(window, key, text, done);
        let prefix = terminal_text(prefix);
        let index = self.wire.row_of(window);
        // Assistant draws as Document only; a deferred one waits for its timer.
        let is_assistant = kind == LineKind::Assistant;
        if let Some(message) = self
            .front
            .answer(window, key, kind, &prefix, &text, done, index)
        {
            self.wire.push(message);
        } else if !is_assistant {
            self.wire.stream(window, key, kind, &prefix, &text, done);
        }
    }
    fn status(&mut self, text: &str) {
        let text = terminal_text(text);
        self.wire.status(&text);
    }
    fn note(&mut self, kind: LineKind, text: &str) {
        let text = terminal_text(text);
        self.wire.note(kind, &text);
    }
    fn layout(&mut self, layout: &Layout) {
        // A name's server row is the client's to write, from the session list it is
        // handed; this half only draws.
        self.wire.layout(layout);
    }
    fn outline(&mut self, window: &str, nodes: &[protocol::OutlineNode]) {
        self.wire.outline(window, nodes);
    }
    fn jump(&mut self, window: &str, index: i64) {
        self.wire.jump(window, index);
    }
    fn rewrite(&mut self, window: &str, key: &str, text: &str) {
        let text = terminal_text(text);
        if let Some(streams) = self.front.streams.get_mut(window) {
            streams.remove(key);
            if streams.is_empty() {
                self.front.streams.remove(window);
            }
        }
        self.wire.rewrite(window, key, &text);
        if let Some(message) = self.front.rewritten(window, key, &text) {
            self.wire.push(message);
        }
        self.front.drop_dirty_key(window, key);
    }
    fn replace_stream(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
    ) {
        self.rewrite(window, key, text);
        self.stream(window, key, kind, prefix, "", true);
    }
    fn tool_call(
        &mut self,
        window: &str,
        key: &str,
        head: &protocol::Head,
        streamed: bool,
        started_at: i64,
    ) {
        let head = terminal_head(head);
        self.wire
            .tool_call(window, key, &head, streamed, started_at);
    }
    fn relabel(&mut self, window: &str, key: &str, tag: &str, kind: LineKind) {
        let tag = terminal_text(tag);
        if kind == LineKind::Assistant
            && let Some(entry) = self
                .front
                .answers
                .get_mut(window)
                .and_then(|held| held.get_mut(key))
        {
            entry.tag = tag.clone();
        }
        self.wire.relabel(window, key, &tag, kind);
    }
    fn forget(&mut self, window: &str) {
        self.wire.forget(window);
        self.front.drop_window(window);
    }
    fn clear(&mut self, window: &str) {
        self.wire.clear(window);
        self.front.drop_window(window);
    }
    fn sticky_session(&mut self, name: Option<&str>) {
        self.wire.sticky_session(name);
    }
    fn stopped(&mut self, session: &str, failed: bool) {
        self.wire.stopped(session, failed);
    }
    fn settled(&mut self, id: u64, ok: bool) {
        self.wire.settled(id, ok);
    }
    fn path_chunk(
        &mut self,
        request: u64,
        data: String,
        offset: u64,
        eof: bool,
        error: Option<String>,
    ) {
        self.wire.push(RenderMessage::PathChunk {
            request,
            data,
            offset,
            eof,
            error,
        });
    }
    fn insert_page(&mut self, window: &str, rows: &[PastRow], before: i64) {
        let rows = self.front.page_rows(window, rows);
        self.wire.insert_page(window, &rows, before);
    }

    fn replace(&mut self, window: &str, rows: &[PastRow]) {
        let rows = self.front.page_rows(window, rows);
        self.front.drop_dirty_window(window);
        self.wire.replace(window, &rows);
    }

    fn trim(&mut self, window: &str, lo: i64, hi: i64) {
        self.front.drop_dirty_window(window);
        self.wire.trim(window, lo, hi);
    }
}
