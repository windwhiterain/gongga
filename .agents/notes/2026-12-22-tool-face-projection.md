# Project stored tools into the serving API shape

`fix/tool-face-projection`, worktree `.worktrees/tool-face-projection`.

## Fault

Session `corruption` moved from `minimax-cn-plan/MiniMax-M4` (Anthropic face) to
`deepseek-official/deepseek-flash` (Responses face). Its stored tool head kept the
first face's `{name, input_schema}` entries. `LlmClient::offered_tool` only unwrapped
Chat Completions' `{function: ...}` entries on the Responses path, so it returned
the Anthropic entries unchanged. DeepSeek answered HTTP 200 with text instead of
native function calls.

## Invariant

A stored tool keeps the face that first wrote it. Every request normalizes the
`function` wrapper and reads either `parameters` or `input_schema` before projecting
the serving face. A model switch never sends another face's schema unchanged.

## Evidence

- Before the fix, `corruption` request event `881141` completed with HTTP 200,
  `tool_items=0`, and one text output containing DSML. SQLite had 180 tool calls
  before the switch and none after it.
- A real-process probe started an Anthropic fake provider, stamped a session's tool
  head, switched to a Responses fake provider, and inspected both request bodies:
  `PASS · Anthropic→Responses tools=6 · server_sha256=1016a588a8ea4971937f326f410360eeebf7c695e4928f18c2dcf9c355577e97`.
- The verified DSML tail row (`corruption`, index 503, content SHA-256
  `fe589aad467f3a9978c3b47259c66f9234478e40ec4d8395987ddbfe1957fd56`) was deleted
  in a guarded transaction. `sync_session` re-published the transcript ending at
  index 502.
