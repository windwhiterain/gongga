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
    /// How many rows a pane could draw, as the last frame found it; `None` until a
    /// frame has reported one.
    ///
    /// # Invariant
    ///
    /// A count of rows and never a statement about the run: a height that was
    /// reported for an earlier showing sizes this page wrongly and nothing worse,
    /// so no window waits on it to be refilled again.
    fn room_of(&self, window: &str) -> Option<usize>;
    /// Records the rows a pane could draw: the only writer `room_of` has.
    ///
    /// # Invariant
    ///
    /// Only the drawing knows its own height, so this is the one fact a UI has to
    /// tell the client rather than the other way round. See `UiIntent::Room`.
    fn note_room(&mut self, window: &str, rows: usize);
    /// Records the columns a pane could draw: the width a document is fitted to.
    fn note_columns(&mut self, _window: &str, _columns: usize) {}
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

/// Brings each rendered window's run to its viewport.
///
/// # Invariant
///
/// The client's own statement of what it renders is the trigger: a session nobody
/// shows costs nothing, and a shown window is asked for once the frame has measured
/// its pane. No report a front-end dedupes stands between the two. The client owns
/// the interval and hands the window the one change, never a row outside it or one
/// it already has.
pub async fn update_windows(
    client: &mut crate::Client,
    link: Option<&crate::Link>,
    ui: &mut dyn crate::runtime::Frontend,
    keep_rows: usize,
) {
    let Some(open) = link else {
        return;
    };
    for name in client.shown().to_vec() {
        let Some(room) = ui.room_of(&name) else {
            continue;
        };
        let message = {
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
