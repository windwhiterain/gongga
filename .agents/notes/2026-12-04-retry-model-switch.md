# Retry, model switch: the wait ends there

`feature/retry-model-switch`, worktree `.worktrees/retry-model-switch`,
base `371205bb`.

## What was asked

While a session's request is retrying, a change of its provider/model must be tried
at once, and the exponential delay must start over.

## Where it lives

| where | what |
| --- | --- |
| `session.rs` | `SessionInner::tuning` became `TuningInForce` (tuning + `epoch`), and `model_change` is a `watch::Sender<u64>` carrying the same number. `set_tuning` raises it only when the model string differs. `model_in_force` returns the tuning and a `ModelWatch` stamped under one lock. |
| `llm.rs` | `stream` takes the `ModelWatch`; the attempt loop checks it before every attempt, and the backoff `select!` waits on it beside `cancel`. Either ends the stream with `LlmEvent::ModelChanged`. |
| `agent.rs` | `settings` returns the watch with the client, `Attempt` carries it, `step_inner` passes it to `stream`. On `ModelChanged` it closes the streamed parts, drops their drafts, truncates to `window`, logs the change, and returns `StepResult::ModelChanged`. The turn loop repairs the step row and `continue`s on the *same* step number: the next `settings` builds the client for the model in force and the new `stream` counts its attempts from the first rung. |

The ladder is per `stream` call, so "the exponent resets" needs no state to reset.

## Choices made

- Only the model string triggers it (the user's "provider/model" is one name). A
  roster edit or a key fix still lands at the next step, as the monitor prompt says.
- A change that lands *during* an attempt is not a kill: the attempt finishes or
  fails, and the change is honoured before the next attempt is sent. That keeps a
  half-answer that completed from being thrown away.
- `run_builtin`'s own retry loop is untouched: it is one tool call, not a session
  request.

## Evidence

- `scripts/retry_model_switch_selftest.sh` (new, L3, one home, two fake endpoints):
  `PASS · retry-model-switch · 26s · 371205bb`. Rungs 800/1600/3200 on a model
  answering 500, a `set_session` to a second dead model, then to one that answers.
  The 3200ms rung was cut 511ms in; the request went out 25ms after the change was
  noticed; the first rung after the change is 800 again; the answer lands; no
  "superseded rows stayed" warning.
- `scripts/fake_llm.py` gained `FAKE_LLM_STATUS=<code>` (a 5xx is retryable, and
  `FAKE_LLM_FAIL_MODEL`'s 400 is not).
- Gates: `cargo build` green; `cargo fmt --check` clean; `test-layout-check` 0
  violations; `skill_contract.sh` PASS; `comments-check` 124 tree-wide both here and
  on the main checkout, and 0 in `session.rs` / only pre-existing lines in
  `llm.rs` and `agent.rs`. `handoff_selftest.sh` and `ship.sh --check` not run: no
  schema/handoff and no `ship/` content was touched.

## Left open

- Merged as `cb119fda` (first parent `54eaa67c`). The main checkout held another
  session's uncommitted work in `agent.rs` and `docs/notes/server-agent.md`, so the
  merge was made with that work stashed and popped back: the pop was clean, and the
  merged tree plus that work builds (`cargo build -p gongga-server`, `Finished`).
- `docs/notes/server-agent.md`, `server-llm.md`, `server-session.md` describe the
  behaviour.
- A request whose model is switched to one that *shares* the old client (same
  roster entry, same name) still ends and re-sends: the count is on the string, not
  on the resolution.