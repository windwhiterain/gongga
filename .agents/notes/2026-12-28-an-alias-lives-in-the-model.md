# An argument alias lives in the model, not in a provider

## What happened

An alias registered for `deepseek-official/deepseek-flash` (`exec`: `args` ->
`command`) did nothing in sessions running `opencode-go/deepseek-v4.1-flash`.
The lookup is an exact match on `llm.model()` (`provider/model_name`), and the
roster sells one model under two names: `[[model]] id = "deepseek-flash"` is sold
by `deepseek-official` as `deepseek-flash` and by `opencode-go` as a
`[[serving]]` with `wire_id = "deepseek-v4.1-flash"`.

## The user's verdict (2026-12-28)

- The space an alias lives in is the model, never the provider: those two
  session models are one model and must share one row of aliases.
- So the model's own id (`[[model]] id`) is the key, and a provider is only
  where that model is sold.

## What the code does now

- `providers/layers.rs`: a `[[serving]]` records the shared model id in
  `model_id` on the expanded row, beside the route's wire name in `id`.
- `providers.rs`: `Model::model_id` and `Entry::model_id` carry it;
  `Catalog::model_id(spelling)` (and `Handle::model_id`) resolves any spelling
  the roster places -- the model id, a bare name, a `provider/model` -- to it;
  a spelling the roster cannot place is taken as a bare model name.
- `aliases.rs` writes (`set_alias`, `set_session_alias`), reads (`ls_alias`) and
  drops (`del_alias`) all go through `model_id`, and so does the call layer
  (`agent.rs`) and the head stamp (`tool_set_in_force`).
- Wording: content protocol 55; VERSION 27 with `ship/migrate/26-to-27.py`
  rekeying `provider/model` rows to the bare name (all a migrator can know
  without the roster; an opencode-go wire-name row stays inert until re-registered).

## Evidence (worktree `.worktrees/model-alias-model`)

- `.dev/alias-space-verify.sh` on an isolated home: a roster selling one
  `[[model]]` over `official` and `relay` (`wire_id = "ERNIE-WIRE"`), a session
  on `relay/ERNIE-WIRE`, alias registered as `official/ernie` -> stored as
  `ernie`; `ls_alias relay/ERNIE-WIRE` lists it; a fake-model turn writing
  `{"bin":"bash","command":[...]}` ran `exec` (output `alias-translated`), and
  the stored call row kept `command`. PASS.
- 26-to-27 on a scratch db: two prefixed rows rekeyed; a second run is a no-op.
