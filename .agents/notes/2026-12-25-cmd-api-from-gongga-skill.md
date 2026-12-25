# A command's argument types come from the gongga skill's Python API

Session `missing-review-notice`, branch `fix/cmd-api-from-gongga-skill`.

## What was wrong

`subscribe`'s `cmds` (a list) arrived at the handler as the JSON text of the list: the
catalog typed it with the fallback string, and `json_schema::coerce_strings` stringifies
what a string-only argument holds. The reviewer's verdict watch was stored as one command
named `[{"name":"send_message",...}]`, fired `unknown command`, and its verdict never
reached the main session's inbox. The same shape hit `when` (an object).

`c4b7182f` patched the hand table; `ff055516` replaced it with a table generated from
`SPEC.md`. This branch replaces that with the declaration the harness already has for
everything a Python caller uses: the `gongga` skill's own functions.

## What this branch does

- `ship/skills/gongga/commands.py`: every server command is a Python function there, with
  SPEC's argument types as annotations (`cmds: list[Cmd]`, `when: dict`); its body calls
  the command through `_client`. `__init__.py` imports them, so `schemas.py` writes their
  signatures into `schema.json` -- the way every skill function is declared.
- `crates/server/src/skill_commands.rs`: a skill function whose name the catalog already
  declares types that row's arguments from its schema (no second row). A property with no
  `type` (a union, or an unannotated parameter) is `any`, which coerces nothing.
- `crates/server/src/commands.rs`: the hand `type_of` table is gone; `arg_spec` starts an
  argument at `any` and the merge fills what the signature states.
- The SPEC-driven `build.rs` and `src/arg_types.rs` (`ff055516`) are removed.

`continue` is a Python keyword: the package spells the parameter `continue_turn` and sends
it as `continue`, so the catalog's `continue` argument stays `any` (a boolean is read as
one either way).

## Open

- The content side is committed locally in the ship source (`f4ba3f3`), not published:
  a home sees these types only after `scripts/ship.sh` publishes it.
- Without content installed, native arguments have no declared type and stay `any`
  (no coercion). That is the cost of the types coming from the Python API.
