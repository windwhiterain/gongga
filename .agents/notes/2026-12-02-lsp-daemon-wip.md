# Standalone LSP daemon WIP

2026-12-02. Continuation state for the approved daemon migration.

## Objective

Replace the rejected Rust-kernel LSP implementation with a standalone system daemon.
The shipped `lsp` skill exposes only nonblocking `create` and `close`; other harnesses
and an IDE stdio proxy use the same daemon and language server process.

## Implemented and merged

- Rust LSP module, commands, tables and dependencies removed; protocol returned to 19.
- `ship/skills/lsp` is a create/close wrapper; no LSP tool row or declared command.
- Skill runner adds the community root to `PYTHONPATH` only for skill subprocesses
  (`eb4a3477`), not for session shells.
- Real `rust-analyzer` direct checks passed: shared daemon/server pid, document sync,
  workspace symbol, definition, references, rename, IDE proxy, and exact-pid close.
- Community package is implemented in
  `C:/Users/17124/.agents/gongga-agents/.worktrees/lsp-daemon` with
  `language-servers.toml`, `gongga_lsp/`, `pyproject.toml`, README and WIP note.

## Current branch and publication state

- Main and `feature/lsp-daemon`: `52c97bae`, clean.
- The recorded harness run used build `8c1ee981`; current HEAD adds the provider price
  commit `b7c6b7f7` and this note, so the final build still needs its gates.
- `ship/main`: held at `d24d8ee` to prevent partial publication.
- LSP wrapper content remains on `feature/lsp-daemon` at `f99a93a`.
- Live home is protocol 19 and has no `lsp` skill; the user's restart did not install it.
- Community package is uncommitted. Its worktree is based on `origin/main`
  `04d6edf`, which lacks `scripts/check_prices.py`; the shared hook therefore cannot
  run there. The existing community `local` main `c416eee` has the checker and its
  roster passes all 81 servings, while the feature roster fails 27 of 65. Publication
  is waiting for the superior's choice between rebasing onto local main, porting the
  price fixes, or holding.

## Harness integration test status

Completed with one default registry for both the skill and every `gongga-lsp` CLI call.
The isolated server loaded feature content and listed `lsp`; its catalog offered only
`create` and `close`. `skill_create` returned in 0.281s with `state: starting`.
Through the real harness `exec` route, `wait-ready` returned the shared daemon and
rust-analyzer pids, `workspace/symbol` returned the fixture symbol, and `rename` changed
both occurrences. Skill `close` returned in 0.203s and `wait-closed` returned `stopped`.
Both exact process identities were gone and the registry record was removed. The
isolated server was cancelled and the scratch home was deleted.

Measurements are in `.dev/verify/8c1ee981-lsp-harness.json`.

## Next actions

1. Resolve the community pre-commit blocker with the superior; do not bypass the hook.
2. Commit and publish the community package, then fast-forward `ship/main` to the LSP
   wrapper and publish content.
3. Restart the live server on the new build and verify `ls_skill lsp` plus completion.

## References

- @file(.agents/notes/2026-12-02-lsp-daemon-plan.md)
- @file(.dev/verify/ea214f92-lsp-daemon.json)
- @file(C:/Users/17124/.agents/gongga-agents/.worktrees/lsp-daemon/.agents/notes/2026-12-02-lsp-daemon.md)
- @file(ship/skills/lsp/SKILL.md)

No test or selftest script was written. No scratch daemon, proxy, server or registry
entry remains.
