# update_xxx Phase 2: four domains in parallel via subagents

User verdict (2026-12-21, session auto-review): 「用subagent并行」 — run the remaining
Phase 2 domains as parallel subagents, one worktree each. Parent orchestrates merges.

## Assignments (all branched from main ad7b679f)

| subagent | worktree / branch | domain cmd | monitoring removed |
| --- | --- | --- | --- |
| `auto-review/providers` | `.worktrees/update-providers` · `feature/update-providers` | `update_providers` | roster/keys stamp-check (`providers.rs`), roster-generation poll in the `lib.rs` 2s tick |
| `auto-review/config` | `.worktrees/update-config` · `feature/update-config` | `update_config` | `Live<Arc<Config>>` (`config.rs:1378`), `Derived` tool registry (`agent.rs:70`, `lib.rs:482`), prompts `Stamp` |
| `auto-review/remotes` | `.worktrees/update-remotes` · `feature/update-remotes` | `update_remotes` | `Live<Vec<RemoteConfig>>` (`remotes.rs:94`) |
| `auto-review/agents` | `.worktrees/update-agents` · `feature/update-agents` | `update_agents` | hourly sync loop (`agents.rs` `REFRESH=1h`); start keeps the one-shot sync |

Config: recorded `subagent_config.config` (stepfun-plan/step-5), no roles recorded, so
`new_configured_subagent(name)` without role; workspace set per child via `set_session`.
Ship submodule initialized in each worktree via `git clone --shared /c/resource/gongga/ship`.
Phase 1 verify records copied into each worktree's `.dev/verify/` (untracked there).

## Boundaries given to the children (conflict avoidance)

- The 2s tick also runs `nudge_inboxes` and `monitor::sweep`: NOT this directive's scope;
  providers child leaves them, flags in report if it thinks they are monitoring.
- Quota reader's hourly re-read (SPEC LLM API clause) is a network quota query, not
  filesystem monitoring: untouched.
- `live.rs` + `config.rs` owned by the config child; remotes child keeps its changes in
  `remotes.rs` and must not edit them. `Live` type stays until both merge; parent decides
  `live.rs` retirement afterwards.
- agents child does NOT wire sync→providers refresh (update_providers does not exist on
  its branch); reports the dependency, parent wires at merge.
- No child edits SPEC.md (parent extends `## Filesystem Refresh` once at merge) and no
  child merges to main (parent merges sequentially).

## Merge plan (parent)

Order: providers → config → remotes → agents (remotes after config for `live.rs`;
agents last so the sync→`update_providers` wiring can be added). After each merge run the
gates; the main checkout's `target/debug/gongga-server.exe` is locked by the live server,
so combined verification builds in a scratch worktree at main HEAD (Phase 1 precedent).
Parent duties at merge: extend SPEC `## Filesystem Refresh` with the four cmds; wire
`update_agents` → providers refresh; decide `live.rs` retirement; copy children's
`.dev/verify/<sha>-update-<domain>.json` into the main checkout; squash per feature.

## Decisions

- 2026-12-21, config child asked whether to add `Event::Config` or per-tool deltas:
  **protocol untouched**. Phase 1 precedent stands — the catalog is one derived artifact
  and its unit of change is the whole `Commands` table. `update_config` republishes
  `Commands` only when the refreshed catalog actually differs; unrelated tables are never
  re-sent (that is what the brief's "not a whole-table re-send" meant). A protocol shape
  change would raise `protocol` and is out of this phase's authorization. Any config-derived
  client state beyond the catalog goes in the report, not into a new event.

## Incidents

- **Disk full (C: 0 avail)** during the four cold builds plus other sessions' builds.
  All four children paused builds/writes on parent notice; WIP committed first
  (providers `6a45f602`, config `c882fb3f` minus config.rs/tools/mod.rs — pre-commit
  forces cargo test on those paths, remotes `18e30425` minus lib.rs/tools/channel.rs,
  agents `d155b88e`). Recovery: a cache cleanup (store 81.7 GiB vs 20 GiB budget) dropped one
  over-budget 3.0 GiB target; one target could not be removed (held by another session's
  build, os error 5 — left alone). Free went 0 → ~25 GiB. Builds resumed in two batches
  (agents+config, then providers+remotes) with an 8 GiB floor check before each build.
  Lesson: four cold worktree builds at once can fill the disk; stagger cold builds.
- providers selftest false negative: readiness probed with TCP `connect_ex` but the
  server listens UDP; fixed to UDP greeting retry (`gongga.connect`).

## Remotes wire event (merge review)

The remotes child added `Event::Remotes` (full `Vec<String>` of names, only when the set
changes) and bumped wire `PROTOCOL_VERSION` 5→6. Verified the gap is real: the greeting
carries `ServerInfo.remotes` once (`protocol/message.rs:390`) and no event could update
the client's completion source; the catalog carries no remote names. The wire version is
checked at handshake (`server/signal.rs:102`), so the bump is the right mechanism. This is
the wire protocol, NOT the ship content protocol (31, unchanged). Accepted pending diff
review at merge; note the branch also deletes `server/space.rs` (44 lines) — check why.

## Status

- 2026-12-21: briefs dispatched to all four; disk-full incident paused and recovered
  (see Incidents); all four finished with gates exit 0 and selftest PASS on their branches.
- Merged sequentially (squash): providers `75f79986`, config `5ba085b3`, remotes
  `9a70ba86`, agents `0cee3ef0`; wiring + live.rs retirement + SPEC cmd list `69e9f2a8`;
  comment budgets `e557128a`.
- Merge-pass refinements: providers generation is content-aware (advances only when
  providers+keys differ; republish only on advance — unifies the four domains' shape);
  `refresh_community` door wires community sync (start + update_agents) to the provider
  refresh; `Space::answer_timeout` removed (orphaned by Space::peer removal); live.rs
  deleted (no readers left); SPEC ## Filesystem Refresh lists the four cmds.
- Combined verification at `e557128a` in `.dev/verify-phase2` (main binary locked):
  build/fmt/comments/layout/skill_contract/ship --check --local/handoff_selftest all
  exit 0; all four selftests PASS (providers gained scenario D: unchanged refresh is
  silent). Record: `.dev/verify/e557128a-update-cmds-phase2.json`.
- monitor::sweep / nudge_inboxes verdict: not filesystem-content monitoring (DB/network/
  system stat), kept.
- Feature branches and children's worktrees deleted by parent; subagent sessions kept
  for trajectory reference. Live server still runs the old build — user must evolve.