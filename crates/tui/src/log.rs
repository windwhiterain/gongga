//! The scrollback: row offsets cached per line, so a frame never walks the log.
//!
//! # Invariant
//!
//! A frame touches only the visible rows, and an append lands on exactly the
//! rows a reflow of the whole line would. A drawn row is `top - offset`. Page
//! insertion preserves visible rows through block placement and never writes the
//! pane's `offset`. See `docs/notes/tui-log.md`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::LineKind;
use client::RESULT_KEY;
use client::link::{LinkCheck, LinkPlace};
use client::protocol;

/// Stable identity of one rendered block within this Log.
pub(crate) type BlockId = u64;
use client::render_wire::{CodeBlock, PastRow};
use client::window_index::{Ledger, OpenView};

/// The action drawn on a fenced block's opening row.
const COPY_LABEL: &str = "[copy]";
const COPY_WIDTH: usize = COPY_LABEL.len();

/// The path context every block in one log recognizes links against.
#[derive(Debug, Clone)]
struct LinkContext {
    places: Rc<HashMap<String, LinkPlace>>,
    server_local: bool,
    local_cwd: PathBuf,
}

/// One block: a line that may still be growing, plus its rows.
///
/// # Invariant
///
/// `tag` holds the label the block opened with and is *not* part of `text`, so a
/// block whose first row is above the window can repeat it. `window` is the name the
/// line carried, and `at` is where the block sits inside that window's own rows.
struct Entry {
    kind: LineKind,
    /// The transcript index this object represents; zero until a row stamp arrives.
    index: i64,
    /// The virtual row this block's first row is drawn at, in its own window.
    ///
    /// # Invariant
    ///
    /// Assigned when the block enters history. Page insertion may move hidden
    /// blocks to make room, but a visible block keeps its `top` and the pane keeps
    /// its `offset`. Width changes re-place the run and restore the reader through
    /// the resize anchor.
    top: i64,
    /// The window this block belongs to, as the line said.
    ///
    /// # Invariant
    ///
    /// Shared with its window's ledger, so a session holds its own name once
    /// however many blocks it writes. See `docs/notes/tui-log.md`.
    window: Arc<str>,
    /// The log's current path context, replaced when a `Layout` changes places.
    link_context: Rc<LinkContext>,
    /// The caller's name for this block, so a click can find it again.
    key: String,
    /// The label this block was opened with, printed on its top visible row.
    ///
    /// # Invariant
    ///
    /// A label is never body content. Folded rows and reservation labels are
    /// projections of this field; `text` never contains it. See `docs/notes/tui-log.md`.
    tag: String,
    /// The only canonical body for every kind of entry.
    ///
    /// # Invariant
    ///
    /// Tool calls materialize their structured detail here when their head arrives;
    /// tool results keep their output here; markdown keeps its source here. Every
    /// derived row starts from this string. See `docs/notes/tui-log.md`.
    text: String,
    /// The columns this block was last wrapped at: the fold is cut to them.
    width: usize,
    /// Byte offset of each wrapped row's first character; its length is the row count.
    starts: Vec<usize>,
    /// Display columns used by the last row: the whole wrap state an append resumes.
    col: usize,
    /// No more text can arrive, so the block is scrollback.
    sealed: bool,
    /// Whether this block already occupies its one slot in the window's history.
    in_history: bool,
    /// Structured call fields, once the call's head arrives.
    call: Option<client::protocol::Head>,
    /// Whether this block's rows came from the client, already parsed and fitted.
    document: bool,
    /// The client-parsed rows retained for link recognition rebuilds.
    ///
    /// # Invariant
    ///
    /// Present exactly when `document` is true; `styled` and `body_links` are
    /// derived from these rows under the current `LinkCheck`.
    document_rows: Vec<Vec<client::render_wire::DocumentSpan>>,
    /// The rows of that document, already styled and already fitted to `width`.
    ///
    /// # Invariant
    ///
    /// Derived from `text` by the client. A non-empty body keeps its source even
    /// when fitted rows are present, so a later projection never needs a second
    /// body string. See `docs/notes/tui-log.md`.
    styled: Vec<Line<'static>>,
    /// Fenced code kept whole, paired with the opening fence's document row.
    code_blocks: Vec<CodeBlock>,
    /// The summary this block shows while it is folded, fitted to `width`.
    ///
    /// # Invariant
    ///
    /// SPEC's `(line)` is one row and a shape without it is a block, so the rows are
    /// made in `reflow` from the same text a frame draws: a `(line)` is cut, a block
    /// wraps. Nothing here is measured again per frame. See `docs/notes/tui-log.md`.
    fold: Vec<String>,
    /// Link intervals per unlabelled body row; draw and click share these rows.
    ///
    /// # Invariant
    ///
    /// A projection of `body_content` (or of the fitted document rows) onto the
    /// current wrap: layout recomputes it by arithmetic, never by recognizing or
    /// probing again. See `docs/notes/tui-links.md`.
    body_links: Vec<Vec<crate::link::LinkRange>>,
    /// The body's links as byte intervals, recognized when a frame draws the block.
    ///
    /// # Invariant
    ///
    /// Content decides links, not layout: a width change projects these onto new
    /// rows without scanning or probing. Empty until first drawn (and for a document
    /// block, whose fitted rows carry their own intervals). See `docs/notes/tui-links.md`.
    body_content: Vec<client::link::ContentLink>,
    /// Where the growing tail token begins: an append re-recognizes from here, never the sealed prefix.
    recognize_from: usize,
    /// Link intervals per folded summary row, without its mark column.
    fold_links: Vec<Vec<crate::link::LinkRange>>,
    /// Whether this block's links still owe recognition.
    ///
    /// # Invariant
    ///
    /// Recognition is lazy: a block arriving in a page is wrapped for placement but
    /// not scanned or probed until a frame draws it (or a click hits it). Only rendered
    /// content pays for link recognition; the rest of the page stays plain until scrolled
    /// to. A place change marks it stale again. See `docs/notes/tui-links.md`.
    links_stale: bool,
}

/// A structured call as the one body an opened call reads.
///
/// # Invariant
///
/// The head is materialized once, when it arrives. Folded summaries still read the
/// head, but no expanded view keeps a second body string beside `Entry.text`. See
/// `docs/notes/tui-log.md`.
fn call_detail(call: &client::protocol::Head) -> String {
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
        rows.push(match lines.next().unwrap_or_default() {
            "" => format!("{name}:"),
            first => format!("{name}: {first}"),
        });
        rows.extend(lines.map(str::to_string));
    }
    rows.join("\n")
}

impl Entry {
    fn new(
        window: &str,
        kind: LineKind,
        text: String,
        width: usize,
        link_context: Rc<LinkContext>,
    ) -> Self {
        Self::with_tag(window, kind, "", text, width, link_context)
    }

    /// A block that streams under `tag`: the label is not text, so no cut can take it.
    fn with_tag(
        window: &str,
        kind: LineKind,
        tag: &str,
        text: String,
        width: usize,
        link_context: Rc<LinkContext>,
    ) -> Self {
        let mut entry = Self {
            kind,
            index: 0,
            window: Arc::from(window),
            link_context,
            key: String::new(),
            tag: tag.to_string(),
            document: false,
            document_rows: Vec::new(),
            text,
            width,
            starts: vec![0],
            col: 0,
            sealed: false,
            in_history: false,
            call: None,
            styled: Vec::new(),
            code_blocks: Vec::new(),
            fold: Vec::new(),
            body_links: Vec::new(),
            body_content: Vec::new(),
            recognize_from: 0,
            fold_links: Vec::new(),
            links_stale: true,
            top: 0,
        };
        // Width 0 means "not measured yet": the first draw reflows at its own width.
        if width > 0 {
            entry.rebuild(width);
        }
        entry
    }

    /// Recognizes the body's links as byte intervals over `text`.
    ///
    /// # Invariant
    ///
    /// The whole text is scanned so a token the wrap breaks stays one link. Called
    /// only when a frame draws the block (or a click hits it), never at arrival.
    fn recognize_body(&mut self) {
        self.body_content = client::link::content_links(&self.text, &self.link_check());
        self.recognize_from = tail_boundary(&self.text, 0);
    }

    /// Projects the recognized content onto the current wrap, without I/O.
    fn project_body(&mut self) {
        self.body_links = crate::link::project_ranges(&self.text, &self.starts, &self.body_content);
    }

    /// Recognizes the folded summary rows, sharing one pass's existence verdicts.
    fn recognize_fold(&mut self) {
        let check = self.link_check();
        let mut cache = client::link::LinkCache::default();
        self.fold_links = self
            .fold
            .iter()
            .map(|s| crate::link::plain_ranges_cached(s, &check, &mut cache))
            .collect();
    }

    /// Marks the links owed and drops the stale ranges, keeping the wrap.
    fn mark_links_stale(&mut self) {
        self.links_stale = true;
        self.body_content.clear();
        self.body_links = vec![Vec::new(); self.starts.len().max(1)];
        self.fold_links = vec![Vec::new(); self.fold.len()];
    }

    /// Recognizes the links a drawn block owes: body, fold, or fitted document.
    ///
    /// # Invariant
    ///
    /// The one place recognition happens for history: a frame ensures only the blocks
    /// it draws, so an off-viewport block in a fetched page is never scanned or probed.
    fn ensure_links(&mut self) {
        if !self.links_stale {
            return;
        }
        self.links_stale = false;
        if self.document {
            let (lines, links) =
                crate::link::document_lines(&self.document_rows, &self.link_check());
            self.styled = lines;
            self.body_links = links;
            if self.styled.is_empty() {
                self.styled.push(Line::default());
            }
            return;
        }
        self.recognize_body();
        self.project_body();
        self.recognize_fold();
    }

    /// Content arrived: lay it out at `width`; its links wait until it is drawn.
    fn rebuild(&mut self, width: usize) {
        self.links_stale = true;
        self.body_content.clear();
        self.reflow(width);
    }

    /// The place changed: the links owe recognition again under it, keeping the wrap.
    fn relink(&mut self) {
        self.mark_links_stale();
        if self.document {
            // Styling carries link ink: redraw it plain until the block is drawn.
            self.style_document_plain();
        }
    }

    /// Fitted document rows arrived: style them plain; link ink waits for a draw.
    fn fit_document(&mut self, width: usize) {
        if width == 0 {
            self.starts = vec![0];
            self.styled = vec![Line::default()];
            self.body_links = vec![Vec::new()];
            return;
        }
        self.width = width.max(1);
        self.links_stale = true;
        self.style_document_plain();
    }

    /// Styles the fitted rows without recognizing links: the arrival pass, no I/O.
    fn style_document_plain(&mut self) {
        let (lines, links) = crate::link::document_lines_plain(&self.document_rows);
        self.styled = lines;
        self.body_links = links;
        if self.styled.is_empty() {
            self.styled.push(Line::default());
        }
    }

