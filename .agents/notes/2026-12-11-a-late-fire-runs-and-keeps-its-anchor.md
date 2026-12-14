# A fire that lands late still runs, and keeps its anchor (2026-12-11)

## What was observed

`research/daily` (session `research/dispatch`, `days = 1`, `window_ms` NULL) is due at
03:00 and ran at 08:41 on 12-10 and at 09:50 on 12-11. The server log carries the same
warning both times:

```
2026-12-10T00:41:31Z WARN gongga_server::schedule: firing a schedule late: the machine was
asleep or the server was down at that instant, and this fire's interval was still open.
The next fire keeps the row's instant, not this moment.
schedule=research/daily late_ms=20491399

2026-12-11T01:50:23Z WARN gongga_server::schedule: ... schedule=research/daily late_ms=24623147
```

After the 12-10 fire the row read `fire_at = 2026-12-11 03:00:00` with
`updated_at = 2026-12-10 08:41:32`: the anchor did not move to the time the fire ran.

## Why a late fire is not dropped

- **The row states no window.** `window_ms` is NULL, and `is_closed()` answers false for
  `None` by its own invariant: an unstated window is the absence of a bound, so the fire
  is owed however late the machine wakes. `drop_fire` -- the branch that skips a round and
  moves the row forward a period -- is reachable only for a row that states a window.
- **The next instant is counted from the row, not from the waking.** A fire computes
  `next_open(row, row.fire_at + period, now)`, and `next_open` only walks forward past
  periods whose own interval has already closed. With no window, none closes, so the next
  fire is `fire_at + 1 day` -- still 03:00.

## Why this job deliberately states no window

This machine cannot be woken by a timer. A `WakeToRun` scheduled task fires nothing out of
Modern Standby (two trials; `powercfg /devicequery wake_programmable` lists no timer
device; Microsoft's own answer says Modern Standby does not support the wake timer). The
02:58 task is therefore only useful *after* the machine is awake: it holds
`ES_SYSTEM_REQUIRED` until the round's sessions are idle, so the machine does not fall back
to sleep mid-round.

A window would then do the opposite of what this job wants. Six to twelve hours late is the
normal first wake of the day, so any window tight enough to mean anything (`2h`) would drop
the round on nearly every day -- and `drop_fire` moves the row a whole period forward, so a
dropped round is a day of papers never read, silently. The round is worth more late than
not at all; the anchor is worth more fixed than drifting.

So the rule this deployment relies on: **late, but fired; the anchor stays at 03:00**, which
is what makes the next fire a new day's papers rather than a shift of the clock.

## Where this lives

`crates/server/src/schedule.rs` (`is_closed`, `drop_fire`, `next_open`), the "window"
section of `docs/notes/server-schedule.md`, and the absent `window` argument in the
`set_schedule` call that stated `research/daily`.

## A fire that lands inside the period is a no-op (2026-12-14)

The 03:00 fire arrived at 09:38:50 local (`late_ms=23930444`, 6h38m) and `daily()`
answered `not due` for all four topics -- 7,772 to 7,933 seconds left of the 86,400-second
period. Nothing was polled, no paper entered the queue, and the round did nothing. The
watermarks say why: the last real poll was 2026-12-13 11:48-11:51, so the fire landed
21.8 hours later.

The skill's tolerance is `EARLY = 600` seconds -- ten minutes, from when a fire could arrive
a few minutes before its period. A wake that is routinely six to seven hours late needs a
tolerance of the same order, or the two facts cancel: a fire less than a period after the
last poll is a no-op, and the next fire lands a period and a half after it and does the
work. On this machine the cadence therefore degrades to roughly every second fire, which is
what 12-14 shows.

The fix is one line -- make the tolerance the lateness a wake can carry (or let a fire poll
regardless of `due`) -- and it is not applied here: which of those the pipeline should have
is the owner's call, not a nightly round's.
