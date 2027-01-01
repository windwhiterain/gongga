# server/quota.rs

## quota.rs

SPEC's `active_quota` block says what the few most recently asked providers still
allow, and says it gets updated at every step's end. The numbers are not this
server's to compute: a provider knows its own balance, and the roster already
knows how to ask it -- `[[provider.quota_query]]` in `providers.toml`, with a
`script` that prints one JSON reading. This module is the part that runs that
script and files what it said under SPEC's own labels.

Nothing here speaks HTTP. The roster's `url` and `jsonpath` fields describe an
endpoint for a human reading the file; the script is the machine-readable half,
and running a script is the wheel this repository already has (`script.rs` spawns
one the same way). A query with no `script` is skipped rather than half-read, and a
provider all of whose queries are like that has no row at all -- see `run`.

## READER_TIMEOUT

A hang guard, not a budget. One provider's endpoint that never answers must not
keep a child process alive for the life of the server, and the row is worth less
than the turn it hangs behind.

The reader is told its own clock as well: `ask` passes `--timeout` with
`reader_budget()`, nine tenths of `READER_TIMEOUT`, and the share the guard keeps
back covers the interpreter's launch (measured ~0.12 s) and the reader printing
its reason. Three quarters left the reader 6 s of HTTP inside `contract.py`'s
1.5 s headroom, so a slow endpoint that answered in 4-8 s had a 2 s second
attempt and failed where the default 10 s used to read it -- 2026-12-29, the
usage endpoint answering in 2-4 s.
Without it the guard killed the child first and every slow endpoint was filed as
"the reader did not answer in time", dropping the cause the reader was about to
print. The budget is derived from `READER_TIMEOUT`, never set beside it, so the
two cannot drift apart: the reader's clock has to run out inside the guard.
`contract.py` keeps a fixed headroom of its own inside whatever `--timeout` it is
handed, and its per-attempt timeout bounds one blocking call rather than the
whole wall clock, so the share kept back also covers the launch and an attempt
that overran.

## Last

A reading is filed by provider, because SPEC's block is several providers at once,
and because a choice between providers is a comparison. `requested` is the other
half of the block: the ordinal of the last request sent to each provider, with
`next_request` handing the ordinals out. One counter for every provider on purpose
-- "asked most recently" is a comparison *between* providers, so two providers'
numbers have to come from the same sequence.

`in_flight` is what keeps a fast turn from starting one child per step: two steps'
ends inside one slow read are one question about the same provider, and the second
one answers with what the first is about to publish. It is keyed by provider
because one read covers every query that provider lists.

`answered` is the other half, and the reason it is keyed by **endpoint**
(`<provider>/<query id>`) rather than by provider: the interval is a statement
about one URL. Minimax lists three readers for one provider, and a provider-level
clock would let the M Plan reader -- the one that answers -- decide how often the
pay-as-you-go wallet may be asked.

## readings

A window that attaches between two steps must be told the rows that are already
known, or the block is blank until the session happens to spend something. The
greeting carries the sessions and the catalog; this is the same idea for the
measurements that are not part of either: `readings` hands back every row this run
has, ordered by `request`, and the greeting sends them one event at a time.

The order is computed, never inherited from the arrival: an endpoint that took ten
seconds to answer belongs where its request put it, which is why `readings` sorts
instead of reusing the order the answers landed in.

## note_request, requested

`note_request` is called where the request is made -- `llm::stream` -- and never
where the answer is filed. SPEC orders the block by the last request, and a step
that has been waiting a minute has still been waiting since it started: stamping at
its end would put a slow provider behind one that was asked later and answered
sooner.

`requested` is the lookup `publish` uses to stamp the row it is about to publish;
0 means no request has gone to that provider in this run.

## publish

Called at a step's end, from inside the turn's stream loop, and the reason it
spawns instead of awaiting: reading an allowance is a network call through a child
process, and a turn that waited on a provider's billing endpoint before its last
token could be reported would be a turn that stalls for something nobody asked
for. The step goes on; the row arrives when the answer does.

`interval` is the cadence in `[server] quota_interval_secs` (default 60s, `0` asks
every step end). A step end is seconds apart from the one before it, and a balance
is not: asking a billing endpoint once per step
is a request per step per provider, which is what a provider rate-limits, and the
rows SPEC asks for do not change in between.

A read the server's stop abandons is no answer, and two checks hold that. `publish`
races the read against the dispatch's `shutdown` token, the token polled first
(`biased`), so a poll after the stop takes the stop branch and drops the read with
its child (`kill_on_drop`). And the token is read again where the answer is filed:
`run` reads it after every await and before it `remember`s an answer, `publish`
reads it once more before filing a row.