    /// The path place and local directory this block recognizes links against.
    fn link_check(&self) -> LinkCheck<'_> {
        LinkCheck::new(
            self.link_context.places.get(self.window.as_ref()),
            self.link_context.server_local,
            &self.link_context.local_cwd,
        )
    }

    /// The rows this block occupies in its window's history.
    ///
    /// # Invariant
    ///
    /// Fixed once the block is placed: a sealed item of a folding kind is one row
    /// (two for the reasoning shape SPEC gives an ending), and every other block is
    /// its whole body. Nothing here reads `expanded` -- an item the operator opened
    /// keeps its folded row in the list, because what was opened is drawn in the
    /// reservation. See `docs/notes/tui-log.md`.
    fn rows(&self) -> usize {
        match self.folded() {
            // Not measured yet: a summary still owes the frame its one placeholder row.
            true => self.fold.len().max(1),
            false => self.full_rows(),
        }
    }

    /// The rows this block's whole body takes, as the reservation draws it.
    fn full_rows(&self) -> usize {
        if self.document {
            return self.styled.len().max(1);
        }
        self.starts.len()
    }

    /// Whether this block has a folded representation.
    ///
    /// # Invariant
    ///
    /// A structured head folds by its call metadata even when its line kind is not
    /// otherwise folding. Every fold decision reads this one predicate, so a command
    /// head cannot fall out of the path a tool call takes. See `docs/notes/tui-log.md`.
    fn foldable(&self) -> bool {
        self.kind.folds() || self.call.is_some()
    }

    /// Whether this block is drawn as SPEC's `summary`, in the rows `summary_rows` made.
    ///
    /// # Invariant
    ///
    /// Only a sealed foldable item. Whether the operator opened it is not this
    /// question: the list always draws the folded row, and the reservation draws
    /// the body of the same block. See `docs/notes/tui-log.md`.
    fn folded(&self) -> bool {
        self.sealed && self.foldable()
    }

    /// The first and last lines the model wrote that have anything in them.
    ///
    /// # Invariant
    ///
    /// SPEC's two lines are lines of the *text*, never rows of its wrap: a row is
    /// a column of a line, so ending on one showed half a sentence. Blank lines
    /// are passed over at both ends: a row with nothing on it is not an end.
    /// See `docs/notes/tui-log.md`.
    fn ends(&self) -> Option<(&str, &str)> {
        let first = self
            .text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())?;
        let last = self
            .text
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())?;
        Some((first, last))
    }

    /// The rows this item shows while it is folded: SPEC's summary, fitted to `width`.
    ///
    /// # Invariant
    ///
    /// A shape SPEC marks `(line)` is one row, cut with `…` where it is wider than the
    /// window: a reasoning item's beginning and ending, an injection's beginning. A
    /// shape SPEC gives no `(line)` -- a call and a result -- is a block, so its
    /// summary wraps to the rows it needs instead of losing its end to a cut, and
    /// `block_size` is what caps that. See `docs/notes/tui-log.md`.
    fn summary_rows(&self) -> Vec<String> {
        // The mark owns one column of every row, so this is what the text may use.
        let room = self.width.max(1).saturating_sub(self.kind.mark().width());
        match self.kind {
            // SPEC's two `(line)`s: the ends of the text, and `…` for what lies
            // between. One line is both ends, so it is one row.
            LineKind::Reasoning => match self.ends() {
                Some((first, last)) if first != last => vec![
                    cut(&format!("{}{}", self.tag, first), room),
                    cut(&format!("\u{2026} {last}"), room),
                ],
                Some((first, _)) => vec![cut(&format!("{}{}", self.tag, first), room)],
                None => vec![self.tag.clone()],
            },
            // SPEC's `harness_injection{beginning (line)}`: the one line it began with.
            LineKind::Inject => match self.beginning() {
                Some(beginning) => vec![cut(beginning, room)],
                None => vec![String::new()],
            },
            // TUI's call and result are one row each. Label growth cannot change height, or a running clock would move rows below.
            _ => vec![cut(&self.summary_text(), room)],
        }
    }

    /// The first line of the text that has anything in it: what a `(line)` shows.
    fn beginning(&self) -> Option<&str> {
        self.text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
    }

    /// The summary a shape without a `(line)` is drawn from.
    ///
    /// # Invariant
    ///
    /// A result says how it went, never what it printed: `{ok, time}` is the whole of
    /// its summary, and the output is the click. A call says what was asked, from the
    /// fields when the server sent them -- a streamed call that never got its head is
    /// its own text.
    fn summary_text(&self) -> String {
        match self.kind {
            LineKind::ToolOutput | LineKind::ToolError => self.summary(),
            // The summary, not the label: `layout` cuts the label to the row it rides on.
            _ => match &self.call {
                Some(_) => self.call_label(),
                None => match self.tag.trim_end() {
                    "" if self.document => self.shown(0, false, true).text().into_owned(),
                    "" => self.row(0).to_string(),
                    label => label.to_string(),
                },
            },
        }
    }

    /// The row a call is read on: its structured summary.
    fn call_label(&self) -> String {
        match &self.call {
            Some(call) => call.summary(),
            None => String::new(),
        }
    }

    /// Re-derives the summary rows at the width the block is laid out at.
    ///
    /// # Invariant
    ///
    /// Only a foldable block has a summary to make, and only a width says how many rows
    /// it becomes: an unmeasured block keeps none and owes the frame one placeholder.
    fn refold(&mut self) {
        self.fold = match self.foldable() && self.width > 0 {
            true => self.summary_rows(),
            false => Vec::new(),
        };
        if self.links_stale {
            self.fold_links = vec![Vec::new(); self.fold.len()];
        } else {
            self.recognize_fold();
        }
    }

    /// Outcome first: long arguments cannot hide the elapsed time.
    fn summary(&self) -> String {
        self.tag.trim_end().to_string()
    }

    /// Recomputes the block at `width`: its body, then the summary it folds into.
    ///
    /// # Invariant
    ///
    /// The summary is made from the body this call has just laid out -- a call that
    /// never got its head folds from its own first row -- so the two can never be one
    /// width apart. See `docs/notes/tui-log.md`.
    fn reflow(&mut self, width: usize) {
        self.layout(width);
        self.refold();
    }

    /// Recomputes every body row at `width`, independently of the title.
    ///
    /// # Invariant
    ///
    /// A markdown block is laid out at the width it is drawn at, so a table's columns
    /// are the window's and a run keeps its ink across a break. Every other block is
    /// wrapped from the text it already holds. See `docs/notes/tui-log.md`.
    fn layout(&mut self, width: usize) {
        if width == 0 {
            // Not measured yet: the first draw reflows at its own width.
            self.starts = vec![0];
            self.styled = vec![Line::default()];
            self.body_links = vec![Vec::new()];
            return;
        }
        let width = width.max(1);
        // The label stays: the list keeps drawing this folded row, and the reservation reads the same label above the body.
        if self.call.is_some() {
            let label = self.call_label();
            self.tag = cut(&label, width.saturating_sub(self.kind.mark().width()));
        }
        self.width = width;
        if self.document {
            // Fitted rows arrive recognized; width is answered by the client's refit, place by relink.
            if self.styled.is_empty() {
                self.styled.push(Line::default());
            }
            return;
        }
        self.starts.clear();
        let mut wrap = Wrap { width, col: 0 };
        // The first row of any block exists before a character is wrapped into it.
        self.starts.push(0);
        let Self { text, starts, .. } = self;
        wrap.feed(text, 0, starts);
        self.col = wrap.col;
        // Layout only projects: recognition happened when the content arrived.
        self.project_body();
    }

    /// Appends to the body the block is drawn from.
    ///
    /// # Invariant
    ///
    /// An answer appends to its *document*, and the rows are laid out again: markdown
    /// is not append-safe, so a delta can change a row above the one arriving. At
    /// width 0 nothing is measured, and nothing may pretend to be. See
    /// `docs/notes/tui-log.md`.
    fn append(&mut self, text: &str, width: usize) {
        if self.document {
            // Document rows arrive fitted and recognized from the client: a growing body re-derives nothing.
            self.text.push_str(text);
            return;
        }
        if width == 0 {
            // A window no pane has drawn yet: one placeholder row until it does.
            self.text.push_str(text);
            return;
        }
        let width = width.max(1);
        let base = self.text.len();
        let first_rebuilt = self.starts.len().saturating_sub(1);
        self.width = width;
        let mut wrap = Wrap {
            width,
            col: self.col,
        };
        wrap.feed(text, base, &mut self.starts);
        self.col = wrap.col;
        self.text.push_str(text);
        // A drawn block keeps links current incrementally (the growing tail); a stale one waits for a draw.
        if !self.links_stale {
            let from = self.recognize_from.min(base);
            let fresh = client::link::content_links(&self.text[from..], &self.link_check());
            self.body_content.retain(|link| link.start < from);
            self.body_content.extend(fresh.into_iter().map(|mut link| {
                link.start += from;
                link.end += from;
                link
            }));
            self.recognize_from = tail_boundary(&self.text, from);
        }
        let rebuilt = crate::link::project_ranges_from(
            &self.text,
            &self.starts,
            &self.body_content,
            first_rebuilt,
        );
        self.body_links.truncate(first_rebuilt);
        self.body_links.extend(rebuilt);
        // A sealed block is drawn folded, so its summary follows the body it grew.
        if self.sealed {
            self.refold();
        }
    }

    /// The text of row `row`, with the newline that ended it removed.
    ///
    /// # Invariant
    ///
    /// A row runs to the next row's start, one byte past the newline that broke
    /// it, so a trailing newline yields a final empty row. See
    /// `docs/notes/tui-log.md`.
    fn row(&self, row: usize) -> &str {
        let text = self.text.as_str();
        let start = match self.starts.get(row) {
            Some(start) => *start,
            None => return "",
        };
        let end = self.starts.get(row + 1).copied().unwrap_or(text.len());
        // A start the text no longer reaches is no slice to take: return nothing.
        let text = match text.get(start..end) {
            Some(text) => text,
            None => return "",
        };
        text.strip_suffix('\n').unwrap_or(text)
    }

    /// The item's own label: its mark and its tag, and none of its body.
    fn label(&self) -> Cow<'_, str> {
        Cow::Owned(format!("{}{}", self.kind.mark(), self.summary()))
    }

    /// How row `row` is drawn: a document's runs, or the block's own text.
    ///
    /// # Invariant
    ///
    /// A markdown block yields its rows exactly as the document styled them: nothing
    /// about the drawing is decided again here -- not the ink, not the wrap.
    /// See `docs/notes/tui-log.md`.
    fn shown(&self, row: usize, labelled: bool, full: bool) -> Shown<'_> {
        if self.document {
            return match self.styled.get(row) {
                Some(line) => Shown::Styled(&line.spans),
                None => Shown::Text(Cow::Borrowed("")),
            };
        }
        Shown::Text(self.view_row(row, labelled, full))
    }

    /// How row `row` is drawn with the block's label in front of it.
    ///
    /// # Invariant
    ///
    /// The one place a label is decided, so every state of a block -- folded,
    /// opened, in the events list, in the streaming reservation -- puts the mark on
    /// the row its window starts with and nowhere else. A document keeps every run
    /// of its own ink and takes the mark ahead of the first, so an answer drawn as
    /// markdown is labelled by the same rule a plain-text block is.
    fn marked(&self, row: usize, labelled: bool, full: bool) -> Shown<'_> {
        if !self.document
            && let Some(spans) = self.plain_link_spans(row, labelled, full)
        {
            return Shown::StyledOwned(spans);
        }
        let button = self.width >= COPY_WIDTH
            && self
                .code_blocks
                .binary_search_by_key(&row, |block| block.row)
                .is_ok();
        if (!full && self.folded()) || !self.document || (!labelled && !button) {
            return self.shown(row, labelled, full);
        }
        let mut spans = Vec::new();
        if labelled {
            spans.push(Span::styled(
                self.kind.mark(),
                crate::render::style_for(self.kind),
            ));
        }
        if let Some(line) = self.styled.get(row) {
            spans.extend(line.spans.iter().cloned());
        }
        if button {
            let column = self.width - COPY_WIDTH;
            spans = fit_spans(spans, column);
            let text = spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>();
            let used = UnicodeWidthStr::width(text.as_str());
            if used < column {
                spans.push(Span::raw(" ".repeat(column - used)));
            }
            spans.push(Span::styled(
                COPY_LABEL,
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        Shown::StyledOwned(spans)
    }

    /// The whole code block whose copy button covers this document cell.
    fn code_at(&self, row: usize, column: usize) -> Option<String> {
        let index = self
            .code_blocks
            .binary_search_by_key(&row, |block| block.row)
            .ok()?;
        let block = self.code_blocks.get(index)?;
        let start = self.width.checked_sub(COPY_WIDTH)?;
        (column >= start && column < self.width).then(|| block.text.clone())
    }

    /// One row as a frame shows it, with the block's label on the row the window
    /// starts with.
    ///
    /// # Invariant
    ///
    /// Only the top row of a block carries its label, and a clipped tail loses
    /// nothing: those characters start the row below it.
    fn view_row(&self, row: usize, labelled: bool, full: bool) -> Cow<'_, str> {
        if !full && self.folded() {
            // Fitted by `summary_rows`: drawn as it is, beside the mark, so a second
            // row starts under the first one's text.
            let summary = self.fold.get(row).map(String::as_str).unwrap_or_default();
            let label = match labelled {
                true => self.kind.mark(),
                false => " ".repeat(self.kind.mark().width()),
            };
            return Cow::Owned(format!("{label}{summary}"));
        }
        let row = self.row(row);
        if !labelled {
            return Cow::Borrowed(row);
        }
        Cow::Owned(format!("{}{}", self.label_prefix(true), row))
    }

    fn label_prefix(&self, labelled: bool) -> String {
        if !labelled {
            return String::new();
        }
        let tag = match self.call.is_some() {
            true => "",
            false => self.tag.as_str(),
        };
        format!(
            "{}{}",
            self.kind.mark(),
            cut(tag, self.width.saturating_sub(self.kind.mark().width()))
        )
    }

    fn link_label_width(&self, labelled: bool, full: bool) -> usize {
        if !full && self.folded() {
            return self.kind.mark().width();
        }
        crate::link::text_width(&self.label_prefix(labelled))
    }

    fn plain_link_spans(
        &self,
        row: usize,
        labelled: bool,
        full: bool,
    ) -> Option<Vec<Span<'static>>> {
        let ranges = if !full && self.folded() {
            self.fold_links.get(row)?
        } else {
            self.body_links.get(row)?
        };
        if ranges.is_empty() {
            return None;
        }
        let text = self.view_row(row, labelled, full);
        let shift = self.link_label_width(labelled, full);
        Some(crate::link::highlight_text(self.kind, &text, ranges, shift))
    }

    fn link_at_index(
        &self,
        row: usize,
        full: bool,
        labelled: bool,
        column: usize,
    ) -> Option<client::render_wire::LinkTarget> {
        let ranges = if !full && self.folded() {
            self.fold_links.get(row)?
        } else {
            self.body_links.get(row)?
        };
        crate::link::lookup(ranges, self.link_label_width(labelled, full), column)
    }
}

