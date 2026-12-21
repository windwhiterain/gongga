# Auto-review: a skill-declared subscription reviews each done turn

Session `auto-review`, branch `feature/auto-review`, worktree `.worktrees/auto-review`.
Verified at sha `12ea73b2` (`.dev/verify/12ea73b2-auto-review.json`).

## What was built

A generic mechanism plus the `reviewer` skill that uses it.

- **Skills declare subscriptions.** A package publishes a `subscriptions` member in
  `schema.json` (generator: `ship/skills/harness-python/schemas.py` +
  `gongga_skill.subscriptions_schema`). Each template names `event`, `function`,
  `args`, optional `when`, and `enabled_by` (a dotted path of a boolean config field
  the same skill declares under `session_config`).
- **The server arms them generically** (`crates/server/src/declared_subscriptions.rs`):
  on `new_session`/`set_session` and at boot it reconciles — arms a persistent
  subscription `declared/<skill>/<name>` anchored `^<event>:<session>$` when
  `enabled_by` is true, disarms when falsy. It spells no skill's field or behavior.
- **`when`** is a new optional event-field equality filter on a subscription action
  (`subscriptions.rs`), alongside the regex pattern. The turn-end `Record` now carries
  `mode` (`agent.rs`), so a watch can require `outcome=done, mode=all`.
- **`reviewer` skill** (`ship/skills/reviewer`): declares `reviewer_config {config,
  auto}` (`gongga_types.ReviewerConfig`) and the watch `review_on_turn_end`. `review`
  reuses the `subagent` skill to create/reuse `<caller>/@reviewer`, injects
  `@skill(reviewer)` on first creation, sends the answer. The reviewer checks
  invariant conformance, SPEC spirit, and algorithm complexity; it only reports.

## Decisions

- `reviewer_config` is **skill-declared**, not builtin: the server reacts to the
  generic `subscriptions` declaration, so it never spells the field. This is the
  shape the user steered toward ("use subscribe, not hook").
- Auto fires only on **done** turns in **all** mode (approved assumption).
- **Verdict returns as context, not a turn** (`continue=false`, stored `kind=inject`).
  This breaks the review→verdict→turn→review chain by construction. The caller reads
  the verdict on its next genuine turn; the reviewer session shows it directly.
  OPEN: if the caller should *act* on verdicts automatically, this needs a different
  loop guard — flagged for the user.
- The reviewer child inherits the caller's config **minus `reviewer_config`**, so a
  review is never itself reviewed.

## Follow-ups

- **Dream migration** is NOT a relabel of the current mechanism. The declared watch
  fires immediately; dream's keepalive is a deferred fire inside a model-derived cache
  band `[lower, upper)`, retired by a newer turn/checkpoint (epoch + generation stamped
  at arm, re-checked at wake), gate-claimed, with mute and live-dream ownership. None of
  that is implemented here, and the reviewer needs none of it. Migrating dream would
  first require adding deferred + superseding fires to the watch engine (or keeping
  dream's bespoke timer and sharing only the skill-run door). Separate, larger design.
- Merge `feature/auto-review` to main and publish the ship content (`scripts/ship.sh`)
  — pending user approval, since publishing reaches the live home's content.