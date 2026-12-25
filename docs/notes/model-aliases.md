# Model argument aliases

A model sometimes keeps writing an argument name the tool does not declare
(observed 2026-12-24: `deepseek-flash` intermittently added `"command": "x"`
to `exec` calls). The refusal is correct, but teaching the model once per
call is wasted turns. An alias makes the habitual name a durable fact.

## The user's verdict (2026-12-24)

- The key includes the tool: `(model, tool, parameter) -> alias`. Parameter
  names belong to tools; a habit on `exec` does not leak to another tool.
- A call stating both the parameter and its alias is **refused**, never
  silently resolved: two values for one parameter have no honest winner.
- Storage is the home database (`model_aliases`), not the roster and not the
  content-pinned config: an alias is one machine's tuning, not a community
  fact.
- One alias per key; registering again overwrites the model's old one.

## Commands

- `set_alias {model, tool, parameter, alias}` — `model` is `provider/model`
  as the session row spells it. Registration is judged against the schema a
  model is offered: the tool's own arguments plus the shared arguments every
  tool call carries (`description`, `max_output`). The parameter must be
  declared, the alias must not be (a shadowed parameter could never be named
  again), the alias must differ from the parameter, and one alias name has one
  parameter per (model, tool).
- `set_session_alias {tool, parameter, alias, session?}` — the session version:
  the model is the session's own, read off its row (`session` omitted is the
  caller's session), so a model never spells its own model. Registration is
  `set_alias`'s.
- `ls_alias {model?}` — one model's aliases, or every alias the home holds.
- `del_alias {model, tool, parameter}` — a key that held nothing is said,
  not an error.

## Where it takes effect

1. **The call layer** (`tools::alias::apply`, called from `agent.rs` before
   `ToolRegistry::call`): an alias key is read as its parameter. This is a
   reading, never a rewrite — the stored call row keeps the model's own
   arguments, so "store and send as-is" and the prefix cache are untouched.
   A command door never translates: an alias is a fact about one model's
   spelling, not about a command. A db read failure refuses the call rather
   than silently skipping the table.
2. **A new session's stamped schema** (`ToolRegistry::stamp(&aliases)`):
   the parameter's description gains `(alias: <name>)`. An existing session's
   head is never re-rendered (`write_head_once`), so a mid-turn registration
   reaches that session through the call layer at once and its schema on the
   next session. A stale alias (parameter a later build dropped) annotates
   nothing and translates nothing.

The unknown-argument refusal names `set_session_alias` so the model can
register the habit itself for its own session's model and retry.

## Limits, honestly

An alias fixes "the model writes only the wrong name". It does not fix the
observed duplicate-placeholder case (`args` correct **and** a stray
`command`): that call is refused by the both-present rule, and the pointed
refusal is what helps the model self-correct there.

## Schema

`model_aliases` in `schema_tables.sql`; existing homes reach it through
`ship/migrate/24-to-25.py` (VERSION 25). The table's `UNIQUE (model, tool,
alias)` is the second belt behind the command's owner check.