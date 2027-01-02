# A page answer is cut to lines, not to the notice

Date: 2026-12-26
Branch: `feature/read-page`
Worktree: `C:/resource/gongga/.worktrees/read-page`

## Symptom

Many sessions say the output cap is annoying. Measured on the live db (24h to
2026-12-26 10:22 UTC): 605 of 11,887 tool calls were capped (5.1%); 38 of the 42
sessions that called a tool hit it at least once; 114 of them were `read`; 134 of the
605 capped answers were followed by another capped answer. The notice tells the model
to read the spilled file, and `read` is held to the same cap, so the second call caps
again (the session reproduced it here: `ls` capped, reading the spill capped again).

Other harnesses page `read` themselves and exempt it from their spill cap (Claude
Code's FileReadTool is `Infinity`; DeepSeek Harness `spill-policy` passes `read`
through). See the survey in the session turn.

## Decision

`read`'s page answer is exempt from the notice; the cap cuts it to whole lines:
`returned` becomes the lines kept, `whole` is false, and `next` is the offset that
continues the page. Nothing is spilled for it. A line is never split: a page whose
first line alone is over the cap has no line boundary to cut at and keeps the notice.
The one cap stays in `tools::call`; no tool caps itself.

## Evidence

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: no violations.
- `test-layout-check --config test-layout.toml`: 0 violations.
- `bash scripts/max_output_selftest.sh`: `PASS - one cap, every call`.
- `bash scripts/tool_selftest.sh`: `PASS · 45s · 7cdae2fd`.
- `bash scripts/server_dry_run_selftest.sh`: `PASS · server-dry-run · 7cdae2fd`.
- `bash scripts/python_check.sh`: `PASS · python-check · 4 project(s)`.
- `bash scripts/skill_contract.sh`, `scripts/submodule_clean_check.sh`,
  `scripts/git_check.sh`, `scripts/migrate_chain_check.sh`: exit 0.
- Real turn through a stand-in model on a disposable home (`.dev/read-page-check.sh`):
  a 500-line, 23,500-byte file read with no `max_output` answered a page
  `returned: 170, whole: false, next: 170, text_chars: 7990`, no notice; the next turn
  with `offset: 170` answered `first: 170, returned: 170, next: 340`, first line
  `LINE 0170`; a 20,000-character single-line file with `max_output: 1000` took the
  notice; a 17-byte file stayed `whole: true`.

## Docs / content

- `docs/notes/server-tools-mod.md` (`ToolContext::cap`) and
  `docs/notes/server-config.md` state the page exemption and `next`.
- `crates/server/src/tools/laws.rs` `max_output` sentence states page cut vs notice.
- No shipped content changed; no protocol bump.

## Pending

- Commit, merge to main, delete this branch and its worktree.
