# Dream keepalive: continue the current work

## Decision

The keepalive notice offers spawning a disposable dreamer, handing off to a fresh
context, or continuing the current work. Continuing calls neither skill; the turn
epilogue arms the timer again. `mute_keep_alive` remains the separate option for a
long stretch that needs no further heartbeat notices.

## Changes

- `crates/server/src/commands.rs`: add continuing to the fallback notice and remove
  the instruction to choose before starting work.
- `crates/server/src/prompts.rs`: keep the template comment in sync.
- `ship/skills/dreamer/SKILL.md`: document the three main choices and when to use
  each, retaining mute as its own action.
- `docs/notes/server-dream.md`: record the no-tool continuation path.

## Verification

- `mbx build`: exit 0 (`mbx[cache]: 6 hits, 15 misses, 7 bypassed`).
- `mbx fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0, no violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 14 skills passed.
- `bash scripts/ship.sh --check`: exit 0 before and after publication; protocol 31 on both sides.
- Published content: `792295cd74f8cefe64b09c05c9e277a7810acee0`; its `skills/dreamer/SKILL.md` contains the continuation option.

No Rust tests were added or changed.

## Follow-up: explicit handoff continuation

The dream-triggered handoff option now states `continue = false` in the fallback
notice, the dreamer skill, and the design note. This matches handoff's default of
`continue = true` being explicitly overridden for the dream contract. The root
repository must also advance the `ship` gitlink to the published content commit so
a fresh worktree does not restore the older skill text.

Verification for this follow-up:

- `mbx build`: exit 0 (`mbx[cache]: 5 hits, 0 misses, 6 bypassed`).
- `mbx fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0, no violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 14 skills passed.
- `bash scripts/ship.sh --check`: exit 0 before and after publication; protocol 31 on both sides.
- Published content: `a549d28246e39e2d9a549c1a463d8e12b6ca676f`; its `skills/dreamer/SKILL.md` explicitly states `continue = false`.
- The root `ship` gitlink is staged at that published commit.
