//! The views the events area is divided into, over one scrollback.
//!
//! # Invariant
//!
//! A line names the window it belongs to, and every view reads the same blocks: the
//! layout says what a frame shows, never what the client holds. A drawn row is
//! `top - offset`; an interval change preserves it through block placement and
//! never writes `offset`. See `docs/notes/tui-panes.md`.

use crate::log::{Anchor, BlockId, Log, Split, Viewport};
use crate::tree::{self, Row};

use crate::{Layout, LineKind};

/// One view of the events area: what it shows and where it is scrolled.
pub struct Pane {
    pub name: String,
    /// What kind of view this is: SPEC's three parts of the window.
    pub kind: Kind,
    /// The virtual row this view's first drawn row is.
    ///
    /// # Invariant
    ///
    /// An absolute row of the scrollback, never a distance from its newest one: a row
    /// arriving below cannot move what the operator is reading.
    ///
    /// A drawn row is `top - offset`.
    ///
    /// # Invariant
    ///
    /// Only an operator scroll or a bottom/follow action writes `offset`.
    /// `Insert`, `Trim`, appends, growth, and bound changes leave it
    /// untouched; they preserve `top - offset` by placing blocks around the
    /// unchanged viewport. Width reflow and whole-run replacement may restore a
    /// captured anchor. See `docs/notes/tui-panes.md` and
    /// `.agents/notes/2026-12-23-offset-invariant.md`.
    pub offset: i64,
    /// Whether this view was at its newest row when it was last drawn.
    pub follow: bool,
    /// The scroll bound, written back by the renderer.
    pub max_scroll: i64,
    /// The oldest row this view can be drawn from: its top bound.
    ///
    /// # Invariant
    ///
    /// Signed, because an older page sits below the first block. The view may be
    /// scrolled to this number and no further, so "at the top" is this comparison
    /// and never `offset == 0`.
    first: i64,
    /// The height and the row count the last frame drew, so the next one can hold
    /// the rows that frame was reading.
    last_height: usize,
    last_rows: usize,
    /// The width the last frame laid this pane's rows out at; zero until one did.
    last_width: usize,
    /// The block at the viewport's middle and the screen row of its middle row,
    /// held across a resize and its document refits.
    resize_anchor: Option<Anchor>,
    /// The history viewport's screen origin when `resize_anchor` was captured.
    resize_origin: Option<i64>,
    /// The anchor shown by the last frame, before later refits can change the log.
    drawn_anchor: Option<Anchor>,
    /// The history viewport's screen origin in that last frame.
    drawn_origin: Option<i64>,
}

/// Which part of the window a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The session list, which draws names rather than events.
    List,
    /// A session drawn as a header and its own events.
    Shown,
    /// The current `cmd`/`cmd_result` pair.
    Command,
}

impl Kind {
    /// Whether this pane reads events at all: the list draws its own rows.
    pub fn is_events(self) -> bool {
        matches!(self, Kind::Shown | Kind::Command)
    }

    /// Whether the wheel may scroll it: SPEC gives the list and a shown session a
    /// vertical scroll, and the command line none.
    pub fn scrolls(self) -> bool {
        matches!(self, Kind::List | Kind::Shown)
    }
}

/// One step of a vertical scroll: the new offset and whether the view still
/// follows its newest row.
///
/// # Invariant
///
/// Every vertical view -- a pane, the session list, a history outline -- moves by
/// the same rule: `rows` is positive into the past, the result clamps to the
/// view's bound, and pushing into the past leaves the tail. A view at top and
/// bottom is not following; reading the clamp would pull it down.
fn step_scroll(offset: i64, rows: i64, first: i64, max_scroll: i64) -> (i64, bool) {
    let next = (offset - rows).clamp(first.min(max_scroll), first.max(max_scroll));
    let follow = match rows > 0 {
        true => false,
        false => next >= max_scroll,
    };
    (next, follow)
}

impl Pane {
    fn of(name: &str, kind: Kind) -> Self {
        Self {
            name: name.to_string(),
            kind,
            offset: 0,
            follow: true,
            max_scroll: 0,
            last_height: 0,
            last_rows: 0,
            last_width: 0,
            first: 0,
            resize_anchor: None,
            resize_origin: None,
            drawn_anchor: None,
            drawn_origin: None,
        }
    }

    /// Keeps the rows on screen where they are when the window or the log changes.
    ///
    /// # Invariant
    ///
    /// A view following the tail stays at it; a view scrolled away holds its own
    /// offset, so a taller window or a row that arrived adds nothing to what the
    /// operator was reading and takes nothing away. A resize with an anchor keeps
    /// that offset even outside the run's bounds; without an anchor, a geometry
    /// change clamps once. An ordinary bound change never writes a scrolled offset.
    pub fn settle(&mut self, first: i64, rows: usize, height: usize, width: usize) {
        // The bound is in the interval's space, so newest stays reachable when a past page puts the first row below zero.
        let max = first + (rows as i64 - height as i64).max(0);
        let geometry_changed = self.last_width != width || self.last_height != height;
        self.first = first;
        self.max_scroll = max;
        self.offset = match self.follow {
            true => max,
            false if geometry_changed && self.resize_anchor.is_none() => {
                self.offset.clamp(first, max)
            }
            false => self.offset,
        };
        self.last_height = height;
        self.last_rows = rows;
        self.last_width = width;
    }

