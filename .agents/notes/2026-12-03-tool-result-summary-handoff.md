# Tool-result label and raw-summary handoff (2026-12-03)

## Objective

Finish the user's tool-result UI correction without adding unrelated layout or text:

- structured `ToolCall` completes argument streaming, then create the result placeholder;
- the result label shows only a spinner and elapsed time, with no words and no middle dot;
- the call row carries no running clock;
- only the final tool verdict shows `✓` or `✕`;
- a result summary must never render its raw output body.

The latest unresolved report is screenshot 387: two `edit` results in session `scroll` render raw JSON/text in history, while the following result renders `✓ 195ms` normally.

## Constraints

- Do not write Rust tests without permission.
- No panicking code.
- Build only with `cargo <cargo subcommand>`.
- Do not edit `SPEC.md`.
- Do not run servers against the user's live home.
- Do not kill by image name or broad process matching.
- Do not hand-copy binaries into `target/`.
- Do not commit concurrent work from other sessions.
- Track WIP under `.agents/notes/`.

## Completed commits on `main`

- `94cf5da0` — running result placeholder, spinner and elapsed time on the result row.
- `715e7c27` — removed the hard-coded `转动中` text and reverted unintended streaming layout changes.
- `d3824306` — discard a result without a verdict instead of attaching raw output to history.
- `dfa94ece` — remove global `finish_tail/seal_active`; every stream seals by its own key.
- `a28165f4` — remove the extra middle dot from the running result label.

`a28165f4` is a one-line committed change but was not rebuilt or tested before this handoff.

## Verification that passed before `a28165f4`

For `dfa94ece`:

- `cargo build -j 1 -p gongga-tui -p gongga-mock-client`: exit 0.
- `cargo test -j 1 -p gongga-tui --lib`: 10 passed.
- `python scripts/tui_gate.py`: 10 cases, 0 failures.
- `cargo fmt --check`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `comments-check`: repository baseline red; touched `log.rs` stayed at 17 violations.

Keyed-completion mock evidence:

- assistant empty terminal frame left a tool result streaming;
- the result's own final verdict later produced one `✓ 475ms` history row;
- an assistant document sealed normally when its own empty terminal frame arrived.

Data:

- `.dev/verify/dfa94ece-keyed-stream-finish.json`
- `.dev/verify/d3824306-unverdicted-result.json`
- `.dev/verify/715e7c27-label-only.json`

## Raw-summary facts from screenshot 387

Read-only SQLite inspection of the live home confirmed these are real transcript rows in session `scroll`:

- index 828, `tool_result`, call `chatcmpl-tool-ba5bdd5dfe837369`, `ok=true`, `elapsed_ms=201`, output contains `"bytes": 1703`;
- index 830, `tool_result`, call `chatcmpl-tool-b50ee88ec6aedf1c`, `ok=false`, `elapsed_ms=200`, output starts `gongga_skill: no span starts with ...`;
- index 833, `tool_result`, call `chatcmpl-tool-9407ff1b838cafa6`, `ok=true`, `elapsed_ms=195`, and the screenshot shows `✓ 195ms`.

So the raw rows are not invented by the renderer and are not duplicate database rows. The question is which live/refill rendering path produced a block whose summary falls back to raw body text.

Current source behavior:

- `Entry::summary_text` returns only `self.summary()` for `LineKind::ToolOutput | LineKind::ToolError`.
- For other kinds with no call and an empty tag, it can fall back to `self.row(0)`, which is raw body text.
- `page_entry` builds `PastRow::Block` with the kind and tag supplied by the client.
- `Client::handle_tool_answer` uses `ToolOutput/ToolError` only when `ToolAnswerEvent.head` is present; output chunks without a head use `System`.

Therefore the leading hypothesis is: rows 828 and 830 were rendered through a path that left them as `System`/empty-tag blocks, while row 833 had a proper verdict. This is not yet proven.

Relevant server path:

- `crates/server/src/tools/mod.rs::run_command` sets `ToolOutcome.result_index` from `done.data["result_index"]`.
- `crates/server/src/agent.rs` reads a command's stored result instead of appending another row, then publishes the final `ToolAnswer` with that index.
- `grep result_index crates/server/src/content_commands.rs` found no producer there; inspect the skill/command path next.

## Failed or incomplete attempts

- An isolated `write` tool run hung in `uv` while creating `ship/python/.venv`; it never reached the result-rendering path.
- A native `gongga_cli` non-streaming result folded correctly in mock, so the generic final-verdict path is not sufficient to explain screenshot 387.
- A previous real-window run used the wrong expected tool name and timed out; do not treat that as a product failure.
- The exact `a28165f4` build has not run.

