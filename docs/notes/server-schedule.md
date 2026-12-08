# server/schedule.rs

## What a schedule is

SPEC's `set_schedule`: a job that runs a list of commands at a wall-clock instant, and
again every `days`. `crates/server/src/schedule.rs` holds the row, the wait that fires it
and the record a fire writes; the `schedules` table is in `crates/server/src/store.rs`, and
`set_schedule` / `ls_schedule` / `del_schedule` are in `crates/server/src/commands.rs`.

## The id is the job

`Schedule := path`, the same shape `Channel`, `Subscription` and `Skill` are, and the id
is the table's primary key. Two facts follow from that and nothing else does:

- **`set_` states, never adds.** A second `set_schedule` with the same id states that job
  again -- new `time`, new `days`, new `cmds` -- and the row it replaces is the same row.
  This is the rule `set_goal` and `set_session` obey; a call that wants a second job picks
  a second id.
- **The id is a path, and is read like one.** `path_of` brings `/wake/1`, `wake/1` and
  `wake/1/` to one spelling, so a caller that spells an id twice means one job, and
  `checked_path` refuses the spellings no path noun admits: an empty id, or one with an
  empty segment (`a//b`). That check is not a second rule written here -- it is the rule
  sessions were already held to, moved to `commands::checked_path` so both nouns read it.

The session is a different fact and stays distinct: `session` is **who owns the job**, i.e.
where a fire runs and whose delete takes it, while `id` is **what the job is called**.

## `ls_schedule` asks *below*, `del_schedule` asks *at*

The two calls take a path for two different questions, and SPEC states each in its own
comment because the difference is the one a caller gets wrong:

| call | the path means |
| --- | --- |
| `ls_schedule(path)` | every job whose **id** is below it -- `/wake` lists `/wake/1` |
| `del_schedule(path)` | the one job **at** it -- `/wake` drops `wake`, and `/wake/1` stays |

`ls_schedule` lists by id, never by owning session: the id is the job's name, so that is
the tree a caller knows. Each row states its session, which answers "where does this run".
An id is unique in the home, so `del_schedule` needs no session to disambiguate it --
unlike a channel, whose name is its session's alone.

## `time` is a span, the row is an instant

SPEC gives `time` one shape -- a span, the one `wait` and `Result.time` are written in --
and the argument table spells it as an integer. So `set_schedule.time` is **milliseconds
from the call until the first fire**, and the row stores `now + time`: `fire_at` is epoch
milliseconds, not a delay. That distinction is what makes the job durable. A delay
re-armed at every start would restart its wait from zero, so a server restarted more
often than the delay would never fire; an instant re-armed at every start waits whatever
is left, and a fire already overdue fires at once -- while its interval is still open,
which is the next section.

`days = 0` is a one-shot: the row is deleted as it fires, so it is never re-armed and
never listed again. A negative `time` or `days` is refused rather than clamped -- nothing
about "-5 days" means anything a caller could have wanted.

## No catching up

A repeating job's next fire is a period after the instant the row named, never after the
moment a fire happened. A home that was down for a month owes its daily job **one** fire,
not thirty: a burst of backlogged runs is not what "every day" described, and nothing in
the row says which of them a person would have wanted. A fire that did not happen is not
recorded as missed -- the record says what ran, and inventing rows for what did not would
be the server speaking for a run it never made.

## The instant is an interval, and a wake outside it is not a fire

A machine that sleeps at the instant -- every Modern Standby machine does, because the
Desktop Activity Moderator pauses a desktop process for the whole of standby -- wakes with
the row already overdue. Whether that late wake still owes the fire is a question about
the job, not about the machine, so the caller states it: `window` is how far past `fire_at`
the fire is still owed, and the fire's interval is `[fire_at, fire_at + window]`.

- **Inside the interval** the fire runs, late, and the log line says how late; the next
  fire still keeps its own instant, so lateness never moves the anchor.
- **Outside it** the fire is dropped. Nothing runs, the one-shot's row goes, and a
  repeating job moves to the first period whose own interval is still open -- counted from
  the row's instant, so a machine that slept through three days of a daily job wakes to the
  fourth period, not to a burst.
- **No `window` at all** is a fire owed however late it is woken, which is what every row
  written before there was a window carries (`window_ms` NULL). Nothing here invents a
  bound on the caller's behalf: an unstated window is the absence of one, not a default.

The judgement is `schedule::is_closed`, and it is the whole of the rule: the interval is
stated once per statement, and both the drop and the skip-after-a-fire walk by
`schedule::next_open`, so there is no second place that could disagree about when a
period stops being owed.

`days = 0` is a one-shot: a fire deletes the row, so it is never re-armed and never
listed again -- and a one-shot whose interval closed while the machine slept is dropped
the same way, because a job stated for an instant that has gone by is not owed later.

