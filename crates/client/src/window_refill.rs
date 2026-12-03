//! What a window asks for after a greeting, a scroll or a completed completion.
//!
//! See `docs/notes/client-refill.md`.

use crate::LineKind;

/// The window's own facts, read by a refill without naming a terminal.
///
/// # Invariant
///
/// These state what a frame drew, not requests the client sends: once the
/// journal lives here, this trait is implemented by the client itself.
pub trait WindowFacts {
    /// What a window's journal says it has drawn, and of which session.
    fn stamp_of(&self, window: &str) -> Option<(i64, i64)>;
    /// Writes one session's sync bookkeeping into the copy.
    ///
    /// # Invariant
    ///
    /// The numbers a reconciliation needs are state, so the front-end writes them
    /// where the rows are written: a restart reads them back instead of re-guessing.
    /// A front-end with no store keeps nothing, and this is a no-op for it.
    fn save_sync(&mut self, _session: &str, _row: [i64; 9]) {}
    /// The bookkeeping this copy holds for a session, if it holds any.
    ///
    /// # Invariant
    ///
    /// The row is the state: a window that restarts reads where it was instead of
    /// guessing. A front-end with no store has nothing to give.
    fn loaded_sync(&self, _session: &str) -> Option<[i64; 9]> {
        None
    }
    /// The oldest transcript row a window's journal says it holds.
    fn floor_of(&self, window: &str) -> Option<i64>;
    /// How many rows a pane could draw, as the last frame found it.
    fn room_of(&self, window: &str) -> usize;
    /// Records the rows a pane could draw: the only writer `room_of` has.
    ///
    /// # Invariant
    ///
    /// Only the drawing knows its own height, so this is the one fact a UI has to
    /// tell the client rather than the other way round. See `UiIntent::Room`.
    fn note_room(&mut self, window: &str, rows: usize);
    /// Records the columns a pane could draw: the width a document is fitted to.
    ///
    /// # Invariant
    ///
    /// The companion of [`WindowFacts::note_room`] and the reason a body is wrapped
    /// once: the client cannot measure a pane, so the width has to come from the one
    /// process that draws it. See `UiIntent::Columns`.
    fn note_columns(&mut self, _window: &str, _columns: usize) {}
    /// The windows a frame drew last.
    fn drawn(&self) -> &[String];
    /// The vocabulary changed; `version` names the new one so a UI can dedupe.
    fn refresh_completion(&mut self, version: u64);
    /// The rows this window's journal holds above `before`, newest first.
    ///
    /// # Invariant
    ///
    /// The client's copy of the server's state, read back by number: a page comes
    /// from here first, and from the server only when the journal has nothing above
    /// `before`. See `docs/notes/client-window-journal.md`.
    fn events(&self, window: &str, before: u64, count: usize) -> Vec<(u64, protocol::Event)>;

    /// The lines this client drew itself, oldest first: no transcript row stands
    /// behind them.
    ///
    /// # Invariant
    ///
    /// A command echo and its answer are the client's own, so only the journal can
    /// give them back when the window opens again: the server never wrote them.
    fn local_lines(&self, _window: &str) -> Vec<(LineKind, String)> {
        Vec::new()
    }
}

/// One input line, handed to the command layer or sent as a message.
///
/// # Invariant
///
/// Sends what the completion asked for, and reports whether the popup is out of
/// date. It runs outside the key handler, because a completion is answered
/// synchronously and a peer's directory cannot be.
pub async fn answer_completion(
    client: &mut crate::Client,
    link: Option<&crate::Link>,
    ui: &mut dyn WindowFacts,
    seen: &mut u64,
) {
    if let Some(open) = link {
        for path in client.take_wanted_paths() {
            let Some(message) = client.ask_paths(&path) else {
                continue;
            };
            if open.send(message).await.is_err() {
                break;
            }
        }
        for session in client.take_wanted_skills() {
            let Some(message) = client.ask_skills(&session) else {
                continue;
            };
            if open.send(message).await.is_err() {
                break;
            }
        }
    }
    let version = client.listings_version();
    if version != *seen {
        *seen = version;
        ui.refresh_completion(version);
    }
}

