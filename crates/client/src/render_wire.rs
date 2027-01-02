//! The serialized rendering vocabulary a client daemon speaks to its front-ends.
//!
//! See `docs/notes/client-render-wire.md`.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Item, Layout, LineKind, Sink, protocol};

/// One run of a document row: its words, and the class that says how they look.
///
/// # Invariant
///
/// A class is what a run *is* (strong, code, a marker), never a colour or a font: the
/// front-end owns the ink, and two front-ends drawing one answer differ only there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentSpan {
    pub text: String,
    pub class: SpanClass,
    /// The semantic destination behind this run, when it is a link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<LinkTarget>,
}

/// Where a clickable run points, before a session's place resolves relative paths.
///
/// # Invariant
///
/// The destination is never recovered by re-parsing a row's printed text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LinkTarget {
    Url { url: String },
    Path { path: String },
}

/// One fenced code block in a document, kept whole for a front-end copy action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeBlock {
    /// The document row holding the opening fence and its copy button.
    pub row: usize,
    /// The source between the fences, without display wrapping.
    pub text: String,
}

impl DocumentSpan {
    pub fn of(text: impl Into<String>, class: SpanClass) -> Self {
        Self {
            text: text.into(),
            class,
            target: None,
        }
    }

    /// The same words, carrying their destination.
    pub fn with_target(mut self, target: LinkTarget) -> Self {
        self.target = Some(target);
        self
    }

    /// The same words, drawn as a heading.
    pub fn heading(self) -> Self {
        Self {
            class: SpanClass::Heading,
            ..self
        }
    }

    /// The same words, drawn as a heading or an emphasised run.
    pub fn strong(self) -> Self {
        match self.class {
            // A heading's words are often already strong: one class says it once.
            SpanClass::Text => Self {
                class: SpanClass::Strong,
                ..self
            },
            _ => self,
        }
    }
}

/// What a run is, as SPEC's `colored markdown` spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanClass {
    Text,
    /// A heading is not a bold word: a front-end draws it as one, and the words it
    /// holds read as strong inside it.
    Heading,
    Strong,
    Emphasis,
    Strike,
    Code,
    /// A line of a fenced block: the same words as `Code`, drawn as a block rather
    /// than as a word in a sentence.
    CodeBlock,
    /// A list's bullet, a quote's bar, a heading's own mark.
    Marker,
    /// An address, printed after the words that carry it.
    Link,
}

