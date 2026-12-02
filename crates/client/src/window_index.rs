//! One window's ledger, without a terminal.
//!
//! See `docs/notes/client-window-index.md`.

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
/// The order is the transcript's and nothing else. Where each block is drawn is
/// the block's own `top`, assigned once when it enters the history, so this list
/// answers *which* blocks a window holds and never *where* -- that is what keeps a
/// block that grows, or a page that lands, from moving the ones after it.
#[derive(Default)]
pub struct Ledger {
    /// Stable identities of this window's blocks, in render order.
    pub blocks: Vec<u64>,
    /// The one active streaming block, rendered in the fixed reservation.
    pub streaming: Option<u64>,
    /// The sealed block the operator opened, drawn in the reservation instead of the
    /// streaming one.
    ///
    /// # Invariant
    ///
    /// The reservation's second occupant and never a change to the history: an
    /// opened item keeps its folded row in the list, so opening it moves nothing.
    pub viewed: Option<u64>,
    /// Whether the reservation takes the whole pane.
    pub streaming_expanded: bool,
    /// Rows one block may fill in this window; 0 defers to the log's `block_size`.
    pub cap: usize,
    /// The width `blocks` were last laid out at; 0 until a frame asks.
    pub width: usize,
}
