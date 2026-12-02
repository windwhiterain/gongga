//! The views the events area is divided into, over one scrollback.
//!
//! # Invariant
//!
//! A line names the window it belongs to, and every view reads the same blocks: the
//! layout says what a frame shows, never what the client holds. See
//! `docs/notes/tui-panes.md`.

use crate::log::{BlockId, Log, Split, Viewport};
use crate::tree::{self, Row};
use std::collections::BTreeSet;

use crate::{Layout, LineKind};

/// One view of the events area: what it shows and where it is scrolled.
pub struct Pane {
    pub name: String,
    /// What kind of view this is: SPEC's three parts of the window.
    pub kind: Kind,
    /// Rows scrolled up from this pane's newest row: zero is the bottom.
    pub scroll: usize,
    /// The scroll bound, written back by the renderer.
    pub max_scroll: usize,
    /// The height and the row count the last frame drew, so the next one can hold
    /// the rows that frame was reading.
    last_height: usize,
    last_rows: usize,
    /// The width the last frame laid this pane's rows out at; zero until one did.
    last_width: usize,
}

/// Which part of the window a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The session list, which draws names rather than events.
    List,
    /// A session drawn as a header and its own events.
    Shown,
    /// The single line `cmd` and its result share.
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

impl Pane {
    fn of(name: &str, kind: Kind) -> Self {
        Self {
            name: name.to_string(),
            kind,
            scroll: 0,
            max_scroll: 0,
            last_height: 0,
            last_rows: 0,
            last_width: 0,
        }
    }

    /// Keeps the rows on screen where they are when the window or the log changes.
    ///
    /// # Invariant
    ///
    /// A view at its newest row stays there: growing it is what shows more history.
    /// A view scrolled away from the bottom keeps its *top* row, so a taller window
    /// or a line that arrived adds rows underneath what the operator was reading
    /// instead of sliding the paragraph away. See `docs/notes/tui-panes.md`.
    pub fn anchor(&mut self, height: usize, width: usize, rows: usize) {
        if self.scroll > 0 && self.last_height != 0 {
            // start = rows - scroll - height, held across the frame.
            let start = self
                .last_rows
                .saturating_sub(self.scroll)
                .saturating_sub(self.last_height);
            self.scroll = rows.saturating_sub(height).saturating_sub(start);
        }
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
        self.scroll = (self.scroll as i64 + rows).clamp(0, self.max_scroll as i64) as usize;
    }

    /// Writes the bound this view is drawn within, keeping the offset inside it.
    ///
    /// # Invariant
    ///
    /// Called by the frame that draws it, because only a frame knows how tall the
    /// view is: the wheel between frames stops at this bound.
    pub fn bound(&mut self, max_scroll: usize) {
        self.max_scroll = max_scroll;
        self.scroll = self.scroll.min(max_scroll);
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
    /// SPEC's `active_quota` rows, as the command layer spelled them: newest
    /// request first.
    quota: Vec<crate::QuotaRow>,
    /// Windows the operator asked to read above what they hold.
    wants: BTreeSet<String>,
    /// Windows the operator asked to read below what they hold.
    wants_newer: BTreeSet<String>,
}

impl Panes {
    pub fn new() -> Self {
        Self {
            log: Log::new(),
            panes: Vec::new(),
            listed: Vec::new(),
            list_rows: Vec::new(),
            folded: std::collections::BTreeSet::new(),
            expanded_headers: std::collections::BTreeSet::new(),
            unseen: std::collections::BTreeSet::new(),
            quota: Vec::new(),
            wants: BTreeSet::new(),
            wants_newer: BTreeSet::new(),
        }
    }

    /// The windows whose operator asked for a page above what they had.
    pub fn take_wants(&mut self) -> Vec<(String, i64)> {
        std::mem::take(&mut self.wants)
            .into_iter()
            .map(|name| {
                let oldest = self.log.held(&name).map(|(oldest, _)| oldest).unwrap_or(0);
                (name, oldest)
            })
            .collect()
    }