## Current files, processes, branches

- `main` HEAD: `a28165f4`; main worktree is clean.
- The `fix/tool-result-label-dot` worktree and branch were merged and removed.
- Another worktree exists at `.worktrees/tool-text`; it belongs to other work, do not touch.
- Live TUI: PID `53364`, executable `C:/resource/gongga/target/debug/gongga-tui.exe`.
- Last checked live binary version: `dfa94ece3b10`, so the running window does not include `a28165f4`.
- A separate `cargo build -j 1 -p gongga-tui` process tree was seen with PID `57008`, parent `43232`; ownership was not confirmed, so it was not killed.
- No mock/gate processes from this session remain.

## Next actions

1. Build and test `a28165f4`: `cargo build -j 1 -p gongga-tui -p gongga-mock-client`, TUI tests, and `tui_gate.py`.
2. Trace the actual live/refill event path for `scroll` rows 828 and 830. Use read-only database/event inspection; do not write the live home.
3. Inspect `crates/server/src/tools/skill.rs`, command-layer `result_index` producers, `Client::handle_tool_answer`, `Page`, and `PastRow::Block` to determine why those two results lack a verdict-kind/tag at render time.
4. Reproduce with an `edit` tool in an isolated home. The isolated content checkout needs a working Python environment; do not use the user's live home.
5. Apply the smallest fix that prevents any result summary from using raw body text. Prefer fixing the event/refill path that lost the verdict over adding another rendering special case.
6. Re-run the focused mock, TUI tests and gate; record evidence under `.dev/verify/`.

## Resolution (2026-12-03)

The raw-summary cause is the client's refill page accumulator, not the server
payload. `Client::handle_tool_call` opens a `System` result placeholder in the
page; `Page::stream` then replaced its tag and body on the final verdict but left
its kind unchanged. Because `System` is not a folding kind, the TUI drew the
verdict as a label followed by the whole raw result body in history.

A real client-pipe refill of `scroll` reproduced this for all three calls:

- before: `t:chatcmpl-tool-ba5bdd5dfe837369` -> `system`, tag `201ms`;
- before: `t:chatcmpl-tool-b50ee88ec6aedf1c` -> `system`, tag `200ms`;
- before: `t:chatcmpl-tool-9407ff1b838cafa6` -> `system`, tag `195ms`.

The fix makes `Page::stream` update the existing block's kind along with its tag
and body. The same probe after the fix reports `tool_output`, `tool_error` and
`tool_output` respectively. Feeding those real page rows to the TUI produces only
`✓ 201ms`, `✕ 200ms` and `✓ 195ms`; no raw body appears.

Evidence:

- `.dev/verify/page-result-before/frames.jsonl`;
- `.dev/verify/page-result-final/frames.jsonl`;
- `.dev/verify/page-result-after.script`;
- `.dev/mock/20261203-235837-48632/frames.txt`.

Verification after the fix:

- `cargo build -j 1 -p gongga-client`: exit 0;
- `cargo build -j 1 -p gongga-tui -p gongga-mock-client`: exit 0;
- `cargo test -j 1 -p gongga-client --lib`: 5 passed;
- `cargo test -j 1 -p gongga-tui --lib`: 10 passed;
- `python scripts/tui_gate.py`: 10 cases, 0 failures;
- `cargo fmt --check`: exit 0;
- `test-layout-check --config test-layout.toml`: exit 0;
- `bash scripts/skill_contract.sh`: exit 0;
- `comments-check --config comments-check.toml`: baseline red; the touched client
  file remains at its baseline 16 violations, with no new violation;
- `bash scripts/ship.sh --check`: exit 3 because origin did not answer; protocol
  and local content checks passed.

The required unrestricted `cargo build` was attempted and failed at the TUI link
step with `permission denied` while the user's live TUI (PID 53364) and its client
(PID 30444) were running. No process was killed.

## References

- @file(AGENTS.md)
- @file(SPEC.md)
- @file(docs/notes/tui-log.md)
- @file(docs/notes/client-lib.md)
- @file(crates/tui/src/log.rs)
- @file(crates/tui/src/lib.rs)
- @file(crates/client/src/lib.rs)
- @file(crates/server/src/tools/mod.rs)
- @file(crates/server/src/tools/skill.rs)
- @file(crates/server/src/agent.rs)
- @file(scripts/tui_gate.py)
- @file(.dev/verify/dfa94ece-keyed-stream-finish.json)
- @file(.dev/verify/d3824306-unverdicted-result.json)
- @skill(whiting-dev)
