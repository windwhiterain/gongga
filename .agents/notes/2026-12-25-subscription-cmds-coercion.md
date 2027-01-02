# Subscription command lists survive string coercion

## Problem

The live server build `1fca08174bd3` records reviewer verdict subscriptions with
`cmds` as one command whose `name` is the JSON text of the whole command list. A
controlled live probe reproduced the same shape through `gongga-cli`, so the
failure is server-side, not reviewer-specific.

`coerce_command_arguments` runs before every native handler. `subscribe.cmds`
and `set_schedule.cmds` fall through to `type_of("cmds") == "str"`, so their
arrays are converted to compact JSON strings. `parse_cmds` then treats each
string as a command name. `subscribe.when` has the same object-to-string risk.

## Plan

- Publish `cmds` as `any`, preserving string, object and array forms.
- Publish `when` as `object`, preserving event-condition objects.
- Verify with the existing command, subscription, schedule, reviewer and
  self-control self-tests. Do not add Rust tests.

## Evidence

- Live subscription `recursive_dejson/@reviewer` stored a command named
  `[{"name":"send_message",...}]`.
- A temporary live subscription with the same list shape stored the same
  malformed action and was deleted immediately after the probe.
- `crates/server/src/commands.rs`: `coerce_command_arguments` precedes
  `subscribe`; `type_of` currently falls back to `str`.

## Status

- `type_of("cmds")` is now `string | object | array`; `type_of("when")` is
  `object`, so coercion preserves both shapes.
- `reviewer_selftest.sh` now reads `server.http` and passes the temporary
  home's key explicitly, matching the current Python runtime.
- `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `skill_contract.sh`, `cmd_selftest.sh`, and `reviewer_selftest.sh` pass.
- `reviewer_selftest.sh` scenario D observes one verdict row in the caller and
  no new caller turn.
- `subscription_selftest.sh` was also run, but its pre-existing old CLI flag
  calls and `gongga_types` import fail against protocol 43; it is not counted
  as verification of this change.
