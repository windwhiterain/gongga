# dream：服务端只问，模型决定

SPEC's `## Dream`: a turn end arms a timer. When the cache window enters the
dangerous band, the server sends one notice and stops there. The receiving agent
decides what the context needs. Long context hands off with `continue = false` before
the cache goes cold and the next request re-reads it. Short context, or important
unfinished work that must stay in this trajectory, calls `mute_keep_alive()` and
continues. `dream()` is only for a disposable copy that organizes documents. The
server no longer forks a dream and no longer hands off on its own; the model owns
those decisions through `@skill(dreamer)` and `@skill(handoff)`.

## The timer

`arm_keepalive` (commands.rs) owns the chain, and `SessionHandle` owns its only
sleeper. It is armed at the moment the cache was warmed, sleeps to the lower edge
of `cache_fire_after_ms(model, tier)`, and fires only when the elapsed time is inside
`[lower, upper)`. No usage row is read to move the window, and a session busy,
muted, or owning a legacy dream arms nothing. Starting a new turn, replacing the
timer, or deleting the session cancels the current sleeper immediately; a generation
check prevents an old task from clearing its replacement's slot. A generation change
(a new checkpoint) or a mute change also retires the notice under the session gate.

A fire claims the session gate before any durable write, re-checks the armed
identity under it, and only then writes a `keepalive_notice` event and delivers
`keepalive_notice()` -- a required `[prompts]` template; content without it refuses
startup. The notice lands as a fresh turn (`turn_under_gate`) or is
dropped: a busy session never receives it as an inbox injection mid-turn. It names
the choices and nothing else happens server-side; what the agent calls is its own
decision. Doing nothing re-arms the timer, so the notice explicitly tells the model to
mute before continuing short or important unfinished work. Handing off passes
`resume = false`, as SPEC's dream contract requires.

## Mute

`keepalive_handoff_at` is still the durable mute. `@skill(dreamer)`'s
`mute_keep_alive()` writes it through the `mute_keepalive` command, and
`interrupt_session` writes it before stopping the turn so the epilogue cannot
re-arm the timer. The same command with `mute=false` clears it. A delivered message
that starts or continues a turn clears the mute in the transaction that writes the
row. A context-only first prompt -- `handoff(resume=false)` -- writes the mute in
that transaction instead, because no continuation request will warm the cache. Queue
acceptance changes neither: a notice queued behind a running turn spends the mute
only when that turn's step boundary actually injects it, so a mute written after
queueing still wins until delivery. The note arrives as a client-origin command, so
origin cannot distinguish it from a user's message; `first_prompt` plus
`continue=false` is the handoff endpoint.

A muted session's next turn epilogue arms nothing. The next message that starts a
turn clears the mute and, at its end, arms a fresh timer.

## The dreamer

`@skill(dreamer)`'s `dream()` clones the caller with `clone_session --dream_of true`
into `<caller>/dream`, taking `/2`, `/3`, ... while a name is held -- the same
free-name rule the subagent skill uses, so two dreams of one session never share a
transcript -- mutes the caller, and sends the clone a dream
notice that starts its turn. The `dream_of` mark is what makes the copy disposable:
the epilogue discards it at its true turn end. The notice tells the dreamer to
organize `.agents/notes/` and `docs/notes/`, write no code, no tests and no git
writes, and end the turn when the documents are in order. It must not call
`del_session` on itself: that waits on the gate its own turn holds, and the call
is abandoned at 120s.

## continue=false

`send_message` takes `continue` (default `true`); the `handoff` skill takes
`resume` (required). With `false`, the message is expanded and written into the
session's context but no turn is opened. An ordinary context-only message does not interrupt a running
turn: if the session is busy, the row waits in the inbox and the running turn reads
it at its next step; if no turn remains, the inbox sweep writes it without starting
one. `handoff(resume=false)` still archives, verifies and empties the transcript.
Its note is the emptied session's first prompt, so the next step boundary writes it
and ends the current turn there; the agent loop does not make a continuation request.
The turn and its context remain, and other inbox rows wait for the next turn.
Writing that context-only first prompt also mutes keepalive in the same transaction,
so the handoff turn's epilogue cannot start another countdown. The next ordinary
message clears the mute and starts a fresh chain.
