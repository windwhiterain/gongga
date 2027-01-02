# Streaming completion handoff (2026-12-04)

## Objective and constraints

User reported:

- DeepSeek answer did not stream while Step did;
- after switching DeepSeek to Responses, streamed reasoning/answer never left the streaming region and did not enter history;
- delayed or interleaved `done` frames must never cause rendering errors.

Standing constraints:

- do not write Rust tests without permission;
- no panicking code;
- build only with `cargo <cargo subcommand>`;
- `SPEC.md` is the only source of truth and must not be edited without permission;
- never run a server against the user's live home;
- do not kill by image name or broad process matching;
- do not commit concurrent work from other sessions;
- track WIP under `.agents/notes/`.

## Committed fixes on `main`

- `c6fd26fe` — refill tool-result blocks keep the verdict kind instead of remaining `System` and drawing raw output in history.
- `70cd18a8` — Chat Completions closes explicit reasoning before the first answer delta, so reasoning row N is written before answer row N+1 starts streaming.
- `4b25c5f0` — streamed row completion is key-stable and late-frame safe:
  - server keeps the draft reservation through `PartDone`, so terminal frames keep `row:<index>`;
  - client forwards an empty terminal response even after its row is already in the held interval;
  - TUI completed keys are terminal; late deltas, duplicate done frames, stale progress and duplicate structured calls cannot reopen or rewrite history;
  - fallback item keys include turn/step;
  - citations get unique keys.

Current `main` HEAD: `4b25c5f0`.

## Provider catalog changes (uncommitted)

File: `C:/Users/17124/.agents/gongga-agents/providers.toml`

Changes made for this task:

- `deepseek-official`: added `openai-responses` endpoint at `https://api.deepseek.com/v1`; it is now preferred over Chat.
- `stepfun`: added `openai-responses` endpoint at `https://api.stepfun.com/v1` and set route `api = "openai-responses"`.
- `stepfun-plan`: set route `api = "openai-responses"` and updated its note; Responses endpoint already existed.
- Chat endpoints remain as fallbacks.

Direct live probes passed:

- DeepSeek `/v1/responses`: HTTP 200, reasoning `output_item.done` before answer, 196 `response.output_text.delta` chunks.
- Step `/v1/responses`: HTTP 200, 357 `response.output_text.delta` chunks.

Evidence scripts:

- `.dev/verify/deepseek-responses-probe.py`
- `.dev/verify/step-responses-probe.py`

Important: `providers.toml` also contains pre-existing/concurrent changes from other work, including Step/opencode notes and endpoint edits. Do not stage or commit the whole file blindly.

Routes still effectively using Chat Completions after these edits:

- `kimi-coding`
- `xiaomi-mimo`
- `longcat`
- `qwen-token-plan`
- `tencent-tokenhub`
- `dots-studio`
- `baidu-qianfan`
- `qianfan-token-plan`
- `opencode-go`

## Root-cause evidence

Pre-fix isolated Responses probe:

- raw SSE had reasoning deltas followed by answer deltas;
- server DB contained reasoning row 7 and assistant text row 8;
- client received 4232 assistant stream/document frames under `row:8`;
- the final `done:true` document arrived under `item:<id>` with `rows:[[]]`, so it did not seal the `row:8` open block;
- therefore the DB row existed while the TUI remained in streaming.

The old probe's final `done:true` was not proof of successful history sealing: it was the wrong-key empty terminal frame.

Evidence:

- `.dev/verify/harness-stream-responses/frames.jsonl`
- `.dev/verify/harness-stream-responses/home/gongga.db`
- `.dev/verify/harness-stream-responses/server.log`

## Verification status

Passed after the final source changes:

- `cargo check -j 1 -p gongga-server -p gongga-client -p gongga-tui`: exit 0.
- `cargo check -j 1 -p gongga-client -p gongga-tui`: exit 0.
- `cargo fmt --check`: exit 0.
- `git diff --check`: exit 0.

Attempted but blocked by the user's running binaries:

- full `cargo build -j 1 -p gongga-server -p gongga-client -p gongga-tui` reached linking, then failed with `permission denied` replacing `target/debug/gongga-client.exe`; the live TUI/client were running. This was not a compile error.

Per the user's instruction, no runtime test was run after the final `4b25c5f0` fix.

## Current processes and worktrees

- Live TUI: PID `54528`, executable `C:/resource/gongga/target/debug/gongga-tui.exe`.
- Its client: PID `46980`.
- Its server: PID `42512` with child `50532`, home `C:/Users/17124/.gongga`.
- The live TUI has not been restarted, so it does not include `4b25c5f0`.
- No probe or `cargo` processes remain.
- `main` worktree is clean except untracked `.agents/notes/llm-benchmark-batch-2612.md`, which belongs to other work and must not be touched.
- Community catalog worktree has uncommitted `providers.toml` and research-skill changes; only the provider changes above are from this task.

## Unresolved / next actions

1. Runtime verification after `4b25c5f0` is not done. Criterion: with new binaries, a DeepSeek Responses turn streams reasoning and answer, both leave the streaming region, and exactly one history row appears for each; duplicate/late done frames do not duplicate or rewrite history.
2. Provider catalog edits are not committed. Criterion: stage only the DeepSeek/Step hunks in `providers.toml`, commit them to the community repo's local branch, and leave all concurrent research/opencode changes unstaged.
3. Full `cargo build` is not green because the live TUI locks the binary. Criterion: after the user closes the live TUI, run `cargo build` and record exit 0.
4. Do not rerun the old pre-fix probe and treat its `done:true` as success; it used the wrong terminal key.

## References

- @file(AGENTS.md)
- @file(SPEC.md)
- @file(docs/notes/tui-log.md)
- @file(docs/notes/client-lib.md)
- @file(docs/notes/client-render-wire.md)
- @file(crates/tui/src/log.rs)
- @file(crates/tui/src/lib.rs)
- @file(crates/client/src/lib.rs)
- @file(crates/server/src/agent.rs)
- @file(crates/server/src/chat.rs)
- @file(.dev/verify/harness-stream-responses/frames.jsonl)
- @file(.dev/verify/deepseek-responses-probe.py)
- @file(.dev/verify/step-responses-probe.py)
- @skill(whiting-dev)
- @skill(handoff)
