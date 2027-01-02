# selftest reds on main: cleared, with the cause and the exit code

Branch `fix/selftest-reds`, worktree `.worktrees/fix-selftest-reds` (from main `b8e08ecb`).
Goal: clear the pre-existing reds on main, one small commit each, then squash into main.
Every red was stale against what the code does now; none needed a product change.

## Done (on the branch, in order)

- `b3cce172` `memory::tests::a_stated_capacity_refusal_counts`: the assertion was stale.
  `capacity_refusal` changed in `f30a35b8` ("a bare 503 is not one -- a proxy page or a
  model swap") and `memory_tests.rs` was not updated. The test now asserts the words
  rule: a `503` carrying "CUDA out of memory" counts, bare `503`/`507` do not, and a
  context-length wording counts. `cargo test -p gongga-server --lib memory::` -> 4 passed,
  exit 0.
- `b8a55302` `sticky_default_selftest.sh`, `params_selftest.sh`, `goal_selftest.sh`:
  each passed the UDP bind port to `--server`, which `gongga_cli.py` maps to
  `GONGGA_HTTP` (protocol 38 moved the Python client to the HTTP door). They now wait
  for `$home/server.http` and pass that endpoint; the Rust `gongga-client` peer keeps the
  UDP address. Two more stale fixtures in `goal_selftest.sh`: `set_session` no longer
  takes the flat `--model` ("session command has no argument --model"), so the calls
  send `config.model_config.model`; and the roster models need `price` (resolve_model
  refuses one that states none). All three PASS (exit 0): sticky_default `PASS · build
  d9e6f6e4`, params `verdict 10s d9e6f6e4 failures: 0`, goal `PASS · goal · 91s ·
  d9e6f6e4`.
- `1bd6da2e` `catalog_refresh_selftest.sh`: three stale pieces. The fixture built its
  base from the commit before `reviewer`, which predates `ptc` and the current ship.toml
  shape (`missing field 'ptc'`); the base is now this tip's tree with `skills/reviewer`
  deleted, and the tip is the same tree with it back. The Python client is a plain HTTP
  request/response client now (no `pump`/`_event`), so the "connected client" is a real
  `gongga-client` child asked with `complete` intents: `reviewer_config` is offered in
  `set_session`'s config completion once the content lands. The two Python snippets also
  took `GONGGA_SERVER` and the ambient `GONGGA_KEY`; they now take `GONGGA_HTTP` from
  `$home/server.http` with the run's own key. `PASS · catalog-refresh · d9e6f6e4`, exit 0.
- `666a3ad0` `session_skill_selftest.sh`: the migration fixture asserted the `version`
  stamp equals `21`, but `migrate::VERSION` is 25, so the run of 20..25 steps moved the
  file to 25 and the assertion failed ("the version did not move"). The fixture now
  records the build's own version before downgrading the copy to 20 and asserts that is
  the version afterwards; `sessions.skills` comes back through the 20-to-21 step.
  `PASS · session-skill · 43s · d9e6f6e4`, exit 0.
- `d9e6f6e4` `subscription_selftest.sh`: rewritten to the JSON Cmd API and the real
  stop contract. The old script drove the pre-JSON CLI flags, the removed
  `subagent._relay()`, the live home's `ship` copy, and asserted the deleted drain
  ("the drain waits for an action that was already running"). Today: `subscribe` takes
  `{pattern, cmds, session, id, persistant, when}`; an action's `send_message` names its
  session argument explicitly (the catalog requires it); the `cancel` stop is a fixed
  250ms notice window with detached actions and a durable `pending_tasks` row for a
  message written in the window. Scenarios: (1) a `send_message` action reaches the
  caller (operator row + `subscription` outcome row with `ok:true`, `ran:1`); (2) the
  action's text carries `{event.name}`, `{event.kind}` and a null `{event.session}` for
  an unscoped `trigger_event`; (3) a slow `wait` action is still inside its wait when
  `cancel` lands, an event triggered immediately after `cancel` still matches and its
  `send_message continue=false` is a pending row after exit, and the server stops in
  ~0.9s rather than waiting out the 12s action. `PASS · subscription · 11s · d9e6f6e4`,
  exit 0.

## Gates on the branch (all exit 0)

- `cargo build`
- `cargo fmt --check`
- `comments-check --config comments-check.toml` -> "no comment compliance violations found"
- `test-layout-check --config test-layout.toml` -> "0 violations"
- `bash scripts/git_check.sh` -> PASS
- `bash scripts/submodule_clean_check.sh` -> exit 0
- `bash scripts/skill_contract.sh` -> PASS 14 skill(s)
- `bash scripts/migrate_chain_check.sh` -> exit 0 (no VERSION bump)
- `bash scripts/server_dry_run_selftest.sh` -> PASS · server-dry-run
- `bash scripts/ship.sh --check` -> in agreement, and published
- `cargo test -p gongga-server --lib memory::` -> 4 passed

Notes:
- `python_check.sh` was also run: in a worktree the `gongga-agents` submodule is not
  initialised, and with `GONGGA_AGENTS_PATH` pointed at the main checkout's community
  root `ty` reports 72 diagnostics in `ship/skills/gongga` (the Python surface this
  branch never touched); not part of the reds cleared here.
- `<worktree>/ship` is a clone of `C:/resource/gongga/ship` (its unpushed local main);
  removed before merging.
