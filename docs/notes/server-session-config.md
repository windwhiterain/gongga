# server/session_config.rs

SPEC's `SessionConfig`, the one object `new_session` and `set_session` take, flattened
into the typed settings the handler reads. The flat names are internal to that conversion:
the command surface accepts `id` and `config`, and refuses every other root field.

## One object in, flat names out

`flatten` is the only reader of `--config`. Each level keeps what it omits, because an
absent key never reaches the handler: `model_config` and `workspace` are objects of
optional fields, and `SessionConfig` is an object of optional objects. A delta that
names `workspace.cwd` and nothing else changes the directory and nothing else.

A stated `null` is a value, not an absence, for the field that takes it: `cache_tier`
is cleared by saying `none` (the one string spelling) or `null`. There is no `remote`
field to clear: a machine is stated in `workspace.cwd` (`remote://<name>/<path>`), so a
config that names one where a machine used to go is refused as an unknown field.

Every object in the document refuses a key it does not have. This is typed by hand, and
the shapes have moved before (`live_compact` and `prefix_cache_plan` sat beside
`model_config` until they moved inside it): an ignored key is a delta that answers
`ok` and changes nothing, and the operator reads that answer as done. The refusal names
the key and the ones that would have been taken. `model` is read by hand for the same
reason -- as an untagged enum it could only say the value matched no variant.

`workspace.worktree` is the one setting here that is not a preference of the session but
a thing made for it: it is read when the session is created and refused afterwards, and
`none` -- its default, so a delta that says nothing says none -- makes nothing. What the
name becomes is `server-worktree.md`.

`model_config.prefix_cache_plan` is a plain `bool` leaf, default `true`: whether the head
carries the one-shot meta plan. `false` keeps a small-context session's head minimal. It
is read when the head is stamped, so a delta changes only sessions that have no head
yet; `None` follows the home's `[agent] prefix_cache_plan`.

`dream` is a plain `bool` leaf, default `false`: whether the session periodically
considers dreaming when its cached context is near expiry. Server-created monitor
sessions override that default to `true`; dream clones explicitly turn it off.
Existing rows keep the value they already stored.

`mode` is a leaf of the closed set `all` / `read` / `chat`, default `default()` (`all`):
what tools the session may run. It is stored in the row's `mode` column and read at
every call, and a change appends one notice after the stored head. Any caller may set
any session's mode: a mode is a tool permission, not a role, so a `read` or `chat`
orchestrator still creates and configures sessions. `new_session` is `set_session`
with an internal `create_only` that refuses a taken name; that is not an argument.

`harness_control` is a plain `bool` leaf, default `true`. When `false`, harness
commands may only address the caller session itself or its descendants: another
session, channel, goal, schedule, instance-wide state, or a server-wide command
is refused before its handler runs. Ordinary workspace tools (`exec`, `read`,
`write`) are not harness-control commands and still run in the session's normal
workspace. Skill functions declare their own requirement in `schema.json`; functions
marked `harness_control=true` are refused, while safe functions marked `false` remain
callable. A function that declares a `session` parameter is instead governed by the
namespace path: its target must be the caller itself or a descendant, otherwise it is
refused. A safe function that names another session outside the caller namespace is
still refused. A restricted session cannot grant itself `harness_control=true`; only
an operator call with no restricted caller can widen it.

`live_compact` and `prefix_cache_plan` sit under `model_config`, not beside it, because
they describe how one model is asked rather than what the session is for: a checkpoint's
projection and a head's shape both belong to the model that carries them.

## A model is spelled two ways

SPEC spells `Model := {provider, model}`. The session's row, and the sticky entry a
window keeps, spell the same value `provider/model` -- one word, no object. Both are
read here (`ModelValue`), so a client can hand over whichever it holds; a bare name
is the provider's own, and a provider without a model is refused by name rather than
guessed at.

## The schema

`schema` publishes the shape a client completes inside `--config`: the field names,
which completion source each leaf offers, and -- through `accepts` -- the closed sets a
model refuses (`thinking` levels and `cache_tier` names come per model). The leaf names
are also the sticky entry names the window fills, so a leaf renamed here renames the
entry that fills it.

