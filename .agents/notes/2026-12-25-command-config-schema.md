# A command's signature overwrote its own schema

A model used in a session was never remembered: it did not become sticky, and it never
reached the values a completion offers as used before it. The model happened to be one a
relay discovers at run time (OpenCode Go), but nothing about it was special -- the same
happened for every model, and for `workspace`, `config` and every other field a command
takes as one JSON object.

## What was wrong

`56947f90` made a command's argument types come from the `gongga` skill package's Python
signatures. `skill_commands::declare` typed the row the catalog already had from the
signature naming it, and wrote both halves of what a property states:

    argument.type_of = type_of(property);
    argument.schema = structured(property);

`structured` clones an `object`/`array` property as it stands. For a native row that
*ships a document* -- `set_session` and `new_session` carry the whole `SessionConfig`
schema, its fields, their sticky kinds and the models a value completes from -- the
signature's `config: dict` is `{"type": "object"}` and nothing more. Writing it over the
document erased `properties` and `$defs` from the published argument.

Everything that reads that document went quiet with it:

- completion inside `config` offered no member names, and the `model` leaf offered no
  candidates at all (the models come from the same document's source);
- `commands::sticky_kinds`, which walks the published schemas, found no `model`,
  `model_config` or `workspace` kind, so `window_input::stated_entries` retained nothing
  and nothing was written to `used_cmd_arguments` or `sticky_cmd_arguments`;
- `Sticky::fill_struct` could not fill a required `config`, so a `new_session` naming
  only an id was refused for a missing argument it had always been filled from.

## The fix

`declare` writes the signature's structured shape only where the row states none: a
schema the row already carries is its own document, and "this value is an object" is not
a reason to replace it. The type (`object`) is still taken from the signature.

## How it was checked

An isolated home, an isolated roster with one static provider and one whose
`models_script` prints two models, and a real `gongga-client --client_only` asked with
`complete` intents. Two observations, the same script on both builds (content at protocol
43, which this build reads):

- the build before the fix: `set_session`'s `config` published `{"type": "object"}` --
  `config schema properties: []`, `model_config properties: []` -- the model leaf offered
  `[]`, and `client.toml` gained neither a sticky nor a used `model` entry;
- the build with the fix: `config schema properties` =
  `[model_config, workspace, dream, harness_control, reviewer_config, subagent_config]`,
  the model leaf offered the static and the script-discovered models, using
  `dyn/dyn-alpha` wrote it as the sticky `model` and into `used_cmd_arguments`, and the
  popup ranked it first with detail `sticky`.

`scripts/sticky_complete_selftest.sh` (31 checks, the same order through the real
pipes) fails 14 checks on the old build and passes every one of them on the fixed build
in 17s.
