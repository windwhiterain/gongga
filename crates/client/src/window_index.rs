//! One window's ledger, without a terminal.
//!
//! See `docs/notes/client-window-index.md`.

use std::collections::HashMap;

/// One opened block and the first body row its reservation shows.
///
/// # Invariant
///
/// View state belongs to the window, never to the block: opening or scrolling a
/// block changes no content and lays out no rows. `usize::MAX` follows the newest
/// row. See `docs/notes/client-window-index.md`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenView {
    pub block: u64,
    pub inner: usize,
}

/// One window's bookkeeping over the shared blocks.
///
/// # Invariant
///
/// One ledger, one width. A block belongs to exactly one window and is laid out
/// once, at the width of the pane that draws that window -- so a frame that asks
/// two panes for two widths pays for each block at most once, and only a change of
/// shape pays again. See `docs/notes/tui-log.md`.
///
/// # Invariant
///
/// Every transcript index owns exactly one block, and block order strictly follows
/// transcript index order. Where each block is drawn is the block's own `top`,
/// assigned once when it enters the history, so this list answers *which* blocks a
/// window holds and never *where* -- that is what keeps a block that grows, or a
/// page that lands, from moving the ones after it.
#[derive(Default)]
pub struct Ledger {
    /// Stable identities of this window's blocks, in render order.
    pub blocks: Vec<u64>,
    /// The one active streaming block and its reservation row.
    pub streaming: Option<OpenView>,
    /// The row every open streaming block keeps while another stream is shown.
    ///
    /// # Invariant
    ///
    /// Switching the reservation between concurrent streams changes no block and
    /// loses no scroll position. A sealed stream removes its own entry. See
    /// `docs/notes/client-window-index.md`.
    pub open_inner: HashMap<u64, usize>,
    /// The sealed block the operator opened, drawn over the streaming one.
    ///
    /// # Invariant
    ///
    /// The reservation's overlay and never a change to the history: an opened item
    /// keeps its folded row in the list, so opening it moves nothing. A new stream
    /// stays underneath until the overlay is cleared. Clearing it is final for that
    /// opening: expanding the stream never restores the details.
    pub viewed: Option<OpenView>,
    /// Whether the reservation takes the whole pane.
    pub streaming_expanded: bool,
    /// The width `blocks` were last laid out at; 0 until a frame asks.
    pub width: usize,
}