The second check is the one the stop actually rests on. The runtime is dropped only
after the stop (`net::serve` returns on the token, `run` returns, `main` drops it),
and dropping it cancels the blocking pipe read behind `Command::output()`; its
`JoinHandle` reports "task was cancelled", which `io::blocking::Blocking` turns into
an `io::Error` that `ask` formats as `cannot run the reader: task was cancelled`.
That error can only be produced inside `drop(runtime)`, so it is always produced
with the stop already cancelled. It is also produced *inside the read future*, by
the await that returns, and the read's note and `remember` are that same poll, so
the race alone was not enough: the failure is filed and remembered with the token
already set, and one `quota` event row plus one `@monitor/providers` wake lands on
the next server. A genuine failure -- the reader's timeout, a refused connection, a
missing key, a non-zero exit -- is produced with the stop unset, so it is still
reported and still kept.

## read, read_in

One is the live roster, the other is a roster a test hands in. The split is what
makes the whole path testable without a network: a temp `providers.toml` naming a
temp script is read exactly as a real provider's is. Both take the caller's stop
token: `publish` hands the dispatch's, `llm::wait_for_allowance` the turn's, and a
read either of them took is `None` -- no row, no note, no `remember`ed answer.

## interpreter

`config::detect_python` runs child processes to find Python, so it is asked once
and its answer kept. A reader that has no interpreter to run is a note in the
row, never a panic.

## run

A provider whose queries name no script is `None`, not an empty reading: most of
the roster's entries publish an allowance this server cannot read (Qwen's says
`available = false`, several name only a console URL), and a row saying "no reader"
at every step of every turn is noise about a fact nobody can act on. A provider
that *does* publish a reader, and whose reader fails, is a row with a note -- that
one is worth saying, because the allowance exists and this machine could not read
it.

The roster's queries are tried in file order and the first answer is the one
shown. That is the same rule the roster uses for everything else -- file order is
preference order -- and it is what lets one provider carry two products: the
Minimax entry lists the M Plan reader first and the pay-as-you-go wallet second,
so a subscription key reads the plan and a pay-as-you-go key falls through to the
wallet without either naming the other.

`run` reads the stop token before each query, right after each reader answers, and
before it returns the failures it collected. All three are the same rule: an answer
a stop took is no answer, so it is never `remember`ed, never turned into a failure
note, and never handed back to `publish` to file.

A query that fails is remembered rather than reported immediately: a provider whose
first reader needs a credential this machine does not have should still get the
second reader read.

When every query fails, the note carries each reader's failure in roster order --
reader id and its own error, joined -- because the reader that timed out and the
one with nothing to read are both reasons the row has no reading, and a later
failure must not hide an earlier one.

## kept, remember

What one endpoint said, stamped with when it said it, so a step end inside the
interval reuses it instead of asking again. Two facts follow from that, and both
are deliberate:

- **A failure is kept like a reading.** An endpoint that just answered 429, or did
  not answer at all, is exactly the one a retry per step must not hit; the note it
  produced stays the row's note until the interval is up.
- **The answer is indexed by endpoint, so a kept answer cannot be mistaken for a
  fresh one elsewhere.** The roster's preference order still decides which answer
  is shown: a kept reading of the first query returns before the second is looked
  at, and a kept failure falls through to the next query the way a fresh one does.

The clock is `Instant` and the comparison saturates: a monotonic clock that stepped
back is not a reason to panic on a turn's path. `kept` with `interval` of zero is
never fresh, which is how `0` keeps meaning "ask every step end" without a branch
of its own.

## ask

The key goes in the environment, which is where the roster's own scripts look for
it (`script_env`). Argv is the one place it must not go: on this machine every
process can read another's command line, and a balance is not worth a leaked key.

`kill_on_drop` and the timeout are the same promise as the rest of the harness: a
child process does not outlive the question that started it. The `--timeout` the
script is given comes from `reader_budget()` (see `READER_TIMEOUT`), so a reader
that runs out of time says why before the guard kills it.

## Reading, Window, parse

The shape a reading arrives in, kept as the script's own numbers and names. Which
window is "month" is the mapping's business, never the reading's -- the same script
serves a console report that labels windows its own way.

`parse` reads the JSON the reader printed. The whole text is tried first and the
last line second, because a reader may say something before its answer, and a
reading pretty-printed over several lines is still one reading.

## window_of