/// Keeps the styled prefix that fits `width` display columns.
fn fit_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0;
    'outer: for span in spans {
        let mut text = String::new();
        for character in span.content.chars() {
            let advance = UnicodeWidthChar::width(character).unwrap_or(0).max(1);
            if used + advance > width {
                break 'outer;
            }
            text.push(character);
            used += advance;
        }
        if !text.is_empty() {
            out.push(Span::styled(text, span.style));
        }
    }
    out
}

/// `text` cut to `width` columns, marked when it was cut.
fn cut(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let advance = UnicodeWidthChar::width(ch).unwrap_or(0).max(1);
        if used + advance > width.saturating_sub(1) {
            out.push('\u{2026}');
            return out;
        }
        out.push(ch);
        used += advance;
    }
    out
}

/// The byte just after the last token separator at or after `from`, or `from`.
///
/// # Invariant
///
/// A token never contains a separator, so recognizing from this byte covers any
/// token that crosses an append boundary. The separators are the scanner's own.
fn tail_boundary(text: &str, from: usize) -> usize {
    text[from..]
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace() || *c == '·')
        .map(|(i, c)| from + i + c.len_utf8())
        .unwrap_or(from)
}

/// The greedy wrap state machine, movable so an append can pick it up mid-line.
///
/// # Invariant
///
/// Wrapping depends only on the current row's column count, which is why one
/// number suffices and why streaming a long line stays linear.
struct Wrap {
    width: usize,
    col: usize,
}

impl Wrap {
    /// Feeds `text` into the wrapper, recording each row start shifted by `base`.
    fn feed(&mut self, text: &str, base: usize, starts: &mut Vec<usize>) {
        for (i, ch) in text.char_indices() {
            if ch == '\n' {
                starts.push(base + i + 1);
                self.col = 0;
                continue;
            }
            // A control character has no width but still advances one column.
            let w = ch.width().unwrap_or(0).max(1);
            if self.col + w > self.width && self.col > 0 {
                starts.push(base + i);
                self.col = 0;
            }
            self.col += w;
        }
    }
}

/// One row of a frame: what it is, how it is drawn, and which rule of a box it is.
///
/// # Invariant
///
/// A block the operator opened is the only thing SPEC gives a scroll of its own, so
/// it is the only one that has a box, and the box is one rule above its rows and one
/// below: a row is the top rule, the bottom rule, or neither. See
/// `docs/notes/tui-log.md`.
pub type Row<'a> = (LineKind, Shown<'a>, Rule);

/// How one row of a frame is drawn.
///
/// # Invariant
///
/// A `Styled` row is drawn exactly as it is: its runs were decided by the document
/// that wrote it, so a row a break split keeps its ink on both sides. `Text` is a row
/// no document wrote, and the frame draws it in its kind's ink.
pub enum Shown<'a> {
    Text(Cow<'a, str>),
    Styled(&'a [Span<'static>]),
    /// A document row the block's label was put in front of; the one row a block
    /// copies. See [`Entry::marked`].
    StyledOwned(Vec<Span<'static>>),
}

impl Shown<'_> {
    /// The row's characters, whatever ink they are drawn in.
    pub fn text(&self) -> Cow<'_, str> {
        match self {
            Shown::Text(text) => Cow::Borrowed(text),
            Shown::Styled(spans) => Cow::Owned(
                spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>(),
            ),
            Shown::StyledOwned(spans) => Cow::Owned(
                spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>(),
            ),
        }
    }
}

/// Which rule of its box a row is drawn as.
///
/// # Invariant
///
/// A box is a rule above and a rule below and nothing on its sides: the sides cost
/// every row of the body two columns, and the pair of rules already says where the
/// box starts and ends. So a body row is as wide as the window, and starts at the
/// window's own left edge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Rule {
    /// A row of the body of a block that has no box.
    #[default]
    Free,
    /// A row of the box's body, inside the margin the box leaves on each side.
    Inside,
    /// The box's top rule, which also carries the item's label.
    Top,
    /// The box's bottom rule.
    Bottom,
    /// The rule between scrollable history and the streaming tail.
    Separator,
}

/// What one frame needs: the rows that fit, borrowed from the log, and the bound.
pub struct Viewport<'a> {
    pub rows: Vec<Row<'a>>,
    /// Rows hidden above the window; only the renderer can work this out.
    pub max_scroll: usize,
}

/// One pane's scrollable history and its always-visible streaming tail.
pub struct Split<'a> {
    pub history: Viewport<'a>,
    pub tail: Viewport<'a>,
    /// Rows the tail takes, so history uses the rest of the pane.
    pub history_height: usize,
    /// Content rows of the tail frame, without its separator.
    pub tail_height: usize,
    /// Whether `tail` starts with its separator rule.
    pub separator: bool,
}

/// One cell of a window, as the walk that answers a press and a wheel finds it.
struct Hit {
    /// The block shown there.
    block: BlockId,
    /// Which of that block's shown rows the cell is, from the top.
    index: usize,
    /// How many rows the block occupies here, box included.
    shown: usize,
    /// Whether those rows are an opened item's box.
    boxed: bool,
}

/// The scrollback: blocks keyed by stable identity, plus one ordered ledger per
/// window.
///
/// # Invariant
///
/// A block's identity never moves. Each window owns its own order, so inserting or
/// removing a page in one window cannot invalidate another window's positions.
/// See `docs/notes/tui-log.md`.
pub struct Log {
    /// Blocks by stable identity; window ledgers own their order.
    entries: HashMap<BlockId, Entry>,
    next_id: BlockId,
    /// One ledger per window name a line has carried, each at its own width.
    views: HashMap<Arc<str>, Ledger>,
    /// The transcript index stamped for the next live object in each window.
    stamps: HashMap<Arc<str>, i64>,
    /// Open streams by window, then key; values are stable block identities.
    open: HashMap<Arc<str>, HashMap<String, BlockId>>,
    /// The terminal frame was consumed. A late frame cannot reopen a finished generation, even after its block leaves.
    completed: HashMap<Arc<str>, HashSet<String>>,
    /// The path context shared with every block, replaced when places change.
    link_context: Rc<LinkContext>,
    /// How many rows one block may fill. See [`Log::set_block_size`].
    block_size: usize,
    /// Columns a box leaves to its pane on each side, above or below its drawing. See [`Log::set_box_edge`].
    edge: usize,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 0,
            views: HashMap::new(),
            stamps: HashMap::new(),
            open: HashMap::new(),
            completed: HashMap::new(),
            link_context: Rc::new(LinkContext {
                places: Rc::new(HashMap::new()),
                server_local: true,
                local_cwd: std::env::current_dir().unwrap_or_default(),
            }),
            // The reservation's height, like TUI's `RenderConfig.block_size`. Unconfigured windows still reserve something.
            block_size: 8,
            edge: protocol::DEFAULT_BOX_EDGE,
        }
    }
}

/// How many of a box's own columns on each side belong to the wheel of the window.
///
/// # Invariant
///
/// A region, never a layout: the box is drawn at the window's full width either way,
/// and these columns are only where a wheel is the pane's. Never more than leaves the
/// box one column of its own. See `docs/notes/tui-log.md`.
pub(crate) fn box_margin(width: usize, edge: usize) -> usize {
    edge.min(width.saturating_sub(1) / 2)
}

impl Log {
    pub fn new() -> Self {
        Self::default()
    }

    /// Refreshes relative-path places from the session list.
    pub fn set_link_places(&mut self, listed: &[client::Listed]) {
        let places: HashMap<String, LinkPlace> = listed
            .iter()
            .map(|row| {
                (
                    row.name.clone(),
                    LinkPlace {
                        cwd: row.cwd.clone(),
                        remote: row.remote.clone(),
                    },
                )
            })
            .collect();
        if places == *self.link_context.places {
            return;
        }
        // Only windows whose place moved recognize again: a new session's name no block wears yet.
        let changed: HashSet<String> = places
            .iter()
            .filter(|(name, place)| self.link_context.places.get(*name) != Some(place))
            .map(|(name, _)| name.clone())
            .chain(
                self.link_context
                    .places
                    .keys()
                    .filter(|name| !places.contains_key(*name))
                    .cloned(),
            )
            .collect();
        let mut next = (*self.link_context).clone();
        next.places = Rc::new(places);
        self.link_context = Rc::new(next);
        self.relink_windows(Some(&changed));
    }

    /// Sets whether server-local paths belong to this process's machine.
    pub fn configure_links(&mut self, server_local: bool, local_cwd: PathBuf) {
        if self.link_context.server_local == server_local
            && self.link_context.local_cwd == local_cwd
        {
            return;
        }
        let mut next = (*self.link_context).clone();
        next.server_local = server_local;
        next.local_cwd = local_cwd;
        self.link_context = Rc::new(next);
        // The machine or the local cwd moves every window's relative paths.
        self.relink_windows(None);
    }

    /// The place one window's relative paths stand in.
    pub fn link_place(&self, window: &str) -> Option<&LinkPlace> {
        self.link_context.places.get(window)
    }

    /// Re-recognizes links under the current path context, for the windows it moved.
    ///
    /// # Invariant
    ///
    /// `None` moves every window. A window whose place is unchanged keeps its ink:
    /// recognition belongs to content and place, and nothing here re-wraps or
    /// re-probes a block whose place stood still.
    fn relink_windows(&mut self, only: Option<&HashSet<String>>) {
        for entry in self.entries.values_mut() {
            let moved = only.is_none_or(|set| set.contains(entry.window.as_ref()));
            entry.link_context = self.link_context.clone();
            if moved {
                entry.relink();
            }
        }
    }

    /// How many rows the fixed streaming reservation is drawn at.
    ///
    /// # Invariant
    ///
    /// A height, never a cap on a block: the reservation is what grows, and the
    /// history it sits under never moves. Nothing is laid out again, because no
    /// placed block's height was ever this number. See `docs/notes/tui-log.md`.
    pub fn set_block_size(&mut self, lines: usize) {
        self.block_size = lines;
    }

    /// How many of a box's own columns on each side scroll the window instead.
    ///
    /// # Invariant
    ///
    /// Nothing to lay out: the box is drawn at the window's full width either way.
    pub fn set_box_edge(&mut self, columns: usize) {
        self.edge = columns;
    }

    /// Drops every block the window `window` holds: the session that wrote it is gone.
    ///
    /// # Invariant
    ///
    /// The name keeps nothing -- no block, no ledger, and no stream left open in
    /// it -- so a block arriving under a reused name is that session's first and
    /// starts at row zero. See `docs/notes/tui-log.md`.
    pub fn forget(&mut self, window: &str) {
        self.drop_window(window);
    }

    /// Replaces the window's whole run with finished objects, in order.
    ///
    /// # Invariant
    ///
    /// The client changed the interval as a whole, so every old object and every
    /// open stream goes. The new objects start at zero; a pane is runtime and keeps
    /// its own scroll, which the frame settles against the new bounds.
    pub fn replace(&mut self, window: &str, rows: &[PastRow]) -> usize {
        self.drop_window(window);
        self.insert_page(window, rows, 1, None).0
    }

    /// Keeps only indexed objects in the closed transcript interval `[lo, hi]`.
    ///
    /// # Invariant
    ///
    /// Index-zero live objects stay. Every indexed object that stays keeps its
    /// position, so trimming the client's interval is not a scroll.
    pub fn trim(&mut self, window: &str, lo: i64, hi: i64) -> usize {
        let Some(ledger) = self.views.get(window) else {
            return 0;
        };
        let dropping: Vec<BlockId> = ledger
            .blocks
            .iter()
            .copied()
            .filter(|at| {
                self.entries
                    .get(at)
                    .is_some_and(|entry| entry.index > 0 && (entry.index < lo || entry.index > hi))
            })
            .collect();
        self.drop_blocks(dropping)
    }

    /// Removes blocks by stable identity and rebuilds only their windows.
    fn drop_blocks(&mut self, dropping: Vec<BlockId>) -> usize {
        if dropping.is_empty() {
            return 0;
        }
        let gone: usize = dropping.iter().map(|at| self.entries[at].rows()).sum();
        let mut windows = std::collections::HashSet::new();
        for at in dropping {
            if let Some(entry) = self.entries.remove(&at) {
                windows.insert(entry.window);
            }
        }
        for streams in self.open.values_mut() {
            streams.retain(|_, at| self.entries.contains_key(at));
        }
        for window in windows {
            self.reindex_window(&window);
        }
        gone
    }

