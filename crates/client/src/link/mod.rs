//! Shared link scanning, machine resolution, and R3 snapshot fetching.
//!
//! See `docs/notes/tui-links.md`.

mod fetch;
mod resolve;
mod scan;

pub use crate::render_wire::LinkTarget;
pub use fetch::{FetchProgress, SnapshotFetcher};
pub use resolve::{ResolvedLink, resolve, server_is_local};
pub use scan::{LinkPiece, span_pieces, text_pieces};

/// Where one window's relative paths stand: its session's `cwd` and machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkPlace {
    pub cwd: String,
    pub remote: Option<String>,
}

/// One link's display-column interval on an unlabelled row.
///
/// # Invariant
///
/// Intervals in one row are sorted by `start` and pairwise disjoint; each is a
/// half-open `[start, end)` range measured in terminal columns, never bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRange {
    pub start: usize,
    pub end: usize,
    pub target: LinkTarget,
}

/// Looks up a display column in unshifted intervals drawn after `shift` columns.
///
/// # Invariant
///
/// Binary search over the same sorted ranges the frame highlights: draw and hit
/// never compute different columns.
pub fn lookup(ranges: &[LinkRange], shift: usize, column: usize) -> Option<LinkTarget> {
    if column < shift {
        return None;
    }
    let local = column - shift;
    let at = ranges.partition_point(|range| range.end <= local);
    let range = ranges.get(at)?;
    (local >= range.start && local < range.end).then(|| range.target.clone())
}