Each leaf states its **type** too, in SPEC's spelling (`str`, `bool`, `int`, `path`,
`Model`, `optional[Remote]`): a client writes a leaf's value from that -- quoting a
string, writing `true` for a switch -- instead of guessing it from the text it is
about to insert. A type left off is a shape whose values have to be typed by hand,
so a leaf added here states its type.

`schema` also names the sticky types in it, read off each field's `spelling` by
`protocol::argtype::named_sticky` (a named type's own entry, never a scalar leaf's): the
argument's own `kind` is `config` (`SessionConfig`),
the `model_config` field carries `model_config` (`ModelConfig`), its `model` leaf carries
`model` (`Model`), and the `workspace` field carries `workspace` (`Workspace`). A field
carries a *named* type's kind only: `dream`, `mode`, `harness_control` and the two
`model_config` switches carry none because SPEC marks no scalar sticky, and a leaf's entry would beat
the wider object's entry the fill reads.

`ArgSpec::update` separates `new_session` as a value and for `set_session` as a
struct update: a value may be filled from a sticky entry, an update may only write
the entries it stated. `session_config::declare_config` is the one place that decides
which -- and the one that hangs this schema on the catalog's `config` argument, whose
name, order and sentence are the skill declaration's.

Each leaf also states its **default**, in SPEC's own spelling (`provider_default()`,
`70%`, `none`, `.`, `false`), and a field without one states nothing. The client uses
that as the fallback after sticky entries: an entry may fill a defaulted field, and the
default applies only when no entry supplies it. `defaulted` is the one place a field is
marked, so a default SPEC states and a default this schema forgets cannot drift apart
unnoticed.

## Fields a skill declares

A `SessionConfig` also carries the fields installed skills declare for it: the server
spells none of their names. A package declares them in `__init__.py` as
`SESSION_CONFIG = {field: PythonType}`. Its generated `schema.json` lists only
`"session_config": {"<field>": "<Python type name>"}` (`ship/skills/gongga/schemas.py`)
so a reader knows which fields exist, who owns them and what type name to look for --
it never carries a JSON Schema for them.

`extensions::Registry::load` reads those field names from every package skill of the
harness and machine layers -- the layers `skill::Roots::all` reads, not a project
layer, because a session setting does not come from one checkout. The first skill to
declare a name owns it; a second is ignored with a warning, and a name the server gives
a session (`model_config`, `workspace`, `dream`, `mode`, `harness_control`) is no
skill's to add.

A declared value is checked by Python itself (`gongga_skill.py`'s `session_config`
request -> `session_config_types.py::check_session_config`), against the package's own
`SESSION_CONFIG` Python annotations (`TypedDict` via `typing.get_type_hints`,
`Union`/`Optional`, `Literal`, `list`, `dict`, `Enum`, primitives). A `SessionConfig`
TypedDict inside a declared value also admits the declaring package's `SESSION_CONFIG`
fields, so a child's config may itself carry `subagent_config` for grandchildren.
The server holds no type-checker for these fields and validates no JSON Schema for
them (`json_schema.rs` keeps only string coercion and offered shapes for tool and
command argument schemas). `set_session` runs `extensions::check` on the patch's
non-null declared values before touching any session; fields owned by one package are
checked together in one Python process, and a non-zero exit refuses the whole patch
with Python's sentence. A stated `null` skips Python because it only clears the key.

A declared field is stored in one column, `sessions.extensions`: a JSON object keyed by
field name, `NULL` when the session holds none. A skill adding a field needs no
migration. Sticky per field: a delta naming it replaces that key, one that names
something else keeps it, `null` drops it. `session_config` spreads the object into the
published `config` (`SessionInfo.config`), and `gongga_types.config_of_session` passes
any key it does not know through, so a skill reads its own field back through
`self_config()`.

`schema` publishes each declared field as an open `dict` property (`type: "object"`,
no nested `properties`, no `$defs`) with its owner's skill and Python type name in the
description; `config_arg`'s description names each declared field and the skill that
declares it. Completion offers the field name without pretending to know the type
leaves the server does not check.

Content step `19-to-20.py` adds the column and moves the subagent skill's kept
`subagent_config` rows out of the `state` table into it -- that table stays, as the
generic envelope it is, with no user in the shipped content.
