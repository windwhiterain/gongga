//! The completion vocabulary shared with the front-end.
//!
//! See `docs/notes/client-complete.md`.

use serde::{Deserialize, Serialize};

/// Where one candidate stands in the popup's order.
///
/// # Invariant
///
/// The operator's order (2026-12-09): what is special to the place -- the value
/// already typed, a prefix that names a machine -- then the sticky value, then the
/// values used recently, newest first, then whatever the source lists in its own
/// order. A list is handed to a front-end already in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Rank {
    Special,
    Sticky,
    Recent,
    #[default]
    Source,
}

impl Rank {
    /// What the popup's right-hand column calls a candidate of this rank.
    pub fn detail(self) -> &'static str {
        match self {
            Rank::Special | Rank::Source => "",
            Rank::Sticky => "sticky",
            Rank::Recent => "recent",
        }
    }
}

/// One completion option: what the popup shows, and the text it writes.
///
/// # Invariant
///
/// The popup draws `label` and `detail`, and accepting the option replaces the
/// answer's range with `new_text` — or with this item's own [`Item::range`], when
/// it states one. `snippet` says whether `new_text` carries stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Shown in the popup.
    pub label: String,
    /// Shown on the right of the popup.
    pub detail: String,
    /// What accepting it writes.
    pub new_text: String,
    /// Whether `new_text` carries snippet stops (`$0`), expanded by
    /// [`expand`] where it is applied.
    #[serde(default)]
    pub snippet: bool,
    /// The bytes this item replaces, when the answer's own range is not it.
    ///
    /// # Invariant
    ///
    /// An answer states one range for all of its items; an item states its own
    /// only where its token is not that range. See `Offered`.
    #[serde(default)]
    pub range: Option<(usize, usize)>,
    /// Whether this item completes a path value.
    #[serde(default)]
    pub path: bool,
    /// Where this item sorts among the answer's.
    ///
    /// # Invariant
    ///
    /// The client's own: it decides the order the list is handed over in, and a
    /// front-end never reads it. See `docs/notes/client-complete.md`.
    #[serde(skip)]
    pub rank: Rank,
}

impl Item {
    /// A word, with a space after it.
    pub fn word(insert: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::plain(insert, detail, true)
    }

    /// A word nothing follows: a directory a key's descent enters.
    pub fn path(insert: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::plain(insert, detail, false)
    }

    /// A word as it is written, with a space after it only when `space` says so.
    fn plain(insert: impl Into<String>, detail: impl Into<String>, space: bool) -> Self {
        let text: String = insert.into();
        let mut new_text = text.clone();
        if space {
            new_text.push(' ');
        }
        Self {
            label: text,
            detail: detail.into(),
            new_text,
            snippet: false,
            range: None,
            path: false,
            rank: Rank::default(),
        }
    }

    /// Puts this candidate where `rank` says, among the answer's.
    pub fn ranked(mut self, rank: Rank) -> Self {
        self.rank = rank;
        self
    }

    /// An item that writes a whole token by itself, over its own range.
    ///
    /// # Invariant
    ///
    /// `new_text` is what the line holds after accepting it, minus snippet
    /// expansion: a token that opens something writes its closers too, and the
    /// caret lands on the stop `$0` when `snippet` is set.
    pub fn at(
        range: (usize, usize),
        new_text: impl Into<String>,
        snippet: bool,
        label: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            new_text: new_text.into(),
            snippet,
            range: Some(range),
            path: false,
            rank: Rank::default(),
        }
    }

    /// Moves a path snippet's caret past its closing quote.
    pub fn close_path(&mut self) {
        if !self.new_text.starts_with('"') {
            return;
        }
        let comma = self.new_text.ends_with(',');
        let text = if comma {
            &self.new_text[..self.new_text.len() - 1]
        } else {
            &self.new_text
        };
        let closed = if let Some(held) = text.strip_suffix("$0\"") {
            format!("{held}\"$0")
        } else if let Some(held) = text.strip_suffix("$0") {
            format!("{held}\"$0")
        } else {
            return;
        };
        self.new_text = if comma { format!("{closed},") } else { closed };
    }
}

/// What one completion is: the options, and what they are for.
///
/// # Invariant
///
/// `subject` names the argument whose value these complete (`--cache_tier`), and
/// is `None` when they are a command name, a flag name or a reference: the popup
/// says what it is asking for, so a value is never read as some other list.
///
/// `start` and `end` are the range every item replaces unless it states its own
/// ([`Item::range`]). They are `None` for the token under the cursor.
#[derive(Debug, Clone, Default)]
pub struct Offered {
    pub subject: Option<String>,
    pub start: Option<usize>,
    pub end: Option<usize>,
    pub items: Vec<Item>,
}

