# `del_session` refused every session: a table the diff-mode removal left behind

2026-11-30. The user could not delete any session -- `Rusd` first, then every one.

## What it said

The server's own answer, from the live home (`gongga_cli del_session path=Rusd`):

```
deleted 0 session(s) under "Rusd": Rusd, Rusd/mentor/3, Rusd/mentor/2, Rusd/mentor,
Rusd/ui, Rusd/split2, Rusd/split; 7 session(s) were left in place: Rusd: no such table:
main.call_memories_legacy; ... (one per session)
```

`del_session` keeps a per-session refusal and still answers `ok`, so the failure only ever
showed as a sentence -- the command "ran", in 132 ms, and deleted nothing.

## Why

`call_memory_rows` (a table of the removed diff mode, `641e875f` stopped reading it and
also removed its `DROP TABLE`) had `memory_id ... REFERENCES call_memories(memory_id)`.
`memory::migrate` sets an old-shaped `call_memories` aside with
`ALTER TABLE call_memories RENAME TO call_memories_legacy`, and SQLite rewrites a child's
reference along with the rename -- so the child's key came to name
`"call_memories_legacy"`, and the migration then dropped that table. With
`PRAGMA foreign_keys = ON`, deleting a `sessions` row has to resolve the child's parent
table, so *every* `del_session` failed on a schema question, with no row involved: the
live `call_memory_rows` held 0 rows.

## The fix

`memory::migrate` drops `call_memory_rows` first, before the rename: the rewrite cannot
happen, and a home already in the broken state is repaired by opening it. Not restoring
the table was right; not dropping it was the bug.

## Observed

`cargo build` -- clean, no new warnings. `bash .dev/verify/del-session-legacy-table.sh`
(PASS, 104 s): a schema-only copy of the live home carries the break
(`DELETE FROM sessions` -> `no such table: main.call_memories_legacy`), the fixed server
opens it, and `del_session path=probe` through the wire answers
`{"ok":true,"message":"deleted session probe"}`, leaving `call_memory_rows=gone`.

Still to do by whoever restarts the home: the running server is an older build, so the
repair reaches the live home only when a new build opens it.

## Two more, from the same report

- `del_session` answered `ok` while refusing every row, which is why the operator saw a
delete that deleted nothing. A path that leaves a row behind is a refusal now
(`ok=false`), with the survivors named and only the rows that went listed after the
colon. `docs/notes/server-commands.md`, `## del_session`.
- `docs/notes/server-live-compact.md` still described the removed diff mode (its table,
`file_ranges`, `enforce_diff_limit`, the write-payload path). Rewritten as what the code
does: `call_memories` blocks registered in mask mode, one order space with
`memory_blocks`, one ceiling (`memory_token_limit`), and the two subsections that were
still true kept.

Observed: `.dev/verify/del-session-refusal.sh` PASS -- two rows under `p`, one claiming a
worktree on a machine the home does not configure; the answer is `ok=false`, `deleted 1
session(s) under "p": p/ok; 1 session(s) were left in place: p/bad: no remote named
"nosuchpeer"`, and `p/bad` survives.

Live home unblocked 2026-11-30 without a restart: `DROP TABLE call_memory_rows` on
`~/.gongga/gongga.db`, then `new_session del-probe` + `del_session del-probe` answered
`deleted session del-probe` and left 0 rows. `Rusd` was not deleted -- a path delete
takes `Rusd/mentor*` with it, and the archive the handoff had just written would go too.
