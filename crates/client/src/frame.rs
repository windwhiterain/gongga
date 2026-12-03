//! What the client knows about the windows it has drawn, and the copy of the
//! server's state behind them.
//!
//! See `docs/notes/client-store.md`.
//!
//! # Invariant
//!
//! The rows are the server's, in the server's own table: a transcript row is written
//! by its `(session_id, index)`, so applying a delta twice is applying it once. Nothing
//! this process invents is a row -- a command echo, a notice, a rendered block are the
//! window's, and a window is not a state.

use crate::render_wire::CursorMessage;
use std::collections::BTreeMap;
/// One frame's bookkeeping: which windows it drew, how tall each pane is, and which
/// commands were answered.
///
/// # Invariant
///
/// Nothing here outlives a frame, and nothing here is state. The state is the copy
/// (the client's database, one handle, `Client`'s); a window is a runtime thing -- a
/// pane, a height, a scroll -- so what is remembered about it lives exactly as long as
/// the drawing does.
pub struct Frame {
    drawn: Vec<String>,
    room: BTreeMap<String, usize>,
    settled: Vec<(u64, bool)>,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            drawn: Vec::new(),
            room: BTreeMap::new(),
            settled: Vec::new(),
        }
    }
}

impl Frame {
    pub fn new() -> Self {
        Self::default()
    }

    /// Points at another endpoint: `connect_server` moved the address.
    ///
    /// # Invariant
    ///
    /// A journal keeps nothing from another endpoint, and it opens no database: the
    /// copy is the client's, one handle, and this file only remembers what one frame
    /// is drawing.
    /// Records which server row each named session is.
    ///
    /// # Invariant
    ///
    /// The session list is the only source: a name and the id its rows carry travel
    /// together, or the rows of one session would be filed under another's key.
    /// Eats the cursor half of `Sink`: those answers belong to the client.
    ///
    /// # Invariant
    ///
    /// Only an accepted command writes its sticky values back. Everything else
    /// the cursor half once carried belonged to the window's interval, which is
    /// the client's now, and is not a frame's to remember.
    pub fn consume(&mut self, cursor: CursorMessage) {
        match cursor {
            CursorMessage::Settled { id, ok } => self.settled.push((id, ok)),
        }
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
    /// reported yet still asks for one row. See `docs/notes/client-store.md`.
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
        // Nothing is kept here: a window that left the frame lost its drawing, and
        // where it stands is the `sync` row's to say.
        let _ = window;
    }

    /// Records how many rows a pane could draw this frame.
    pub fn note_room(&mut self, window: &str, rows: usize) {
        self.room.insert(window.to_string(), rows.max(1));
    }

    /// Forgets a window whose session was deleted.
    ///
    /// # Invariant
    ///
    /// The frame drops nothing for the window: the client owns its interval and its
    /// rows, and a frame owns no database.
    pub fn forget(&mut self, window: &str) {
        self.room.remove(window);
        self.drawn.retain(|held| held != window);
    }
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
