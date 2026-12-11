# A spent allowance is waited for, not retried

A model request a provider refuses because the account cannot pay for it used to
fall into one of two wrong places. `insufficient_quota` was in
`REFUSED_KINDS`, so a streamed refusal ended the turn at once; a `402` was not
retryable by `status_retryable`, so it did the same. A `429` carrying an
account's own wording climbed the doubling ladder for ever, because nothing in
that ladder can make an empty account full.

The rule now: a spent allowance is neither a refusal nor a bad minute. The
roster's quota reader is the only thing that knows when the account can pay, so
the request is parked on the reader's own clock instead of the ladder's.

## Three answers, one of which stops the turn

- `Some(quota)` with a reset instant for a spent window: wait for it, send again.
- `Some(quota)` with no instant: read it again every hour until it shows
  allowance. A cadence, never a budget -- the turn's cancel is the only end.
- `None`, which is a roster entry publishing no reader at all: fail the turn with
  that reason. A request sent again and again for an allowance nobody can measure
  is the one outcome this must not have, and it is what the user asked for
  explicitly.

The wait is a `LlmEvent::Waiting`, not `Retrying`: the attempt ladder keeps its
rung, because an empty account is not the request's fault and `max_retries` is a
statement about attempts.

## The choices the user made

- **Which reset instant**: only a window that reads as spent counts, and when
  several are spent the latest of their instants is the one to wait for -- every
  one of them has to come back. A window with room left states when that room is
  replaced, never when the refusal ends. Rejected: the earliest instant of any
  window (restores sooner, but can wait on the wrong clock and refuse again) and
  the latest of every window (waits out windows that were never the blocker).
- **`429` with an account's wording counts as spent**. Rejected: only `402` and
  `insufficient_quota`, which would leave Minimax and DeepSeek-style refusals on
  a ladder that cannot end them.
- **"Has allowance" is any of**: a wallet with money, a credit count above zero,
  or any window with a share left. Rejected: requiring every window above zero,
  which would park a request that a provider would have served.

## One resend a contradiction buys

A reading taken right after the refusal can show allowance -- a stale reader, a
different account, a wallet the refusal was not about. Acting on it is worth
exactly one resend; after that every resend waits for a poll. Without that bit,
such a reader turns the wait into a request per second; with it, the worst case
is one wasted request per hour.

## Where the discovery happens

`Failed.quota` is stated where the provider's own kind, status or body still
exists -- the HTTP refusal site, and the three streamed `error` handlers -- and
never inferred from prose further up the loop. `exhausted_words` is the fallback
for bodies with no kind at all, and deliberately leaves out a bare `quota
exceeded`, which several providers use for a per-minute rate limit.

## Evidence

`scripts/quota_wait_selftest.sh` (four scenarios, one home, one server, five fake
endpoints, PASS · 41s): a stated instant is waited for (11.0s against a 6s stamp
plus the 5s slack) and the resend is answered; a reading stating no reset parks
and is cut by `interrupt_session` in 0.7s; a provider with no reader fails the
turn with its words and status `error`; and a `429` naming `insufficient_balance`
parks instead of climbing, with no `delay_ms` line anywhere in the run.

`scripts/fake_llm.py` grew `FAKE_LLM_STATUS_TIMES`, `FAKE_LLM_MESSAGE` and
`FAKE_LLM_ERROR_TYPE` for this: a refusal that ends, in the provider's own
words, is what a spent allowance looks like once its window refills.
