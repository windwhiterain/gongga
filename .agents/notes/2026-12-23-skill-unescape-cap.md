# Capped skill answers keep their projection

Date: 2026-12-23
Branch: `fix/skill-unescape-cap`
Worktree: `C:/resource/gongga/.worktrees/projection-ui`

## Symptom

A `web-search.fetch` call with `max_output: 2500` returned a capped answer whose
`output` field was still an escaped JSON string instead of the `<unescape>`
projection. The call itself was at 22:34 on the live server; the model saw the
cap notice escaped inside the command `Result`.

## Cause

`capped()` replaced the long `output` with the short cap notice and discarded
`wire_output` when the answer changed. The unescape path was not retained, so
no projection was recomputed from the new capped answer. The old long answer
was correctly not reused, but the notice itself stayed escaped.

## Fix

`ToolOutcome` now carries the `unescape` JSON Pointer beside `wire_output`.
When `capped()` changes an answer, it recomputes the projection from the capped
answer using that path. It never reuses the discarded text, so the old output
cannot bypass `max_output`. The cap notice itself becomes readable below the
JSON envelope.

`Tools::run` records the tool's own unescape path before capping, and
`run_command` keeps the command's path on the outcome.

## Test

`scripts/async_skill_selftest.sh` now sends a second real turn through
`gongga_cli` with `max_output: 80` and a 500-character skill answer. It asserts
the stored provider content has `"output":"<unescape>"` and the cap notice for
80 characters.

## Verified

- `cargo build`: exit 0 after the capped reprojection change.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/async_skill_selftest.sh`: `PASS · async-skill · 26s · 18a6eddb`;
  the new capped turn stored `"output":"<unescape>"` plus the readable cap notice.
- `bash scripts/tool_selftest.sh`: `PASS · 36s · 18a6eddb` after the test stopped
  falling back to the live home's newer content protocol.
- `bash scripts/max_output_selftest.sh`: `PASS - one cap, every call`.

## Selftest endpoint fixes

`max_output_selftest.sh` and `tool_selftest.sh` also passed the UDP `$port` as
`--server` while `GONGGA_HTTP` held the HTTP endpoint; both now use `$GONGGA_HTTP`.
`tool_selftest.sh` now clones `$root/ship` and refuses to fall back to the live home.

## Pending

- Commit, merge to main, delete this branch.
