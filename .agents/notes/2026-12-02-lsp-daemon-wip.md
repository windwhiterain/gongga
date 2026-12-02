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

- Main and `feature/lsp-daemon` were aligned at `4f4db20c` before this note.
- The recorded harness run used build `8c1ee981`; current HEAD adds the provider price
  commit `b7c6b7f7` and later notes, so the final build still needs its gates.
- `ship/main`: held at `d24d8ee` to prevent partial publication.
- LSP wrapper content remains on `feature/lsp-daemon` at `f99a93a`.
- Live home is protocol 19 and has no `lsp` skill; the user's restart did not install it.
- Community package is published at `8cdb535`. The 31 public commits that had been
  sitting on `local` were moved to `main`, the LSP package was committed on top, and
  `pub:main` was pushed. `local`, `main` and `origin/main` now all point to `8cdb535`.
  The pre-existing uncommitted `skills/proxy/guard.py` change was preserved.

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

1. Rebase the LSP wrapper onto current `ship/main` and publish the content.
2. Build the current main repo, run every required gate, restart the live server, and
   verify `ls_skill lsp` plus completion.
3. Clean the feature branches and worktrees only after final publication and live
   verification.

## References

- @file(.agents/notes/2026-12-02-lsp-daemon-plan.md)
- @file(.dev/verify/ea214f92-lsp-daemon.json)
- @file(.dev/verify/8c1ee981-lsp-harness.json)
- @file(.dev/verify/8cdb535-community-lsp.json)
- @file(C:/Users/17124/.agents/gongga-agents/.worktrees/lsp-daemon/.agents/notes/2026-12-02-lsp-daemon.md)
- @file(ship/skills/lsp/SKILL.md)

No test or selftest script was written. No scratch daemon, proxy, server or registry
entry remains.
