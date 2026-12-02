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

- Main and `feature/lsp-daemon` were aligned at `cb8f6417` before this note.
- The final runtime harness build was `86ccd7d3`; `7c444868` only formats the test file
  added by main and is the bundle used for the live handover.
- `ship/main` is published at `45214c2`, which removes `ship/skills/lsp`; the live
  home's `main` and `origin/main` both point there, with local config commit
  `0916577` on top.
- The live server is pid `30672`; `ls_skill lsp` succeeds from the `general` bucket
  and the catalog offers only `create` and `close`.
- Community package and skill are published at `116763d`. `skills/lsp` is linked from
  `~/.agents/skills/lsp`; `local`, `main` and `origin/main` all point to `116763d`.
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

The final repeat is recorded in `.dev/verify/86ccd7d3-lsp-final.json`, and the
live handover in `.dev/verify/7c444868-lsp-live.json`. The only red gate is
`comments-check`: 42 errors against the 38-error baseline, all outside the LSP files.

## Next actions

No implementation actions remain. After final approval, remove the
`feature/lsp-daemon` branch and the parent-owned `.worktrees/lsp` worktree.

## References

- @file(.agents/notes/2026-12-02-lsp-daemon-plan.md)
- @file(.dev/verify/ea214f92-lsp-daemon.json)
- @file(.dev/verify/8c1ee981-lsp-harness.json)
- @file(.dev/verify/8cdb535-community-lsp.json)
- @file(.dev/verify/86ccd7d3-lsp-final.json)
- @file(.dev/verify/7c444868-lsp-live.json)
- @file(.dev/verify/116763d-lsp-skill-move.json)
- @file(C:/Users/17124/.agents/gongga-agents/.worktrees/lsp-daemon/.agents/notes/2026-12-02-lsp-daemon.md)
- @file(C:/Users/17124/.agents/gongga-agents/skills/lsp/SKILL.md)

No test or selftest script was written. No scratch daemon, proxy, server or registry
entry remains.
