//! Shared link scanning, machine resolution, and R3 snapshot fetching.
//!
//! See `docs/notes/tui-links.md`.

mod fetch;
mod resolve;
mod scan;

use std::path::Path;

pub use crate::render_wire::LinkTarget;
pub use fetch::{FetchProgress, SnapshotFetcher};
pub use resolve::{ResolvedLink, resolve, server_is_local};
pub use scan::{
    ContentLink, LinkPiece, content_links, span_pieces, span_pieces_cached, text_pieces,
    text_pieces_cached,
};

/// Where one window's relative paths stand: its session's `cwd` and machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkPlace {
    pub cwd: String,
    pub remote: Option<String>,
}

/// The machine place and local directory used when recognizing link targets.
#[derive(Debug, Clone, Copy)]
pub struct LinkCheck<'a> {
    pub place: Option<&'a LinkPlace>,
    pub server_local: bool,
    pub local_cwd: &'a Path,
}

impl<'a> LinkCheck<'a> {
    /// Builds the context for one window's link recognition.
    pub fn new(place: Option<&'a LinkPlace>, server_local: bool, local_cwd: &'a Path) -> Self {
        Self {
            place,
            server_local,
            local_cwd,
        }
    }

    /// Whether a target should be recognized as a link in this window.
    ///
    /// # Invariant
    ///
    /// URLs need no filesystem probe. A resolved local path must exist; a remote
    /// `FetchPath` stays lexical because verdict A does not probe peer filesystems.
    /// An unresolvable target is not recognized.
    pub fn allows(&self, target: &LinkTarget) -> bool {
        self.allows_cached(target, &mut LinkCache::default())
    }

    /// [`Self::allows`] with the existence verdicts one recognition pass shares.
    ///
    /// # Invariant
    ///
    /// The cache key is the resolved path, so two spellings of one file probe
    /// once. A pass recognizes one drawn block: "exists now" is judged when a
    /// frame draws the content, never per wrapped row or per width.
    pub fn allows_cached(&self, target: &LinkTarget, cache: &mut LinkCache) -> bool {
        match resolve(target, self.place, self.server_local, self.local_cwd) {
            Ok(ResolvedLink::OpenPath { path, .. }) => {
                if let Some(verdict) = cache.0.get(&path) {
                    return *verdict;
                }
                let verdict = path.exists();
                cache.0.insert(path, verdict);
                verdict
            }
            Ok(ResolvedLink::OpenUrl { .. } | ResolvedLink::FetchPath { .. }) => true,
            Err(_) => false,
        }
    }
}

/// Existence verdicts memoized for one recognition pass, keyed by resolved path.
#[derive(Debug, Default)]
pub struct LinkCache(std::collections::HashMap<std::path::PathBuf, bool>);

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