    /// Moves this view `rows` rows, positive into its past, within its bound.
    ///
    /// # Invariant
    ///
    /// The bound is the renderer's: only a frame knows how tall this view is drawn,
    /// so a scroll between frames stops where the last one ended. See
    /// `docs/notes/tui-panes.md`.
    pub fn scroll_by(&mut self, rows: i64) {
        self.resize_anchor = None;
        self.resize_origin = None;
        // The top is `first`, not zero: clamping to zero scrolled above the oldest held row, where nothing remained.
        let (next, follow) = step_scroll(self.offset, rows, self.first, self.max_scroll);
        self.offset = next;
        self.follow = follow;
    }

    /// Shows the newest row and keeps following it.
    pub fn to_bottom(&mut self) {
        self.resize_anchor = None;
        self.resize_origin = None;
        self.offset = self.max_scroll;
        self.follow = true;
    }

    /// Places one held row at the top of the pane: an outline node's jump.
    ///
    /// # Invariant
    ///
    /// The offset is the block's own position; the view stops following, and the
    /// scroll stays the operator's afterwards.
    pub fn jump_to(&mut self, offset: i64) {
        self.resize_anchor = None;
        self.resize_origin = None;
        self.offset = offset;
        self.follow = false;
    }

    /// Rows between this view's newest drawn row and the newest one there is.
    pub fn from_bottom(&self) -> usize {
        (self.max_scroll - self.offset).max(0) as usize
    }

    /// Writes the bound this view is drawn within.
    ///
    /// # Invariant
    ///
    /// Only a frame knows the view's height, so it supplies the bound. A scrolled
    /// pane's `offset` is not written here: a changed bound is not a scroll. A
    /// following pane is newest by definition and is placed at the new bound. See
    /// `docs/notes/tui-panes.md` and `.agents/notes/2026-12-23-offset-invariant.md`.
    pub fn bound(&mut self, first: i64, rows: usize, height: usize) {
        let max = first + (rows as i64 - height as i64).max(0);
        self.max_scroll = max;
        self.first = first;
        if self.follow {
            self.offset = max;
        }
    }
}

/// One window's outline scroll, under the same rules as a view of the log.
///
/// # Invariant
///
/// `offset` is the first node row the scroll area draws; `follow` means the view
/// sits at its newest node and stays there when nodes arrive; `max_scroll` is the
/// bound the last frame wrote from the height it drew. A bound change never moves
/// a scrolled view, only a wheel gesture or the bottom action writes `offset`.
struct OutlineScroll {
    offset: usize,
    follow: bool,
    max_scroll: usize,
}

impl Default for OutlineScroll {
    fn default() -> Self {
        Self {
            offset: 0,
            follow: true,
            max_scroll: 0,
        }
    }
}

impl OutlineScroll {
    /// Writes the bound the frame just computed and places a following view at it.
    ///
    /// # Invariant
    ///
    /// A view scrolled into the past keeps its offset while the bound grows; a
    /// shorter bound clamps it once so a later frame never draws past the rows.
    fn settle(&mut self, rows: usize, height: usize) {
        let max = rows.saturating_sub(height);
        self.max_scroll = max;
        self.offset = match self.follow {
            true => max,
            false => self.offset.min(max),
        };
    }

    fn from_bottom(&self) -> usize {
        self.max_scroll.saturating_sub(self.offset)
    }

    fn scroll_by(&mut self, rows: i64) {
        let (next, follow) = step_scroll(self.offset as i64, rows, 0, self.max_scroll as i64);
        self.offset = next as usize;
        self.follow = follow;
    }

    fn to_bottom(&mut self) {
        self.offset = self.max_scroll;
        self.follow = true;
    }
}

/// One scrollback, and the panes that show it.
#[derive(Default)]
pub struct Panes {
    log: Log,
    panes: Vec<Pane>,
    /// The session list, which is drawn from the command layer's announcement
    /// rather than from the log.
    listed: Vec<crate::Listed>,
    /// The rows that announcement puts in the list: SPEC's session list, as a tree.
    list_rows: Vec<Row>,
    /// The marked paths, as the layout stated them.
    ///
    /// # Invariant
    ///
    /// Server state, a view of the layout's `marks`: the frame and the click derive
    /// a row's pin from this set, never from a choice of this window.
    marks: std::collections::BTreeSet<String>,
    /// The marked paths and their sessions, as the bottom section's tree.
    ///
    /// # Invariant
    ///
    /// The tree's other half: a session a marked path covers is in here and
    /// nowhere in `list_rows`. See `docs/notes/client-tree.md`.
    marked_rows: Vec<Row>,
    /// The names whose rows are folded away, by their own full name.
    ///
    /// # Invariant
    ///
    /// A view, never a deletion: folding a name keeps every block under it, and a
    /// name that is gone leaves its entry here as one string that matches nothing.
    folded: std::collections::BTreeSet<String>,
    /// The sessions whose header is opened: everything it carries is drawn.
    ///
    /// # Invariant
    ///
    /// A view, never a deletion: a name absent from here shows its header folded to
    /// one line, which is the state a frame starts in. A name that is gone leaves its
    /// entry here as one string that matches nothing.
    expanded_headers: std::collections::BTreeSet<String>,
    /// The sessions that stopped while they were not shown.
    ///
    /// # Invariant
    ///
    /// A view, never a deletion: the name stays until the session is shown again,
    /// and a name that is gone leaves its entry here as one string that matches
    /// nothing.
    unseen: std::collections::BTreeSet<String>,
    /// Shown panes temporarily absent from the split, with their runtime position.
    ///
    /// # Invariant
    ///
    /// Hiding changes the split, not the reader's place. The log keeps the hidden
    /// blocks and this map keeps the pane that will read them when shown again.
    hidden: std::collections::BTreeMap<String, Pane>,
    /// SPEC's `active_quota` rows, as the command layer spelled them: newest
    /// request first.
    quota: Vec<crate::QuotaRow>,
    /// The history outline nodes each window holds, as the client stated them.
    ///
    /// # Invariant
    ///
    /// A view of the client's state, never transcript ownership: a hidden window
    /// keeps its nodes the way it keeps its blocks, and a deleted session's leave
    /// with [`Self::forget`].
    outlines: std::collections::BTreeMap<String, Vec<client::protocol::OutlineNode>>,
    /// Each window's outline scroll: the shared scroll rules, in node rows.
    outline_scroll: std::collections::BTreeMap<String, OutlineScroll>,
    /// The columns each shown window gives its outline; `0` folds it away.
    outline_width: usize,
}

