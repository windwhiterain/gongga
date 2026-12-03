//! What the client knows about the windows it has drawn, and the copy of the
//! server's state behind them.
//!
//! See `docs/notes/client-store.md`.
//!
//! # Invariant
//!
//! The rows are the server's, in the server's own table: a transcript row is written
//! by its `(session_id, seq)`, so applying a delta twice is applying it once. Nothing
//! this process invents is a row -- a command echo, a notice, a rendered block are the
//! window's, and a window is not a state.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::protocol;
use crate::render_wire::CursorMessage;
use crate::store::Store;

/// What the client knows about the windows it has drawn, and their rows.
///
/// # Invariant
///
/// No terminal type and no query crosses a process boundary: a frame reports its
/// facts, the cursor half of `Sink` is consumed here, and a refill reads the answer
/// from this one place.
pub struct WindowJournal {
    /// The server's own id for each session a window names: the key its rows carry.
    ///
    /// # Invariant
    ///
    /// Told by the session list and nothing else. A window whose session has no id is
    /// one whose rows cannot be filed at all, and it is not invented here.
    ids: BTreeMap<String, i64>,
    /// When each session was created, as the greeting or a stamp stated it.
    created: BTreeMap<String, i64>,
    drawn: Vec<String>,
    room: BTreeMap<String, usize>,
    wants: BTreeSet<String>,
    settled: Vec<(u64, bool)>,
    /// The copy itself, under this client's own root and endpoint.
    store: Option<Store>,
    /// Where that copy lives, so `repoint` can open the next endpoint's.
    root: PathBuf,
}

impl Default for WindowJournal {
    fn default() -> Self {
        Self {
            ids: BTreeMap::new(),
            created: BTreeMap::new(),
            drawn: Vec::new(),
            room: BTreeMap::new(),
            wants: BTreeSet::new(),
            settled: Vec::new(),
            store: None,
            root: PathBuf::new(),
        }
    }
}

impl WindowJournal {
    pub fn new() -> Self {
        Self::default()
    }

    /// The copy of one endpoint's state under this client's root.
    ///
    /// # Invariant
    ///
    /// One endpoint is one state: another server's rows are another file, never a
    /// second meaning for the same number.
    pub fn open(root: &Path, endpoint: &str) -> Self {
        let mut journal = Self {
            root: root.to_path_buf(),
            ..Self::default()
        };
        journal.repoint(root, endpoint);
        journal
    }

    /// Points at another endpoint's copy: `connect_server` moved the address.
    ///
    /// # Invariant
    ///
    /// Another endpoint is another state, so the ids and the creation times it never
    /// stated are dropped with it.
    pub fn repoint(&mut self, root: &Path, endpoint: &str) {
        self.root = root.to_path_buf();
        self.ids.clear();
        self.created.clear();
        self.store = Store::open(&path_of(root, endpoint)).ok();
    }

    /// Records which server row each named session is.
    ///
    /// # Invariant
    ///
    /// The session list is the only source: a name and the id its rows carry travel
    /// together, or the rows of one session would be filed under another's key.
    pub fn note_sessions(&mut self, sessions: &[(i64, String)]) {
        for (id, name) in sessions {
            if *id > 0 {
                self.ids.insert(name.clone(), *id);
            } else {
                self.ids.remove(name);
            }
        }
    }

    /// Eats the cursor half of `Sink`: those answers belong to the client.
    ///
    /// # Invariant
    ///
    /// What a window *holds* is its rows, so a transcript's end is read from them and
    /// never kept beside them; what is remembered here is the creation time, which is
    /// the one fact about a session the rows do not carry.
    pub fn consume(&mut self, cursor: CursorMessage) {
        match cursor {
            CursorMessage::Settled { id, ok } => self.settled.push((id, ok)),
            CursorMessage::Transcript {
                session,
                created,
                seq: _,
            } => {
                self.created.insert(session, created);
            }
            CursorMessage::Landed {
                window, created, ..
            } => {
                self.created.insert(window, created);
            }
            CursorMessage::Rewind { window } => {
                let _ = self.rewind(&window);
            }
            CursorMessage::Older { .. } => {}
        }
    }

    /// Writes down one row of a transcript: the client's copy of the server's state.
    ///
    /// # Invariant
    ///
    /// The row is the server's, under the key the server gave it: `(session_id, seq)`
    /// is an upsert, so a row delivered twice is stored once.
    pub fn event(&mut self, window: &str, seq: u64, session: &str, body: &protocol::Event) {
        let Some(id) = self.ids.get(session).copied() else {
            return;
        };
        let Some(store) = self.store.as_ref() else {
            return;
        };
        let Ok(fields) = serde_json::to_value(body) else {
            return;
        };
        let display = fields.to_string();
        let kind = fields
            .get("t")
            .and_then(|t| t.as_str())
            .unwrap_or("row")
            .to_string();
        let call_id = fields.get("call_id").and_then(|c| c.as_str());
        let created_at = now_ms();
        let _ = store.upsert_row(
            id, seq as i64, &kind, None, &display, call_id, None, None, created_at,
        );
        let _ = window;
    }