/// The open completion popup: which token is replaced, and the options.
///
/// See `docs/notes/client-complete.md`.
#[derive(Debug, Clone)]
pub struct Completion {
    /// The line this answers, and the caret it was asked at.
    ///
    /// # Invariant
    ///
    /// An answer belongs to the text it was computed from, and says which: a
    /// window applies it only while its own input still reads this, so a key typed
    /// between the question and the answer is never edited by an answer for the
    /// words it replaced. See `docs/notes/tui-lib.md`.
    pub line: String,
    pub cursor: usize,
    /// Byte range of the token being replaced, for the items that state none.
    pub start: usize,
    pub end: usize,
    /// The argument being completed, for the popup's title.
    pub subject: Option<String>,
    pub items: Vec<Item>,
    pub selected: usize,
}

impl Completion {
    /// Builds the popup answer for `line` and `cursor` from a completer's answer.
    pub fn from_offered(line: String, cursor: usize, offered: Offered) -> Self {
        let (token_start, token_end, _) = token_bounds(&line, cursor);
        Self {
            line,
            cursor,
            start: offered.start.unwrap_or(token_start),
            end: offered.end.unwrap_or(token_end),
            subject: offered.subject,
            items: offered.items,
            selected: 0,
        }
    }

    /// Whether two answers replace the same range for the same candidates.
    pub fn same_offering(&self, other: &Self) -> bool {
        self.start == other.start
            && self.end == other.end
            && self.subject == other.subject
            && self.items.len() == other.items.len()
            && self
                .items
                .iter()
                .zip(&other.items)
                .all(|(a, b)| a.label == b.label && a.detail == b.detail && a.path == b.path)
    }

    /// Applies `chosen` (or the selected candidate) to the whole draft and returns the new line and caret.
    pub fn accept(&self, chosen: Option<usize>) -> Option<(String, usize)> {
        let mut item = match chosen {
            Some(index) if index < self.items.len() => self.items.get(index)?,
            _ => self.current()?,
        }
        .clone();
        if item.path && self.path_target_is_current(&item) {
            item.close_path();
        }
        let (start, end, replacement, caret) = self.apply(&item)?;
        let mut text = self.line.clone();
        text.replace_range(start..end, &replacement);
        Some((text, caret))
    }

    fn path_target_is_current(&self, item: &Item) -> bool {
        let (start, end) = item.range.unwrap_or((self.start, self.end));
        let Some(current) = self.line.get(start..end) else {
            return false;
        };
        let current = current.strip_prefix('"').unwrap_or(current);
        let current = current.strip_suffix(',').unwrap_or(current);
        let current = current.strip_suffix('"').unwrap_or(current);
        let target = item.label.strip_prefix('"').unwrap_or(&item.label);
        let target = target.strip_suffix('"').unwrap_or(target);
        current == target
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let len = self.items.len() as isize;
        let current = self.selected as isize;
        self.selected = (((current + delta) % len + len) % len) as usize;
    }

    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    /// What accepting `item` writes, and where the caret lands in the line.
    ///
    /// # Invariant
    ///
    /// The edit is applied whole: the item's own range or the token's, never a
    /// part of either. A word never doubles the space it ends with.
    pub fn apply(&self, item: &Item) -> Option<(usize, usize, String, usize)> {
        let (start, end) = item.range.unwrap_or((self.start, self.end));
        if start > end || end > self.line.len() {
            return None;
        }
        if !self.line.is_char_boundary(start) || !self.line.is_char_boundary(end) {
            return None;
        }
        let (mut new_text, caret) = match item.snippet {
            true => expand(&item.new_text),
            false => (item.new_text.clone(), None),
        };
        // A word never doubles the space it ends with: the line already has one.
        if new_text.ends_with(' ') && self.line[end..].starts_with(char::is_whitespace) {
            new_text.pop();
        }
        if new_text.is_empty() && start == end {
            return None;
        }
        let at = caret.unwrap_or(new_text.len()).min(new_text.len());
        Some((start, end, new_text, start + at))
    }
}

