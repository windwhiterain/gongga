# set_alias sees the shared arguments: max_output can be aliased

Date: 2026-12-25
Session: `ptc missing arg`
Branch: `fix/ptc-alias`
Worktree: `.worktrees/ptc-alias`

## Symptom

`@session(agent-animation/benchmark/)` (session 858) said it could not set an alias.
Message index 850: `set_session_alias(tool="ptc", parameter="max_output",
alias="max_output_tokens")` answered `` `ptc` has no parameter `max_output` ``. It
concluded that a shared harness argument cannot be aliased.

## Cause

`aliases::register` read `row.spec().schema()` — the canonical row schema, which
holds only the arguments the tool's own row declares. `description` and `max_output`
are not row arguments: `tools::general_parameters` adds them (`tools::laws::ALL`) to
the schema a model is offered only. The name a call can state was not a name the
check could see, so the alias was refused before it was registered.

## Fix

`aliases::register` judges against `crate::tools::general_parameters(row.as_ref())`,
the schema a model is offered: the tool's own arguments plus the shared ones. Both
the parameter check and the alias-shadow check now see `description` and `max_output`.

## Verified

- `cargo build` exit 0; `cargo fmt --check` exit 0; `cargo test -p gongga-server --lib aliases::` exit 0 (0 tests in the module).
- `comments-check --config comments-check.toml` exit 0; `test-layout-check --config test-layout.toml` exit 0.
- `bash scripts/submodule_clean_check.sh` exit 0; `bash scripts/git_check.sh` exit 0.
- `bash scripts/server_dry_run_selftest.sh` PASS; `bash scripts/skill_contract.sh` PASS; `bash scripts/python_check.sh` PASS; `bash scripts/migrate_chain_check.sh` exit 0.
- `bash .dev/alias_verify.sh` exit 0, `PASS - alias shared argument - 2026-12-25T15:42:23Z`:
  - `set_session_alias(tool="ptc", parameter="max_output", alias="max_output_tokens")` now answers ok: "fake/flash-fake: `ptc`'s `max_output` is now also read as `max_output_tokens`".
  - `ls_alias` lists the row; a new session's `ptc` schema has `max_output.description == "(alias: max_output_tokens)"`.
  - a real turn calling `exec` with `max_output_tokens: 50` (no `max_output`) is capped at 50.
