//! The values each sticky kind was used with before the one in force.
//!
//! See `docs/notes/tui-state.md`.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

/// One sticky kind's used values, newest first, as `client.toml` keeps them.
///
/// # Invariant
///
/// A value stands once under its kind, at the place of its latest use, and no cap
/// sends it away: an entry leaves when the file is edited, never because a newer
/// one crowded it out. The place is a counter that only grows, so "newer" is an
/// order this one writer stated and not a clock two of them could disagree about.
#[derive(Debug, Clone, Default)]
pub struct Used {
    /// Every value at `(kind, newest first)`: the range one kind's completion reads.
    places: BTreeMap<(String, Reverse<u64>), String>,
    /// Where each `(kind, value)` stands, so using it again is one lookup.
    standing: HashMap<(String, String), u64>,
    /// The next place to hand out.
    next: u64,
}

impl Used {
    /// Reads the file's section: its order is newest first within each kind.
    ///
    /// # Invariant
    ///
    /// A place grows with each use, and the file states each kind newest first, so
    /// the read walks the pairs backwards: the newest is remembered last and takes
    /// the highest place. Reading them in file order gave the newest the lowest
    /// place, which turned the list around on every reload.
    pub fn load(entries: &[(String, String)]) -> Self {
        let mut used = Self::default();
        for (kind, value) in entries.iter().rev() {
            used.remember(kind, value);
        }
        used
    }

    /// The section as the file keeps it: by kind, newest first.
    pub fn entries(&self) -> Vec<(String, String)> {
        self.places
            .iter()
            .map(|((kind, _), value)| (kind.clone(), value.clone()))
            .collect()
    }

    /// One kind's values, newest first.
    pub fn of<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.places
            .range((kind.to_string(), Reverse(u64::MAX))..)
            .take_while(move |((held, _), _)| held == kind)
            .map(|(_, value)| value.as_str())
    }

    /// Makes a value the newest use of its kind, whatever it was before.
    pub fn remember(&mut self, kind: &str, value: &str) {
        let key = (kind.to_string(), value.to_string());
        if let Some(before) = self.standing.insert(key.clone(), self.next) {
            self.places.remove(&(kind.to_string(), Reverse(before)));
        }
        self.places
            .insert((kind.to_string(), Reverse(self.next)), value.to_string());
        self.next = self.next.saturating_add(1);
    }
}