    /// Takes one window's blocks and ledger out of memory.
    fn drop_window(&mut self, window: &str) {
        self.completed.remove(window);
        self.stamps.remove(window);
        if let Some(streams) = self.open.remove(window) {
            for at in streams.values() {
                self.entries.remove(at);
            }
        }
        if let Some(ledger) = self.views.remove(window) {
            for at in ledger
                .blocks
                .into_iter()
                .chain(ledger.streaming.map(|view| view.block))
            {
                self.entries.remove(&at);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Stamps the next live object in `window` with its transcript index.
    pub fn set_row_index(&mut self, window: &str, index: i64) {
        if index > 0 {
            self.stamps.insert(Arc::from(window), index);
        } else {
            self.stamps.remove(window);
        }
    }

    fn stamp(&self, window: &str) -> i64 {
        self.stamps.get(window).copied().unwrap_or(0)
    }

    /// The position a block takes when it joins the end of a window's history.
    ///
    /// # Invariant
    ///
    /// A screen row is `top - offset`. Appends and seals leave existing tops alone;
    /// page insertion moves only hidden blocks around unchanged visible tops, and
    /// a width change restores the reader through the resize anchor. None of these
    /// ordinary mutations writes the pane's `offset`.
    fn end_top(&self, window: &str) -> i64 {
        self.views
            .get(window)
            .and_then(|ledger| ledger.blocks.last())
            .map(|at| self.entries[at].top + self.entries[at].rows() as i64)
            .unwrap_or(0)
    }

    /// Ordinary height changes leave every assigned position alone.
    ///
    /// # Invariant
    ///
    /// Only a width change re-places a run, in `place_after_resize`. A seal, label
    /// or append must not move the row an operator is reading.
    fn remeasure_all(&mut self, window: &str) {
        let _ = window;
    }

    /// Re-places a window after its blocks were re-wrapped at another width.
    ///
    /// # Invariant
    ///
    /// Only a width change rewrites existing tops. Ordinary appends, seals and
    /// labels keep every block's assigned position; see [`Log::resize`].
    fn place_after_resize(&mut self, window: &str) {
        let Some(ledger) = self.views.get(window) else {
            return;
        };
        let Some(first) = ledger.blocks.first() else {
            return;
        };
        let mut top = self.entries[first].top;
        for at in &ledger.blocks {
            if let Some(entry) = self.entries.get_mut(at) {
                entry.top = top;
                top += entry.rows() as i64;
            }
        }
    }

    /// Re-places a window only if the block `at` changed height.
    ///
    /// # Invariant
    ///
    /// The cheap arm of [`Log::place`]: a label that grew within its one row, or a
    /// verdict that replaced it, costs nothing.
    fn remeasure(&mut self, at: BlockId, before: usize) {
        let Some(entry) = self.entries.get(&at) else {
            return;
        };
        if entry.rows() == before {
            return;
        }
        let window = entry.window.clone();
        self.remeasure_all(&window);
    }

    /// Lays a window out at a new width and preserves its resize anchor.
    ///
    /// # Invariant
    ///
    /// The pane supplies the anchor captured from its last drawn viewport, so a
    /// later document refit cannot change which block the operator was reading.
    /// If that anchor is gone, the current visible middle is the fallback. After
    /// reflow, the returned offset puts the same block back on that row. A following
    /// pane ignores the returned offset and settles at the newest row as usual.
    pub fn resize(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        offset: i64,
        drawn_anchor: Option<(BlockId, i64)>,
    ) -> Option<(i64, Option<(BlockId, i64)>)> {
        let width = width.max(1);
        if self.width_of(window) == width {
            return None;
        }
        let anchor = drawn_anchor
            .filter(|(block, _)| self.entries.contains_key(block))
            .or_else(|| self.resize_anchor(window, height, offset));
        self.lay_out(window, width);
        let offset = anchor.map_or(offset, |(block, row)| {
            self.entries
                .get(&block)
                .map_or(offset, |entry| entry.top - row)
        });
        Some((offset, anchor))
    }

    /// The offset that keeps a captured resize anchor on its original screen row.
    pub fn anchored_offset(&self, anchor: (BlockId, i64)) -> Option<i64> {
        let (block, row) = anchor;
        self.entries.get(&block).map(|entry| entry.top - row)
    }

    /// The visible user block nearest the viewport's middle and its screen row.
    pub(crate) fn resize_anchor(
        &self,
        window: &str,
        height: usize,
        offset: i64,
    ) -> Option<(BlockId, i64)> {
        if height == 0 {
            return None;
        }
        let ledger = self.ledger(window)?;
        let first = self
            .entries
            .get(ledger.blocks.first()?)
            .map(|entry| entry.top)?;
        let total = ledger
            .blocks
            .last()
            .and_then(|at| self.entries.get(at))
            .map_or(first, |entry| entry.top + entry.rows() as i64);
        let height = height as i64;
        let max = first + (total - first - height).max(0);
        let offset = offset.clamp(first, max);
        let end = (offset + height).min(total);
        let middle = offset + height / 2;
        ledger
            .blocks
            .iter()
            .filter_map(|at| {
                let entry = self.entries.get(at)?;
                if entry.kind != LineKind::User {
                    return None;
                }
                let bottom = entry.top + entry.rows() as i64;
                if bottom <= offset || entry.top >= end {
                    return None;
                }
                let center = entry.top + entry.rows() as i64 / 2;
                Some(((*at), entry.top - offset, (center - middle).abs()))
            })
            .min_by_key(|(_, _, distance)| *distance)
            .map(|(block, row, _)| (block, row))
    }

    /// The width this window's blocks are laid out at; 0 until a frame asks.
    fn width_of(&self, window: &str) -> usize {
        self.views
            .get(window)
            .map(|ledger| ledger.width)
            .unwrap_or(0)
    }

    /// Allocates a stable identity without changing any window's order.
    fn allocate(&mut self, entry: Entry) -> BlockId {
        let at = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.entries.insert(at, entry);
        at
    }

    /// Inserts finished blocks at the client's canonical transcript anchor.
    ///
    /// # Invariant
    ///
    /// The client has already ordered and deduplicated the page. `before` is the
    /// transcript index that must follow it; index-zero live blocks are newer.
    /// Visible blocks keep their `top`; hidden blocks on the other side move to
    /// make room. The pane layer must not write `offset` for this insertion. See
    /// `.agents/notes/2026-12-23-offset-invariant.md`.
    pub(crate) fn insert_page(
        &mut self,
        name: &str,
        rows: &[PastRow],
        before: i64,
        visible_from: Option<usize>,
    ) -> (usize, i64) {
        if rows.is_empty() {
            return (0, 0);
        }
        for row in rows {
            let key = match row {
                PastRow::Call { key, .. } | PastRow::Block { key, .. } => Some(key),
                PastRow::Line { .. } => None,
            };
            if let Some(key) = key {
                self.complete_key(name, key);
            }
        }
        let existing: HashSet<i64> = self
            .views
            .get(name)
            .map(|ledger| {
                ledger
                    .blocks
                    .iter()
                    .filter_map(|at| self.entries.get(at))
                    .map(|entry| entry.index)
                    .filter(|index| *index > 0)
                    .collect()
            })
            .unwrap_or_default();
        let page_rows: Vec<&PastRow> = rows
            .iter()
            .filter(|row| row.index() <= 0 || !existing.contains(&row.index()))
            .collect();
        if page_rows.is_empty() {
            return (0, 0);
        }
        let width = self.width_of(name);
        let mut ids = Vec::with_capacity(page_rows.len());
        for row in &page_rows {
            ids.push(self.allocate(self.page_entry(name, row, width)));
        }
        let ledger = self.views.entry(Arc::from(name)).or_default();
        let at = ledger
            .blocks
            .iter()
            .position(|at| {
                let index = self.entries[at].index;
                index == 0 || index >= before
            })
            .unwrap_or(ledger.blocks.len());
        let mut top = 0;
        if width > 0 {
            top = ledger
                .blocks
                .get(at)
                .map(|at| self.entries[at].top)
                .or_else(|| {
                    ledger
                        .blocks
                        .last()
                        .map(|at| self.entries[at].top + self.entries[at].rows() as i64)
                })
                .unwrap_or(0);
            let widths: Vec<i64> = ids
                .iter()
                .map(|at| self.entries[at].rows() as i64)
                .collect();
            let total: i64 = widths.iter().sum();
            let preserve_suffix =
                !ledger.blocks.is_empty() && visible_from.is_some_and(|visible| visible >= at);
            let page_top = match preserve_suffix {
                true => top - total,
                false => top,
            };
            let mut cursor = page_top;
            for (id, width) in ids.iter().zip(widths) {
                if let Some(entry) = self.entries.get_mut(id) {
                    entry.top = cursor;
                }
                cursor += width;
            }
            match preserve_suffix {
                true => {
                    for block in ledger.blocks[..at].iter().copied() {
                        if let Some(entry) = self.entries.get_mut(&block) {
                            entry.top -= total;
                        }
                    }
                }
                false => {
                    for block in ledger.blocks[at..].iter().copied() {
                        if let Some(entry) = self.entries.get_mut(&block) {
                            entry.top += total;
                        }
                    }
                }
            }
            top = page_top;
        }
        for at in &ids {
            if let Some(entry) = self.entries.get_mut(at) {
                entry.in_history = true;
            }
        }
        ledger.blocks.splice(at..at, ids.iter().copied());
        let added = ids.iter().map(|at| self.entries[at].rows()).sum();
        (added, top)
    }

    /// One block of a page: finished, and stamped with the row it came from.
    fn page_entry(&self, name: &str, row: &PastRow, width: usize) -> Entry {
        let mut entry = match row {
            // A call keeps its structure as its own item kind, so a page rebuilds a live `tool_call` row. See `PastRow::Call`.
            PastRow::Call { key, head, .. } => {
                let mut entry = Entry::with_tag(
                    name,
                    crate::LineKind::from_head(head.kind),
                    &head.name,
                    call_detail(head),
                    0,
                    self.link_context.clone(),
                );
                entry.key = key.clone();
                entry.call = Some(head.clone());
                // Build the fold only after the complete head is attached.
                entry.rebuild(width);
                entry
            }
            PastRow::Line { kind, text, .. } => {
                Entry::new(name, *kind, text.clone(), width, self.link_context.clone())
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
                let mut entry = Entry::with_tag(
                    name,
                    *kind,
                    tag,
                    text.clone(),
                    width,
                    self.link_context.clone(),
                );
                entry.key = key.clone();
                // A page's answer arrives fitted, as the document of a streamed one does.
                if !rows.is_empty() {
                    entry.document_rows = rows.clone();
                    entry.document = true;
                    entry.code_blocks = code_blocks.clone();
                    entry.fit_document(width);
                }
                entry
            }
        };
        entry.index = row.index();
        // A page is what already happened: nothing of it streams in later.
        entry.sealed = true;
        entry
    }

    /// Adds a finished line to the window `name` names.
    ///
    /// # Invariant
    ///
    /// One object, at the end of the run: the client hands each row over once, so
    /// a repeated line is never searched for or replaced by position in a table.
    pub fn push(&mut self, name: &str, kind: LineKind, text: impl Into<String>) {
        let width = self.width_of(name);
        let mut entry = Entry::new(name, kind, text.into(), width, self.link_context.clone());
        entry.index = self.stamp(name);
        entry.sealed = true;
        let at = self.allocate(entry);
        self.attach(at, None);
    }

    /// Shares the window's name and records a sealed block in history.
    ///
    /// # Invariant
    ///
    /// Indexed blocks remain a transcript-ordered prefix. A block that receives
    /// its positive index after entering history moves into that prefix; index-zero
    /// blocks stay in arrival order in the suffix. Physical `top` order follows the
    /// same move without opening a gap or overlap. An already ordered block
    /// returns without rescanning or rebuilding the ledger.
    fn attach(&mut self, at: BlockId, visible_from: Option<usize>) {
        self.share_window(at);
        let window = self.entries[&at].window.clone();
        let index = self.entries[&at].index;
        let in_history = self.entries[&at].in_history;
        if in_history {
            let ordered = index == 0
                || self.views.get(&window).is_some_and(|ledger| {
                    let desired = ledger.blocks.partition_point(|block| {
                        let existing = self.entries[block].index;
                        existing > 0 && existing <= index
                    });
                    desired.checked_sub(1).and_then(|at| ledger.blocks.get(at)) == Some(&at)
                });
            if ordered {
                self.finish_attach(at);
                return;
            }
        }
        let old = in_history
            .then(|| {
                self.views
                    .get(&window)
                    .and_then(|ledger| ledger.blocks.iter().position(|block| *block == at))
            })
            .flatten();
        if let Some(old) = old
            && let Some(ledger) = self.views.get_mut(&window)
        {
            ledger.blocks.remove(old);
        }
        let desired = self
            .views
            .get(&window)
            .map_or(0, |ledger| match index == 0 {
                true => ledger.blocks.len(),
                false => ledger.blocks.partition_point(|block| {
                    let existing = self.entries[block].index;
                    existing > 0 && existing <= index
                }),
            });
        if self.width_of(&window) > 0 {
            let height = self.entries[&at].rows() as i64;
            let moved_down = old.is_some_and(|old| old < desired);
            // A newly indexed result above the visible suffix moves only the hidden prefix, keeping answer rows fixed.
            let preserve_suffix = old.is_none()
                && visible_from.is_some_and(|visible| visible >= desired)
                && self
                    .views
                    .get(&window)
                    .is_some_and(|ledger| desired < ledger.blocks.len());
            if moved_down && let Some(ledger) = self.views.get_mut(&window) {
                let old = old.unwrap_or(0);
                for block in &ledger.blocks[old..desired] {
                    if let Some(entry) = self.entries.get_mut(block) {
                        entry.top -= height;
                    }
                }
            }
            let top = self
                .views
                .get(&window)
                .and_then(|ledger| {
                    ledger
                        .blocks
                        .get(desired)
                        .map(|block| self.entries[block].top)
                })
                .map(|top| match (moved_down, preserve_suffix) {
                    (true, _) => top - height,
                    (false, true) => top - height,
                    (false, false) => top,
                })
                .unwrap_or_else(|| self.end_top(&window));
            if let Some(entry) = self.entries.get_mut(&at) {
                entry.top = top;
            }
            if preserve_suffix && let Some(ledger) = self.views.get_mut(&window) {
                for block in &ledger.blocks[..desired] {
                    if let Some(entry) = self.entries.get_mut(block) {
                        entry.top -= height;
                    }
                }
            } else if !moved_down && let Some(ledger) = self.views.get_mut(&window) {
                for block in &ledger.blocks[desired..] {
                    if let Some(entry) = self.entries.get_mut(block) {
                        entry.top += height;
                    }
                }
            }
        }
        let ledger = self.views.entry(window).or_default();
        ledger.blocks.insert(desired, at);
        self.finish_attach(at);
    }

    /// Marks an attached block as history and clears its streaming reservation.
    fn finish_attach(&mut self, at: BlockId) {
        if let Some(entry) = self.entries.get_mut(&at) {
            entry.in_history = true;
        }
        let window = self.entries[&at].window.clone();
        if let Some(ledger) = self.views.get_mut(&window) {
            if ledger.streaming.is_some_and(|view| view.block == at) {
                ledger.streaming = None;
            }
            ledger.open_inner.remove(&at);
        }
    }

    /// Shares the window's name and points the reservation at an open block.
    ///
    /// # Invariant
    ///
    /// The region is SPEC's `currently stream`, but provider deltas for several
    /// calls may interleave. Switching the displayed block never seals another open
    /// one: each key keeps one writer block until its own completion. A sealed block
    /// is history, and a re-sent part must not pull it back out as though it were news.
    fn attach_stream(&mut self, at: BlockId) {
        // A sealed block is history and cannot be pulled back. A block still being written belongs to the region.
        if self.entries.get(&at).is_some_and(|entry| entry.sealed) {
            self.attach(at, None);
            return;
        }
        self.share_window(at);
        let window = self.entries[&at].window.clone();
        let ledger = self.views.entry(window).or_default();
        let was_sealed = ledger.blocks.iter().any(|id| *id == at);
        ledger.blocks.retain(|id| *id != at);
        let inner = ledger.open_inner.get(&at).copied().unwrap_or(usize::MAX);
        ledger.open_inner.insert(at, inner);
        ledger.streaming = Some(OpenView { block: at, inner });
        if let Some(entry) = self.entries.get_mut(&at) {
            entry.in_history = false;
        }
        if was_sealed {
            let window = self.entries[&at].window.clone();
            self.reindex_window(&window);
        }
    }

    fn share_window(&mut self, at: BlockId) {
        let shared = self
            .views
            .get_key_value(self.entries[&at].window.as_ref())
            .map(|(name, _)| name.clone());
        if let Some(shared) = shared {
            if let Some(entry) = self.entries.get_mut(&at) {
                entry.window = shared;
            }
        }
    }

    fn is_streaming(&self, at: BlockId) -> bool {
        self.entries.get(&at).is_some_and(|entry| {
            self.views
                .get(&entry.window)
                .is_some_and(|ledger| ledger.streaming.is_some_and(|view| view.block == at))
        })
    }

    /// Whether this block is the one the reservation is showing.
    fn is_viewed(&self, at: BlockId) -> bool {
        self.entries.get(&at).is_some_and(|entry| {
            self.views
                .get(&entry.window)
                .is_some_and(|ledger| ledger.viewed.is_some_and(|view| view.block == at))
        })
    }

    /// The reservation state for one block, if it is open or viewed.
    fn open_view(&self, at: BlockId) -> Option<OpenView> {
        let window = self.entries.get(&at)?.window.clone();
        let ledger = self.views.get(&window)?;
        if ledger.viewed.is_some_and(|view| view.block == at) {
            return ledger.viewed;
        }
        ledger.streaming.filter(|view| view.block == at)
    }

    /// The same view state, mutable without borrowing the block's content.
    fn open_view_mut(&mut self, at: BlockId) -> Option<&mut OpenView> {
        let window = self.entries.get(&at)?.window.clone();
        let ledger = self.views.get_mut(&window)?;
        if ledger.viewed.is_some_and(|view| view.block == at) {
            return ledger.viewed.as_mut();
        }
        ledger.streaming.as_mut().filter(|view| view.block == at)
    }

    /// Sets one open block's reservation row in the window's view state.
    fn set_open_inner(&mut self, at: BlockId, inner: usize) {
        let streaming = self.is_streaming(at);
        if let Some(view) = self.open_view_mut(at) {
            view.inner = inner;
        }
        if streaming
            && let Some(window) = self.entries.get(&at).map(|entry| entry.window.clone())
            && let Some(ledger) = self.views.get_mut(&window)
        {
            ledger.open_inner.insert(at, inner);
        }
    }

    /// Whether this key's terminal frame has already been consumed.
    fn is_completed(&self, window: &str, key: &str) -> bool {
        self.completed
            .get(window)
            .is_some_and(|keys| keys.contains(key))
    }

    /// Marks one key finished and removes any unfinished duplicate for it.
    fn complete_key(&mut self, window: &str, key: &str) {
        self.completed
            .entry(Arc::from(window))
            .or_default()
            .insert(key.to_string());
        let open = self
            .open
            .get_mut(window)
            .and_then(|streams| streams.remove(key));
        if let Some(at) = open
            && self.entries.get(&at).is_some_and(|entry| !entry.in_history)
        {
            self.drop_blocks(vec![at]);
        }
    }

    /// Finds the open block for a key, else the newest block with that key.
    fn entry_by_key(&self, window: &str, key: &str) -> Option<BlockId> {
        if let Some(at) = self.open.get(window).and_then(|streams| streams.get(key)) {
            return Some(*at);
        }
        let ledger = self.views.get(window)?;
        ledger
            .blocks
            .iter()
            .rev()
            .chain(ledger.streaming.iter().map(|view| &view.block))
            .find(|at| self.entries[*at].key == key)
            .copied()
    }

    /// Drops every block of one window, keeping the window itself.
    ///
    /// # Invariant
    ///
    /// The view alone: SPEC's command area shows only the current `cmd` and
    /// `cmd_result` pair, so a new command removes the previous pair.
    pub fn clear(&mut self, window: &str) {
        self.drop_window(window);
    }

    /// Replaces the whole text of the block `key` names and re-wraps it.
    ///
    /// # Invariant
    ///
    /// For a block whose text is *derived* from what arrived -- an answer drawn as
    /// markdown, where one more delta can change a row above the last one -- so an
    /// append would be wrong and a rewrite is the only honest thing. Its window's
    /// row sum moves by the difference in rows, as it does for a fold.
    pub fn rewrite(&mut self, window: &str, key: &str, text: &str) {
        let Some(at) = self
            .open
            .get(window)
            .and_then(|streams| streams.get(key))
            .copied()
        else {
            return;
        };
        let before = self.entries[&at].rows();
        let width = self.width_of(&self.entries[&at].window);
        let Some(entry) = self.entries.get_mut(&at) else {
            return;
        };
        if entry.text == text {
            return;
        }
        entry.text.clear();
        entry.text.push_str(text);
        if let Some(entry) = self.entries.get_mut(&at) {
            entry.rebuild(width);
        }
        self.remeasure(at, before);
    }

    /// Whether a block under this key exists already.
    pub fn has_block(&self, window: &str, key: &str) -> bool {
        self.entry_by_key(window, key).is_some()
    }

    /// Scrolls what the reservation is showing, positive into its past.
    ///
    /// # Invariant
    ///
    /// Answers whether it moved. The bound is the rows the reservation does not
    /// show, and nothing else is consulted: the same gesture over a running stream
    /// and over an item the operator opened.
    pub fn scroll_block(&mut self, at: BlockId, rows: i64, body: usize) -> bool {
        if !self.is_streaming(at) && !self.is_viewed(at) {
            return false;
        }
        let Some(entry) = self.entries.get(&at) else {
            return false;
        };
        let bound = entry.full_rows().saturating_sub(body);
        let Some(view) = self.open_view(at) else {
            return false;
        };
        // The stored row is shown first, so a notch into the past lowers it. `usize::MAX` means a running stream follows newest.
        let current = if view.inner == usize::MAX {
            bound
        } else {
            view.inner.min(bound)
        };
        let next = (current as i64 - rows).clamp(0, bound as i64) as usize;
        self.set_open_inner(at, next);
        next != current
    }

    /// Opens or closes the `abstract` at one block, by the identity a click got.
    ///
    /// # Invariant
    ///
    /// The block, not the key: one key can name several blocks -- a turn's second
    /// reasoning is `r:<session>:<turn>:Reasoning` again -- so a press has to say
    /// which of them it landed on, or the wrong item opens.
    pub fn toggle_at(&mut self, at: BlockId) -> bool {
        self.fold(at)
    }

    /// Opens or closes the `abstract` the block under `key` is.
    ///
    /// # Invariant
    ///
    /// The block `entry_by_key` answers -- the live one, else the newest -- so a
    /// script addressing an item it never clicked flips the same block a lookup
    /// names. See `Log::fold`.
    pub fn toggle(&mut self, window: &str, key: &str) -> bool {
        match self.entry_by_key(window, key) {
            Some(at) => self.fold(at),
            None => false,
        }
    }

    /// Opens or closes the item at one block, in the reservation.
    ///
    /// # Invariant
    ///
    /// An item that opens is read from its first row, and one that closes forgets
    /// where it was, so opening it again is the same gesture however it was left.
    /// Nothing in the history moves: the block keeps the folded row it was placed
    /// with, and what it holds is drawn below the history, in the reservation.
    fn fold(&mut self, at: BlockId) -> bool {
        if !self.entries.contains_key(&at) {
            return false;
        }
        let window = self.entries[&at].window.clone();
        let streaming = self.is_streaming(at);
        if !self.entries[&at].foldable() && !streaming {
            return false;
        }
        if streaming {
            if !self.toggle_streaming(&window) {
                return false;
            }
            self.set_open_inner(at, usize::MAX);
            return true;
        }
        let next = match self.is_viewed(at) {
            true => None,
            false => Some(OpenView {
                block: at,
                inner: 0,
            }),
        };
        if let Some(ledger) = self.views.get_mut(&window) {
            ledger.viewed = next;
            // The widget shows what was opened, so opening expands it and closing folds it back to one row.
            ledger.streaming_expanded = next.is_some();
        }
        true
    }

    /// The block under one row of a window, as the key a click carries.
    ///
    /// # Invariant
    ///
    /// It answers with the block *shown* at that cell, counting the fold: a click
    /// on a summary line is a click on the item it summarises, and a click in a
    /// box's margin is the pane's. See `docs/notes/tui-log.md`.
    pub fn block_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
        row: usize,
        column: usize,
    ) -> Option<BlockId> {
        self.hit(window, width, height, scroll, row, column)
            .map(|hit| hit.block)
    }

    /// The link under one history cell, if the glyph there is a link's.
    pub fn link_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
        row: usize,
        column: usize,
    ) -> Option<client::render_wire::LinkTarget> {
        let hit = self.hit(window, width, height, scroll, row, column)?;
        if let Some(entry) = self.entries.get_mut(&hit.block) {
            entry.ensure_links();
        }
        self.entries
            .get(&hit.block)
            .and_then(|entry| entry.link_at_index(hit.index, false, hit.index == 0, column))
    }

    /// The link under one streaming reservation content cell.
    pub fn streaming_link_at(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<client::render_wire::LinkTarget> {
        self.lay_out(window, width);
        if row >= tail_height {
            return None;
        }
        self.ensure_active_links(window);
        let view = self.active_view(window)?;
        let entry = self.entries.get(&view.block)?;
        let travel = entry.full_rows().saturating_sub(tail_height);
        let start = if view.inner == usize::MAX {
            travel
        } else {
            view.inner.min(travel)
        };
        entry.link_at_index(row.checked_add(start)?, true, row == 0, column)
    }

    /// The code block whose copy button covers this history cell.
    pub fn code_block_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
        row: usize,
        column: usize,
    ) -> Option<String> {
        let hit = self.hit(window, width, height, scroll, row, column)?;
        self.entries
            .get(&hit.block)
            .and_then(|entry| entry.code_at(hit.index, column))
    }

    /// The opened block whose own content holds this cell: what a wheel there scrolls.
    ///
    /// # Invariant
    ///
    /// `Some` exactly when the cell is inside a box, because that is the only thing
    /// a wheel can move. A box's rules are its edge and not content, a box's margin
    /// is the window's, and a row of any other block has no scroll of its own -- so
    /// all three answer `None`, and the wheel there is the pane's.
    pub fn box_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
        row: usize,
        column: usize,
    ) -> Option<(BlockId, usize)> {
        let hit = self.hit(window, width, height, scroll, row, column)?;
        self.box_hit(&hit)
    }

