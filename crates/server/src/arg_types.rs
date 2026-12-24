//! SPEC's argument types, read from the table `build.rs` writes out of `SPEC.md`.
//!
//! See `docs/notes/server-commands.md`.
//!
//! # Invariant
//!
//! One declaration: `SPEC.md` types the argument, `crates/server/build.rs` turns the
//! signatures into this table, and the catalog looks the type up here. A hand copy is
//! what let `cmds` fall to the string every unnamed argument got.

include!(concat!(env!("OUT_DIR"), "/arg_types.rs"));

/// The type SPEC gives `name`, or `None` when no declaration covers it.
///
/// # Invariant
///
/// A lookup, not a walk: the table is sorted by name, so one argument's type costs
/// `O(log n)`. The build script refuses a catalog argument the table does not cover,
/// so `None` reaches no argument the catalog declares.
pub(crate) fn of(name: &str) -> Option<&'static str> {
    ARG_TYPES
        .binary_search_by(|(key, _)| key.cmp(&name))
        .ok()
        .map(|at| ARG_TYPES[at].1)
}
