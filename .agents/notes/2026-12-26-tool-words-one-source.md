# One source for a tool's words; SPEC's names for three commands

2026-12-26. Session `high toolcall error rate`, branch `fix/tool-single-source`
in `.worktrees/tool-single-source`.

## What the user asked

Investigate the harness's high tool-call error rate (live home 4-6% over the last
week), then: "必须只能有一个出处", "按照SPEC改", "description optional".

## What changed

### Declared commands: the docstring is the one source

- `ship/skills/gongga/gongga_skill.py`: `describe(entry)` reads the docstring's first
  paragraph; `manifest()` returns a new `descriptions` map beside `functions`
  (`parameters()` already carried each argument's `description` from `Args:`).
- `ship/skills/gongga/schemas.py`: `document()` takes both from the manifest (one
  reader of the docstring); `--check` and the write path now also refuse a function
  with no docstring paragraph or an argument with no `Args:` sentence.
- `crates/server/src/content_commands.rs`: `Manifest.description`, `Signature.description`,
  `description_of`, `signature_of` reads `description`, `argument_of` writes it into
  `sentence`, `spec_of` takes the description and argument sentences from the manifest.
- `crates/server/src/tools/mod.rs` + `spec.rs`: `Declared` now maps a name to
  `DeclaredFunction { summary, arguments }`; `from_declared` sets the row's `summary`
  from the docstring and each argument's `sentence` from the function, and ignores a
  kind or sentence the row states (logged at debug).
- `ship/config/config.toml`: the four declared rows (`read`, `write`, `edit`, `ptc`)
  lost `summary` and `sentence` (they keep only `positional`/`hint`);
  `ship/skills/ptc/__init__.py` gained `run_code`'s description and `Args:` block;
  `ship/skills/dreamer/__init__.py` and `ship/skills/gongga/SKILL.md` follow.

### Shared arguments: `laws::ALL` states them, the schema carries them

- `crates/server/src/tools/laws.rs`: `laws::schema` now writes each shared argument's
  sentence beside its kind (the third tuple element was dead text).
- `ship/config/config.toml` `general_parameters` keeps only the `**path**` paragraph;
  it no longer says `description` is required (SPEC says `optional[str] = none`, the
  server never refused a call without it, and 10-20% of calls omit it).
- `ship/skills/skill/SKILL.md` no longer lists `session` among the shared arguments.
- `crates/server/src/config.rs::expand_exec_schema` writes only `bin.examples` from the
  channel table; the appended "Configured channel names" sentence and "Persistent
  shell" paragraph moved into `[tool.exec]`'s own summary in `config.toml`.

### SPEC's names for three commands

- `del_channel(path)`, `del_schedule(path)`, `clone_session(source, dest)`:
  `commands.rs` handlers, `trajectory_session`, `guard_harness_control`,
  `tools/exec.rs`'s message, `ship/skills/gongga/commands.py`, the `gongga` SKILL.md
  rows, `[tool.del_channel]`'s parameter, the dreamer skill, and the selftests that
  call them (`channel_selftest`, `channel_remote_selftest`, `channel_pair_selftest`,
  `destructive_selftest`, `cmd_selftest`).

### Protocol 46

Both `ship/ship.toml` and `crates/server/ship.toml` say 46: content 46 carries no
config-row sentences for declared commands (a 45 build would read empty descriptions)
and renames the three commands (a 45 build reads `id`/`new_id`). The content main
already carried another session's 46 (`915d669`, the unescape projection); the
rebased commit combines both.

### Docs and hooks

- Deleted `docs/notes/server-tools-text.md` (describes the removed `tools/text.rs` and
  `[tool_text]`), and its row in `docs/notes/README.md`.
- Updated `docs/notes/server-tools-mod.md`, `server-prompts.md`, `server-commands.md`
  and `prompts.rs`'s comment to the new sources.
- `scripts/hooks/pre-commit`: the dead `tools::text::tests` gate (the module is gone,
  so it matched zero tests and passed) is replaced by `scripts/tool_words_check.py`,
  which refuses a config row that copies a declared command's words or leaves its own
  words out. New script, run by that hook.
- `scripts/params_selftest.sh`: asserts the `general_parameters` section is the path
  rule and that every offered tool property has a non-empty description.

## Verification (this worktree's build)

- `cargo build` 0; `cargo fmt --check` 0; `comments-check` 0; `test-layout-check` 0.
- `cargo test -q -p gongga-server --lib`: 52 passed.
- `scripts/skill_contract.sh` PASS (14 skills); `scripts/python_check.sh` 0;
  `scripts/submodule_clean_check.sh` 0; `scripts/git_check.sh` PASS;
  `scripts/migrate_chain_check.sh` 0; `scripts/ship.sh --check` 0 (protocol 46 both,
  content afba847 published); `scripts/server_dry_run_selftest.sh` PASS.
- Real-process selftests: `params_selftest` 0 failures (the stamped head has a
  description on every offered property; the first message is the path rule),
  `tool_selftest.sh` PASS, `channel_selftest.sh` PASS, `cmd_selftest.sh` PASS.
- Content published at `afba847` (ship main).

## Still open (reported to the user, not changed)

- `set_session`: SPEC says `(id, config_delta)`; the published command says
  `(id, config, mode, must_create)`. Not renamed here.
- Other SPEC extras beyond the published signatures (`input_channel`'s `wait`/`until`,
  `get_trajectory`'s `replay`, `subscribe`'s `persistant`/`when`, `new_session`'s
  `mode`) are SPEC-behind, not conflicts.
- SPEC typos: `discription` (line 68), `ls_subsscription` (line 247) — SPEC is the
  user's to edit.
- Native-command tool rows (`ls_channel`, `del_channel`, `live_compact`, `memorize`,
  `recall`) still copy their command's words/arguments from `gongga/schema.json`;
  they are `offered = false` and were left as they were.
- Alias table still empty; the refusal still judges the row schema so
  `max_output_tokens` gets no "did you mean `max_output`".