/// The text a snippet writes, and where the caret lands in it.
///
/// # Invariant
///
/// A stop is `$0`..`$9` or `${0}`..`${9}`; `${n:word}` writes `word` and is the
/// stop too. The caret lands on the lowest stop, at its first appearance, and a
/// snippet stating no stop leaves it at the end. Nothing else is a stop: a `$`
/// that names none is text, since a value may hold one.
pub fn expand(snippet: &str) -> (String, Option<usize>) {
    let mut out = String::with_capacity(snippet.len());
    let mut stop: Option<(u8, usize)> = None;
    let bytes = snippet.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() {
        let digit = match bytes[at] {
            b'$' => match bytes.get(at + 1) {
                Some(d) if d.is_ascii_digit() => Some((*d, at + 2, None)),
                Some(b'{') => braced_stop(bytes, at),
                _ => None,
            },
            _ => None,
        };
        let Some((number, after, default)) = digit else {
            let ch = snippet[at..].chars().next().unwrap_or('\0');
            out.push(ch);
            at += ch.len_utf8();
            continue;
        };
        let number = number - b'0';
        // The lowest stop decides, and the first of that number keeps the place.
        match stop {
            Some((lowest, _)) if lowest <= number => {}
            _ => stop = Some((number, out.len())),
        }
        if let Some((from, to)) = default {
            out.push_str(&snippet[from..to]);
        }
        at = after;
    }
    (out, stop.map(|(_, at)| at))
}

/// A `${n}` or `${n:word}` stop beginning at `from`: the stop, where it ends, and
/// the default text it writes.
fn braced_stop(bytes: &[u8], from: usize) -> Option<(u8, usize, Option<(usize, usize)>)> {
    let number = *bytes.get(from + 2)?;
    if !number.is_ascii_digit() {
        return None;
    }
    match bytes.get(from + 3)? {
        b'}' => Some((number, from + 4, None)),
        b':' => {
            let end = bytes[from + 4..].iter().position(|b| *b == b'}')? + from + 4;
            Some((number, end + 1, Some((from + 4, end))))
        }
        _ => None,
    }
}

/// One transition's instructions for a front-end's editor and query pipe.
///
/// # Invariant
///
/// `edit` is written into the draft before `request` is sent: an accepted item
/// changes the line the follow-up query asks about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletionUpdate {
    /// New draft `(text, byte caret)`, when accepting changed the draft.
    pub edit: Option<(String, usize)>,
    /// A `Complete` query `(line, byte cursor)` the front-end sends now.
    pub request: Option<(String, usize)>,
    /// Whether the open popup changed (opened, closed, or replaced), so the window redraws.
    pub changed: bool,
}

/// Popup selection, last queried line and pending Tab shared by front-ends.
///
/// # Invariant
///
/// `asked` is the last queried `(line, cursor)`; `is_open` holds only when
/// `popup` answers it. A stale popup may stay drawn over a newer draft, but
/// never accepts or moves selection. Answers apply only to their own line and
/// caret, and never reopen a dismissed position. One Tab spends on one matching
/// answer or line change. UIs redraw when `CompletionUpdate::changed`.
#[derive(Debug, Clone, Default)]
pub struct CompletionSession {
    popup: Option<Completion>,
    asked: Option<(String, usize)>,
    tab_asked: bool,
    closed_for: Option<(String, usize)>,
}

impl CompletionSession {
    pub fn popup(&self) -> Option<&Completion> {
        self.popup.as_ref()
    }

    /// Whether a popup answering the last asked line and caret is open.
    pub fn is_open(&self) -> bool {
        self.popup.as_ref().is_some_and(|popup| {
            self.asked
                .as_ref()
                .is_some_and(|asked| asked.0 == popup.line && asked.1 == popup.cursor)
        })
    }

    /// Moves the highlighted row; returns false when no current popup is open.
    pub fn move_selection(&mut self, delta: isize) -> bool {
        if !self.is_open() {
            return false;
        }
        let Some(popup) = self.popup.as_mut() else {
            return false;
        };
        popup.move_selection(delta);
        true
    }

    pub fn close(&mut self) {
        self.popup = None;
        self.tab_asked = false;
        self.closed_for = self.asked.clone();
    }

    /// Pipe mode: records a line/caret change and reports whether to send `Complete`; keeps the drawn popup.
    pub fn line_changed(&mut self, line: &str, cursor: usize) -> bool {
        if self
            .asked
            .as_ref()
            .is_some_and(|asked| asked.0 == line && asked.1 == cursor)
        {
            return false;
        }
        self.asked = Some((line.to_string(), cursor));
        self.closed_for = None;
        self.tab_asked = false;
        true
    }

    /// Pipe mode: asks again for the current line when the vocabulary changed.
    pub fn refresh_pipe(&mut self, line: &str, cursor: usize) {
        self.asked = Some((line.to_string(), cursor));
        self.closed_for = None;
    }

    /// Pipe mode Tab: accepts a current popup, or spends the in-flight (or a new) query on its first candidate.
    pub fn tab_pipe(&mut self, line: &str, cursor: usize) -> CompletionUpdate {
        self.closed_for = None;
        if self.is_open() {
            return self.accept_pipe(None);
        }
        self.tab_asked = true;
        if self
            .asked
            .as_ref()
            .is_some_and(|asked| asked.0 == line && asked.1 == cursor)
        {
            return CompletionUpdate::default();
        }
        self.asked = Some((line.to_string(), cursor));
        CompletionUpdate {
            edit: None,
            request: Some((line.to_string(), cursor)),
            changed: false,
        }
    }

