# Client/UI selective evolution

- Branch: `feature/client-ui-evolve` (merged into `main` as `89268006`).
- Scope: stage independent binaries; selective server/client/UI handover; no bundle dependency.
- Status: complete and verified on the merged tree.

## Decisions

- `evolve stage --parts server,client,ui` (native command); default `server`; `ui` implies `client`.
- Stage server/client/TUI/relay independently under `.dev/evolve-<stamp>/`.
- `request_evolve` reuses `Event::Record`; no wire protocol change.
- Client-only inherits pipes, transfers `client.lock`, preserves `--parent`, and skips server startup.
- UI handoff restores the terminal, starts the staged TUI, and keeps the old TUI as supervisor.
- Unselected server binary is pinned through `GONGGA_SERVER_BIN`.

## Verification on merged main

- `cargo build` — exit 0.
- `cargo check --workspace --all-targets` — exit 0.
- `cargo fmt --check` — exit 0.
- `comments-check --config comments-check.toml` — exit 0.
- `test-layout-check --config test-layout.toml` — exit 0.
- `bash scripts/skill_contract.sh` — exit 0.
- `bash scripts/evolve_selftest.sh` — exit 0, PASS 30s.
- `bash scripts/client_ui_evolve_selftest.sh` — exit 0, PASS 27.782s.
- `bash scripts/ship.sh --check` — exit 0.
- Evidence: `.dev/verify/89268006-client-ui-evolve.json`.

## Process evidence

- Client-only changed the client lock pid while keeping the TUI and server pids.
- UI-only produced a successor TUI, changed the client lock again, and restarted the owned server with the old binary under the new TUI parent.
- The old client/TUI remained alive as supervisors until their successors exited.
