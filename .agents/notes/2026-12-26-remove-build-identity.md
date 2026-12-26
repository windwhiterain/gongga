# Remove the compile-time build identity

Date: 2026-12-26
Branch: `feature/remove-gongga-build`

## Decision

`GONGGA_BUILD` is gone: no protocol build script, no `protocol::BUILD`, no
`build` fields on `ClientInfo` / `ServerInfo`, no evolve manifest or request build,
no relay `--build`, and no prompt `{{build}}`. `--version` reports the package
version through `protocol::version_line()`.

Why: the git-derived build id was a compile input in `protocol`, so every commit
invalidated `protocol` and every crate that links it even when the source did not
change. The wire protocol is versioned by `PROTOCOL_VERSION`; the build id added no
compatibility rule and made workspace crates miss the shared cache across checkouts.

## Wire and content

`PROTOCOL_VERSION` moved 9 -> 10 because `ClientInfo` and `ServerInfo` dropped the
required `build` field. The shipped `request_evolve` command lost its `build`
argument, and the start card and monitor report lost `{{build}}`.

## Verification

- `mbx build`: exit 0.
- `mbx build -p gongga-desktop`: exit 0 (also restored the missing
  `client::protocol` import in `desktop/model.rs` that this build surfaced).
- `mbx test -p gongga-protocol -p gongga-client -p gongga-server -p gongga-relay -p gongga-bridge`: exit 0.
- `mbx test -p gongga-tui --lib --bins`: exit 0.
- `mbx fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/python_check.sh`: exit 0.
- `bash scripts/server_dry_run_selftest.sh`: exit 0.
- `bash scripts/handoff_selftest.sh`: exit 0.
- `bash scripts/prompt_selftest.sh`: exit 0.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/migrate_chain_check.sh`: exit 0.
- `bash scripts/ship.sh --check`: red on the concurrent content protocol 51
  publish, not on this change; this branch and its content commits speak 50.
- `mbx test` (whole workspace): the pre-existing `crates/tui/examples/frame_cost.rs`
  `Log::push` arity error stops it; the package tests above pass.
- `bash scripts/evolve_selftest.sh`: red on the concurrent content protocol 51
  publish (the test home fetches origin/main), not on this change.
- `bash scripts/monitor_selftest.sh`: red because its `--server` names the UDP
  port while the Python `gongga-cli` reads it as the HTTP door; unrelated to this
  change.
