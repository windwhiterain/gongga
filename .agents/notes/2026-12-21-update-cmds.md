# update_xxx: filesystem state refreshed by explicit cmd, not monitoring

User directive (2026-12-21, session auto-review): "不再用任何监控文件的方式更新。所有从文件
系统获取的信息全部都要有对应的 update_xxx cmd。agent 若修改了文件系统，agent call
update_xxx cmd；harness 自己更新了文件系统，harness 调用 update_xxx cmd。" Follow-up verdict:
"改，去掉远程，分期做" — amend the SPEC invariant, remove periodic remote fetch, phase it.

## Phase 1 — DONE (skills/catalog), merged main `ea57cd66`

- `update_skills` cmd: re-read skill declarations → republish catalog. Agent calls after editing a skill.
- `update_ship` cmd: fetch + settle content (spawn_blocking) → refresh_catalog. On-demand; no auto fetch.
- One refresh door `commands::refresh_catalog(d)` (rebuild catalog + publish `Commands`). The harness
  calls it after it writes files (the start fetch settle); the agent reaches it via `update_skills`.
- Removed: the `resolved_commit` 2s-tick poll AND the hourly remote fetch loop (both from the earlier
  catalog-refresh fix `dfa6183c`, now superseded). Start fetch is one-shot; after settle the harness
  calls refresh_catalog.
- SPEC amended (user permission "改"): invariant `ALL Config File Must Be Live Tracked` →
  "filesystem-derived state is refreshed only by an explicit update_xxx cmd"; new `## Filesystem Refresh`.
- Verified: `scripts/catalog_refresh_selftest.sh` PASS (A cached start; B running client gets
  reviewer_config without reconnect; C harness refresh after settle; D update_skills OK+REPUBLISH).
  reviewer_selftest PASS. Record: `.dev/verify/ea57cd66-update-cmds-phase1.json`.

## Remaining phases — still monitoring (NOT done)

| domain | current mechanism | location | future cmd |
| --- | --- | --- | --- |
| config.toml | `Live` stamp-check on `now()` | `live.rs`, `config.rs:1378` | `update_config` |
| tool registry / prompts | `Derived` keyed on config read; `Stamp` | `agent.rs:70`, `prompts.rs` | rides `update_config`/`update_ship` |
| providers roster | stamp-check + generation, 2s-tick poll republish | `providers.rs`, `lib.rs` tick | `update_providers` |
| remotes.toml | `Live` stamp-check | `remotes.rs:94` | `update_remotes` |
| community/agents | hourly sync + link_skills | `agents.rs:191` (`REFRESH=1h`) | `update_agents` |

`live.rs::Live` is lazy stamp-check-on-read (size+mtime), NOT a watcher thread. The 2s tick in
`lib.rs` polls roster generation (and used to poll resolved_commit). Phase 2+ replaces these with
cmds; the harness calls the cmd after it writes, the agent after it edits.

## Decisions / pitfalls

- Explicit model tradeoff: agent MUST call update_xxx after editing (no auto freshness). User accepted.
  Do NOT auto-attach update to write tools unless the user asks — the directive says the agent calls it.
- No periodic remote fetch anymore; content arrives via `update_ship`. Start still installs content
  (validate/update) — that is necessary, not "monitoring".
- The main-checkout `target/debug/gongga-server.exe` is held by the running live server and CANNOT be
  relinked by cargo (Windows lock). Verify in a worktree binary; the user must EVOLVE to run new code.
- reviewer (auto-review feature): verdict returns as context (`continue=false`, kind=inject) to avoid
  review→verdict→turn→review chains. Dream NOT migrated to declared subscriptions (user: 暂时不迁移).
- Worktree per feature under `.worktrees/`; ship is a submodule — init via `git clone --shared
  /c/resource/gongga/ship ship` in the worktree (network submodule update hangs). Publish ship via
  `scripts/ship.sh -m` then fast-forward the serving mirror `C:/resource/gongga/ship` main.

## References

- @file(.dev/verify/ea57cd66-update-cmds-phase1.json) — Phase 1 gates + scenarios.
- @file(.dev/verify/ad1a8d47-auto-review.json) — auto-review feature verification.
- @file(.agents/notes/2026-12-21-auto-review.md) — auto-review design + decisions.
- @file(docs/notes/server-ship.md) — "Refresh while running" section (needs update for the cmd model).
- @file(SPEC.md) — `## Filesystem Refresh` + amended invariant.