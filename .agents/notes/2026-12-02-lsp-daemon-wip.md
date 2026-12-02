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

An isolated server loaded feature content and listed `lsp`; its catalog offered only
`create` and `close`. `skill_create` returned in 0.171s with `state: starting`, and
`exec bin="gongga_cli"` successfully called it through a channel.

The following `wait-ready` probe stalled because the skill-created daemon used the
default user registry while the probe explicitly set `GONGGA_LSP_REGISTRY_DIR` to a
scratch directory. The daemon itself was `ready`. The stalled channel, scratch server,
daemon and registry key were cleaned up. This was a probe configuration mismatch, not
an observed daemon failure.

## Next actions

1. Re-run the isolated harness flow with one registry: let skill create and every
   `gongga-lsp` CLI call use the default registry, or pass the same override to both.
2. Verify `wait-ready`, `request`, `rename`, skill `close`, and `wait-closed` through the
   real harness, then record the result under `.dev/verify/`.
3. Resolve the community pre-commit blocker with the superior; do not bypass the hook.
4. Commit and publish the community package, then fast-forward `ship/main` to the LSP
   wrapper and publish content.
5. Restart the live server on the new build and verify `ls_skill lsp` plus completion.

## References

- @file(.agents/notes/2026-12-02-lsp-daemon-plan.md)
- @file(.dev/verify/ea214f92-lsp-daemon.json)
- @file(C:/Users/17124/.agents/gongga-agents/.worktrees/lsp-daemon/.agents/notes/2026-12-02-lsp-daemon.md)
- @file(ship/skills/lsp/SKILL.md)

No test or selftest script was written. No scratch daemon, proxy, server or registry
entry remains.