Providers spell the same three periods differently: `monthly`, `weekly`,
`five-hour`, `5h`, `current` (Minimax's current interval *is* the five-hour one),
`rolling`. The mapping is the only place that knowledge lives.

An unknown name is not guessed at: a provider inventing a fourth period leaves that
number out of the row rather than filing it under a window it is not.

## Reading::of

SPEC's four figures, from what the reading says:

- a window with a stated capacity is a share of it, which is SPEC's `n%`;
- a window without one is a count of what is left, which is SPEC's `credit n` --
  the GOAT plan's monthly credits are money-shaped but unscored, and calling them
  a percentage of nothing would be a lie;
- a reading with **no** windows is a wallet, and its one number is `money`;
- `error` from the reading is the row's `note`, because the provider's own words
  about a spent window are the most useful thing in the reading.

A plan that reports windows is never also a wallet: its `remaining` is the
tightest of its own windows, which the shares already say.

## currency_of

The roster's `unit` is what says whether a number is a share or a currency, so it
is also what says which symbol the money is in. `cny-left` is `¥`, `usd-left` is
`$`; anything else is not money at all.

## Every provider, not only the last one

`readings()` is every provider read in this run, ordered by its last request, which
is what SPEC's `active_quota` block draws from. `of(provider)` is one of those rows
looked up by roster id, and it exists because choosing between providers is a
comparison: SPEC's monitor picks a flash model by what each provider still allows
(`server-monitor.md`), and one reading says nothing about the others.

The table is in memory only. A reading is a measurement of a moment, not a fact
about a home, so it is not written anywhere and a restarted server learns them
again at the next step end.

## A request the reader answers

The block above is a report. This is the same reading answering a question:
the provider refused a request outright because the account cannot pay for it,
and the reader is the only thing that knows when it can. `llm::wait_for_allowance`
asks here, waits, and sends the request again -- the request stays one request,
and `Retrying`'s attempt ladder keeps the rung it had, because an empty account
is not the provider's bad minute.

It is asked with `interval` of zero: what is being decided is now, so a reading
kept from the step before is the wrong answer to it. It publishes nothing -- the
row is the step end's to update, and a wait is no step.

Three answers, and the third is why this is not a retry ladder:

- the reader states a reset instant for the window that is spent: wait for it.
- it states none: read it again once an hour until it shows allowance. A
  cadence, never a budget -- the caller's cancel is the only end.
- the roster publishes no reader at all: the turn stops. A request sent again
  and again for an allowance nobody can measure is the one outcome this cannot
  have, and the monitor is told so by the turn's own failure.

## spent_reset

A reset instant belongs to a window, and only a window that reads as spent can
say when the refusal ends. The instant of a window that still has room says when
that room is replaced -- a monthly cap refilling in twenty days is not what a
pent five-hour window is waiting for, and the other way round.

When several windows are spent, every one of them has to come back, so the latest
instant is the one to wait for. A spent window whose provider stated no instant
leaves the others to answer: a reading that names one clock is worth more than a
reader asked again for the clock it declined to name.

Wallets -- `credit`, `money` -- have no window and so no instant. A reader that
reports only a balance is the hourly-poll case rather than the timed one.

## has_balance

Whether there is anything to spend right now: money in the wallet, a credit count
above zero, or any window with a share left. One of them being spendable is
enough, because a provider refuses only on the one it counts the request against.

It is asked in exactly one place -- a reading taken right after a refusal that
shows allowance. That reading contradicts the provider, so it buys the request
one more send and no more: after it, every send waits for a poll, which is what
keeps a stale or wrong-account reader from turning the wait into a request per
second.

## reset_after

A reader's instant arrives in its own ISO 8601 spelling, and this decides how long
a request sleeps, so it is read strictly and refused rather than guessed:

- an offset is required. A wall clock with no zone names no instant, and reading
  it as UTC would be this server inventing one -- the poll then answers instead.
- `Z`, `+08:00` and `+0800` are the three spellings accepted; fractional seconds
  are dropped, because when a window comes back is not a millisecond question.
- an instant in the past is not a zero wait. A reader that keeps printing the
  instant of a reset that already happened would otherwise turn the wait into a
  loop that never sleeps, which is the one failure mode of this path that costs
the provider requests rather than time.

`days_from_civil` is Howard Hinnant's inverse of `clock::civil`, which is the only
date arithmetic this repository has: an instant is a number of seconds, and the
civil calendar is only its spelling.

`RESET_SLACK` is added to every wait. The provider's clock and this one are not
the same clock, so a window that resets exactly when its stamp says is asked a
moment later rather than a moment before.

