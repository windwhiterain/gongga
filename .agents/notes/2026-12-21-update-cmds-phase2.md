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

## Status

- 2026-12-21: briefs dispatched to all four; awaiting turn_end receipts.