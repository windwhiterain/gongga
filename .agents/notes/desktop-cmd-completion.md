# Desktop command completion

## Goal

Bring native desktop `/cmd` completion to TUI parity while keeping shared logic in `gongga-client`.

## Branch and worktree

- Worktree: `C:/resource/gongga/.worktrees/desktop-cmd-complete`
- Branch: `feature/desktop-cmd-completion`
- Base: `7d93a198` (`main` at worktree creation)

## Design

- `client::complete::CompletionSession` owns popup items/selection, last queried `(line, cursor)` and pending Tab.
- `Completion::from_offered`, `Completion::accept` and `same_offering` centralize answer assembly, path-target close and selection preservation.
- Pipe UIs return `CompletionUpdate { edit, request }`; front-end applies `edit` before sending `request`.
- Desktop `poll` calls `line_changed`, so typing and caret moves auto-query; Tab closed asks then applies first item, Tab open applies selected item then asks next; click uses `accept_pipe`.
- TUI pipe and local modes refactored to the same session; `runtime.rs` uses `Completion::from_offered`.
- `token_bounds` clamps cursor to a UTF-8 char boundary to avoid panics.

## Verification (2026-12-23)

- `cargo build`, `cargo build -p gongga-desktop`, `cargo build -p gongga-mock-client`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0 (moved one pre-existing catalog comment line under `# Invariant` to fit preamble budget, and removed a stale doc line left in TUI).
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh` from main checkout: exit 0 PASS (worktree submodule checkouts are detached by `git submodule update --init`; main checkout has ship/agents on main).
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/migrate_chain_check.sh`: exit 0.
- `bash scripts/server_dry_run_selftest.sh`: exit 0, `PASS · server-dry-run · 7d93a198`.
- `bash scripts/desktop_selftest.sh`: exit 0, 17 checks PASS, including Tab completion and follow-up popup.
- `bash scripts/desktop_live_selftest.sh`: exit 0, 15 checks PASS; cleaned its leftover temp home (read-only `.git` objects) afterwards.
- Ad-hoc real server + real `gongga-client` child + headless desktop: typed `/set` with NO Tab; popup showed `/set_render`, `/set_sticky` (client catalog) and `/set_session`, `/set_goal`, `/set_schedule` (server catalog); desktop exit 0; evidence in `.dev/verify/7d93a1985c01-desktop-auto-completion.json`; test servers (`server.lock` pids) killed and temp homes removed.

## Note for process cleanup

`gongga-server.exe` spawn wrapper can exit after launching the server recorded in `server.lock`; test cleanup must kill and verify the `server.lock` pid (matching `--home`), not rely on the `Popen` handle alone. `git clone --local` hardlinks read-only `.git/objects`, so Windows `shutil.rmtree` needs a chmod retry handler.