    /// The active block at a content row of the streaming tail.
    pub fn streaming_block_at(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<BlockId> {
        if let Some(hit) = self.streaming_hit(window, width, tail_height, row, column) {
            return Some(hit.block);
        }
        self.lay_out(window, width);
        (row < tail_height)
            .then(|| self.active_view(window).map(|view| view.block))
            .flatten()
    }

    /// The code block whose copy button covers this streaming content row.
    pub fn streaming_code_block_at(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<String> {
        self.lay_out(window, width);
        if row >= tail_height {
            return None;
        }
        let view = self.active_view(window)?;
        let entry = self.entries.get(&view.block)?;
        let travel = entry.full_rows().saturating_sub(tail_height);
        let start = if view.inner == usize::MAX {
            travel
        } else {
            view.inner.min(travel)
        };
        entry.code_at(row.checked_add(start)?, column)
    }

    /// The opened active block holding a content cell of the streaming tail.
    pub fn streaming_box_at(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<(BlockId, usize)> {
        let hit = self.streaming_hit(window, width, tail_height, row, column)?;
        let entry = self.entries.get(&hit.block)?;
        // Like TUI's `box_edge`, each open-block side belongs to the pane's wheel while the reservation covers it.
        let margin = box_margin(entry.width, self.edge);
        if column < margin || column + margin >= entry.width {
            return None;
        }
        (entry.full_rows() > hit.shown.max(1)).then_some((hit.block, hit.shown.max(1)))
    }

    fn box_hit(&self, hit: &Hit) -> Option<(BlockId, usize)> {
        if !hit.boxed || hit.index == 0 || hit.index + 1 == hit.shown {
            return None;
        }
        let entry = self.entries.get(&hit.block)?;
        let body = hit.shown.saturating_sub(2).max(1);
        (entry.full_rows() > body).then_some((hit.block, body))
    }

    /// # Invariant
    ///
    /// `row` is a content row below the separator, and `tail_height` is the
    /// content height the caller drew and hit-tested: the overlay and the base
    /// reservation pass their own geometry rather than re-deriving it here.
    fn streaming_hit(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<Hit> {
        self.lay_out(window, width);
        if row >= tail_height {
            return None;
        }
        let block = self.active_view(window)?.block;
        let expanded = self
            .views
            .get(window)
            .is_some_and(|ledger| ledger.streaming_expanded);
        if !expanded {
            return Some(Hit {
                block,
                index: 0,
                shown: 1,
                boxed: false,
            });
        }
        if row >= tail_height {
            return None;
        }
        let _ = column;
        Some(Hit {
            block,
            index: row,
            shown: tail_height,
            boxed: true,
        })
    }

    /// The block under one row, with where that row sits inside it.
    ///
    /// # Invariant
    ///
    /// The row is the one the frame drew: `offset` is the virtual row the pane starts
    /// at. Padding outside the run is no block, whether a resize put it above or
    /// below the anchored content.
    fn hit(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        offset: i64,
        row: usize,
        column: usize,
    ) -> Option<Hit> {
        self.lay_out(window, width);
        let ledger = self.ledger(window)?;
        // The view is `top - offset`: a page of the past sits below zero, so every
        // number here is signed and nothing is cast.
        let height = height as i64;
        let first = ledger
            .blocks
            .first()
            .map(|at| self.entries[at].top)
            .unwrap_or(0);
        let total = ledger
            .blocks
            .last()
            .map(|at| self.entries[at].top + self.entries[at].rows() as i64)
            .unwrap_or(0);
        let visible_start = offset.max(first);
        let visible_end = (offset + height).min(total);
        let top_pad = (visible_start - offset).max(0);
        let bottom_pad = (offset + height - visible_end).max(0);
        let row = row as i64;
        if row < top_pad || row >= height - bottom_pad {
            return None;
        }
        let want = offset + row;
        if want < first || want >= total {
            return None;
        }
        let pos = ledger
            .blocks
            .partition_point(|at| self.entries[at].top <= want)
            .checked_sub(1)?;
        let block = *ledger.blocks.get(pos)?;
        let entry = self.entries.get(&block)?;
        let index = (want - entry.top).max(0) as usize;
        if index >= entry.rows() {
            return None;
        }
        let _ = column;
        Some(Hit {
            block,
            index,
            shown: entry.rows(),
            boxed: false,
        })
    }

    /// Replaces a call's provisional body with its structured name and fields.
    ///
    /// # Invariant
    ///
    /// The fields are the body: what the block streamed before this -- the
    /// arguments spelled out -- is dropped rather than kept beside them, because a
    /// described call is drawn either folded (its label) or opened (its fields).
    /// The structured detail is materialized once into the same canonical text every
    /// other entry uses.
    /// See `docs/notes/tui-log.md`.
    pub fn describe(&mut self, name: &str, key: &str, head: &client::protocol::Head) {
        if self.is_completed(name, key) {
            return;
        }
        let at = match self.entry_by_key(name, key) {
            Some(at) => at,
            None => {
                let width = self.width_of(name);
                let mut entry = Entry::with_tag(
                    name,
                    crate::LineKind::ToolCall,
                    &head.name,
                    call_detail(head),
                    width,
                    self.link_context.clone(),
                );
                entry.key = key.to_string();
                entry.index = self.stamp(name);
                entry.sealed = true;
                let at = self.allocate(entry);
                self.attach(at, None);
                at
            }
        };
        let was_open = self
            .open
            .get(name)
            .is_some_and(|streams| streams.get(key) == Some(&at));
        let before = self.entries[&at].rows();
        let width = self.width_of(&self.entries[&at].window);
        let index = self.stamp(name);
        let in_history = self.entries[&at].in_history;
        let Some(entry) = self.entries.get_mut(&at) else {
            return;
        };
        entry.text = call_detail(head);
        if index > 0 {
            entry.index = index;
        }
        entry.kind = crate::LineKind::from_head(head.kind);
        entry.call = Some(head.clone());
        // A call's structure is complete independently of its result stream.
        entry.sealed = true;
        entry.rebuild(width);
        self.remeasure(at, before);
        self.close(name, key);
        // An inactive open call was never in history; a sealed one already was.
        if in_history || was_open || self.is_streaming(at) {
            self.attach(at, None);
        }
        self.complete_key(name, key);
    }

    /// Replaces the label of the block `key` names, once its outcome is known.
    ///
    /// # Invariant
    ///
    /// The row count can change: the label is not text, so a longer one eats the
    /// first row's columns and wraps it further. The block is reflowed and its
    /// window's sum corrected, which is what keeps a retro-set label from silently
    /// shifting every block after it. A key nobody opened is nothing to label.
    pub fn relabel(&mut self, window: &str, key: &str, tag: &str, kind: LineKind) {
        // By key, not only through `open`: a verdict arrives on the chunk that
        // ends the call, and the block is sealed by then.
        let Some(at) = self.entry_by_key(window, key) else {
            return;
        };
        if self.entries[&at].tag == tag && self.entries[&at].kind == kind {
            return;
        }
        let before = self.entries[&at].rows();
        let width = self.width_of(&self.entries[&at].window);
        let Some(entry) = self.entries.get_mut(&at) else {
            return;
        };
        entry.tag = tag.to_string();
        entry.kind = kind;
        entry.reflow(width);
        self.remeasure(at, before);
    }

    /// Replaces a running result's label with its latest spinner and elapsed time.
    ///
    /// # Invariant
    ///
    /// The label is the running state, so it is replaced rather than appended to a
    /// call-derived summary. Empty stops the clock; a key no block answers shows nothing.
    pub fn progress(&mut self, window: &str, key: &str, elapsed: &str) {
        let Some(at) = self
            .open
            .get(window)
            .and_then(|streams| streams.get(key))
            .copied()
        else {
            return;
        };
        if self.entries[&at].tag == elapsed {
            return;
        }
        let before = self.entries[&at].rows();
        let width = self.width_of(&self.entries[&at].window);
        let Some(entry) = self.entries.get_mut(&at) else {
            return;
        };
        entry.tag = elapsed.to_string();
        entry.reflow(width);
        self.remeasure(at, before);
    }

    /// Adds to the block `key` names, opening it with `tag` in window `name` on
    /// first use.
    ///
    /// # Invariant
    ///
    /// A block is one label's text: a chunk wearing another label opens a new
    /// block, because gluing two events onto one row reads as a word that was never
    /// typed. `done` seals the block and retires the key, so a late chunk or duplicate
    /// terminal frame cannot reopen or rewrite that finished generation. An empty
    /// first chunk still opens the block, so a slow token keeps its label.
    pub fn stream(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        text: &str,
        done: bool,
        visible_from: Option<usize>,
    ) {
        if self.is_completed(name, key) {
            return;
        }
        let open = self
            .open
            .get(name)
            .and_then(|streams| streams.get(key))
            .copied();
        if let Some(at) = open
            && self.entries[&at].tag != tag
            && !tag.is_empty()
        {
            if done && !tag.is_empty() {
                self.relabel(name, key, tag, kind);
            } else {
                self.seal(name, key, at, visible_from);
                return;
            }
        }
        let open = self
            .open
            .get(name)
            .and_then(|streams| streams.get(key))
            .copied();
        let at = match open {
            Some(at) if text.is_empty() && done => {
                // A terminal replacement must apply its row stamp before sealing, or it stays in the index-zero suffix.
                let index = self.stamp(name);
                if index > 0
                    && let Some(entry) = self.entries.get_mut(&at)
                {
                    entry.index = index;
                }
                if !tag.is_empty() {
                    self.relabel(name, key, tag, kind);
                }
                self.seal(name, key, at, visible_from);
                return;
            }
            Some(at) => {
                let before = self.entries[&at].rows();
                let width = self.width_of(&self.entries[&at].window);
                let index = self.stamp(name);
                if let Some(entry) = self.entries.get_mut(&at) {
                    if index > 0 {
                        entry.index = index;
                    }
                    entry.append(text, width);
                }
                self.remeasure(at, before);
                self.attach_stream(at);
                at
            }
            None if text.trim().is_empty() && tag.is_empty() => {
                if done {
                    self.close(name, key);
                }
                return;
            }
            None => {
                let width = self.width_of(name);
                let mut entry = Entry::with_tag(
                    name,
                    kind,
                    tag,
                    text.to_string(),
                    width,
                    self.link_context.clone(),
                );
                entry.key = key.to_string();
                entry.index = self.stamp(name);
                let at = self.allocate(entry);
                self.attach_stream(at);
                self.open
                    .entry(Arc::from(name))
                    .or_default()
                    .insert(key.to_string(), at);
                at
            }
        };
        if done {
            self.seal(name, key, at, visible_from);
        }
    }

    /// A body as finished rows, from the one process that parsed it.
    ///
    /// # Invariant
    ///
    /// The rows are the whole body, so they replace what the block held: a document is
    /// derived from its source, and one more delta can change a row above the last one.
    /// The block is made the way a stream makes one, because it is the same row.
    pub fn document(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        rows: &[Vec<client::render_wire::DocumentSpan>],
        code_blocks: &[CodeBlock],
        done: bool,
    ) {
        // A terminal event may name a fresh row with no body. It closes only that key's open block, never another stream.
        if done
            && rows
                .iter()
                .all(|row| row.iter().all(|span| span.text.is_empty()))
        {
            if let Some(at) = self
                .open
                .get(name)
                .and_then(|streams| streams.get(key))
                .copied()
            {
                self.seal(name, key, at, None);
            }
            return;
        }
        let existing = self.entry_by_key(name, key);
        let refit = done
            && existing.is_some_and(|at| {
                let entry = &self.entries[&at];
                entry.document && entry.sealed && entry.in_history
            });
        if self.is_completed(name, key) && !refit {
            return;
        }
        // A completed history document may be re-stated as a done whole-body refit.
        let at = match existing {
            Some(at) if refit => at,
            _ => match self
                .open
                .get(name)
                .and_then(|streams| streams.get(key))
                .copied()
            {
                Some(at) if self.entries[&at].window.as_ref() == name => at,
                _ => {
                    let width = self.width_of(name);
                    let mut entry = Entry::with_tag(
                        name,
                        kind,
                        tag,
                        String::new(),
                        width,
                        self.link_context.clone(),
                    );
                    entry.key = key.to_string();
                    entry.index = self.stamp(name);
                    entry.document = true;
                    let at = self.allocate(entry);
                    self.attach_stream(at);
                    at
                }
            },
        };
        let in_history = self.entries[&at].in_history;
        let before = self.entries[&at].rows();
        let was_sealed = self.entries[&at].sealed;
        let index = self.stamp(name);
        let Some(entry) = self.entries.get_mut(&at) else {
            return;
        };
        if index > 0 {
            entry.index = index;
        }
        entry.kind = kind;
        entry.tag = tag.to_string();
        entry.document = true;
        entry.document_rows = rows.to_vec();
        entry.code_blocks = code_blocks.to_vec();
        let width = entry.width;
        // Fitted rows are content arriving: recognize them once, here.
        entry.fit_document(width);
        if in_history {
            self.place_after_resize(name);
            if index > 0 {
                self.attach(at, None);
            }
        } else {
            self.remeasure(at, before);
        }
        if was_sealed && !done {
            return;
        }
        if done {
            self.seal(name, key, at, None);
        } else {
            self.attach_stream(at);
            self.open
                .entry(Arc::from(name))
                .or_default()
                .insert(key.to_string(), at);
        }
    }

    /// Ends a block: no later chunk may append to it.
    fn seal(&mut self, name: &str, key: &str, at: BlockId, visible_from: Option<usize>) {
        self.close(name, key);
        let sealed = self.seal_quiet(at);
        self.complete_key(name, key);
        if sealed {
            self.attach(at, visible_from);
        }
        // An empty expanded reservation would hide the history that just received the block.
        self.collapse_empty_stream(name);
    }

    fn collapse_empty_stream(&mut self, window: &str) {
        if let Some(ledger) = self.views.get_mut(window)
            && ledger.streaming.is_none()
            && ledger.viewed.is_none()
            && self
                .open
                .get(window)
                .is_none_or(|streams| streams.is_empty())
        {
            ledger.streaming_expanded = false;
        }
    }

    fn close(&mut self, name: &str, key: &str) {
        if let Some(streams) = self.open.get_mut(name) {
            streams.remove(key);
        }
    }

    /// Seals a block's rows without touching a journal.
    fn seal_quiet(&mut self, at: BlockId) -> bool {
        if self.entries.get(&at).is_some_and(|entry| {
            // Invariant: a command answer is finished history; only a verdict-less tool result is running state.
            entry.key.starts_with(RESULT_KEY)
                && !matches!(entry.kind, LineKind::ToolOutput | LineKind::ToolError)
                && !client::is_command_answer(&entry.key)
        }) {
            // A result without its verdict is still running state, never history.
            self.drop_blocks(vec![at]);
            return false;
        }
        self.trim_tail(at);
        // Appends kept the body current and left the summary to this: what sealed is
        // the text, not a chunk of it.
        if let Some(entry) = self.entries.get_mut(&at) {
            entry.refold();
        }
        // Sealing can fold the block, and a fold is a row count: the indexes
        // hear about it, or the blocks behind this one shift.
        let before = self.entries[&at].rows();
        if let Some(entry) = self.entries.get_mut(&at) {
            entry.sealed = true;
        }
        self.remeasure(at, before);
        true
    }

    /// Drops the blank tail a finished block ends on.
    ///
    /// # Invariant
    ///
    /// A sealed block never ends in a blank row, so the newline that closes a
    /// command's output cannot leave a gap before the next block. Trimming the
    /// text rather than the rows keeps this correct at a width nobody measured
    /// yet: `reflow` derives the rows from the trimmed text afterwards.
    fn trim_tail(&mut self, at: BlockId) {
        let width = self.width_of(&self.entries[&at].window);
        let before = self.entries[&at].rows();
        let Some(entry) = self.entries.get_mut(&at) else {
            return;
        };
        let kept = entry.text.trim_end().len();
        if kept == entry.text.len() {
            return;
        }
        entry.text.truncate(kept);
        if width > 0 {
            entry.rebuild(width);
        } else {
            entry.starts = vec![0];
            entry.styled = vec![Line::default()];
            entry.body_links = vec![Vec::new()];
        }
        self.remeasure(at, before);
    }

    /// Appends to block `at`; a missing block is ignored rather than panicked on.
    pub fn append(&mut self, at: BlockId, text: &str) {
        if !self.entries.get(&at).is_some_and(|entry| !entry.sealed) {
            return;
        }
        let width = self.width_of(&self.entries[&at].window);
        let before = self.entries[&at].rows();
        if let Some(entry) = self.entries.get_mut(&at) {
            entry.append(text, width);
            // A summary is one line while it is written, not only once it is sealed.
            if entry.foldable() {
                entry.refold();
            }
        }
        self.remeasure(at, before);
    }

    /// The ledger a window reads, or `None` for a name nobody has written to yet.
    fn ledger(&self, window: &str) -> Option<&Ledger> {
        self.views.get(window)
    }

    /// The opened block, else the stream underneath it.
    fn active_view(&self, window: &str) -> Option<OpenView> {
        let ledger = self.ledger(window)?;
        ledger.viewed.or(ledger.streaming)
    }

    /// How many rows this window holds at `width`, laying it out first if needed.
    pub fn rows(&mut self, window: &str, width: usize) -> usize {
        self.bounds(window, width).1
    }

    /// Where a window's interval starts and how many rows it holds.
    ///
    /// # Invariant
    ///
    /// A position may be negative -- a page of the past is placed below the first
    /// block -- so the two numbers a view needs are *this interval's* start and length,
    /// never an absolute end read as if zero were the floor.
    pub fn bounds(&mut self, window: &str, width: usize) -> (i64, usize) {
        self.lay_out(window, width);
        let Some(ledger) = self.ledger(window) else {
            return (0, 0);
        };
        match (ledger.blocks.first(), ledger.blocks.last()) {
            (Some(first), Some(last)) => {
                let first = self.entries[first].top;
                let end = self.entries[last].top + self.entries[last].rows() as i64;
                (first, (end - first).max(0) as usize)
            }
            _ => (0, 0),
        }
    }

    /// The rows for one frame of one window: the last `height` rows, in order.
    pub fn window(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        offset: i64,
    ) -> Viewport<'_> {
        self.lay_out(window, width);
        self.ensure_history_links(window, height, offset);
        self.history_window(window, height, offset)
    }

    /// Expanded overlay content rows above its top rule.
    ///
    /// # Invariant
    ///
    /// An overlay never joins the base split: it exists only while the region is
    /// expanded and has content to show, and its height never exceeds `available`.
    /// `available` includes the one-row rule, so the smallest overlay is two rows.
    pub fn streaming_overlay_height(&self, window: &str, available: usize) -> usize {
        let expanded = self
            .views
            .get(window)
            .is_some_and(|ledger| ledger.streaming_expanded);
        if available < 2 || !expanded || !self.streaming_visible(window) {
            return 0;
        }
        let content = match self.block_size {
            0 => available - 1,
            rows => rows.min(available - 1),
        };
        content + 1
    }

    /// Whether the streaming tail is showing a row before its newest.
    ///
    /// # Invariant
    ///
    /// `tail_height` is the content height the frame drew, never a pane height.
    pub fn streaming_scrolled(&mut self, window: &str, width: usize, tail_height: usize) -> bool {
        self.lay_out(window, width);
        let Some(view) = self.active_view(window) else {
            return false;
        };
        let Some(entry) = self.entries.get(&view.block) else {
            return false;
        };
        let travel = entry.full_rows().saturating_sub(tail_height);
        view.inner != usize::MAX && view.inner < travel
    }

    /// Returns the streaming reservation to its newest row.
    pub fn pin_streaming(&mut self, window: &str) {
        if let Some(view) = self.active_view(window) {
            self.set_open_inner(view.block, usize::MAX);
        }
    }

    /// Scrolls only the streaming widget, positive into its past.
    ///
    /// # Invariant
    ///
    /// `tail_height` is the content height the frame drew, so scrolling an overlay
    /// uses the overlay's rows and never resizes the history beneath it.
    pub fn scroll_streaming(
        &mut self,
        window: &str,
        width: usize,
        rows: i64,
        tail_height: usize,
    ) -> bool {
        self.lay_out(window, width);
        if tail_height == 0 {
            return false;
        }
        let Some(view) = self.active_view(window) else {
            return false;
        };
        self.scroll_block(view.block, rows, tail_height)
    }

    /// Toggles the streaming reservation, even when it holds no active block.
    pub fn toggle_streaming(&mut self, window: &str) -> bool {
        let Some(ledger) = self.views.get_mut(window) else {
            return false;
        };
        ledger.streaming_expanded = !ledger.streaming_expanded;
        if !ledger.streaming_expanded {
            // Collapsing the widget clears its overlay and reveals the stream under it.
            ledger.viewed = None;
        }
        true
    }

    /// Whether this window has a stream or an opened item to reserve.
    pub fn streaming_visible(&self, window: &str) -> bool {
        self.views
            .get(window)
            .is_some_and(|ledger| ledger.streaming.is_some() || ledger.viewed.is_some())
    }

    /// Base rows the streaming widget reserves in chrome before layout clamping.
    ///
    /// # Invariant
    ///
    /// Expansion never changes chrome: only visibility may change this count, and
    /// expanded content lives in an overlay rather than in reserved rows.
    pub fn streaming_rows_natural(&mut self, window: &str, width: usize, height: usize) -> usize {
        self.lay_out(window, width);
        if !self.streaming_visible(window) {
            return 0;
        }
        self.base_tail_rows(height)
    }

    /// Base rows reserved for the folded streaming widget, including its separator.
    ///
    /// # Invariant
    ///
    /// Independent of `streaming_expanded`: opening or closing the overlay must not
    /// change `history_height`, scroll bounds, or any other window's rows.
    pub fn streaming_rows(&mut self, window: &str, width: usize, height: usize) -> usize {
        self.lay_out(window, width);
        self.base_tail_rows(height)
    }

    fn base_tail_rows(&self, height: usize) -> usize {
        let tail = usize::from(height > 0);
        tail + usize::from(tail > 0 && tail < height)
    }

    /// One pane as two independent frames, each clipped to its own rectangle.
    pub fn split(&mut self, window: &str, width: usize, height: usize, offset: i64) -> Split<'_> {
        self.split_with_min_history(window, width, height, offset, 0)
    }

    /// The same split with history rows the reservation may not cover.
    ///
    /// # Invariant
    ///
    /// A command pane keeps its `cmd | result` pair visible while an item is open;
    /// only a session pane may give its whole rectangle to the stream.
    pub fn split_with_min_history(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        offset: i64,
        min_history: usize,
    ) -> Split<'_> {
        self.lay_out(window, width);
        let mut tail_height = usize::from(height > 0);
        let mut separator = tail_height > 0 && tail_height < height;
        let available = height.saturating_sub(min_history + usize::from(separator));
        tail_height = tail_height.min(available);
        separator = tail_height > 0 && tail_height < height;
        let tail_rows = tail_height + usize::from(separator);
        let history_height = height.saturating_sub(tail_rows);
        self.ensure_history_links(window, history_height, offset);
        self.ensure_active_links(window);
        let history = self.history_window(window, history_height, offset);
        let tail = self.streaming_frame(window, width, tail_height, separator);
        Split {
            history,
            tail,
            history_height,
            tail_height,
            separator,
        }
    }

    /// The expanded streaming overlay's frame for its own content height.
    ///
    /// # Invariant
    ///
    /// Row zero of the frame is its top rule; content rows are `content_height`.
    pub fn streaming_overlay_frame(
        &mut self,
        window: &str,
        width: usize,
        content_height: usize,
    ) -> Viewport<'_> {
        self.lay_out(window, width);
        self.ensure_active_links(window);
        self.streaming_frame(window, width, content_height, content_height > 0)
    }