/// What a front-end draws: semantic kinds and text, never colours or columns.
///
/// # Invariant
///
/// Every transcript index owns exactly one render object, in transcript order, and
/// every drawing frame names its own row: `index` is the row the object is written
/// as, `0` while the frame that names its row has not arrived yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RenderMessage {
    Line {
        window: String,
        kind: LineKind,
        text: String,
        index: i64,
    },
    Stream {
        window: String,
        key: String,
        kind: LineKind,
        prefix: String,
        text: String,
        done: bool,
        index: i64,
        /// The paths the block's own text draws, read off the answer's return shape.
        #[serde(default)]
        links: Vec<protocol::PathMark>,
    },
    Status {
        text: String,
    },
    Note {
        kind: LineKind,
        text: String,
    },
    Layout {
        layout: Layout,
    },
    /// The window's own cap and margin: why a block stops growing, and how much of
    /// its width a box gives back.
    ///
    /// # Invariant
    ///
    /// Sent when it changes, and on the first sync after a front-end attaches: the
    /// setting lives in the client, and the process that draws is another one.
    Render {
        block_size: usize,
        box_edge: usize,
        /// The columns each shown window gives its history outline; `0` folds it.
        outline_width: usize,
    },
    /// One window's history outline: its nodes, the client's key marks merged.
    Outline {
        window: String,
        nodes: Vec<protocol::OutlineNode>,
    },
    /// Place the window's events at a transcript row the run now holds.
    Jump {
        window: String,
        index: i64,
    },
    /// The run is replaced whole, by the objects of one interval in table order.
    Replace {
        window: String,
        rows: Vec<PastRow>,
    },
    /// Finished rows inserted at a canonical transcript anchor.
    ///
    /// # Invariant
    ///
    /// The client has already ordered and deduplicated the page. `before` is the
    /// transcript index that must follow the page. Front-ends insert, never merge
    /// or guess an ordinal anchor. See `docs/notes/client-render-wire.md`.
    Insert {
        window: String,
        rows: Vec<PastRow>,
        before: i64,
    },
    /// The run keeps only the closed transcript interval `[lo, hi]`.
    ///
    /// # Invariant
    ///
    /// Rows outside the interval leave. The client owns the bound, so front-ends
    /// never count objects from an end.
    Trim {
        window: String,
        lo: i64,
        hi: i64,
    },
    /// A body as finished rows: SPEC's `output`, already parsed and already fitted to
    /// the width the front-end stated.
    ///
    /// # Invariant
    ///
    /// The rows are the whole body, not the part that grew: a document is derived from
    /// its source, and one more delta can change a row above the last one, so a
    /// front-end replaces what it holds by `key` instead of appending. See
    /// `docs/notes/client-document.md`.
    Document {
        window: String,
        key: String,
        kind: LineKind,
        tag: String,
        rows: Vec<Vec<DocumentSpan>>,
        #[serde(default)]
        code_blocks: Vec<CodeBlock>,
        done: bool,
        index: i64,
    },
    Rewrite {
        window: String,
        key: String,
        text: String,
    },
    ToolCall {
        window: String,
        key: String,
        head: protocol::Head,
        streamed: bool,
        /// When the tool began, as the server said: what a window's clock counts from.
        #[serde(default)]
        started_at: i64,
        index: i64,
    },
    Relabel {
        window: String,
        key: String,
        tag: String,
        kind: LineKind,
    },
    Forget {
        window: String,
    },
    Clear {
        window: String,
    },
    StickySession {
        name: Option<String>,
    },
    Stopped {
        session: String,
        failed: bool,
    },
    /// The unsent line goes back into the input, not into a note.
    Draft {
        text: String,
    },
    /// The header's own / not own label, already spelled for the operator.
    Server {
        label: Option<String>,
        ours: bool,
    },
    /// A handoff successor client is ready at its staged protocol.
    ///
    /// # Invariant
    ///
    /// Local client-to-TUI only: readiness is the successor runtime being up,
    /// lock held, never a server connection.
    EvolveReady {
        protocol: u32,
    },
    /// `connect_server` moved the address: drop the old endpoint's rows.
    Repoint {
        endpoint: String,
    },
    /// The command vocabulary changed: ask again for the current line's words.
    Vocabulary {
        version: u64,
    },
    /// Replace this window and its client from a validated staged pair.
    Evolve {
        client: PathBuf,
        tui: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_bin: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phase: Option<PathBuf>,
        #[serde(default)]
        server: bool,
    },
    /// The candidates for one `Complete` intent, and the token they replace.
    ///
    /// # Invariant
    ///
    /// The answer carries the line and caret it was asked about, because a window
    /// keeps reading keys while the round trip is out: an answer for the words that
    /// were there is not an answer for the words that are.
    Completion {
        line: String,
        cursor: usize,
        start: usize,
        end: usize,
        subject: Option<String>,
        items: Vec<Item>,
    },
    /// One chunk answer for a front-end's `FetchPath`, carried outside the transcript.
    ///
    /// # Invariant
    ///
    /// `error` set means the fetch failed and `data` is empty; otherwise `offset` is
    /// the offset of the next chunk when `eof` is false.
    PathChunk {
        request: u64,
        data: String,
        offset: u64,
        eof: bool,
        error: Option<String>,
    },
    /// What a new session can be asked for: every model with what it takes, and the
    /// directories it could work in.
    ///
    /// # Invariant
    ///
    /// The whole roster and the whole list of directories, never a delta: the answer
    /// replaces whatever the form held, so an edit between two asks leaves no stale
    /// row behind. A directory is spelled as `new_session`'s `config.workspace.cwd`
    /// states one, and its first entry is where a session stating none starts. See
    /// `docs/notes/client-render-wire.md`.
    Choices {
        models: Vec<ModelChoice>,
        default_model: Option<String>,
        cwds: Vec<String>,
    },
}

