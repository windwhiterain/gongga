# The live home now runs the uncapped-read build

2026-12-26, session `cap`. Main was `e0017f41` (read is not capped and is offered
no `max_output`), content main `a324e9b` (protocol 52).

## What was done

- Main checkout's content checkout `C:/resource/gongga/ship` was fast-forwarded
  from `62d2f37` to `a324e9b` (protocol 52) so the home's `[ship] url` serves it.
- Worktree `.worktrees/live-read-exempt` (detached at `e0017f41`) was the
  checkout `evolve` built and staged from; it is kept because the successor runs
  from its `.dev/evolve-20261226-144356/`.
- `evolve stage` `20261226-144356` (`parts: ["server"]`): build `e0017f417d45`.
- `evolve swap 20261226-144356`: old server pid 71600 stopped; successor pid
  78816 (supervisor 55516) runs
  `C:/resource/gongga/.worktrees/live-read-exempt/.dev/evolve-20261226-144356/gongga-server.exe`.
- This handover exercised the `e7bc15ac` log fix: the successor appends to
  `<home>/server.log` (not a `-launch.log`): the file continues with
  `resuming turns left pending by the last run resumed=6` (sessions incl. `cap`).
- Home's ship checkout `local` rebased onto content `a324e9b` (protocol 52) with
  its two personal commits; `ship/skills/file/schema.json` `read.description` is
  the uncapped sentence.

## Note for the next person

Existing sessions stamped before this handover keep their stored tool head (the
old `read` schema with `max_output`); a new session gets the new head without
`max_output` on `read`.
