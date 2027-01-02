# Command result unescape projection

Date: 2026-12-22
Branch: `feature/recursive-dejson`
Worktree: `.worktrees/recursive-dejson`

## Decision

A command may name one optional JSON Pointer in its tool-facing `Result`. When that
path holds a string, the provider projection keeps the original JSON shape, replaces
the string with `<unescape>`, and appends the original string verbatim on the next
line. A missing or non-string path leaves the ordinary JSON projection unchanged.
There is no recursive field walk and no per-field attribute.

The path is relative to the complete `Result` object. The shipped `read` command uses
`/output/text`. Native tools use the same projection through `Cmd::unescape`; `exec`
uses `/output` relative to its own result object.

## Storage boundary

- `display` keeps the original structured result and never contains provider-only
  projection metadata.
- `wire_item` stores the exact provider text in the existing `content` column when a
  projection exists.
- Old rows are not rewritten.
- If output capping changes the answer, its old projection is discarded rather than
  sent past the cap.

## Status

- [x] Command, skill-schema, and script manifest metadata parsed.
- [x] Command outcome carries the optional path.
- [x] Provider-only projection stored beside the original display value.
- [x] Content protocol raised to 37 and `read` configured.
- [x] `cargo build`: exit 0.
- [x] Targeted existing tests: 10 tool tests and 1 command test passed.
- [x] `bash scripts/tool_selftest.sh -v`: `PASS · 38s · 1b2fd280`.
- [x] Real sqlite row 30: provider `content.output` carries `<unescape>` plus raw
  text; `display.output` keeps the original structured result.
- [x] Real provider request dump: requests 7-11 carry the projection.
- [x] Content published as `34089c5`; protocol 37 on both sides.
- [x] `bash scripts/ship_selftest.sh`: `PASS · 156s · ship-protocol · 1b2fd280`.
- [x] `cargo fmt --check`: exit 0.
- [x] `comments-check --config comments-check.toml`: exit 0.
- [x] `test-layout-check --config test-layout.toml`: exit 0.
- [x] `bash scripts/submodule_clean_check.sh`: exit 0.
- [x] `bash scripts/git_check.sh`: exit 0.
- [x] `bash scripts/skill_contract.sh`: exit 0.
- [x] `bash scripts/ship.sh --check`: exit 0, protocol 37 on both sides.
- [x] Feature committed with hooks enabled.
- [x] Native `exec` declares `/output` and projects after capping.
- [x] `cargo check -p gongga-server`: exit 0.
- [x] Existing tool tests: 10 passed.
- [x] `cargo build`: exit 0.
- [x] `bash scripts/tool_selftest.sh -v`: `PASS · 40s · 1973b5e5`.
- [x] Real sqlite exec rows 14 and 22 keep original display output and carry
  `<unescape>` plus raw provider text; provider requests 3-11 contain it.
- [x] `cargo fmt --check`: exit 0.
- [x] `comments-check --config comments-check.toml`: exit 0.
- [x] `test-layout-check --config test-layout.toml`: exit 0.
- [x] `bash scripts/submodule_clean_check.sh`: exit 0.
- [x] `bash scripts/git_check.sh`: exit 0.
- [x] `bash scripts/skill_contract.sh`: exit 0.
- [x] `bash scripts/ship.sh --check`: exit 0, protocol 37 on both sides.
- [x] Feature committed with hooks enabled.
