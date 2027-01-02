# A command's arguments are its Python signature, and only its signature

`commands.rs` no longer lists an argument's name, order, type, required mark, kind, value
hint or completion source. A native command is a name (`NATIVE`), its handler arm in
`run_now`, and what the gongga skill's `schema.json` says its function takes
(`skill_commands::native_rows`). `set_session`/`new_session` add the only thing the
running server knows: `session_config::declare_config` hangs the `SessionConfig` schema
on `config` (with this machine's remotes) and appends the fields installed skills declare.

## Derived by type, never by name

`protocol::argtype` is the one table, and both the sticky slot and the completion read it:

| SPEC type | `kind` | completion | hint |
| --- | --- | --- | --- |
| `Session` | `session` | `sessions` | `name` |
| `Channel` | — | `sessions` | `path` |
| `path` | `path` | `paths` | `path` |
| `Skill` | — | `skills` | `name` |
| `Model` | `model` | `models` | `name` |
| `Remote` | — | `remotes` | `name` |
| `SessionConfig` | `config` | — | `json` |
| `ModelConfig` / `Workspace` | `model_config` / `workspace` | — | — |
| `Subscription` | — | — | `name` |
| `bool` | `bool` | `true`/`false` | `true\|false` |
| `int` | `int` | — | — |
| `"a" \| "b"` | — | closed set (`accepts`) | `a\|b` |

`tools::spec::worded(name)` — the by-name table tools, skill rows and declared commands
used — is gone; `Argument::completion()`/`hint()` and `skill_commands` read the same
`argtype::completed`. A field inside a structured document takes `named_sticky` only
(`config`, `model_config`, `model`, `workspace`): a scalar leaf's entry would beat the
wider object's entry the fill reads.

## Follow-up: Annotated hints, SessionPath, parts as a list

- `value_hint`: a phrase the type cannot state is written on the Python parameter as
  `Annotated[str, "provider/model"]`. `gongga_skill.hint_of` carries it into the manifest
  (`hint`), `schemas.py` writes it as `x-hint`, and `skill_commands` (and
  `content_commands` for declared functions) reads it before the type-derived hint; the
  client falls back to the argument's name. The order is Annotated → type → name.
- `SessionPath`: SPEC now spells `SessionPath := path # sticky` beside `Session`, and
  the ten namespace parameters (`ls_session`, `del_session`, `ls_goal`, `ls_subscription`,
  `del_subscription`, `ls_schedule`, `set_schedule.id`, `del_schedule.id`, `ls_channel`,
  `ls_skill`) are typed `SessionPath` in SPEC and `commands.py`. `argtype` reads it as a
  string, with `Session`'s kind/completion/hint (`session`, `sessions`, `name`) — no new
  validation. `set_schedule.id` and `del_schedule.id` are exact job ids (not prefixes),
  and `ls_skill.path` matches a skill name or bucket word; the rest are component-prefix
  lookups through `commands::under`.
- `evolve.parts` is `list[Literal["server", "client", "ui"]]`. `argtype`'s `item_spec`
  and `literal_values` look through a `list[...]`, so the closed set closes the elements
  (`items.enum` in JSON Schema) and the hint is the joined set; `Parts::of_args` reads
  the array and refuses anything else, and the manifest keeps the comma string it always
  wrote (`Parts::parse`).

## Follow-up 2: one path type per namespace

The ten namespace arguments carry the type of their own namespace, per SPEC:
`SessionPath` for `ls_session`/`del_session`/`ls_goal`, `Subscription` for
`ls_subscription`/`del_subscription`, `Schedule` for `set_schedule.id`/
`del_schedule.id`/`ls_schedule.path`, `Channel` for `ls_channel.path` and
`del_channel.id` (SPEC said `path` there), `Skill` for `ls_skill.path`; SPEC's
`Channel`, `Subscription`, `Schedule` and `Skill` lines state `# sticky`. The sticky
entry (`argtype::sticky`) is named in lower snake case after the type (`session_path`,
`channel`, `skill`, `subscription`, `schedule`, plus `path`, `bool`, `int`), with the
five named ones keeping their old entries (`config`, `model`, `model_config`,
`workspace`); one type, one slot, so a `Channel` path and a `Session` on one command no
longer fill each other. Completion: `Session`/`SessionPath`/`Channel` → `sessions`,
`Skill` → `skills`, `Subscription`/`Schedule` → none (hints `name`/`id`). Only `Session`
has kind `session`, so the client's acting session is never a prefix or an id, and
`catalog::acting_session` is gone again.

## What could not be derived

- `value_hint` phrases with content in them: `provider/model` (`set_alias.model` and
  friends), `begin:end` (`get_trajectory.range`, `sync_session.trajectory`), `ms`/`days`/
  `n`/`id` (`set_schedule.time/days/window`, `input_channel.wait`, `events.since/limit`,
  `set_state.rev`), `kind` (`events.kind`), `pid`, `stamp`/`build`/`mode`. They now fall
  back to the argument's own name in the popup. Suggest: accept that, or carry a hint on
  the Python parameter (`Annotated[str, ...]`) if the wording is worth a declaration.
- `evolve.parts` is a comma-separated selection (`server,client,ui`, `Parts::parse` splits
  on `,`), so it is not a literal-union value set: a `Literal` there would refuse
  `server,client` and complete only single words. It stays `str` (hint falls back to
  `parts`). Suggest: an element-list type (`list[Literal[...]]` over the comma form) if
  the set is worth publishing.
- `del_session`, `ls_session`, `ls_goal`, `ls_subscription`, `del_subscription`,
  `ls_schedule`, `set_schedule.id`, `del_schedule.id`, `ls_channel`, `ls_skill` take SPEC
  `path` values that are harness names rather than directories: by the type rule they now
  complete from `paths` (a directory of the session the line names) and carry kind `path`.
  `del_session`'s `path` used to carry kind `session` (drift, corrected: SPEC says `path`);
  `sticky_complete_selftest.sh` was adjusted to name a session through an `ls_subscription`
  (`Session`-typed) before deleting it.

## Literal unions

`protocol::argtype::base` reads a union of quoted literals (`"all" | "read" | "chat"`) as a
string, `literal_values` states the set, `schema_types` stays `["string"]` so coercion is
unchanged. `set_session`/`new_session.mode`, `evolve.verb` and `LiveCompact.mode` are
typed `Literal` in Python; `gongga_skill.parameters` carries `spec` and `enum`, `schemas.py`
writes `x-type` and `enum` beside JSON Schema's `type`, and the server reads the SPEC type
from `x-type` only. A closed set publishes `accepts`, never `CompletionSource::Static`.

## Positional leaves the wire (protocol 9)

`ArgSpec.positional` is deleted and `PROTOCOL_VERSION` is 9. A bare word is the client's
sugar: the first unfilled argument in catalog order, wrapping past the end. `signature`
and `render_args` draw a required argument bare (`<hint>`) and a defaulted one as
`[--name <hint>]`, which is the required prefix because Python puts defaulted parameters
after the required ones (`commands::bare`).

## Checked

- `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`, `git_check.sh`,
  `submodule_clean_check.sh`, `skill_contract.sh`, `server_dry_run_selftest.sh`,
  `cmd_selftest.sh` (with `GONGGA_SHIP_URL=C:/resource/gongga/ship`), `reviewer_selftest.sh`,
  `sticky_complete_selftest.sh`, `skill_call_selftest.sh`, `tool_selftest.sh`,
  `client_input_selftest.sh` all PASS on this branch.
- A disposable home's `/hello`: `subscribe`'s `cmds` is `list[Cmd]`, `persistant` is `bool`
  kind `bool` with static `true|false`, `set_session.config` is `SessionConfig` kind
  `config` with the full schema and `update`, `mode` carries `accepts` `all|read|chat`,
  `del_session.path` is kind `path`, `evolve.verb` is `accepts` `stage|swap|status|clean`.
- Pre-existing on main (same build of main fails them): `sticky_default_selftest.sh` and
  `params_selftest.sh` pass the UDP bind port as `--server` (now `GONGGA_HTTP`),
  `subscription_selftest.sh` (drain), `catalog_refresh_selftest.sh` (old content ship.toml
  lacks `ptc`), `session_skill_selftest.sh` (migrator version), and the unit test
  `memory::tests::a_stated_capacity_refusal_counts`.
