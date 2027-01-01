# A retry keeps what the failed attempt wrote (2026-12-30)

## What was asked

`agent-animation/benchmark2/hierarchy-3plus` turn 4 step 7 (2026-12-30 17:36–17:38 UTC):
six HTTP-200 attempts, each streamed a complete thinking block and then the provider's
SSE `error` ("Internal server error. Please retry your request. (500)"), each retried
with the same body, then `model request failed and will not be retried`; turn Failed.
The operator saw four near-identical reasoning blocks in one step and asked why the
interrupted thought was not resumed. The chosen answer is option A: keep the completed
thinking block of a failed attempt, fill the resume boundary, and continue from it.

## What the code did before (not what the notes said)

`docs/notes/server-llm.md` and `Store::truncate_after` said the caller drops what a
failed attempt wrote before the next attempt. It did not: `Store::truncate_after` ran
only when the whole `llm.stream` ended (`agent.rs` failure branch, and the model-changed
branch). A retry that later succeeded therefore left every failed attempt's completed
rows in the transcript -- turn 4 step 5 has four reasoning rows for its four attempts
(17:35:16, 17:35:21, 17:35:27, 17:35:49), step 6 four for its four.

So before:

- a failed attempt's completed rows stayed (until the stream's final failure truncated
  them all),
- the retry was the pinned window from before the step (`source.upto_index`), so those
  rows were not sent: the model re-derived the same thought from the same prefix each
  attempt,
- no resume boundary was filled inside the retry (`fill_resume_mark` ran only at the
  start of a step),
- at the final failure everything the attempts wrote was truncated, so the operator's
  next message started from the transcript before the step.

## What was done

1. A retry sends the transcript as the store now has it: the request source is re-pinned
   at `last_index` before each attempt (`RequestSource::repin`; the memory view, and the
   head stating it, are rebuilt in mask mode).
2. The boundary is filled before the next attempt when the transcript ends on the
   model's own words: the row half of `fill_resume_mark` moved to
   `Store::fill_resume_mark`, so the agent (step start) and the retry path share it.
3. `LlmEvent::Retrying` carries a `settled` oneshot: the caller closes the attempt's
   open parts, drops its unfinished drafts, fills the boundary, then signals; the llm
   task waits for it (with the delay, under cancel and model change) before re-pinning
   and opening the next body. Without it the next body could be opened before the
   caller wrote the rows.
4. The failure path no longer truncates: what an attempt completed stays in the
   transcript. `ModelChanged` still truncates to the step's window.
5. Docs: `server-llm.md` (retryable, the retry wait), `server-agent.md` (a retry sends
   what the failed attempt wrote, the resume mark, failed_warning), `server-store.md`
   (truncate_after, fill_resume_mark), `server-body.md` (RequestSource).

The three judgement calls were taken: every completed row of a failed attempt is kept
(text and tool rows too), its unfinished fragments are dropped at the retry boundary,
and the rows are kept at the final failure as well.

## Evidence

`python .dev/verify/retry_resume_e2e.py` (PASS, 9.4 s): a temp home, this worktree's
server, a fake Responses endpoint whose first two requests stream a complete reasoning
item and then drop the socket. Rows after the turn: `reasoning`, `thinking_mark`,
`reasoning`, `thinking_mark`, `text`. Request 1 carried no reasoning; request 2 carried
attempt 1's thought plus the resume mark; request 3 carried both thoughts.

## Blocked on

`scripts/submodule_clean_check.sh` fails on the live home's installed ship:
`M config/config.toml` (`max_retries = 0` -> `5`, mtime 2026-12-30 17:32 UTC), so the
pre-commit hook refuses the commit. Not touched from here.
