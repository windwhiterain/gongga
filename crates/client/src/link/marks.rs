//! The links a call's fields carry: the server's marks, and a routed command's.
//!
//! See `docs/notes/tui-links.md`.

use crate::catalog::Catalog;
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

/// Marks a routed command's own arguments, from the catalog's argument types.
///
/// # Invariant
///
/// `gongga_cli` names a command instead of a row of its own, so its argument types are
/// the command's, which the catalog publishes: a `path` argument's value is marked in
/// the `args` field, and no other argument is. The server's own marks are left as they
/// came; a head that is not a routed command is not touched.
pub fn mark_routed_args(head: &mut Head, catalog: &Catalog) {
    if head.name != "gongga_cli" {
        return;
    }
    let command = head
        .fields
        .iter()
        .find(|field| field.label == "name")
        .map(|field| field.value.clone());
    let Some(command) = command else {
        return;
    };
    let Some(spec) = catalog.command(&command) else {
        return;
    };
    let Some(field) = head.fields.iter_mut().find(|field| field.label == "args") else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&field.value) else {
        return;
    };
    let paths = crate::protocol::typed_paths(&value, &|key| {
        spec.args
            .iter()
            .find(|arg| arg.name == key)
            .map(|arg| arg.type_of.clone())
    });
    field.marks = crate::protocol::json_path_marks(&field.value, &paths);
}
