//! The links a call's fields carry: the marks the server put on them.
//!
//! See `docs/notes/tui-links.md`.

use crate::protocol::{Field, Head};
use crate::render_wire::LinkTarget;

/// One link's byte interval in the text it was marked in.
///
/// # Invariant
///
/// Intervals are sorted by `start`, pairwise disjoint, and half-open `[start, end)`
/// byte offsets into the text they came from: layout projects them onto rows and
/// columns, and never recognises again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLink {
    pub start: usize,
    pub end: usize,
    pub target: LinkTarget,
}

/// The links a result's marks name, over the text they were marked in.
///
/// # Invariant
///
/// Each mark is one link at its own bytes; the mark's `path` is the target, so a
/// result's links read no text.
pub fn mark_links(marks: &[crate::protocol::PathMark]) -> Vec<ContentLink> {
    links_of(marks)
}

/// The links one field's value draws.
///
/// # Invariant
///
/// A mark's bytes are the field's own value, so the interval is the mark's as it came
/// and the target is the path it names. Nothing is read off the text: a value with no
/// marks has no links, however a path it looks.
pub fn field_links(field: &Field) -> Vec<ContentLink> {
    links_of(&field.marks)
}

/// The links a folded summary row draws, over [`Head::summary`]'s own text.
///
/// # Invariant
///
/// The ranges [`Head::summary_marks`] places are the ones the row shows, so a folded
/// call links exactly the paths its open form links.
pub fn summary_links(head: &Head) -> Vec<ContentLink> {
    links_of(&head.summary_marks())
}

/// One mark as a link: the bytes it covers, and the path it names.
fn links_of(marks: &[crate::protocol::PathMark]) -> Vec<ContentLink> {
    marks
        .iter()
        .map(|mark| ContentLink {
            start: mark.start,
            end: mark.end,
            target: LinkTarget::Path {
                path: mark.path.clone(),
            },
        })
        .collect()
}