    /// The windows whose operator asked for a page below what they had.
    ///
    /// # Invariant
    ///
    /// A keystroke, never a frame: a page below is owed because someone pushed
    /// against the newest row this window holds, so a window sitting at it is not
    /// asked about again. See `docs/notes/tui-panes.md`.
    pub fn take_newer(&mut self) -> Vec<(String, i64)> {
        std::mem::take(&mut self.wants_newer)
            .into_iter()
            .map(|name| {
                let newest = self.log.held(&name).map(|(_, newest)| newest).unwrap_or(0);
                (name, newest)
            })
            .collect()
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
    /// `command_rows` is how many rows the command area's content needs at `width`,
    /// asked of the log: SPEC gives that area no `(line)`, so its height is its
    /// content's, and only the log knows what that is. The layout clamps it.
    /// `quota_rows` is asked of the block the same way: SPEC gives it one line per
    /// provider and wraps it, so its height is what its rows wrap into at `width`.
    pub fn chrome(&mut self, width: usize) -> crate::render::Chrome {
        let command = self.command().map(|pane| pane.name.clone());
        let command_rows = match &command {
            // Read back before it is measured: this is the area's height.
            Some(name) => self.log.rows(name, width).max(1) as u16,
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

    /// The row a session's own name draws, when the tree holds one.
    pub fn row_of(&self, name: &str) -> Option<&Row> {
        self.list_rows.iter().find(|row| row.name == name)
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

    /// The rows of the list, as the announcement and the folded names make them.
    fn rebuild_rows(&mut self) {
        self.list_rows = tree::rows(&self.listed, &self.folded, &self.unseen);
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
        // A session that is shown again is seen again: the mark it left goes back
        // to what the session is doing.
        let shown: std::collections::BTreeSet<&str> =
            layout.shown.iter().map(|name| name.as_str()).collect();
        // A window this frame stops drawing holds nothing: the client re-sends it.
        let leaving: Vec<String> = self
            .panes
            .iter()
            .filter(|pane| pane.kind == Kind::Shown && !shown.contains(pane.name.as_str()))
            .map(|pane| pane.name.clone())
            .collect();
        for name in leaving {
            self.log.forget(&name);
        }
        self.unseen.retain(|name| !shown.contains(name.as_str()));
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
            let kept = self
                .panes
                .iter()
                .find(|old| old.name == pane.name && old.kind == pane.kind);
            if let Some(old) = kept {
                pane.scroll = old.scroll;
                pane.max_scroll = old.max_scroll;
                // A split that gained a session resizes every pane: the next frame
                // must see a resize, not a new pane.
                pane.last_height = old.last_height;
                pane.last_rows = old.last_rows;
            }
        }
        for pane in &panes {
            // No view caps its blocks on its own: `block_size` is the only cap.
            self.log.set_cap(&pane.name, 0);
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
        self.log.forget(name);
        self.panes.retain(|pane| pane.name != name);
        self.wants.remove(name);
        self.wants_newer.remove(name);
    }

    /// The panes of one kind, in order.
    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Pane> {
        self.panes.iter().filter(move |pane| pane.kind == kind)
    }

    /// The panes that read events: everything but the session list.
    pub fn events(&self) -> impl Iterator<Item = &Pane> {
        self.panes.iter().filter(|pane| pane.kind.is_events())
    }

    /// The single line `cmd` and its result are drawn on.
    pub fn command(&self) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.kind == Kind::Command)
    }

    pub fn panes(&self) -> &[Pane] {
        &self.panes
    }

    /// Drops what one window holds, keeping the window.
    pub fn clear(&mut self, window: &str) {
        self.log.clear(window);
    }

    pub fn rewind(&mut self, window: &str) {
        self.log.rewind(window);
    }

    /// Replaces the whole text of one block: an answer re-rendered as markdown.
    pub fn rewrite(&mut self, window: &str, key: &str, text: &str) {
        self.log.rewrite(window, key, text);
    }

    /// Whether one block already exists under this key.
    pub fn has_block(&self, window: &str, key: &str) -> bool {
        self.log.has_block(window, key)
    }

    /// Opens or closes the `abstract` `key` names.
    pub fn toggle(&mut self, window: &str, key: &str) -> bool {
        self.log.toggle(window, key)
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
        scroll: usize,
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
        scroll: usize,
        row: usize,
        column: usize,
    ) -> Option<BlockId> {
        self.log
            .block_at(window, width, height, scroll, row, column)
    }

    /// Replaces a call's provisional body with its structured head.
    pub fn describe(&mut self, name: &str, key: &str, head: &client::protocol::Head) {
        self.log.describe(name, key, head);
    }

    /// Replaces the label of the block `key` names, and the kind it is drawn as.
    pub fn relabel(&mut self, window: &str, key: &str, tag: &str, kind: LineKind) {
        self.log.relabel(window, key, tag, kind);
    }

    /// Shows (or clears) the clock a running call is spending on the call's own row.
    pub fn progress(&mut self, window: &str, key: &str, elapsed: &str) {
        self.log.progress(window, key, elapsed);
    }

    /// Puts a page of the past above what `window` holds, and answers its rows.
    pub fn prepend(&mut self, window: &str, rows: &[client::render_wire::PastRow]) -> usize {
        self.log.prepend(window, rows)
    }

    /// Puts a page of what comes after below what its window holds.
    pub fn append(&mut self, window: &str, rows: &[client::render_wire::PastRow]) -> usize {
        self.log.append_page(window, rows)
    }

    /// The stored row a window's sink moved to: what the rows after it belong to.
    pub fn mark(&mut self, window: &str, seq: i64) {
        self.log.mark(window, seq);
    }

    /// The transcript rows the renderer currently holds, oldest and newest.
    pub fn held(&self, window: &str) -> Option<(i64, i64)> {
        self.log.held(window)
    }

    /// Holds a pane's rows while a page goes in above them.
    ///
    /// # Invariant
    ///
    /// A prepend moves the newest row. Manual paging also advances the
    /// bottom-relative offset so trim cannot delete the page before `anchor`
    /// keeps it above the rows being read. Automatic fill keeps offset zero,
    /// leaving a newly selected short session at its newest row.
    pub fn hold_place(&mut self, window: &str, rows: usize, preserve: bool) {
        if let Some(pane) = self.panes.iter_mut().find(|pane| pane.name == window) {
            pane.last_rows = pane.last_rows.saturating_add(rows);
            if preserve {
                pane.scroll = pane.scroll.saturating_add(rows);
            }
        }
    }

    /// Caps every view's blocks, and the ones opened later too.
    pub fn set_block_size(&mut self, lines: usize) {
        self.log.set_block_size(lines);
    }

    /// Keeps the visible rows and the optional margin, dropping everything else.
    ///
    /// # Invariant
    ///
    /// Only the frame knows the pane's height and scroll, so the trim is here.
    /// This is renderer cache eviction only: the client's journal keeps the complete
    /// transcript and supplies either end again when the operator pages for it.
    /// See `docs/notes/tui-panes.md`.
    pub fn trim(&mut self, window: &str, height: usize) {
        if height == 0 {
            return;
        }
        let keep = self.log.keep_rows();
        let below = self.scroll_of(window);
        if below > keep {
            // Drop newer offscreen rows first; keep the viewport fixed.
            // The previous frame's total shrinks with them.
            let dropped = self.log.trim_newest(window, below, keep);
            if let Some(pane) = self.panes.iter_mut().find(|pane| pane.name == window) {
                pane.scroll = pane.scroll.saturating_sub(dropped);
                pane.last_rows = pane.last_rows.saturating_sub(dropped);
            }
        }
        let scroll = self.scroll_of(window);
        // Then the rows above it, down to what the reader scrolled through.
        self.log.trim(window, keep + height + scroll);
    }

    /// How far a window is scrolled up from its newest row.
    fn scroll_of(&self, window: &str) -> usize {
        self.panes
            .iter()
            .find(|pane| pane.name == window)
            .map(|pane| pane.scroll)
            .unwrap_or(0)
    }

    /// The renderer's optional margin beyond the rows its viewport needs.
    pub fn set_keep_rows(&mut self, rows: usize) {
        self.log.set_keep_rows(rows);
    }

    pub fn set_box_edge(&mut self, columns: usize) {
        self.log.set_box_edge(columns);
    }

    pub fn line(&mut self, name: &str, kind: LineKind, text: impl Into<String>) {
        if kind == LineKind::User {
            self.pin(name);
        }
        self.log.push(name, kind, text);
    }

    /// A body as finished rows, from the client's one renderer.
    pub fn document(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        rows: &[Vec<client::render_wire::DocumentSpan>],
        done: bool,
    ) {
        self.log.document(name, key, kind, tag, rows, done);
    }

    pub fn stream(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        done: bool,
    ) {
        self.log.stream(name, key, kind, prefix, text, done);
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
    /// A view that is already showing its oldest row and is scrolled further into
    /// the past is asking for the page above it: that request is recorded here and
    /// sent by the loop, because only a frame knows how much a page is.
    pub fn scroll_by(&mut self, name: &str, rows: i64) {
        let mut older = false;
        let mut newer = false;
        if let Some(pane) = self.get_mut(name) {
            pane.scroll_by(rows);
            older = rows > 0 && pane.kind == Kind::Shown && pane.scroll >= pane.max_scroll;
            // A push against the newest row asks for the rows dropped below it.
            newer = rows < 0 && pane.kind == Kind::Shown && pane.scroll == 0;
        }
        if older {
            self.wants.insert(name.to_string());
        }
        if newer {
            self.wants_newer.insert(name.to_string());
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
        self.wants.remove(name);
        self.wants_newer.remove(name);
        if let Some(pane) = self.get_mut(name) {
            pane.scroll = 0;
        }
    }

    /// Pins every view of the log to its newest line.
    ///
    /// # Invariant
    ///
    /// The list is not one of them: a submitted line appends to the sessions, never
    /// to the names, so pinning it would be the auto scroll SPEC forbids. See
    /// `docs/notes/tui-panes.md`.
    pub fn pin_newest(&mut self) {
        for pane in &mut self.panes {
            if pane.kind.is_events() {
                pane.scroll = 0;
            }
        }
    }

    /// The rows each shown pane could draw: what one page of the past is sized by.
    ///
    /// # Invariant
    ///
    /// Read after a frame, never during one: only the frame knows how tall a pane
    /// is, and a pane nothing has drawn yet is not a page anyone can ask for.
    /// The panes whose oldest row is the top of their frame.
    ///
    /// # Invariant
    ///
    /// Pinned is what the render knows: a scroll it cannot fill is clamped to
    /// `max_scroll`, so `scroll >= max_scroll` is all a pane can say about rows it
    /// does not hold. A pane with nothing to scroll is pinned too -- its frame is
    /// short of rows, not at the end of them.
    pub fn pinned(&self) -> Vec<String> {
        self.panes
            .iter()
            .filter(|pane| pane.kind == Kind::Shown)
            .filter(|pane| pane.scroll >= pane.max_scroll)
            .filter(|pane| pane.last_rows < pane.last_height)
            .map(|pane| pane.name.clone())
            .collect()
    }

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

    /// Rows this window holds at `width`.
    pub fn rows(&mut self, window: &str, width: usize) -> usize {
        self.log.rows(window, width)
    }

    /// The rows one frame of one window shows.
    pub fn window(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        scroll: usize,
    ) -> Viewport<'_> {
        self.log.window(window, width, height, scroll)
    }

    /// Fixed rows reserved for streaming in a shown session pane.
    pub fn streaming_rows(&mut self, window: &str, width: usize, height: usize) -> usize {
        if self
            .get(window)
            .is_some_and(|pane| pane.kind == Kind::Shown)
        {
            self.log.streaming_rows(window, width, height)
        } else {
            0
        }
    }

    /// Scrollable history and the fixed streaming reservation, measured as one pane.
    pub fn split(&mut self, window: &str, width: usize, height: usize, scroll: usize) -> Split<'_> {
        if self
            .get(window)
            .is_some_and(|pane| pane.kind == Kind::Shown)
        {
            self.log.split(window, width, height, scroll)
        } else {
            let history = self.log.window(window, width, height, scroll);
            Split {
                history,
                tail: Viewport {
                    rows: Vec::new(),
                    max_scroll: 0,
                },
                history_height: height,
            }
        }
    }

    /// The active block under a cell of the streaming tail.
    pub fn streaming_block_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        row: usize,
        column: usize,
    ) -> Option<BlockId> {
        self.log
            .streaming_block_at(window, width, height, row, column)
    }

    /// The opened active block under a cell of the streaming tail.
    pub fn streaming_box_at(
        &mut self,
        window: &str,
        width: usize,
        height: usize,
        row: usize,
        column: usize,
    ) -> Option<(BlockId, usize)> {
        self.log
            .streaming_box_at(window, width, height, row, column)
    }
}