    /// The reservation's own rows, zoomed or not.
    ///
    /// # Invariant
    ///
    /// It draws whatever the window has for it -- the block being written, else the
    /// one the operator opened -- and always its *whole* body, scrolled by the
    /// region's own offset. The list above it draws the folded summary of the same
    /// block, so opening an item changes this frame and no other.
    fn streaming_frame(
        &self,
        window: &str,
        width: usize,
        tail_height: usize,
        separator: bool,
    ) -> Viewport<'_> {
        let mut rows = Vec::new();
        if separator {
            rows.push((
                LineKind::System,
                Shown::Text(Cow::Owned("\u{2500}".repeat(width))),
                Rule::Separator,
            ));
        }
        let Some(view) = self.active_view(window) else {
            pad_rows(&mut rows, tail_height);
            return Viewport {
                rows,
                max_scroll: 0,
            };
        };
        let Some(entry) = self.entries.get(&view.block) else {
            pad_rows(&mut rows, tail_height);
            return Viewport {
                rows,
                max_scroll: 0,
            };
        };
        let block = view.block;
        if tail_height == 0 {
            return Viewport {
                rows,
                max_scroll: 0,
            };
        }
        let total = entry.full_rows();
        let travel = total.saturating_sub(tail_height);
        let start = if view.inner == usize::MAX {
            travel
        } else {
            view.inner.min(travel)
        };
        let shown_blocks = [ShownBlock {
            block,
            first: start as i64,
            top: start as i64,
            bottom: ((start + tail_height).min(total)) as i64,
            head: start,
            shown: tail_height,
            boxed: false,
            labelled: true,
            full: true,
        }];
        rows.extend(draw_blocks(&self.entries, &shown_blocks));
        let filled = rows.len() - usize::from(separator);
        pad_rows(&mut rows, tail_height.saturating_sub(filled));
        Viewport {
            rows,
            max_scroll: travel,
        }
    }

    /// The history blocks one viewport shows, in order, with their visible rows.
    fn visible_history_blocks(&self, window: &str, height: usize, offset: i64) -> Vec<ShownBlock> {
        let Log { entries, views, .. } = self;
        let Some(ledger) = views.get(window) else {
            return Vec::new();
        };
        let first = ledger.blocks.first().map(|at| entries[at].top).unwrap_or(0);
        let total = ledger
            .blocks
            .last()
            .map(|at| entries[at].top + entries[at].rows() as i64)
            .unwrap_or(0);
        let height = height as i64;
        let visible_start = offset.max(first);
        let visible_end = (offset + height).min(total);
        let mut shown_blocks: Vec<ShownBlock> = Vec::new();
        if visible_start < visible_end && !ledger.blocks.is_empty() {
            let mut pos = ledger
                .blocks
                .partition_point(|at| entries[at].top <= visible_start)
                .saturating_sub(1);
            while let Some(&block) = ledger.blocks.get(pos) {
                let Some(entry) = entries.get(&block) else {
                    break;
                };
                let first = entry.top;
                let shown = entry.rows();
                let next = first + shown as i64;
                let top = visible_start.max(first);
                let bottom = visible_end.min(next);
                let labelled = top == first;
                if bottom > top {
                    shown_blocks.push(ShownBlock {
                        block,
                        first,
                        top,
                        bottom,
                        head: 0,
                        shown,
                        boxed: false,
                        labelled,
                        full: false,
                    });
                }
                if bottom >= visible_end || pos + 1 >= ledger.blocks.len() {
                    break;
                }
                pos += 1;
            }
        }
        shown_blocks
    }

    /// Recognizes the links of the history blocks one viewport is about to draw.
    ///
    /// # Invariant
    ///
    /// The lazy half of link recognition: every other block in a fetched page stays
    /// unscanned until a frame draws it. No off-viewport probe.
    fn ensure_history_links(&mut self, window: &str, height: usize, offset: i64) {
        let blocks = self.visible_history_blocks(window, height, offset);
        for spot in blocks {
            if let Some(entry) = self.entries.get_mut(&spot.block) {
                entry.ensure_links();
            }
        }
    }

    /// Recognizes the links of the reservation's block, the one the tail draws whole.
    fn ensure_active_links(&mut self, window: &str) {
        if let Some(view) = self.active_view(window)
            && let Some(entry) = self.entries.get_mut(&view.block)
        {
            entry.ensure_links();
        }
    }

    fn history_window(&self, window: &str, height: usize, offset: i64) -> Viewport<'_> {
        let Log { entries, views, .. } = self;
        let Some(ledger) = views.get(window) else {
            return Viewport {
                rows: Vec::new(),
                max_scroll: 0,
            };
        };
        // A resize anchor may sit outside the run; pad the exposed side, never clamp it.
        let first = ledger.blocks.first().map(|at| entries[at].top).unwrap_or(0);
        let total = ledger
            .blocks
            .last()
            .map(|at| entries[at].top + entries[at].rows() as i64)
            .unwrap_or(0);
        let height = height as i64;
        let max_scroll = first + (total - first - height).max(0);
        let end = offset + height;
        let visible_start = offset.max(first);
        let visible_end = end.min(total);
        let top_pad = (visible_start - offset).max(0) as usize;
        let bottom_pad = (end - visible_end).max(0) as usize;

        let mut rows = Vec::with_capacity(height as usize);
        pad_rows(&mut rows, top_pad);
        let shown_blocks = self.visible_history_blocks(window, height as usize, offset);
        rows.extend(draw_blocks(entries, &shown_blocks));
        pad_rows(&mut rows, bottom_pad);
        Viewport {
            rows,
            max_scroll: max_scroll.max(0) as usize,
        }
    }

    /// The first and last objects a history viewport shows, counted in the run.
    ///
    /// # Invariant
    ///
    /// The same signed coordinates and the same split a frame draws: an object's
    /// ordinal is its place in this window's order, never a transcript row.
    pub fn visible(&self, window: &str, height: usize, offset: i64) -> (usize, usize) {
        self.visible_range(window, height, offset).unwrap_or((0, 0))
    }

    /// The first and last indexed history objects a history viewport shows.
    ///
    /// # Invariant
    ///
    /// Indexed history is a ledger prefix; index-zero live objects are its
    /// suffix. Client ordinals count only the prefix. A following viewport, or
    /// one whose bottom reaches the live suffix, uses the one-past bottom so the
    /// client clamps it to the newest indexed row.
    pub fn visible_history(
        &self,
        window: &str,
        height: usize,
        offset: i64,
        follows: bool,
    ) -> (usize, usize) {
        let Some(ledger) = self.views.get(window) else {
            return (0, 0);
        };
        let indexed = ledger
            .blocks
            .partition_point(|at| self.entries[at].index > 0);
        if indexed == 0 {
            return (0, 0);
        }
        let Some((first, last)) = self.visible_range(window, height, offset) else {
            let first_top = ledger
                .blocks
                .first()
                .map(|at| self.entries[at].top)
                .unwrap_or(0);
            let above = offset + height as i64 <= first_top;
            return match follows || !above {
                true => (indexed - 1, indexed),
                false => (0, 0),
            };
        };
        match first < indexed {
            true => (
                first,
                if follows || last >= indexed {
                    indexed
                } else {
                    last
                },
            ),
            false => (indexed - 1, indexed),
        }
    }

    /// The physical ordinal of the first visible indexed block.
    ///
    /// # Invariant
    ///
    /// Replacement anchors use physical ledger positions for `top_of`; filtered
    /// client ordinals are never passed back into physical geometry.
    pub fn visible_history_anchor(
        &self,
        window: &str,
        height: usize,
        offset: i64,
    ) -> Option<usize> {
        let ledger = self.views.get(window)?;
        let indexed = ledger
            .blocks
            .partition_point(|at| self.entries[at].index > 0);
        let (first, _) = self.visible_range(window, height, offset)?;
        (first < indexed).then_some(first)
    }

    /// The physical first and last objects a history viewport shows.
    fn visible_range(&self, window: &str, height: usize, offset: i64) -> Option<(usize, usize)> {
        let Some(ledger) = self.views.get(window) else {
            return None;
        };
        if ledger.blocks.is_empty() {
            return None;
        }
        let tail_rows = self.base_tail_rows(height);
        let height = height.saturating_sub(tail_rows);
        let first = self.entries[&ledger.blocks[0]].top;
        let total = ledger.blocks.last().map_or(first, |at| {
            self.entries[at].top + self.entries[at].rows() as i64
        });
        let start = offset.max(first);
        let end = (offset + height as i64).min(total);
        if start >= end {
            return None;
        }
        let at = |row| {
            ledger
                .blocks
                .partition_point(|at| self.entries[at].top <= row)
                .saturating_sub(1)
        };
        Some((at(offset), at(end - 1)))
    }

    /// The screen-row coordinate of one object in a window's run.
    ///
    /// # Invariant
    ///
    /// Ordinals are the same ones `visible` returns. This is the bridge that lets
    /// a whole-run replacement keep the reader on the same object even though
    /// every old `BlockId` is gone.
    pub fn top_of(&self, window: &str, ordinal: usize) -> Option<i64> {
        let ledger = self.views.get(window)?;
        let block = *ledger.blocks.get(ordinal)?;
        Some(self.entries.get(&block)?.top)
    }

    /// Every window this log holds blocks for.
    pub fn windows(&self) -> Vec<String> {
        self.views.keys().map(|name| name.to_string()).collect()
    }

    /// Drops entries for blocks no window holds any more, and re-places what is left.
    fn reindex_window(&mut self, window: &str) {
        {
            let Some(ledger) = self.views.get_mut(window) else {
                return;
            };
            ledger.blocks.retain(|at| self.entries.contains_key(at));
            if ledger
                .streaming
                .is_some_and(|view| !self.entries.contains_key(&view.block))
            {
                ledger.streaming = None;
            }
            if ledger
                .viewed
                .is_some_and(|view| !self.entries.contains_key(&view.block))
            {
                ledger.viewed = None;
            }
            ledger
                .open_inner
                .retain(|at, _| self.entries.contains_key(at));
        }
        self.place_after_resize(window);
    }

    /// Places an unmeasured run once, after its first real-width layout.
    fn place_first_layout(&mut self, window: &str) {
        let Some(ledger) = self.views.get_mut(window) else {
            return;
        };
        let mut top = 0;
        for at in &ledger.blocks {
            if let Some(entry) = self.entries.get_mut(at) {
                entry.top = top;
                top += entry.rows() as i64;
            }
        }
    }

    /// Lays this window's blocks out at `width`, and no other window's.
    ///
    /// # Invariant
    ///
    /// A block belongs to exactly one window, so this is the only place a width
    /// costs a layout -- and a width is a shape change, not something a frame does.
    /// Two panes of different widths therefore never pay for each other's blocks:
    /// which is what a single width for the whole log could not do, at the price of
    /// laying the log out twice per frame. See `docs/notes/tui-log.md`.
    fn lay_out(&mut self, window: &str, width: usize) {
        let width = width.max(1);
        let (blocks, first_layout) = {
            let Some(ledger) = self.views.get_mut(window) else {
                return;
            };
            if ledger.width == width {
                return;
            }
            let first_layout = ledger.width == 0;
            ledger.width = width;
            let blocks = ledger
                .blocks
                .iter()
                .chain(ledger.streaming.iter().map(|view| &view.block))
                .copied()
                .collect::<Vec<_>>();
            (blocks, first_layout)
        };
        for at in blocks {
            if let Some(entry) = self.entries.get_mut(&at) {
                if first_layout {
                    // Unmeasured blocks owe their first recognition at this width.
                    entry.rebuild(width);
                } else {
                    // A resize only re-wraps and re-projects: content stood still.
                    entry.reflow(width);
                }
            }
        }
        if first_layout {
            self.place_first_layout(window);
        } else {
            self.place_after_resize(window);
        }
    }
}

