# `set_schedule`: a job that runs commands at a wall-clock instant

Superior's request (2026-11-29): a server cmd for a repeating job -- durable, re-armed at
start, with `ls_schedule` / `del_schedule` so it can be seen and stopped, and no budget of
any kind. First pass implemented `schedule(time, days, cmds)` with an int id; the superior's
verdict on it (same day) is what this note now records:

> the id is a path, not an int; the cmd is `set_schedule`, because `set_` states a job
> rather than adding one; the id is a parameter.

Contract: `SPEC.md` `## Server Cmd`, `Schedule := path` + the three functions. Reasoning:
`docs/notes/server-schedule.md`. Source: `crates/server/src/schedule.rs`, the `schedules`
table in `store.rs`, and the three handlers in `commands.rs`.

## The verdict, as implemented

1. **`Schedule := path`, the primary key is `id TEXT`.** No integer identifier survives:
   not in the row, not in `set_schedule`'s answer, not in SPEC.
2. **`set_` states, never adds.** A second `set_schedule` on one id replaces `time`,
   `days` and `cmds` of that row and re-arms its wait -- the rule `set_goal` and
   `set_session` obey.
3. **The id is read like every other path noun**, not by a new rule: `path_of` normalises
   (`/wake/1` = `wake/1` = `wake/1/`, so two spellings are one job) and the empty-id / 
   empty-segment refusal is now `commands::checked_path`, the check `session::checked_name`
   already was, lifted out of `session.rs` so both nouns read one implementation.
4. **`ls_schedule(path)` asks *below*, `del_schedule(path)` asks *at*.** SPEC states which
   is which in each call's own comment; the L3 proves the difference (`del_schedule wake`
   leaves `wake/twice` alone).
5. **The id and the session stay distinct**: `id` is what the job is called (unique in the
   home, so `del_schedule` needs no session to disambiguate), `session` is who owns it --
   where a fire runs, whose `del_session` takes it along.
6. **`generation` on the row.** A wait cannot be cancelled, only told it is stale: every
   `set_schedule` bumps the number, a wait fires only for the one it was armed for, and the
   fire's own writes (`set_schedule_fire_at`, `retire_schedule`) are `WHERE id = ? AND
   generation = ?` so a fire overtaken mid-run cannot overwrite the statement after it.

## Decisions from the first pass that still stand

1. **`time` is a span in milliseconds from the call**, the one shape the argument table
   gives `time` (an integer, as `wait` and `Result.time` are). The row stores the
   absolute instant (`now + time`), which is what makes a restart wait only what is left.
   If the superior meant a civil instant (`2026-11-29 10:45 UTC`), that is a different
   argument type and a different parser.
2. **A job belongs to the caller's session**, because the signature has no session
   argument -- only the id. So `set_schedule` is refused from a client that names no
   session (a plain shell outside a session); it is callable from a session's shell
   (`GONGGA_SESSION`) or a tool call.
3. **The job states its session in each command.** `send_message` refuses a call with no
   `session`, even when the caller is one, so `set_schedule` fills every argument the catalog
   declares with sticky kind `session` and the call leaves out -- once, at registration
   (`commands::named_for`), so the row and `ls_schedule` show what will run and a later
   catalog edit cannot change an armed job. Without this a job could only run commands
   that name no session, which is nearly none. This is the one place the implementation
   adds something the literal wording did not say.
4. **No catching up.** A fire missed while the server was down is one fire, and the next
   one is a period after the instant the row named (`fire_at + days`), so a month of
   downtime does not produce thirty runs. Since 2026-12-08 that fire is also owed only
   while its interval is open -- see "The interval" below.
5. ~~`ls_schedule(path)` filters by owning session; `del_schedule(id)` takes a row id.~~
   Superseded by the verdict: both take the job's own path id, `ls_` below it and `del_`
   at it.
6. **`del_session` drops a session's jobs** in the same transaction as the session, and a
   fire that finds its session gone drops the row and logs why -- a repeating job nobody
   can stop is the leak this feature must not leave.
7. **No pause verb and no UI**: stopping and re-arming is one call and one row, and a
   fire is an event-log row the client already draws.

## Reused rather than reinvented

- The wall-clock timer shape `arm_keepalive` uses: one spawned task, one `sleep`, the row
  re-read at every wake -- no ticker, no polling loop, no in-memory registry to keep in
  step with the rows (`del_schedule` is a row that is gone by the time the wait ends).
- `subscribe`'s command list: `Action::from_stored` (reading) and `Action::run_in`
  (running, in order, stopping at the first refusal) are now one implementation shared by
  both; `Subscriptions::run_cmds` and its private `run_cmd` were folded into `run_in`.
- `goal`'s shape for a command over rows: `ls_goal`-style path filter, `count_of` for
  integers, `now_millis` for the clock, `clock::at` for the civil spelling in the answer.

## Verification

`.dev/schedule_selftest.sh` (real server, temporary home inside the worktree, one roster,
no LLM request: every job runs `send_message --continue false`): 23 checks, PASS. The
run's record is `.dev/verify/<sha>-schedule.json`, which names the commit it ran on. `(a)` one-shot fires once and is gone, and the answer's id is a path; `(b)`
repeating stays armed, next fire a day on, `ls_schedule` lists it, `del_schedule` drops it;
`(c)` stop + restart re-arms and an overdue one-shot fires after the restart; `(d)`
`del_session` takes its jobs; `(e)` three spellings of one id are one row, the row is the
last statement's, `ls_schedule wake` lists it and `del_schedule wake` leaves it alone
(below vs at), and `del_schedule` at the id stops it.

Three findings the script produced, and their fixes:

- the fire's `send_message` was refused `missing required argument(s): session` -- that is
  decision 3 above;
- the CLI prints the whole frame, so the answer's row sits under `v.event` in what it
  prints;
- a re-stated job needed a generation on the row (verdict 6): the first pass fired the old
  wait and the new one for the same id.

## The interval (2026-12-08)

Superior's request: "给 schedule 的时间改成时间区间，若迟到超过区间则不触发". Context: this
machine only offers Modern Standby (S0ix), the Desktop Activity Moderator pauses a desktop
process for the whole of standby, and no in-machine timer can wake it, so a schedule on a
sleeping machine is always late -- the question became how late is still a fire.

Shape and semantics, all carried in SPEC and `docs/notes/server-schedule.md`:

1. **`window: optional[time] = none` is a new argument of the job, not a new type.** The
   interval is `[fire_at, fire_at + window]`; a span plus an instant is the same interval
   written smaller than a `{begin, end}` pair, and SPEC's `time` stays one shape.
2. **Dropped, not fired late.** A wake outside the interval runs nothing. A one-shot's row
   goes; a repeating job moves to the first period whose own interval is open
   (`schedule::next_open`), counted from the row's instant.
3. **No window means no bound, and that is not a default.** The column is NULL for every
   row stated before this version, so an old job keeps the behaviour it was given; nothing
   here invents a number for a caller who did not state one.
4. **One judgement, one walk.** `schedule::is_closed` is the whole rule and `next_open`
   is the only walk over periods, so a fire's own advance and a drop cannot disagree.
5. **Schema.** `schedules.window_ms INTEGER` (NULL = unbounded), version 16 -> 17, and the
   migrator ship in the content repository (`ship/migrate/16-to-17.py`) -- it only adds
   the column, so the content is inert to any build that never asks for it.
