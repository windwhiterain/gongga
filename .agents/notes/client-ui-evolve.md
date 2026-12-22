# Client/UI selective evolution

- Branch: `feature/client-ui-evolve`
- Scope: stage independent binaries; selective server/client/UI handover; no bundle dependency.
- Status: implementation and verification complete; ready to commit and merge.

## Decisions

- `evolve.sh stage --parts server,client,ui`; default `server`; `ui` implies `client`.
- Stage server/client/TUI/relay independently under `.dev/evolve-<stamp>/`.
- `request_evolve` reuses `Event::Record`; no wire protocol change.
- Client-only inherits pipes, transfers `client.lock`, preserves `--parent`, and skips server startup.
- UI handoff restores the terminal, starts the staged TUI, and keeps the old TUI as supervisor.
- Unselected server binary is pinned through `GONGGA_SERVER_BIN`.

## Verification

- `mbx build` — exit 0.
- `bash scripts/client_ui_evolve_selftest.sh` — PASS; client-only kept TUI/server pids, UI-only changed window/client and restarted the old server binary under the new TUI.

## Gates

- `mbx build` — exit 0.
- `mbx check --workspace --all-targets` — exit 0.
- `mbx fmt --check` — exit 0.
- `comments-check --config comments-check.toml` — exit 0.
- `test-layout-check --config test-layout.toml` — exit 0.
- `bash scripts/skill_contract.sh` — exit 0.
- `bash scripts/evolve_selftest.sh` — exit 0, PASS 30s.
- `bash scripts/client_ui_evolve_selftest.sh` — exit 0, PASS 23.125s.
- `bash scripts/ship.sh --check` — exit 0 after aligning this temporary worktree's submodule with the main checkout.
- Evidence: `.dev/verify/d671dddc-dirty-client-ui-evolve.json`.

## Remaining

- Commit, merge checkpoint, remove feature branch/worktree per session rules.
