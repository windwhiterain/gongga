# SPEC's Goal

A goal is a standing instruction one session keeps answering until somebody stops it.
`SPEC.md` `## Goal` is the contract; this note is what the code decided around it.

Sources: `crates/server/src/goal.rs` (the state), the `goals` table and its accessors in
`crates/server/src/store.rs`, `set_goal` / `ls_goal` / `del_goal` and the epilogue in
`crates/server/src/commands.rs`, and the `goal_notice` template in
`ship/config/config.toml`.

## A row and an epilogue, never a timer

`keep_alive` is a timer because a cached prefix is a wall-clock fact; a goal is not, so
it has no sleeper. Every turn's end (`spawn_turn`'s epilogue in `commands.rs`) reads the
row and starts the next turn, which means:

- the chain has no last link to keep alive, and nothing has to be re-armed after a
  restart, a compaction or a model change;
- the decision reads the state *now*, so a `set_goal --paused` that lands while a turn is
  running holds: that turn ends, sees `paused`, and starts nothing;
- a turn already owed wins. `turn_for_goal` claims the same session gate every other
  turn takes, so a goal notice never lands inside one.

A start asks the same question once (`commands::resume_goals`, after `resume_pending`),
for the sessions a stop left idle while their goal was running.

## One row per session

`goals.session_id` is the primary key: a goal is not a history, it is what the session is
answering now. A second `set_goal` with a `prompt` replaces the prompt; without one it
keeps the prompt the goal already carries.

`paused` is written on every call and defaults to `false`, so the state a goal has is the
state its last `set_goal` asked for. A call that mentions no switch asks for a running
goal: keeping a goal paused is something a caller says each time, not something the row
remembers on its behalf. This is where it parts from `mute_keepalive`, whose switch
defaults to `true` because a mute is the quiet side -- here the quiet side is the one
that would silently stop work the operator asked for.

The session's own list carries the state through a subquery in `Store::SESSION_SELECT`,
so a client that draws the session list sees a paused goal without asking for the table,
and `SessionInfo.goal` is that same column as a field.

`del_session` drops the row in its own transaction, with the rows keyed by the session's
name. There is no foreign key: the delete cascade in this store is SQL in one transaction,
and a goal that outlived its session would be a row nobody reads.

## What pauses a goal

Three ends pause it, and only these:

| end | why |
| --- | --- |
| the turn failed | the provider's or the harness's to explain before another turn spends the same thing again |
| `interrupt_session` | the operator said stop; a running goal would start the next turn at once |
| the agent itself, through `gongga_cli` | it finished, or it is blocked and says so |

The third is the one the notice teaches, and it is the only one that is not an accident.

`cancel` does **not** pause: SPEC continues the turn it cut on the next start, and that
turn's own end is what decides. The distinction is the same one `interrupt_session` and
`cancel` already draw for turns (`docs/notes/server-commands.md`).

`interrupt_session` pauses before the turn's epilogue runs, and `pause_goal` refuses a
goal that is not running, so the two paths write one event and not two.

## The notice is the message

`goal_notice` carries the prompt and nothing else of the goal: a turn is built from
messages, not from the database. It is the opening of every turn of the chain, including
the first, so there is one shape rather than a first-turn case and a later-turn case.

It is in `prompts::REQUIRED`: a goal turn with no words is a chain that spends a request
saying nothing, so a home whose content predates the template refuses to start. That is
why its arrival is content protocol 19 -- a protocol-18 build walks back to the last
commit that speaks 18, which is what keeps it on the content it reads.

## What is not here

- No budget. How many turns a goal may run, how long it may live, and how much it may
  spend are not limited: a goal ends when somebody pauses or deletes it, which is the
  same rule every other turn in this harness obeys.
- No queue. One goal per session, so "which goal is in force" is never a question the
  schema answers.
- No UI. The client prints `goal running` in the session line because `SessionInfo.goal` is a
  field it already draws; a goal's own pane, its round count and its history are not drawn
  and would be another pass.