## Whose commands they are

The signature SPEC asks for has no session argument, so a job belongs to **the caller's
session**: that is where its commands run, through the same command layer a tool call
goes through, so a job can do exactly what its session can do and nothing else. Two
consequences:

- A job outlives the turn that registered it, and the call that would have written it
  from a shell with no session is refused -- a job with nobody to run in is a leak.
- A job whose session is gone cannot fire. `del_session` drops a session's jobs in the
  same transaction as the session itself (they are keyed by name, like subscriptions), and
  a fire that finds no session anyway drops the row and says so in the log: a repeating
  job nobody can stop is the failure this feature must not have.

### The job states its session in each command

Running as a session and *naming* one are two different things, and the command layer is
strict about the second: `send_message` refuses a call that states no `session`, whoever
the caller is. So `set_schedule` fills it -- once, at registration (`commands::named_for`),
never at a fire. Every argument the catalog declares with the sticky kind `session`,
which the call leaves out, becomes the caller's session name, and the row keeps the
filled commands. That is SPEC's Sticky rule with the server standing in for the client a
job does not have, done at registration for two reasons:

- `ls_schedule` and the row then show exactly what will run, so nobody has to know the
  rule to read an armed job;
- a catalog edited after registration cannot change what an armed job does -- the same
  reason the row stores the whole command list rather than a name to look up.

A command that states its own session is never touched: a job may still wake some other
session, and `{event.session}` stays usable where a fire's referent is wanted.

## The commands are a sequence, and one shared reader

`cmds` is the same list `subscribe` takes, read by the same code (`Action::from_stored`)
and run by the same code (`Action::run_in`): in order, stopping at the first refusal, with
`ran` saying how far it got. A schedule's fire has no event behind it, so the referent its
string arguments may name has the two fields every event has -- `{event.name}` is
`schedule` and `{event.session}` is the owning session -- and nothing else.

A fire writes one event-log row of kind `schedule` with `schedule` (the id), `session`,
`cmds`, `ran`, `ok` and `output`. `schedule_set` and `schedule_deleted` are the other two
rows, so the log answers "who set this, and who stopped it" without a second table; the
`schedule_set` row carries `restated`, which is true when it replaced a row rather than
writing one.

## Armed once, after the command layer exists

`Schedules::arm_all` runs at a start, after `install_layer` and nowhere earlier: an
overdue job fires at once, and the commands it runs are the layer's, so arming before the
layer would refuse the only fire that job was owed. After that each fire re-arms itself,
so there is no sweep and no ticker: one task per job, one wall-clock wait per task, the
same shape `arm_keepalive` uses.

The database is the registry. There is no in-memory list of armed jobs to keep in step
with the rows: every wake re-reads its own row, so a `del_schedule` is a row that is gone
by the time the wait ends, and the task that was waiting for it ends on the same read.
That is why `del_schedule` needs no handle to cancel.

### A wait belongs to the statement it was armed for

Stating a job again is the one case the re-read alone cannot settle: the old wait is
still sleeping for an id that now means something else, and its wake would fire a job that
another task has just armed. So the row carries `generation`, every `set_schedule` bumps
it, and a wait fires only when the row still says the number it was armed for. The three
writes a fire makes name that number too -- `set_schedule_fire_at` and `retire_schedule`
are `WHERE id = ? AND generation = ?` -- so a fire that was overtaken while it ran changes
nothing instead of overwriting the statement that followed it. It is the same idiom
`keepalive_generation` uses, for the same reason: a wall-clock wait cannot be cancelled,
only told it is stale.

The task a re-statement leaves behind is not a leak: it wakes at its old instant, reads
the newer generation, and returns. Nothing has to find it to end it.

## What is not here

- **No budget.** No maximum run count, no maximum lifetime, no backoff. A job ends when
  `del_schedule` stops it or its session is deleted; "how long may this run" is not a
  question this table answers.
- **No second name.** A channel is named per session and renamed by `rename_channel`, so
  its name is a handle that moves. A schedule's id is its row's key and a path: it is what
  `ls_schedule` lists and `del_schedule` stops by, and there is no verb that moves it --
  `set_schedule` under the new id plus `del_schedule` under the old is the same thing said
  twice.
- **No pause.** `set_goal --paused` exists because a goal is a chain of turns a person
  wants to hold; stopping a job and arming it again is one call and one row, and a second
  state would be a second meaning for `days`.
- **No UI.** A job's fires are event-log rows the client already draws as they arrive;
  a schedule's own pane, its next-fire countdown and its history are not drawn.
- **No time zone.** `at` spells the next fire in the same `UTC` the prompt uses, and
  `fire_at` is the machine value beside it.
