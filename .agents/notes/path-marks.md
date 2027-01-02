# Path marks: a pin names a path, not a session

The user's request (2027-01-02, session `session archive and marker`): the marked
sessions are drawn in the same hierarchy as the list, a mark is a **path** -- marking
one path brings every session under it and the path itself into the marked section --
and a path that names no session can be marked too.

## What a path is

A session's name is its path (`work/api`), and a mark is a path in the same namespace.
`protocol::under_path(name, path)` is the one rule (whole `/` segments, so `work/a`
covers `work/a` and `work/a/b` and never `work/ab`); `protocol::marked_by(name, marks)`
walks the name's own prefixes, one lookup per segment, so it and `under_path` cannot
disagree. `commands::under` (the list filter, the namespace guard) now calls
`under_path` instead of repeating the rule.

## Server

- `path_marks(path TEXT PRIMARY KEY)` replaces `sessions.marked`
  (`schema_tables.sql`; `29-to-30.py` creates the table, copies every marked session's
  name into it and drops the column; `migrate::VERSION` is 30).
- `mark_path(path = caller, marked = true)` replaces `mark_session`. The path is
  `checked_path`-validated, need not name a session, and is refused outside the
  caller's namespace by `guard_harness_control`. It publishes `Event::MarkPath`.
- `ServerMessage::Hello` carries `marks: Vec<String>` (the whole set, like the session
  list). `SessionInfo.marked` is gone: a pin is derived from the set, so marking one
  path pins everything below it with one answer. `ls_session` still answers a derived
  `marked` per row.
- The archive sweep skips a session `marked_by` covers, reads the set once per pass
  and again under each session's claim, and archives nothing when the set cannot be
  read.

## Client and front-ends

- `Client.marks: BTreeSet<String>` is the state; `Layout.marks` publishes it, and
  `Listed.marked` is gone.
- `tree::rows(listed, marks, folded, unseen)` returns two trees from one builder:
  `tree` (sessions no mark covers) and `marked` (the marks and everything under
  them), cut at the shortest marked paths -- the mark is the root at depth 0 with its
  whole path as the label, and a mark below a mark is a row of the same tree. A
  marked path no session sits under is a row like any other and sorts after the nodes
  that have a session, by name.
- TUI: every row has a pin column (`*` marked, `·` unmarked); the click sends
  `Operation::MarkPath`. The status columns (`2..4`) and the `|` fold; the pin column
  does not. Folding works in the marked section too.
- Desktop's stale `tree::rows` call sites were updated to the new signature (the
  crate is opt-in and was already out of date).

## Evidence

- `scripts/archive_selftest.sh` (extended): `mark_path` on a session's own path and
  on a prefix no session names, the path row in `path_marks`, the derived `marked` in
  `ls_session`, every session under a marked path spared by the sweep, a mark on an
  empty path, the layout frame carrying `marks`, and unpinning putting the subtree
  back under the clock. PASS · archive (29 checks).
- `29-to-30.py` run twice on a scratch v29 database: 2 marked sessions became 2
  `path_marks` rows, `sessions.marked` dropped, the second run a no-op.
- Gates: `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `submodule_clean_check.sh`, `git_check.sh`, `server_dry_run_selftest.sh`,
  `outline_selftest.sh`, `skill_contract.sh`, `python_check.sh`,
  `handoff_selftest.sh`, `migrate_chain_check.sh`, `ship.sh --check` -- all exit 0.
- Not driven: the TUI's own frame for the two trees. The JSON front-end only sees
  `Layout.marks` and `listed`; `tree::rows` runs inside the TUI/desktop, and writing a
  Rust test needs the user's permission.