/// One model the new-session form can offer, with the levels it takes.
///
/// # Invariant
///
/// The levels are the roster's own spelling, as the `new_session` schema
/// publishes them. An empty list is a model whose roster entry states no level,
/// never a model that takes none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoice {
    /// `provider/model`, as `--model` spells it.
    pub model: String,
    pub thinking: Vec<String>,
}

/// What a new session can be asked for, as the client answers one question.
///
/// # Invariant
///
/// The three fields `RenderMessage::Choices` carries, so the question has one shape
/// from the client to the page. `cwds` is spelled as `new_session`'s
/// `config.workspace.cwd` takes a directory, and its first entry is where a session
/// that states no directory starts. See `docs/notes/client-catalog.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub models: Vec<ModelChoice>,
    pub default_model: Option<String>,
    pub cwds: Vec<String>,
}

impl RenderMessage {
    /// The session window this frame draws, when it belongs to one.
    ///
    /// # Invariant
    ///
    /// Control frames have no window. A front-end can therefore filter hidden
    /// session drawings without suppressing layout, status or command answers.
    pub fn window(&self) -> Option<&str> {
        match self {
            Self::Line { window, .. }
            | Self::Stream { window, .. }
            | Self::Replace { window, .. }
            | Self::Insert { window, .. }
            | Self::Trim { window, .. }
            | Self::Document { window, .. }
            | Self::Rewrite { window, .. }
            | Self::ToolCall { window, .. }
            | Self::Relabel { window, .. }
            | Self::Forget { window, .. }
            | Self::Clear { window, .. }
            | Self::Outline { window, .. }
            | Self::Jump { window, .. } => Some(window),
            _ => None,
        }
    }
}

/// One finished interval object, carrying its transcript index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "row", rename_all = "snake_case")]
pub enum PastRow {
    /// A call stays structured instead of flattening into streamed text.
    ///
    /// # Invariant
    ///
    /// Its key pairs it with the result; its index supplies transcript order.
    Call {
        index: i64,
        key: String,
        head: protocol::Head,
        streamed: bool,
    },
    Line {
        index: i64,
        kind: LineKind,
        text: String,
    },
    /// A block that streams under `tag`, kept by `key` while it lived.
    ///
    /// # Invariant
    ///
    /// Its body is `rows`, the same runs a live answer's `document` carries: the client
    /// parses and fits once, so a page and a stream cannot disagree about a body's ink or
    /// its shape. `text` stays for the label, the fold and the mark. A block with no rows
    /// is one that arrived before this build parsed for it. See
    /// `docs/notes/client-render-wire.md`.
    Block {
        index: i64,
        key: String,
        kind: LineKind,
        tag: String,
        text: String,
        #[serde(default)]
        rows: Vec<Vec<DocumentSpan>>,
        #[serde(default)]
        code_blocks: Vec<CodeBlock>,
    },
}

impl PastRow {
    /// The transcript index this finished object represents.
    pub fn index(&self) -> i64 {
        match self {
            Self::Call { index, .. } | Self::Line { index, .. } | Self::Block { index, .. } => {
                *index
            }
        }
    }
}

/// The cursor half of `Sink`: the answers the daemon consumes itself.
///
/// # Invariant
///
/// A command's outcome is the one fact the front-end does not own. Everything the
/// cursor half once carried belonged to the window's interval, which is the
/// client's now, and never crosses the pipe. See `docs/notes/client-render-wire.md`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CursorMessage {
    Settled { id: u64, ok: bool },
}