/// Tells the client what this window's own journals hold, once per greeting.
///
/// # Invariant
///
/// A cached generation or range the server no longer has must not be rendered.
pub fn declare(client: &mut crate::Client, ui: &mut dyn crate::runtime::Frontend) {
    let invalid: Vec<String> = client
        .sessions()
        .iter()
        .filter_map(|session| {
            ui.stamp_of(&session.name)
                .filter(|(created, drawn)| {
                    *created != session.created_at || *drawn > session.transcript
                })
                .map(|_| session.name.clone())
        })
        .collect();
    for name in invalid {
        ui.sink().forget(&name);
        client.declare_empty(&name);
    }
}

/// Asks the server for the rows of the windows a frame drew and the greeting
/// found behind.
///
/// # Invariant
///
/// The draw is the trigger: a session nobody is reading is never fetched, so a
/// reconnect costs one request per window the operator is looking at rather than
/// one per session on the machine. The answer arrives as the events that drew
/// those rows the first time, so a refilled window is drawn by the code that drew
/// it live.
pub async fn answer_transcripts(
    client: &mut crate::Client,
    link: Option<&crate::Link>,
    ui: &mut dyn crate::runtime::Frontend,
) {
    let Some(open) = link else {
        return;
    };
    for name in ui.drawn().to_vec() {
        if client.needs_restore(&name)
            && let Some((created, drawn)) = ui.stamp_of(&name)
            && drawn >= client.visible_floor(&name, ui.room_of(&name))
        {
            let first = client.visible_floor(&name, ui.room_of(&name));
            let mut held = ui.events(
                &name,
                (drawn.max(0) as u64).saturating_add(1),
                ui.room_of(&name).max(1),
            );
            held.retain(|(seq, _)| *seq >= first as u64);
            held.reverse();
            if let Some((floor, _)) = held.first() {
                let floor = *floor as i64;
                // Declare the newest restored row, not the stamp the watermark outruns,
                // so the tail after it is still fetched.
                let newest = held.last().map(|(seq, _)| *seq as i64).unwrap_or(floor);
                {
                    let local = ui.local_lines(&name);
                    let mut sink = ui.sink();
                    sink.clear(&name);
                    for (kind, text) in &local {
                        sink.line(&name, *kind, text);
                    }
                    for (_, event) in held {
                        client.handle_event(event, &mut *sink);
                    }
                }
                client.declare_drawn(&name, created, newest, Some(floor));
            }
        }
        let message = match client.ask_owed_range(&name) {
            Some(message) => Some(message),
            None => ask_the_interval(client, &name, ui.room_of(&name)),
        };
        let Some(message) = message else {
            continue;
        };
        if open.send(message.clone()).await.is_err() {
            client.never_sent(&message);
            break;
        }
    }
}

/// Asks the server for the page below what the windows the operator scrolled past
/// their newest row hold.
///
/// # Invariant
///
/// The mirror of [`answer_older`]: the keystroke is the request, one page is asked
/// once, and `owed` is what has not been sent yet. A window that reaches the
/// server's own end is owed nothing. See `docs/notes/client-refill.md`.
pub async fn answer_newer(
    client: &mut crate::Client,
    link: Option<&crate::Link>,
    ui: &mut dyn crate::runtime::Frontend,
    owed: &mut Vec<(String, i64)>,
) {
    let Some(open) = link else {
        return;
    };
    let names: std::collections::BTreeSet<(String, i64)> =
        std::mem::take(owed).into_iter().collect();
    for (name, after) in names {
        if client.waiting(&name) {
            owed.push((name, after));
            continue;
        }
        // The mirror answers first: a page below is a read of rows the copy already
        // has, not a request. The server is asked only for what the mirror lacks --
        // the same rule the page above obeys.
        let room = ui.room_of(&name).max(1);
        if let Some((created, _)) = ui.stamp_of(&name) {
            let mut held = ui.events(&name, u64::MAX, room);
            held.retain(|(seq, _)| *seq as i64 > after);
            held.reverse();
            let start = held.first().map(|(seq, _)| *seq as i64);
            let through = held.last().map(|(seq, _)| *seq as i64);
            if let (Some(start), Some(through)) = (start, through)
                && start == after + 1
            {
                let mut page = crate::Page::default();
                for (_, event) in held {
                    client.handle_event(event, &mut page);
                }
                ui.sink().newer_page(&name, &page.rows);
                client.extend_drawn(&name, created, start, through);
                continue;
            }
        }
        match client.ask_newer(&name, after, ui.room_of(&name)) {
            Some(message) => {
                if open.send(message.clone()).await.is_err() {
                    client.never_sent(&message);
                    break;
                }
            }
            None if client.waiting(&name) => owed.push((name, after)),
            None => {}
        }
    }
}

