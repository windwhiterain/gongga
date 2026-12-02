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

- Main head: `eb4a3477`.
- `feature/lsp-daemon`: `eb4a3477`, clean.
- `ship/main`: held at `d24d8ee` to prevent partial publication.
- LSP wrapper content remains on `feature/lsp-daemon` at `f99a93a`.
- Live home is protocol 19 and has no `lsp` skill; the user's restart did not install it.
- Community package is uncommitted because the public pre-commit hook is blocked by
  missing `scripts/check_prices.py` and 27 public roster price errors.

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
