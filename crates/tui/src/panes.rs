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
    /// The virtual row this view's first drawn row is.
    ///
    /// # Invariant
    ///
    /// An absolute row of the scrollback, never a distance from its newest one: a row
    /// arriving below cannot move what the operator is reading.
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
    /// A page of the past was asked for and has not landed yet.
    ///
    /// # Invariant
    ///
    /// One request per reach of the oldest held row: asking again on every frame
    /// while the view sits at its top is a request per repaint, and a server with
    /// nothing more to give answers each one.
    asked_older: bool,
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
            offset: 0,
            follow: true,
            max_scroll: 0,
            last_height: 0,
            last_rows: 0,
            last_width: 0,
            asked_older: false,
            first: 0,
        }
    }

    /// Keeps the rows on screen where they are when the window or the log changes.
    ///
    /// # Invariant
    ///
    /// A view following the tail stays at it; a view scrolled away holds its own
    /// offset, so a taller window or a row that arrived adds nothing to what the
    /// operator was reading and takes nothing away.
    pub fn settle(&mut self, first: i64, rows: usize, height: usize, width: usize) {
        // The bound is a position in the interval's own space, so the newest row is
        // reachable even when a page of the past put the first one below zero.
        let max = first + (rows as i64 - height as i64).max(0);
        self.max_scroll = max;
        self.offset = match self.follow {
            true => max,
            false => self.offset.clamp(first, max),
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
        // The top is `first`, not zero: an older page sits below the first block, so
        // the row coordinates run negative and `0` is somewhere in the middle of a
        // window that has paged. Clamping to zero let the operator scroll into the
        // empty space above the oldest row the window holds -- where there was
        // nothing left to ask for.
        let next = (self.offset - rows).clamp(self.first, self.max_scroll);
        self.offset = next;
        // Pushing into the past leaves the tail, whatever the clamp did: a view with
        // nowhere to scroll is at its top *and* its bottom, and reading the clamp
        // would call that following -- so a row arriving would pull it back down.
        self.follow = match rows > 0 {
            true => false,
            false => next >= self.max_scroll,
        };
    }

    /// Shows the newest row and keeps following it.
    pub fn to_bottom(&mut self) {
        self.offset = self.max_scroll;
        self.follow = true;
    }

    /// Rows between this view's newest drawn row and the newest one there is.
    pub fn from_bottom(&self) -> usize {
        (self.max_scroll - self.offset).max(0) as usize
    }

    /// Writes the bound this view is drawn within.
    ///
    /// # Invariant
    ///
    /// Only a frame knows how tall the view is, so this is where the bound comes
    /// from -- but **only `keep bottom` may write the offset here**: a following
    /// window is at its newest row by definition. A window the operator scrolled is
    /// never moved by a bound changing under it; a page landing above, a row landing
    /// below, or a block growing all change the numbers around it and leave the row
    /// it is reading where it was. See `docs/notes/tui-log.md`.
    pub fn bound(&mut self, first: i64, rows: usize, height: usize) {
        let max = first + (rows as i64 - height as i64).max(0);
        self.max_scroll = max;
        self.first = first;
        if self.follow {
            self.offset = max;
        }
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
    ///
    /// # Invariant
    ///
    /// A name, never a row: which rows a window holds is the copy's record, and the
    /// drawing answers only for what it drew. See `UiIntent::Older`.
    pub fn take_wants(&mut self) -> Vec<String> {
        std::mem::take(&mut self.wants).into_iter().collect()
    }

    /// The windows whose operator asked for a page below what they had.
    ///
    /// # Invariant
    ///
    /// A keystroke, never a frame: a page below is owed because someone pushed
    /// against the newest row this window holds, so a window sitting at it is not
    /// asked about again. See `docs/notes/tui-panes.md`.
    pub fn take_newer(&mut self) -> Vec<String> {
        std::mem::take(&mut self.wants_newer).into_iter().collect()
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
        // Hiding changes only the split. Local command echoes have no transcript
        // seq, so the renderer must keep them for the window's next showing.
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
                pane.offset = old.offset;
                pane.follow = old.follow;
                pane.max_scroll = old.max_scroll;
                // A split that gained a session resizes every pane: the next frame
                // must see a resize, not a new pane.
                pane.last_height = old.last_height;
                pane.last_rows = old.last_rows;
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
        // Positions never move, so a page landing below the first block changes no
        // row the reader is on: there is nothing to compensate for. A page that
        // carried rows may owe one more, so the request flag is cleared for it.
        let (added, _top) = self.log.prepend(window, rows);
        if added > 0
            && let Some(pane) = self.get_mut(window)
        {
            pane.asked_older = false;
        }
        added
    }

    /// Puts a page of what comes after below what its window holds.
    pub fn append(&mut self, window: &str, rows: &[client::render_wire::PastRow]) -> usize {
        let (added, _top) = self.log.append_page(window, rows);
        added
    }

    /// The stored row a window's sink moved to: what the rows after it belong to.
    pub fn mark(&mut self, window: &str, seq: i64) {
        self.log.mark(window, seq);
    }

    /// The transcript rows the renderer currently holds, oldest and newest.
    pub fn held(&self, window: &str) -> Option<(i64, i64)> {
        self.log.held(window)
    }

    /// What each shown window draws: its oldest row, its newest row and its offset.
    ///
    /// # Invariant
    ///
    /// Facts, not decisions: a window states which of the rows it was given it now
    /// shows, so the copy in the client follows it at both ends. A window with no
    /// transcript row behind what it draws states nothing.
    pub fn landed(&self) -> Vec<(String, i64, i64, i64)> {
        self.panes
            .iter()
            .filter(|pane| pane.kind == Kind::Shown)
            // A window that holds no row says so: `(0, 0)`. Clearing is the drawing's
            // own business, but the copy has to hear about it, or a window the operator
            // emptied would be believed complete and never asked for again.
            .map(|pane| {
                let (first, last) = self.log.held(&pane.name).unwrap_or((0, 0));
                (pane.name.clone(), first, last, pane.from_bottom() as i64)
            })
            .collect()
    }

    /// Caps every view's blocks, and the ones opened later too.
    pub fn set_block_size(&mut self, lines: usize) {
        self.log.set_block_size(lines);
    }

    /// Drops the rows of one window the client no longer includes.
    ///
    /// # Invariant
    ///
    /// The range is the client's; this only keeps the drawing consistent with it, by
    /// moving the offset by the rows that left below the viewport -- the ones the
    /// offset was counting.
    pub fn trim_range(&mut self, _window: &str, _first: i64, _last: i64) {
        // Nothing is dropped. The interval a window states says which rows it *draws*,
        // never which rows it keeps: a block that is dropped is a row the operator can
        // scroll back to and find gone -- and dropping is what made the screen empty
        // the moment the view was at the edge of the interval.
    }

    /// How far a window is scrolled up from its newest row.
    fn scroll_of(&self, window: &str) -> usize {
        self.panes
            .iter()
            .find(|pane| pane.name == window)
            .map(|pane| pane.from_bottom())
            .unwrap_or(0)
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
            older = rows > 0
                && pane.kind == Kind::Shown
                && pane.offset <= pane.first + pane.last_height as i64
                && !pane.asked_older;
            // Anywhere but the top owes nothing: the request is for the top itself.
            if rows < 0 {
                pane.asked_older = false;
            }
            // A push against the newest row asks for the rows dropped below it.
            newer = rows < 0 && pane.kind == Kind::Shown && pane.follow;
        }
        if older {
            if let Some(pane) = self.get_mut(name) {
                pane.asked_older = true;
            }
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
            pane.to_bottom();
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
                pane.to_bottom();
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
            // Two reasons to owe rows above: a following window that cannot fill,
            // and a window within one page of the oldest row it holds -- which is the
            // one the operator reaches by scrolling. The margin is a page: asking at
            // the boundary itself means the screen is empty while the page is on its
            // way, and the operator has to scroll again to hear about it.
            .filter(|pane| {
                pane.offset <= pane.first + pane.last_height as i64
                    || (pane.follow && pane.last_rows < pane.last_height)
            })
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
    pub fn bounds(&mut self, window: &str, width: usize) -> (i64, usize) {
        self.log.bounds(window, width)
    }

    pub fn rows(&mut self, window: &str, width: usize) -> usize {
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
    pub fn split(&mut self, window: &str, width: usize, height: usize, scroll: i64) -> Split<'_> {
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

    /// Toggles the fixed streaming region, including when it is empty.
    pub fn toggle_streaming(&mut self, window: &str) -> bool {
        self.log.toggle_streaming(window)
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