/// What a front-end asks the daemon to do, in the same words a keyboard would.
///
/// # Invariant
///
/// A gesture names what it means instead of spelling a command line. The viewport
/// is geometry inside a run; the client owns the index interval and the request.
/// See `docs/notes/tui-lib.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum UiIntent {
    /// A finished input line; it may contain newlines.
    Submit { line: String },
    /// A gesture of the window's own, never a command line.
    Operate { operation: protocol::Operation },
    /// What each window's viewport can see, as positions inside its run:
    /// `(window, first object, last object, follows)`.
    ///
    /// # Invariant
    ///
    /// Geometry and not row numbers: the client owns the index interval and maps
    /// an object's place in the run to a row itself. A report names the first and
    /// last objects the viewport shows, and whether its bottom is the run's end.
    /// It moves by a page, never per frame; `follows` turning is news at once.
    Viewport {
        windows: Vec<(String, usize, usize, bool)>,
    },
    /// How many rows each pane could draw: what one page of the past is sized by.
    ///
    /// # Invariant
    ///
    /// Sent when a pane's height changes, never per frame: only the drawing knows
    /// how tall a window is, and the page a wheel above the first row asks for is
    /// that height, not a constant. See `docs/notes/client-window-journal.md`.
    Room { windows: Vec<(String, usize)> },
    /// How many columns each pane can draw: the width a document is fitted to.
    ///
    /// # Invariant
    ///
    /// A document is wrapped once, here, so every front-end of one answer sees the
    /// same rows. Sent when a pane's width changes, for the same reason `Room` is.
    Columns { windows: Vec<(String, usize)> },
    /// The client answers with candidates, so syntax stays out of the UI.
    Complete { line: String, cursor: usize },
    /// Reads one chunk of `path` through the server for a front-end opening it.
    FetchPath {
        request: u64,
        path: String,
        offset: u64,
    },
    /// Asks what a new session can be asked for; the answer is `RenderMessage::Choices`.
    ///
    /// # Invariant
    ///
    /// The question names no session: the roster is the server's, and the answer
    /// is the same whichever window asked.
    Choices,
    /// Creates a session with these settings; the named skills become its first message.
    ///
    /// # Invariant
    ///
    /// `skills` are names, never a message: `@skill(...)` is the harness's
    /// spelling and the client writes it. The context message is written only once
    /// the server accepted the session, so a name already taken writes into no
    /// session at all. `cwd` is the directory the session works in, spelled as
    /// `new_session`'s `config.workspace.cwd` takes one; `None` is the server's own
    /// directory.
    NewSession {
        name: String,
        model: Option<String>,
        thinking: Option<String>,
        cwd: Option<String>,
        skills: Vec<String>,
    },
    /// Ctrl+Q: leave.
    Quit,
}

/// A `Sink` that encodes every call instead of drawing it.
///
/// # Invariant
///
/// `tool_call` is overridden so a structured `Head` crosses as itself; the trait's
/// default would flatten it into text and a front-end could no longer show the call.
/// See `docs/notes/client-render-wire.md`.
#[derive(Debug, Default)]
pub struct WireSink {
    render: Vec<RenderMessage>,
    cursor: Vec<CursorMessage>,
    /// The transcript row each window's next live object is written as.
    ///
    /// # Invariant
    ///
    /// The stamp is read by every drawing frame this sink builds, so a frame cannot
    /// be emitted without the row it belongs to: no window-scoped frame carries it
    /// on the wire, and nothing has to be paired with a `Row` frame later. See
    /// `docs/notes/client-render-wire.md`.
    rows: HashMap<String, i64>,
}

impl WireSink {
    /// The transcript row `window`'s next live object is written as, zero when none.
    pub fn row_of(&self, window: &str) -> i64 {
        self.rows.get(window).copied().unwrap_or(0)
    }

    /// Stamps `window`'s next live object with its transcript index; zero clears it.
    pub fn set_row(&mut self, window: &str, index: i64) {
        if index > 0 {
            self.rows.insert(window.to_string(), index);
        } else {
            self.rows.remove(window);
        }
    }