/// Pads a fixed streaming reservation with blank rows.
fn pad_rows(rows: &mut Vec<Row<'_>>, count: usize) {
    for _ in 0..count {
        rows.push((LineKind::System, Shown::Text(Cow::Borrowed("")), Rule::Free));
    }
}

/// Draws the visible rows of the blocks one frame selected.
fn draw_blocks<'a>(
    entries: &'a HashMap<BlockId, Entry>,
    shown_blocks: &[ShownBlock],
) -> Vec<Row<'a>> {
    let mut rows = Vec::new();
    for spot in shown_blocks {
        let Some(entry) = entries.get(&spot.block) else {
            continue;
        };
        for row in spot.top..spot.bottom {
            let index = (row - spot.first).max(0) as usize;
            if spot.boxed && index == 0 {
                rows.push((entry.kind, Shown::Text(entry.label()), Rule::Top));
                continue;
            }
            if spot.boxed && index + 1 == spot.shown {
                rows.push((entry.kind, Shown::Text(Cow::Borrowed("")), Rule::Bottom));
                continue;
            }
            let body_row = match spot.boxed {
                true => index - 1 + spot.head,
                false => index + spot.head,
            };
            let print = spot.labelled && !spot.boxed && index == 0;
            let rule = match spot.boxed {
                true => Rule::Inside,
                false => Rule::Free,
            };
            rows.push((entry.kind, entry.marked(body_row, print, spot.full), rule));
        }
    }
    rows
}