impl Panes {
    pub fn new() -> Self {
        Self {
            log: Log::new(),
            panes: Vec::new(),
            listed: Vec::new(),
            list_rows: Vec::new(),
            marks: std::collections::BTreeSet::new(),
            marked_rows: Vec::new(),
            folded: std::collections::BTreeSet::new(),
            expanded_headers: std::collections::BTreeSet::new(),
            unseen: std::collections::BTreeSet::new(),
            hidden: std::collections::BTreeMap::new(),
            quota: Vec::new(),
            outlines: std::collections::BTreeMap::new(),
            outline_scroll: std::collections::BTreeMap::new(),
            outline_width: client::protocol::DEFAULT_OUTLINE_WIDTH,
        }
    }

    /// The columns each shown window gives its history outline.
    pub fn outline_width(&self) -> usize {
        self.outline_width
    }

    pub fn set_outline_width(&mut self, columns: usize) {
        self.outline_width = columns;
    }

    /// Records one window's outline: the whole list, marks already merged.
    pub fn set_outline(&mut self, window: &str, nodes: &[client::protocol::OutlineNode]) {
        self.outlines.insert(window.to_string(), nodes.to_vec());
    }

    /// The nodes one window's outline draws, in the order the client stated them.
    pub fn outline_nodes(&self, window: &str) -> &[client::protocol::OutlineNode] {
        self.outlines
            .get(window)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// How far one window's outline is scrolled into its rows.
    pub fn outline_scroll_of(&self, window: &str) -> usize {
        self.outline_scroll
            .get(window)
            .map(|scroll| scroll.offset)
            .unwrap_or(0)
    }

    /// Writes the bound the outline frame just computed, as a pane's draw does.
    ///
    /// # Invariant
    ///
    /// Only the frame knows how many rows the scroll area has, so it states both
    /// the row count and the height; the scroll rules are [`OutlineScroll`]'s.
    pub fn outline_settle(&mut self, window: &str, rows: usize, height: usize) {
        self.outline_scroll
            .entry(window.to_string())
            .or_default()
            .settle(rows, height);
    }

    /// Rows between one window's outline bottom and its newest node.
    pub fn outline_from_bottom(&self, window: &str) -> usize {
        self.outline_scroll
            .get(window)
            .map(OutlineScroll::from_bottom)
            .unwrap_or(0)
    }

    /// Scrolls one window's outline `rows` rows, positive into its past.
    pub fn outline_scroll_by(&mut self, window: &str, rows: i64) {
        self.outline_scroll
            .entry(window.to_string())
            .or_default()
            .scroll_by(rows);
    }

    /// Pins one window's outline to its newest node: what its bottom hint means.
    pub fn outline_to_bottom(&mut self, window: &str) {
        self.outline_scroll
            .entry(window.to_string())
            .or_default()
            .to_bottom();
    }

    /// The offset that puts one transcript row's block at the top of its pane.
    pub fn jump_offset(&self, window: &str, index: i64) -> Option<i64> {
        self.log.jump_offset(window, index)
    }

    /// The place one window's relative paths stand in.
    pub fn link_place(&self, window: &str) -> Option<&client::link::LinkPlace> {
        self.log.link_place(window)
    }

    /// Every window this view holds blocks for.
    pub fn windows(&self) -> Vec<String> {
        self.log.windows()
    }

    /// The session list, as the command layer announced it.
    pub fn listed(&self) -> &[crate::Listed] {
        &self.listed
    }

    /// What a frame's chrome is made of, as [`crate::render::areas`] needs it.
    ///
    /// # Invariant
    ///
    /// `command_rows` is the height of the current command/result pair. The layout
    /// still clamps it to the window's height. `quota_rows` is asked of the block the
    /// same way: SPEC gives it one line per provider and wraps it, so its height is
    /// what its rows wrap into at `width`.
    pub fn chrome(&mut self, width: usize) -> crate::render::Chrome {
        let command = self.command().map(|pane| pane.name.clone());
        let command_rows = match &command {
            Some(name) => {
                let history = self.rows(name, width).max(1);
                let tail = self.log.streaming_rows_natural(name, width, history);
                (history + tail).max(1) as u16
            }
            None => 0,
        };
        crate::render::Chrome {
            command: command.is_some(),
            command_rows,
            quota_rows: crate::render::quota_rows(&self.quota, width),
        }
    }

    /// SPEC's `active_quota` rows, when a reading has arrived.
    pub fn quota(&self) -> &[crate::QuotaRow] {
        &self.quota
    }

    /// The rows the session list draws, in its order.
    ///
    /// # Invariant
    ///
    /// Every session the server knows, shown or not, and one row per prefix of its
    /// name: the list is where a name is clicked, so a name missing from it is a
    /// session nobody can show again.
    pub fn list_rows(&self) -> &[Row] {
        &self.list_rows
    }

    /// The rows of the list's fixed bottom section: the pinned sessions.
    pub fn marked_rows(&self) -> &[Row] {
        &self.marked_rows
    }

    /// The row a session's own name draws, when the list holds one.
    pub fn row_of(&self, name: &str) -> Option<&Row> {
        self.marked_rows
            .iter()
            .chain(self.list_rows.iter())
            .find(|row| row.name == name)
    }

    /// Folds this row's children away, or brings them back.
    ///
    /// # Invariant
    ///
    /// The rows are rebuilt here rather than in the frame: a click is the one thing
    /// that changes the shape of the list, so the next frame and the next click read
    /// the same rows. See `docs/notes/tui-panes.md`.
    pub fn toggle_row(&mut self, name: &str) {
        if !self.folded.remove(name) {
            self.folded.insert(name.to_string());
        }
        self.rebuild_rows();
    }

    /// The rows of the list, as the announcement, the marks and the folded names
    /// make them.
    fn rebuild_rows(&mut self) {
        let rows = tree::rows(&self.listed, &self.marks, &self.folded, &self.unseen);
        self.list_rows = rows.tree;
        self.marked_rows = rows.marked;
    }

    /// Whether this session has a window beside the list.
    ///
    /// # Invariant
    ///
    /// Whether a session's header shows everything it carries, or only its first line.
    pub fn header_expanded(&self, name: &str) -> bool {
        self.expanded_headers.contains(name)
    }

    /// Folds a session's header to one line, or opens it to all of them.
    pub fn toggle_header(&mut self, name: &str) {
        if !self.expanded_headers.remove(name) {
            self.expanded_headers.insert(name.to_string());
        }
    }

    /// The layout's own answer: a session nobody set shows, a hidden one has no window.
    pub fn is_shown(&self, name: &str) -> bool {
        self.panes
            .iter()
            .any(|pane| pane.kind == Kind::Shown && pane.name == name)
    }

    /// Says this session stopped while it was not shown, so the list marks it.
    ///
    /// # Invariant
    ///
    /// The rows are rebuilt here rather than in the frame: the mark is what the
    /// operator reads, and the click reads the same rows. See `docs/notes/tui-panes.md`.
    pub fn mark_unseen(&mut self, name: &str) {
        if self.unseen.insert(name.to_string()) {
            self.rebuild_rows();
        }
    }

    /// What the announcement says this session is doing, empty when it is not in it.
    pub fn status_of(&self, name: &str) -> &str {
        self.listed
            .iter()
            .find(|listed| listed.name == name)
            .map(|listed| listed.status.as_str())
            .unwrap_or("")
    }

    /// Sets the views to show; the lines they hold never change.
    ///
    /// # Invariant
    ///
    /// Each list keeps the order it came with -- the rows the announcement's, the
    /// panes the split's -- and the command line is always last of the panes: it is
    /// drawn under everything else.
    pub fn layout(&mut self, layout: &Layout) {
        self.listed = layout.listed.clone();
        self.marks = layout.marks.iter().cloned().collect();
        self.log.set_link_places(&layout.listed);
        // A session that is shown again is seen again: the mark it left goes back
        // to what the session is doing.
        let shown: std::collections::BTreeSet<&str> =
            layout.shown.iter().map(|name| name.as_str()).collect();
        // Hiding changes the split, not the reader's position.
        self.unseen.retain(|name| !shown.contains(name.as_str()));
        for pane in std::mem::take(&mut self.panes) {
            if pane.kind == Kind::Shown && !shown.contains(pane.name.as_str()) {
                self.hidden.insert(pane.name.clone(), pane);
            } else {
                self.panes.push(pane);
            }
        }
        self.rebuild_rows();
        self.quota = layout.quota.clone();
        let mut panes = vec![Pane::of("", Kind::List)];
        panes.extend(layout.shown.iter().map(|name| Pane::of(name, Kind::Shown)));
        // An empty name is no command line: a frame of events alone.
        if !layout.command.is_empty() {
            panes.push(Pane::of(&layout.command, Kind::Command));
        }
        // A relayout says what is drawn; where each view is scrolled it leaves.
        for pane in &mut panes {
            let hidden = self.hidden.remove(&pane.name);
            let kept = self
                .panes
                .iter()
                .find(|old| old.name == pane.name && old.kind == pane.kind)
                .or(hidden.as_ref());
            if let Some(old) = kept {
                pane.offset = old.offset;
                pane.follow = old.follow;
                pane.max_scroll = old.max_scroll;
                pane.first = old.first;
                pane.last_width = old.last_width;
                // A split that gained a session resizes every pane: the next frame
                // must see a resize, not a new pane.
                pane.last_height = old.last_height;
                pane.last_rows = old.last_rows;
                pane.resize_anchor = old.resize_anchor;
                pane.resize_origin = old.resize_origin;
                pane.drawn_anchor = old.drawn_anchor;
                pane.drawn_origin = old.drawn_origin;
            }
        }
        self.panes = panes;
    }

    /// Drops what a window held: the session that name belonged to is gone.
    ///
    /// # Invariant
    ///
    /// The pane goes with its blocks, so a session that takes the name again
    /// starts at its newest row rather than where the deleted one was scrolled to.
    /// See `docs/notes/tui-panes.md`.
    pub fn forget(&mut self, name: &str) {
        self.hidden.remove(name);
        self.log.forget(name);
        self.panes.retain(|pane| pane.name != name);
        self.outlines.remove(name);
        self.outline_scroll.remove(name);
    }

    /// The panes of one kind, in order.
    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Pane> {
        self.panes.iter().filter(move |pane| pane.kind == kind)
    }

    /// The panes that read events: everything but the session list.
    pub fn events(&self) -> impl Iterator<Item = &Pane> {
        self.panes.iter().filter(|pane| pane.kind.is_events())
    }

    /// The area the current `cmd`/`cmd_result` pair is drawn on.
    pub fn command(&self) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.kind == Kind::Command)
    }

    pub fn panes(&self) -> &[Pane] {
        &self.panes
    }

    /// Drops what one window holds, keeping the window.
    pub fn clear(&mut self, window: &str) {
        self.hidden.remove(window);
        self.log.clear(window);
        self.refresh_bounds(window);
    }

    /// Replaces the whole text of one block: an answer re-rendered as markdown.
    pub fn rewrite(&mut self, window: &str, key: &str, text: &str) {
        self.log.rewrite(window, key, text);
        self.refresh_bounds(window);
    }

    /// The opened block whose own content holds a cell: what a wheel there scrolls.
    ///
    /// # Invariant
    ///
    /// Only a box answers. Its rules, its margin and every row of any other block
    /// are the pane's. See [`Log::box_at`].
    pub fn box_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
        row: usize,
        column: usize,
    ) -> Option<(BlockId, usize)> {
        self.log.box_at(window, width, height, scroll, row, column)
    }

    /// Scrolls the box of an opened item, which SPEC makes scrollable.
    ///
    /// # Invariant
    ///
    /// Answers whether the box moved. A box with nothing left in that direction
    /// moves nothing and still holds the wheel: the cell decides, once. A box that
    /// could never move is not one the wheel is offered at all -- see
    /// [`Log::box_at`].
    pub fn scroll_block(&mut self, at: BlockId, rows: i64, body: usize) -> bool {
        self.log.scroll_block(at, rows, body)
    }

    /// Opens or closes the `abstract` at one block, which is what a press names.
    pub fn toggle_at(&mut self, at: BlockId) -> bool {
        self.log.toggle_at(at)
    }

    /// The block under one cell of a window, as the key a press carries.
    pub fn block_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
        row: usize,
        column: usize,
    ) -> Option<BlockId> {
        self.log
            .block_at(window, width, height, scroll, row, column)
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
        self.log
            .code_block_at(window, width, height, scroll, row, column)
    }

    /// The link whose glyph covers this history cell.
    pub fn link_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
        row: usize,
        column: usize,
    ) -> Option<client::render_wire::LinkTarget> {
        self.log.link_at(window, width, height, scroll, row, column)
    }

    /// Replaces a window's whole run while preserving a scrolled reader's row.
    ///
    /// # Invariant
    ///
    /// `BlockId` is not stable across replacement, but the transcript index is. A
    /// following pane keeps following the newest row; a scrolled pane stays on the
    /// row it was reading when the new run holds that index, and otherwise lands on
    /// the nearest held row, never on the newest row by itself. The restored offset
    /// is clamped into the new run so the viewport never opens on padding.
    pub fn replace(&mut self, window: &str, rows: &[client::render_wire::PastRow]) -> usize {
        let anchor = self.get(window).and_then(|pane| {
            if pane.follow || pane.last_height == 0 {
                return None;
            }
            let ordinal = self
                .log
                .visible_history_anchor(window, pane.last_height, pane.offset)?;
            let index = self.log.index_of(window, ordinal)?;
            let top = self.log.top_of(window, ordinal)?;
            Some((index, top - pane.offset))
        });
        let added = self.log.replace(window, rows);
        let restored = anchor.and_then(|(index, screen_row)| {
            let (top, exact) = self.log.index_position(window, index)?;
            Some(match exact {
                true => top - screen_row,
                false => top,
            })
        });
        if let Some(pane) = self.get_mut(window) {
            pane.resize_anchor = None;
            pane.resize_origin = None;
            pane.drawn_anchor = None;
            pane.drawn_origin = None;
            if let Some(offset) = restored {
                pane.offset = offset;
            }
        }
        self.refresh_bounds(window);
        if let Some(pane) = self.get_mut(window)
            && !pane.follow
            && pane.last_width > 0
        {
            pane.offset = pane.offset.clamp(
                pane.first.min(pane.max_scroll),
                pane.first.max(pane.max_scroll),
            );
        }
        added
    }

    /// Keeps only indexed objects in the client's closed transcript interval.
    pub fn trim(&mut self, window: &str, lo: i64, hi: i64) -> usize {
        let dropped = self.log.trim(window, lo, hi);
        self.refresh_bounds(window);
        dropped
    }

    /// Replaces a call's provisional body with its structured head.
    pub fn describe(&mut self, name: &str, key: &str, head: &client::protocol::Head, index: i64) {
        self.log.describe(name, key, head, index);
        self.refresh_bounds(name);
    }

    /// Replaces the label of the block `key` names, and the kind it is drawn as.
    pub fn relabel(&mut self, window: &str, key: &str, tag: &str, kind: LineKind) {
        self.log.relabel(window, key, tag, kind);
        self.refresh_bounds(window);
    }

    /// Shows (or clears) the clock a running call is spending on the call's own row.
    pub fn progress(&mut self, window: &str, key: &str, elapsed: &str) {
        self.log.progress(window, key, elapsed);
    }

    /// Inserts a client-ordered page at its canonical transcript anchor.
    pub fn insert(
        &mut self,
        window: &str,
        rows: &[client::render_wire::PastRow],
        before: i64,
    ) -> usize {
        self.insert_page(window, rows, before)
    }

    /// Inserts a page without moving the reader's viewport.
    ///
    /// # Invariant
    ///
    /// `offset` has no writer here. The log places the page at one end of its
    /// contiguous run, so every block after it moves by the page's height and the
    /// reader's screen row is `top - offset` before and after. See
    /// `.agents/notes/2026-12-23-offset-invariant.md`.
    fn insert_page(
        &mut self,
        window: &str,
        rows: &[client::render_wire::PastRow],
        before: i64,
    ) -> usize {
        let anchor = self.reader_anchor(window);
        let (added, _top) = self.log.insert_page(window, rows, before);
        self.restore_reader(window, anchor);
        self.refresh_bounds(window);
        added
    }

    /// The block the reader is on and the screen row it holds.
    ///
    /// # Invariant
    ///
    /// A following pane has no anchor: it settles at the newest row. A scrolled pane
    /// keeps the first block its viewport shows, so a re-lay of the run can put that
    /// block back on that same screen row. See `docs/notes/tui-panes.md`.
    fn reader_anchor(&self, window: &str) -> Option<(BlockId, i64)> {
        let pane = self.get(window)?;
        if pane.follow || pane.last_height == 0 {
            return None;
        }
        let ordinal = self.log.visible(window, pane.last_height, pane.offset).0;
        let (block, position) = self.log.anchored(window, ordinal)?;
        Some((block, position - pane.offset))
    }

    /// Puts the reader back on the row it held, after the run was laid out again.
    fn restore_reader(&mut self, window: &str, anchor: Option<(BlockId, i64)>) {
        let Some((block, row)) = anchor else {
            return;
        };
        let Some(position) = self.log.position_of(block) else {
            return;
        };
        if let Some(pane) = self.get_mut(window) {
            pane.offset = position - row;
        }
    }

    /// Publishes current history geometry before the next input gesture.
    ///
    /// # Invariant
    ///
    /// A wheel or page key must clamp against the current `first` and `max_scroll`,
    /// never the bounds left over from the previous frame.
    fn refresh_bounds(&mut self, window: &str) {
        let Some(pane) = self.get(window) else {
            return;
        };
        if pane.last_width == 0 {
            return;
        }
        let width = pane.last_width;
        let height = pane.last_height;
        let (first, rows) = self.log.bounds(window, width);
        if let Some(pane) = self.get_mut(window) {
            pane.bound(first, rows, height);
        }
    }

    /// What each shown window's viewport can see, in objects counted in its run.
    ///
    /// # Invariant
    ///
    /// The drawing's geometry and no index: the client owns the interval and maps
    /// these ordinals to rows. A pane that has not been drawn yet says nothing.
    pub fn views(&self) -> Vec<(String, usize, usize, bool)> {
        self.panes
            .iter()
            .filter(|pane| pane.kind == Kind::Shown && pane.last_height > 0)
            .map(|pane| {
                let (first, last) = self.log.visible_history(
                    &pane.name,
                    pane.last_height,
                    pane.offset,
                    pane.follow,
                );
                (pane.name.clone(), first, last, pane.follow)
            })
            .collect()
    }

    /// Caps every view's blocks, and the ones opened later too.
    pub fn set_block_size(&mut self, lines: usize) {
        self.log.set_block_size(lines);
    }

    pub fn set_box_edge(&mut self, columns: usize) {
        self.log.set_box_edge(columns);
    }

    pub fn line(&mut self, name: &str, kind: LineKind, text: impl Into<String>, index: i64) {
        self.log.push(name, kind, text, index);
        self.refresh_bounds(name);
    }

    /// A body as finished rows, from the client's one renderer.
    pub fn document(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        rows: &[Vec<client::render_wire::DocumentSpan>],
        code_blocks: &[client::render_wire::CodeBlock],
        done: bool,
        index: i64,
    ) {
        let anchor = self.get(name).and_then(|pane| pane.resize_anchor);
        self.log
            .document(name, key, kind, tag, rows, code_blocks, done, index);
        if let Some(anchor) = anchor {
            let offset = self.log.anchored_offset(anchor);
            if let Some(pane) = self.get_mut(name) {
                match offset {
                    Some(offset) => pane.offset = offset,
                    None => {
                        pane.resize_anchor = None;
                        pane.resize_origin = None;
                    }
                }
            }
        }
        self.refresh_bounds(name);
    }

    pub fn stream(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        done: bool,
        index: i64,
        links: &[client::protocol::PathMark],
    ) {
        let anchor = self.reader_anchor(name);
        self.log
            .stream(name, key, kind, prefix, text, done, index, links);
        self.restore_reader(name, anchor);
        self.refresh_bounds(name);
    }

    /// The pane `name` shows, read-only.
    pub fn get(&self, name: &str) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|pane| pane.name == name)
    }

    /// The session list: the one view drawn from the announcement, not the log.
    ///
    /// # Invariant
    ///
    /// Its name is empty because it has no window of the log to read: the rows it
    /// draws are SPEC's session list, and `list_rows` is where they come from.
    pub fn list(&self) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.kind == Kind::List)
    }

    pub fn list_mut(&mut self) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|pane| pane.kind == Kind::List)
    }

    /// Positive scrolls into the past, negative towards the newest line.
    ///
    /// # Invariant
    ///
    /// Only the operator's gesture moves the offset. The next viewport report is
    /// what asks the client for the interval change; the drawing never asks for a
    /// page or latches a request of its own.
    pub fn scroll_by(&mut self, name: &str, rows: i64) {
        if let Some(pane) = self.get_mut(name) {
            pane.scroll_by(rows);
        }
    }

    /// Scrolls the session list by `rows`, by the rule every other view obeys.
    pub fn scroll_list_by(&mut self, rows: i64) {
        if let Some(pane) = self.list_mut() {
            pane.scroll_by(rows);
        }
    }

    /// Pins one pane to its newest line: what "back to the bottom" means.
    pub fn pin(&mut self, name: &str) {
        if let Some(pane) = self.get_mut(name) {
            pane.to_bottom();
        }
        self.log.pin_streaming(name);
    }

    /// The rows each shown pane could draw: what one page of the past is sized by.
    ///
    /// # Invariant
    ///
    /// Read after a frame, never during one: only the frame knows how tall a pane
    /// is, and a pane nothing has drawn yet is not a page anyone can ask for.
    pub fn rooms(&self) -> Vec<(String, usize)> {
        self.panes
            .iter()
            .filter(|pane| pane.kind == Kind::Shown && pane.last_height > 0)
            .map(|pane| (pane.name.clone(), pane.last_height))
            .collect()
    }

    /// The width each drawn window lays a body out at.
    ///
    /// # Invariant
    ///
    /// The companion of [`Panes::rooms`], the same frame's other fact: the client
    /// wraps a body once, so the width can only come from the process that draws it.
    /// A window missing here is wrapped at the client's default, and a default that
    /// does not match the pane is a row the drawing wraps a second time. See
    /// `docs/notes/client-document.md`.
    pub fn columns(&self) -> Vec<(String, usize)> {
        self.panes
            .iter()
            .filter(|pane| pane.kind == Kind::Shown && pane.last_width > 0)
            .map(|pane| (pane.name.clone(), pane.last_width))
            .collect()
    }

    /// Reflows a window at a new width while holding its reader in place.
    ///
    /// # Invariant
    ///
    /// This runs before any width-dependent log query. A scrolled pane adopts the
    /// offset captured from its last drawn viewport, not a log mutated by later
    /// document refits; a following pane keeps its follow flag and is moved to the
    /// newest row by `settle`.
    pub fn resize(&mut self, window: &str, width: usize) {
        let Some(pane) = self.get(window) else {
            return;
        };
        if pane.last_width == width.max(1) {
            return;
        }
        let follow = pane.follow;
        let offset = pane.offset;
        let height = pane.last_height;
        let drawn_anchor = pane.drawn_anchor;
        let drawn_origin = pane.drawn_origin;
        if let Some((offset, anchor)) = self.log.resize(window, width, height, offset, drawn_anchor)
            && let Some(pane) = self.get_mut(window)
        {
            if follow {
                pane.resize_anchor = None;
                pane.resize_origin = None;
            } else {
                pane.offset = offset;
                pane.resize_anchor = anchor;
                pane.resize_origin = match anchor == drawn_anchor {
                    true => drawn_origin,
                    false => None,
                };
            }
        }
    }

    /// Keeps the anchored screen row fixed when the history viewport itself moves.
    pub fn adjust_anchor_origin(&mut self, window: &str, origin: i64) {
        if let Some(pane) = self.get_mut(window)
            && pane.resize_anchor.is_some()
            && let Some(previous) = pane.resize_origin
        {
            pane.offset += origin - previous;
            pane.resize_origin = Some(origin);
        }
    }

    /// Remembers the anchor the frame actually shows, before later refits can move it.
    pub fn remember_anchor(&mut self, window: &str, height: usize, offset: i64, origin: i64) {
        let Some(pane) = self.get(window) else {
            return;
        };
        let anchor = match pane.follow {
            true => None,
            false => self.log.resize_anchor(window, height, offset),
        };
        if let Some(pane) = self.get_mut(window) {
            pane.drawn_anchor = anchor;
            pane.drawn_origin = anchor.map(|_| origin);
        }
    }

    /// Rows this window holds at `width`.
    pub fn bounds(&mut self, window: &str, width: usize) -> (i64, usize) {
        self.resize(window, width);
        let stale_anchor = self
            .get(window)
            .and_then(|pane| pane.resize_anchor)
            .is_some_and(|anchor| self.log.anchored_offset(anchor).is_none());
        if stale_anchor && let Some(pane) = self.get_mut(window) {
            pane.resize_anchor = None;
            pane.resize_origin = None;
        }
        self.log.bounds(window, width)
    }

    pub fn rows(&mut self, window: &str, width: usize) -> usize {
        self.resize(window, width);
        self.log.rows(window, width)
    }

    /// The rows one frame of one window shows.
    pub fn window(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: i64,
    ) -> Viewport<'_> {
        self.resize(window, width);
        self.log.window(window, width, height, scroll)
    }

    /// Base rows reserved for streaming in a shown or command pane.
    ///
    /// # Invariant
    ///
    /// Independent of streaming expansion; expanded content draws in an overlay.
    pub fn streaming_rows(&mut self, window: &str, width: usize, height: usize) -> usize {
        self.resize(window, width);
        let Some((kind, scroll)) = self.get(window).map(|pane| (pane.kind, pane.offset)) else {
            return 0;
        };
        match kind {
            Kind::Shown => self.log.streaming_rows(window, width, height),
            Kind::Command => {
                if !self.log.streaming_visible(window) {
                    return 0;
                }
                let history = self.rows(window, width).max(1);
                let split = self
                    .log
                    .split_with_min_history(window, width, height, scroll, history);
                height - split.history_height
            }
            Kind::List => 0,
        }
    }

    /// Scrollable history and the fixed streaming reservation, measured as one pane.
    pub fn split(&mut self, window: &str, width: usize, height: usize, scroll: i64) -> Split<'_> {
        self.resize(window, width);
        let scroll = self.get(window).map_or(scroll, |pane| pane.offset);
        let kind = self.get(window).map(|pane| pane.kind);
        match kind {
            Some(Kind::Shown) => self.log.split(window, width, height, scroll),
            Some(Kind::Command) => {
                if !self.log.streaming_visible(window) {
                    let history = self.log.window(window, width, height, scroll);
                    return Split {
                        history,
                        tail: Viewport {
                            rows: Vec::new(),
                            max_scroll: 0,
                        },
                        history_height: height,
                        tail_height: 0,
                        separator: false,
                    };
                }
                let history = self.rows(window, width).max(1);
                self.log
                    .split_with_min_history(window, width, height, scroll, history)
            }
            _ => {
                let history = self.log.window(window, width, height, scroll);
                Split {
                    history,
                    tail: Viewport {
                        rows: Vec::new(),
                        max_scroll: 0,
                    },
                    history_height: height,
                    tail_height: 0,
                    separator: false,
                }
            }
        }
    }

    /// Expanded overlay height (top rule included), or zero when folded.
    pub fn streaming_overlay_height(&self, window: &str, available: usize) -> usize {
        self.log.streaming_overlay_height(window, available)
    }

    /// Draws the expanded streaming overlay into its own content rectangle.
    pub fn streaming_overlay_frame(
        &mut self,
        window: &str,
        width: usize,
        content_height: usize,
    ) -> Viewport<'_> {
        self.resize(window, width);
        self.log
            .streaming_overlay_frame(window, width, content_height)
    }

    /// Scrolls the streaming widget without moving the history viewport.
    pub fn scroll_streaming(
        &mut self,
        window: &str,
        width: usize,
        rows: i64,
        tail_height: usize,
    ) -> bool {
        self.resize(window, width);
        if self
            .get(window)
            .is_some_and(|pane| matches!(pane.kind, Kind::Shown | Kind::Command))
        {
            self.log.scroll_streaming(window, width, rows, tail_height)
        } else {
            false
        }
    }

    /// Toggles the streaming overlay, including when it is empty.
    pub fn toggle_streaming(&mut self, window: &str) -> bool {
        self.log.toggle_streaming(window)
    }

    /// Whether the streaming tail is showing a row before its newest.
    pub fn streaming_scrolled(&mut self, window: &str, width: usize, tail_height: usize) -> bool {
        self.log.streaming_scrolled(window, width, tail_height)
    }

    /// Returns the streaming reservation to its newest row.
    pub fn pin_streaming(&mut self, window: &str) {
        self.log.pin_streaming(window);
    }

    /// The active block under a content row of the streaming tail.
    pub fn streaming_block_at(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<BlockId> {
        self.log
            .streaming_block_at(window, width, tail_height, row, column)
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
        self.log
            .streaming_code_block_at(window, width, tail_height, row, column)
    }

    /// The link whose glyph covers this streaming content cell.
    pub fn streaming_link_at(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<client::render_wire::LinkTarget> {
        self.log
            .streaming_link_at(window, width, tail_height, row, column)
    }

    /// The opened active block under a content cell of the streaming tail.
    pub fn streaming_box_at(
        &mut self,
        window: &str,
        width: usize,
        tail_height: usize,
        row: usize,
        column: usize,
    ) -> Option<(BlockId, usize)> {
        self.log
            .streaming_box_at(window, width, tail_height, row, column)
    }
}