    /// Finished rows inserted at the client's canonical transcript anchor.
    ///
    /// # Invariant
    ///
    /// The client has already ordered and deduplicated the page. The front-end
    /// inserts before `before` and never guesses a ledger ordinal. See
    /// `docs/notes/client-render-wire.md`.
    pub fn insert_page(&mut self, window: &str, rows: &[PastRow], before: i64) {
        self.render.push(RenderMessage::Insert {
            window: window.to_string(),
            rows: rows.to_vec(),
            before,
        });
    }

    /// Queues a frame another part of this process built, in the order the rest
    /// of the same row's frames were queued.
    ///
    /// # Invariant
    ///
    /// There is one queue per sink call: a frame sent around it can arrive before
    /// the `Clear` that was meant to precede it, which is a row drawn into a
    /// window that then empties. See `docs/notes/client-pipe.md`.
    pub fn replace(&mut self, window: &str, rows: &[PastRow]) {
        self.render.push(RenderMessage::Replace {
            window: window.to_string(),
            rows: rows.to_vec(),
        });
    }

    /// The run keeps only the closed transcript interval `[lo, hi]`.
    pub fn trim(&mut self, window: &str, lo: i64, hi: i64) {
        self.render.push(RenderMessage::Trim {
            window: window.to_string(),
            lo,
            hi,
        });
    }

    pub fn push(&mut self, message: RenderMessage) {
        self.render.push(message);
    }

    pub fn take_render(&mut self) -> Vec<RenderMessage> {
        std::mem::take(&mut self.render)
    }

    pub fn take_cursor(&mut self) -> Vec<CursorMessage> {
        std::mem::take(&mut self.cursor)
    }
}

impl Sink for WireSink {
    fn row(&mut self, window: &str, index: i64) {
        self.set_row(window, index);
    }

    fn line(&mut self, window: &str, kind: LineKind, text: &str) {
        let index = self.row_of(window);
        self.render.push(RenderMessage::Line {
            window: window.to_string(),
            kind,
            text: text.to_string(),
            index,
        });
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
        self.stream_links(window, key, kind, prefix, text, done, &[]);
    }

    fn stream_links(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        done: bool,
        links: &[protocol::PathMark],
    ) {
        let index = self.row_of(window);
        self.render.push(RenderMessage::Stream {
            window: window.to_string(),
            key: key.to_string(),
            kind,
            prefix: prefix.to_string(),
            text: text.to_string(),
            done,
            index,
            links: links.to_vec(),
        });
    }

    fn replace_stream_links(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        links: &[protocol::PathMark],
    ) {
        self.rewrite(window, key, text);
        self.stream_links(window, key, kind, prefix, "", true, links);
    }

    fn status(&mut self, text: &str) {
        self.render.push(RenderMessage::Status {
            text: text.to_string(),
        });
    }

    fn note(&mut self, kind: LineKind, text: &str) {
        self.render.push(RenderMessage::Note {
            kind,
            text: text.to_string(),
        });
    }

    fn layout(&mut self, layout: &Layout) {
        self.render.push(RenderMessage::Layout {
            layout: layout.clone(),
        });
    }

    fn outline(&mut self, window: &str, nodes: &[protocol::OutlineNode]) {
        self.render.push(RenderMessage::Outline {
            window: window.to_string(),
            nodes: nodes.to_vec(),
        });
    }

    fn jump(&mut self, window: &str, index: i64) {
        self.render.push(RenderMessage::Jump {
            window: window.to_string(),
            index,
        });
    }

    fn rewrite(&mut self, window: &str, key: &str, text: &str) {
        self.render.push(RenderMessage::Rewrite {
            window: window.to_string(),
            key: key.to_string(),
            text: text.to_string(),
        });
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
        let index = self.row_of(window);
        self.render.push(RenderMessage::ToolCall {
            window: window.to_string(),
            key: key.to_string(),
            head: head.clone(),
            streamed,
            started_at,
            index,
        });
    }

    fn relabel(&mut self, window: &str, key: &str, tag: &str, kind: LineKind) {
        self.render.push(RenderMessage::Relabel {
            window: window.to_string(),
            key: key.to_string(),
            tag: tag.to_string(),
            kind,
        });
    }

