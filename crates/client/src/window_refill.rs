//! What a window asks for after a greeting, a scroll or a completed completion.
//!
//! See `docs/notes/client-refill.md`.

/// The window's own facts, read by a refill without naming a terminal.
///
/// # Invariant
///
/// These state what a frame drew, not requests the client sends: the client owns
/// the interval, and the window owns only the geometry it reports.
pub trait WindowFacts {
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
    fn note_columns(&mut self, _window: &str, _columns: usize) {}
    /// The windows a frame drew last.
    fn drawn(&self) -> &[String];
    /// The vocabulary changed; `version` names the new one so a UI can dedupe.
    fn refresh_completion(&mut self, version: u64);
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

/// Brings each drawn window's run to its viewport.
///
/// # Invariant
///
/// The draw is the trigger: a session nobody is reading costs nothing. The client
/// owns the interval and decides the one change it needs; the window is handed
/// exactly that change, never a row outside it and never a row it already has.
pub async fn update_windows(
    client: &mut crate::Client,
    link: Option<&crate::Link>,
    ui: &mut dyn crate::runtime::Frontend,
    keep_rows: usize,
) {
    let Some(open) = link else {
        return;
    };
    for name in ui.drawn().to_vec() {
        let message = {
            let room = ui.room_of(&name);
            let mut sink = ui.sink();
            client.update(&name, room, keep_rows, sink.as_mut())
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
