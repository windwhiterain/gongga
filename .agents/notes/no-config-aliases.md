# No session-config aliases

- Remove flat `live_compact_*` and `prefix_cache_plan` arguments from the published
  `new_session` / `set_session` command surface.
- Make `config` required and reject every root argument except `id`, `config`, `mode`
  and `must_create`.
- Route internal session creation and retuning through `config`.
- Update completion documentation and refusal paths to name the nested fields.

Verification: `cargo build`, `cargo fmt --check`, server command tests, client tests,
`comments-check`, `test-layout-check`, `scripts/skill_contract.sh` and
`scripts/ship.sh --check` passed. A live isolated server catalog listed only
`--id --config [--mode]` for `new_session` and added only `--must_create` for
`set_session`.