    fn forget(&mut self, window: &str) {
        self.render.push(RenderMessage::Forget {
            window: window.to_string(),
        });
    }

    fn insert_page(&mut self, window: &str, rows: &[PastRow], before: i64) {
        self.insert_page(window, rows, before);
    }

    fn trim(&mut self, window: &str, lo: i64, hi: i64) {
        self.trim(window, lo, hi);
    }

    fn replace(&mut self, window: &str, rows: &[PastRow]) {
        self.replace(window, rows);
    }

    fn clear(&mut self, window: &str) {
        self.render.push(RenderMessage::Clear {
            window: window.to_string(),
        });
    }

    fn sticky_session(&mut self, name: Option<&str>) {
        self.render.push(RenderMessage::StickySession {
            name: name.map(str::to_string),
        });
    }

    fn stopped(&mut self, session: &str, failed: bool) {
        self.render.push(RenderMessage::Stopped {
            session: session.to_string(),
            failed,
        });
    }

    fn settled(&mut self, id: u64, ok: bool) {
        self.cursor.push(CursorMessage::Settled { id, ok });
    }
}

/// One JSON value per line: a frame ends at the newline, never inside a string.
///
/// # Invariant
///
/// `serde_json` escapes a newline inside a string, so a submitted line holding
/// paragraphs is still one frame. See `docs/notes/client-render-wire.md`.
pub fn encode_frame(message: &RenderMessage) -> anyhow::Result<String> {
    Ok(serde_json::to_string(message)? + "\n")
}

/// Reads one intent from a line the front-end wrote.
pub fn decode_intent(line: &str) -> anyhow::Result<UiIntent> {
    Ok(serde_json::from_str(line)?)
}

/// Writes one intent as one JSON line, the mirror of `encode_frame`.
pub fn encode_intent(intent: &UiIntent) -> anyhow::Result<String> {
    Ok(serde_json::to_string(intent)? + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_frames_round_trip() {
        let frames = vec![
            RenderMessage::Draft {
                text: "keep this line\nand this one".to_string(),
            },
            RenderMessage::Server {
                label: Some("own #42".to_string()),
                ours: true,
            },
            RenderMessage::Server {
                label: None,
                ours: false,
            },
            RenderMessage::Repoint {
                endpoint: "127.0.0.1:9000".to_string(),
            },
            RenderMessage::Vocabulary { version: 7 },
            RenderMessage::Completion {
                line: "/set_session{\"id\":\"m".to_string(),
                cursor: 18,
                start: 14,
                end: 17,
                subject: Some("id".to_string()),
                items: vec![Item::word("main", "a session")],
            },
        ];
        for frame in frames {
            let encoded = encode_frame(&frame).unwrap();
            assert_eq!(encoded.lines().count(), 1);
            assert_eq!(
                serde_json::from_str::<RenderMessage>(&encoded).unwrap(),
                frame
            );
        }
    }

    #[test]
    fn a_complete_intent_carries_the_line_and_cursor() {
        let intent = decode_intent(r#"{"intent":"complete","line":"/set m","cursor":6}"#).unwrap();
        assert_eq!(
            intent,
            UiIntent::Complete {
                line: "/set m".to_string(),
                cursor: 6,
            }
        );
    }

    #[test]
    fn a_room_intent_names_a_pane_and_its_rows() {
        let intent = UiIntent::Room {
            windows: vec![("one".to_string(), 24)],
        };
        let encoded = encode_intent(&intent).unwrap();
        assert_eq!(decode_intent(&encoded).unwrap(), intent);
    }

    #[test]
    fn an_intent_round_trips_as_one_line() {
        let intent = UiIntent::Submit {
            line: "one\ntwo".to_string(),
        };
        let encoded = encode_intent(&intent).unwrap();
        assert_eq!(encoded.lines().count(), 1);
        assert_eq!(decode_intent(&encoded).unwrap(), intent);
    }
}