    /// The rows this window holds above `before`, newest first, at most `count`.
    pub fn events(&self, window: &str, before: u64, count: usize) -> Vec<(u64, protocol::Event)> {
        let Some(id) = self.ids.get(window).copied() else {
            return Vec::new();
        };
        let Some(store) = self.store.as_ref() else {
            return Vec::new();
        };
        store
            .rows_before(id, before as i64, count)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(seq, display)| {
                serde_json::from_str::<protocol::Event>(&display)
                    .ok()
                    .map(|event| (seq as u64, event))
            })
            .collect()
    }

    /// What a window has drawn, and of which session: the rows are the authority.
    pub fn stamp_of(&self, window: &str) -> Option<(i64, i64)> {
        let created = *self.created.get(window)?;
        let id = self.ids.get(window).copied()?;
        let newest = self.store.as_ref()?.newest(id).ok()?;
        Some((created, newest))
    }

    /// The oldest transcript row a window holds.
    pub fn floor_of(&self, window: &str) -> Option<i64> {
        let id = self.ids.get(window).copied()?;
        let floor = self.store.as_ref()?.oldest(id).ok()?;
        (floor > 0).then_some(floor)
    }

    /// One session's sync bookkeeping, read back from the copy.
    ///
    /// # Invariant
    ///
    /// The numbers a reconciliation needs are state, so they are rows beside the rows
    /// they are about: a restart reads them instead of re-guessing, and no second copy
    /// of them lives in memory. See `docs/notes/client-store.md`.
    pub fn sync_row(&self, session: &str) -> Option<[i64; 9]> {
        self.store.as_ref()?.sync_row(session).ok()?
    }

    /// Writes one session's sync bookkeeping back to the copy.
    pub fn save_sync(&self, session: &str, row: [i64; 9]) {
        if let Some(store) = self.store.as_ref() {
            let _ = store.save_sync(session, row);
        }
    }

    /// Throws away what no stored row accounts for, and answers where to cut.
    ///
    /// # Invariant
    ///
    /// The cut is the row the window ends at: rows above it were drawn after the last
    /// one the copy accounts for, so they are not the copy's.
    pub fn rewind(&mut self, window: &str) -> Option<u64> {
        let (_, seq) = self.stamp_of(window)?;
        let id = self.ids.get(window).copied()?;
        let store = self.store.as_ref()?;
        let _ = store.trim_above(id, seq);
        Some(seq as u64)
    }

    /// The windows the last frame drew.
    pub fn drawn(&self) -> &[String] {
        &self.drawn
    }

    /// The rows a window's pane could draw last frame: what one page is sized by.
    ///
    /// # Invariant
    ///
    /// A page is what a pane can show, never a constant, and a pane that has not
    /// reported yet still asks for one row. See `docs/notes/tui-cache.md`.
    pub fn room_of(&self, window: &str) -> usize {
        self.room.get(window).copied().unwrap_or(1)
    }

    /// The commands the server answered since the last frame.
    pub fn take_settled(&mut self) -> Vec<(u64, bool)> {
        std::mem::take(&mut self.settled)
    }

    /// Starts a frame: nothing has been drawn yet.
    pub fn begin_frame(&mut self) {
        self.drawn.clear();
    }

    /// Says this window's rows were drawn this frame.
    pub fn mark_drawn(&mut self, window: &str) {
        if !self.drawn.iter().any(|name| name == window) {
            self.drawn.push(window.to_string());
        }
    }

    /// Says this window holds nothing on screen.
    ///
    /// # Invariant
    ///
    /// The rows stay: a window that left the frame lost its drawing, not the copy of
    /// the server's state, and a page above them is still read from there.
    pub fn forget_held(&mut self, window: &str) {
        let Some((created, _)) = self.stamp_of(window) else {
            return;
        };
        self.created.insert(window.to_string(), created);
    }

    /// Records how many rows a pane could draw this frame.
    pub fn note_room(&mut self, window: &str, rows: usize) {
        self.room.insert(window.to_string(), rows.max(1));
    }

    /// Records that the operator scrolled past the oldest row this window holds.
    ///
    /// # Invariant
    ///
    /// A keystroke, never a frame: the page above is owed because someone asked
    /// to read it, so a window sitting at its oldest row is not refilled again.
    pub fn want(&mut self, window: &str) {
        self.wants.insert(window.to_string());
    }

    /// Takes the windows owed a page above what they hold.
    pub fn take_wants(&mut self) -> Vec<String> {
        std::mem::take(&mut self.wants).into_iter().collect()
    }

    /// Forgets a window whose session was deleted.
    ///
    /// # Invariant
    ///
    /// The rows go with it: the server no longer has the session, so a copy of its
    /// transcript is a copy of nothing.
    pub fn forget(&mut self, window: &str) {
        if let Some(id) = self.ids.get(window).copied()
            && let Some(store) = self.store.as_ref()
        {
            let _ = store.remove_session(id);
        }
        self.ids.remove(window);
        self.created.remove(window);
        self.wants.remove(window);
    }
}

/// One endpoint's copy under this client's root.
fn path_of(root: &Path, endpoint: &str) -> PathBuf {
    root.join(escaped(endpoint)).join("state.db")
}

/// The wall clock, in the server's own milliseconds.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// One path component from a name: every byte that is not plainly a word is escaped.
///
/// # Invariant
///
/// One endpoint is one directory, so the escaping has to be a function of the name
/// alone -- two names cannot land on one file.
pub fn escaped(window: &str) -> String {
    let mut out = String::with_capacity(window.len());
    for byte in window.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}
