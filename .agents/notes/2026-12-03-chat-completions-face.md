# 2026-12-03 — Chat Completions face

StepCode's first-party `step` provider calls Step 5 through
`https://api.stepfun.com/step_plan/v1/chat/completions`. Gongga previously spoke
only Responses and Anthropic, so the same Step Plan model used
`/step_plan/v1/responses`.

This change adds `openai-completions` as a third `Face`:

- `chat.rs` builds Chat Completions heads, converts stored rows and tools, maps
  usage, and parses streamed reasoning, text, and tool calls.
- `body.rs` routes stored rows through the Chat converter; pictures use inline
  `image_url` data URIs.
- `llm.rs` selects the URL, head, and stream parser from the endpoint label.
- `probe.rs` records Chat chunk timings without changing the provider's raw
  usage object.
- The local community roster now selects `openai-completions` for
  `stepfun-plan`; its Responses endpoint remains available.

Validation is recorded in `.dev/verify/2cdbb542-step5-ttft.json` and the final
build/request results for this change.

## Validation

Build `3b0a42c6`:

- `cargo build`: pass.
- `cargo fmt --check`: pass.
- `cargo test -p gongga-server llm::tests`: 5 passed, 0 failed.
- `comments-check`: exit 1 with 107 existing violations, down from the baseline's
  110; zero violations in the files changed here.
- `test-layout-check`: 0 violations.
- `scripts/skill_contract.sh`: pass, 11 skills.
- `scripts/ship.sh --check`: exit 0, "in agreement, and published".
- `.dev/verify/chat_face_l3.sh`: pass in 6 seconds; body, tools, reasoning,
  text, usage, tool replay, and lifecycle all checked.
- `.dev/verify/chat_face_stepfun_l3.sh`: pass in 9 seconds; the real request used
  `/step_plan/v1/chat/completions`, returned `OK`, and recorded usage
  `input=19917 cached=19712 ttft_ms=4110`.
- Scoped `git diff --check`: pass. The global check still reports pre-existing
  trailing whitespace in `crates/server/src/commands.rs:1260`, outside this change.