/// The one question a window's interval owes: the rows it wants and does not hold.
///
/// # Invariant
///
/// One interval, asked at its own edges. A copy holding nothing is owed the *tail* --
/// the rows a pane can draw -- and not the transcript's first row. A copy whose
/// interval reaches past what it holds is owed the gap on that side, and nothing is
/// asked for a row it already has.
///
/// See `crates/client/src/runtime.rs` for the interval itself.
fn ask_the_interval(
    client: &mut crate::Client,
    name: &str,
    room: usize,
) -> Option<protocol::ClientMessage> {
    let (want_first, want_last) = client.expected_of(name);
    let (held_first, held_last) = client.held_of(name);
    if held_last == 0 {
        return client.ask_transcript(name, room);
    }
    if want_last > held_last {
        return client.ask_newer(name, held_last, (want_last - held_last) as usize);
    }
    if want_first > 0 && want_first < held_first {
        return client.ask_older(name, held_first, (held_first - want_first) as usize);
    }
    None
}

/// Asks the server for the page above what the windows the operator scrolled past
/// their first row hold.
///
/// # Invariant
///
/// The keystroke is the request: a page is fetched because someone asked to read
/// above the rows they had, so a window sitting at its oldest row is not refilled
/// over and over. `owed` is what the window asked for and has not been sent yet:
/// a page is asked once, and kept only while an answer is already on its way.
pub async fn answer_older(
    client: &mut crate::Client,
    link: Option<&crate::Link>,
    ui: &mut dyn crate::runtime::Frontend,
    owed: &mut Vec<(String, i64)>,
) {
    let Some(open) = link else {
        return;
    };
    let names: std::collections::BTreeSet<(String, i64)> =
        std::mem::take(owed).into_iter().collect();
    for (name, before) in names {
        if client.waiting(&name) {
            owed.push((name, before));
            continue;
        }
        let floor = if before > 0 {
            before
        } else {
            // `sync` is the client's state for this session: the anchor is the oldest
            // row it says the window draws, which is `actual`'s lower bound.
            let Some(sync) = client.sync(&name) else {
                continue;
            };
            let Some(floor) = sync.held_floor().or_else(|| sync.floor()) else {
                continue;
            };
            floor
        };
        if floor <= 1 {
            continue;
        }
        if let Some(((created, through), first)) = ui.stamp_of(&name).zip(ui.floor_of(&name))
            && through >= floor - 1
            && first < floor
        {
            let held = ui.events(&name, floor as u64, ui.room_of(&name).max(1));
            let mut held: Vec<_> = held
                .into_iter()
                .filter(|(seq, _)| *seq >= first as u64)
                .collect();
            held.reverse();
            if let Some((start, _)) = held.first() {
                let start = *start as i64;
                let mut page = crate::Page::default();
                for (_, event) in held {
                    client.handle_event(event, &mut page);
                }
                ui.sink().older_page(&name, &page.rows);
                client.extend_drawn(&name, created, start, floor - 1);
                continue;
            }
        }
        // Anchored at the row the window is short of; the pane's height is only how
        // much history comes back with it.
        match client.ask_older(&name, before, ui.room_of(&name)) {
            Some(message) => {
                if open.send(message.clone()).await.is_err() {
                    client.never_sent(&message);
                    break;
                }
            }
            None if client.waiting(&name) => owed.push((name, before)),
            None => {}
        }
    }
}