/// One block a window is about to draw, and which of its rows.
struct ShownBlock {
    block: BlockId,
    /// The block's first row in the view and the rows shown. Signed: past pages sit below the first block.
    first: i64,
    top: i64,
    bottom: i64,
    /// Rows of the block the view does not show, and how many it does.
    head: usize,
    shown: usize,
    boxed: bool,
    labelled: bool,
    /// The whole body rather than the folded summary: what the reservation draws.
    full: bool,
}

/// One run of a document, in the ink its class says.
///
/// # Invariant
///
/// The class decides, never the text: `code` is the mono ink whatever it holds, and a
/// marker is quiet so the words beside it stay the loudest thing on the row.
pub(crate) fn document_span_style(class: client::render_wire::SpanClass) -> Style {
    use client::render_wire::SpanClass;
    // SPEC draws an answer in the brightest ink it has.
    let base = Style::default().fg(Color::White);
    // The brightest ink there is, or the quiet grey of a mark: no hue, because weight
    // and rule already say what a run is.
    let style = match class {
        SpanClass::Text => base,
        // Yellow for a heading: the brightest slot a heading can take that is still
        // a hue, and one no theme draws dark.
        SpanClass::Heading => Style::default()
            .fg(Color::LightYellow)
            .add_modifier(Modifier::BOLD),
        SpanClass::Strong => base.add_modifier(Modifier::BOLD),
        SpanClass::Emphasis => base.add_modifier(Modifier::ITALIC),
        SpanClass::Strike => base.add_modifier(Modifier::CROSSED_OUT),
        // Brown for code inside a sentence: one hue, so a name like `let_me()` shows.
        SpanClass::Code => Style::default().fg(Color::Indexed(180)),
        SpanClass::CodeBlock => base,
        SpanClass::Marker => Style::default().fg(Color::DarkGray),
        // Index 117, not `LightBlue`: that slot is #3B78FF, dark on a dark background.
        SpanClass::Link => Style::default()
            .fg(Color::Indexed(117))
            .add_modifier(Modifier::UNDERLINED),
    };
    style
}