    /// Pipe mode click or accept: applies a current popup and queries the resulting line.
    pub fn accept_pipe(&mut self, chosen: Option<usize>) -> CompletionUpdate {
        if !self.is_open() {
            return CompletionUpdate::default();
        }
        let Some(edit) = self.accept_in_place(chosen) else {
            return CompletionUpdate {
                changed: true,
                ..CompletionUpdate::default()
            };
        };
        self.asked = Some(edit.clone());
        CompletionUpdate {
            request: Some(edit.clone()),
            edit: Some(edit),
            changed: true,
        }
    }

    /// Pipe mode answer: replaces the popup, or spends a pending Tab on its first item.
    pub fn receive_pipe(
        &mut self,
        mut completion: Completion,
        line: &str,
        cursor: usize,
    ) -> CompletionUpdate {
        if completion.line != line || completion.cursor != cursor {
            return CompletionUpdate::default();
        }
        if self
            .closed_for
            .as_ref()
            .is_some_and(|closed| closed.0 == line && closed.1 == cursor)
        {
            return CompletionUpdate::default();
        }
        if let Some(previous) = self.popup.as_ref()
            && previous.same_offering(&completion)
            && !completion.items.is_empty()
        {
            completion.selected = previous
                .selected
                .min(completion.items.len().saturating_sub(1));
        }
        self.asked = Some((line.to_string(), cursor));
        let offered = !completion.items.is_empty();
        self.popup = offered.then_some(completion);
        let spend_tab = std::mem::take(&mut self.tab_asked);
        if !spend_tab || !offered {
            return CompletionUpdate {
                changed: true,
                ..CompletionUpdate::default()
            };
        }
        self.accept_pipe(None)
    }

    /// Local mode: rebuilds from the shared completer, keeping the selected row of an unchanged offering.
    pub fn refresh_local(&mut self, completer: &SharedCompleter, line: &str, cursor: usize) {
        let offered = completer.complete(line, cursor);
        let fresh = (!offered.items.is_empty())
            .then(|| Completion::from_offered(line.to_string(), cursor, offered));
        self.asked = Some((line.to_string(), cursor));
        self.tab_asked = false;
        self.closed_for = None;
        self.popup = match (self.popup.take(), fresh) {
            (Some(old), Some(mut new)) if old.same_offering(&new) => {
                new.selected = old.selected.min(new.items.len().saturating_sub(1));
                Some(new)
            }
            (_, fresh) => fresh,
        };
    }

    /// Local mode Tab: fills the next word and leaves the next popup open without a round trip.
    pub fn tab_local(
        &mut self,
        completer: &SharedCompleter,
        line: &str,
        cursor: usize,
    ) -> CompletionUpdate {
        if self.popup.is_none() {
            self.refresh_local(completer, line, cursor);
        }
        let Some(edit) = self.accept_in_place(None) else {
            return CompletionUpdate {
                changed: true,
                ..CompletionUpdate::default()
            };
        };
        self.refresh_local(completer, &edit.0, edit.1);
        CompletionUpdate {
            edit: Some(edit),
            request: None,
            changed: true,
        }
    }

    fn accept_in_place(&mut self, chosen: Option<usize>) -> Option<(String, usize)> {
        let popup = self.popup.take()?;
        let edit = popup.accept(chosen);
        self.tab_asked = false;
        edit
    }
}

/// Supplies completion options for the token under the cursor; empty means offer
/// nothing.
pub trait Completer: Send + Sync {
    fn complete(&self, line: &str, cursor: usize) -> Offered;

    /// Whether the last completion asked for something only the connection can
    /// answer.
    ///
    /// # Invariant
    ///
    /// `complete` stays synchronous, so a value it cannot answer now is asked for
    /// later and reported here. A front-end reads this after a key it handled and
    /// goes round its loop, which is the one place an ask can be sent from.
    fn wants(&self) -> bool {
        false
    }
}

/// A completer the front-end shares; the command layer swaps the catalog in it.
pub type SharedCompleter = std::sync::Arc<dyn Completer + Send + Sync>;

/// Byte range of the whitespace-delimited token containing `cursor`.
///
/// See `docs/notes/client-complete.md`.
pub fn token_bounds(input: &str, cursor: usize) -> (usize, usize, String) {
    let mut cursor = cursor.min(input.len());
    while cursor > 0 && !input.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let before = &input[..cursor];
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let after = &input[cursor..];
    let end = after
        .char_indices()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, _)| cursor + i)
        .unwrap_or(input.len());
    let start = start.min(end);
    (start, end, input[start..end].to_string())
}
