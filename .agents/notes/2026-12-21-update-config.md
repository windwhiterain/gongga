# update_config: explicit filesystem refresh for the config domain

Session `auto-review/config`, branch `feature/update-config`, worktree
`.worktrees/update-config`, based on `ad7b679f`.

## Directive

No watching, stamp-checking or polling filesystem-derived state. The agent calls
`update_xxx` after editing; the harness calls the same door after it writes.

## Readers and derived state

- `config::Current::now`: lazy `Live` size+mtime reload, used by model setup,
  channels, sessions, tool contexts and command defaults.
- `Agent::tools`: `live::Derived`, keyed by `Config::read`.
- `prompts::Prompts::templates`: lazy `Stamp` re-read of `[prompts]`.
- `Agent::clients`: keyed by `(providers generation, Config::read)`; the new
  explicit config read advances the generation, so the next model route rebuilds
  its client. No client-side event represents this server cache.
- The client-visible artifact is `Commands`. Per parent verdict (2026-12-21), the
  catalog's change unit is the whole table, as in Phase 1. `update_config` compares
  the catalogs before and after and publishes exactly once only when different.
  No protocol change and no per-tool event.

## Implementation plan

1. Replace `Current`'s `Live` with an `RwLock<Arc<Config>>`; add a fallible explicit
   reload that preserves the last good value on failure.
2. Replace `Agent::tools` with a rebuilt registry swapped by one refresh method;
   remove the `Derived` reader from this domain.
3. Make prompt templates a snapshot installed at startup and replaced only by the
   explicit refresh door.
4. Add `update_config` and one shared `refresh_config` door in `commands.rs`.
5. Call the door after startup's background ship settle and `update_ship` writes.
6. Update config docs, add the hermetic L3 selftest, run every required gate and
   record `.dev/verify/<sha>-update-config.json`.

## Boundaries

Do not edit `SPEC.md`, `remotes.rs`, or `live.rs`; sibling branches own remotes and
the parent decides whether `Live` remains after merging. Do not merge main.
