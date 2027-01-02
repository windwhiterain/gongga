# A command's answer is `{ok, result}`

Branch: `fix/command-cap-result` (worktree `./.worktrees/command-cap-result`), protocol
`13` (server) and content `56`.

## Symptom

`agent-animation/benchmark` spent its context on one call: `gongga_cli get_trajectory`
answered 179 rows (3.2M characters) and the cap measured only the answer's `message`
field, so the unbounded part -- the rows -- went straight into the model's context.

## Decision (the user's, as a shape change and not a patch)

- A command's answer is `{ok, result}`: `ok` is the verdict, `result` is the command's
  **own return value**. No `message`, no `data`, no `events`, no `rows` field anywhere
  in it.
- A transcript read (`get_trajectory`, `replay`, `events`, `ls_*`) returns its rows
  `[{index, event}, …]` as that result. The range asked for is the requester's and is
  never returned; `last_index` / `as_of` / `first_index` / `through_index` are gone from
  the answer -- where a transcript ends is the session's `Transcript` watermark (state)
  and the connection's own cursor.
- The cap measures `result` whole: over the cap the answer is `{ok, <cap notice>}` and
  the whole result JSON is spilled to the file the notice names.
- One shape for every door: the agent's `gongga_cli` tool call, the UDP `cmd_result` and
  the HTTP command door all answer the same object. `ServerMessage::Row` is deleted; rows
  travel in `cmd_result`.
- The content carries the change: the Python `Reply(ok, result)`, and the `unescape`
  projection pointer is gone (the XML envelope of the whole answer is the one and only
  projection), which is content protocol 56.

## What was changed

Server (Rust): `Event::CmdResult { id, ok, result }`, `ServerMessage::Row` deleted,
`PROTOCOL_VERSION = 13`; `commands::Outcome { ok, result }` and `rows_value(events)`;
every handler returns its own value; `net.rs` sends one `cmd_result` (no `Row`, no
`local_as_of`, and the now unused `ConnStream.seen` is gone); `net_http.rs` answers
`{ok, result}` -- refusals included, which still said `message`; `tools/mod.rs`
`run_command` answers `{ok, result}`; `tools/spill.rs::cap_answer` measures
`answer_text(&result)` and spills the whole result; `client` and `bridge` read the rows
off the result and bound a fill by the session watermark.

Content (`C:/resource/gongga/ship`, commit `a308210`): `gongga.py` `Reply(ok, result)`
with `__str__` as the one text rule (a string as it is, anything else its JSON);
`commands.py::_run`; `ask_session.py` (the tail is the highest row index the read
returned; status is `ls_session`'s, not the transcript's); `gongga_cli.py` prints the one
`cmd_result` line; `handoff`, `subagent`, `dreamer`, `remote` read `result`; `SKILL.md`
prose; `unescape`/`RESULT_UNESCAPE` dropped from `schemas.py`, `gongga_skill.py`, five
packages and two `[[command]]` rows; `protocol = 56` with its note.

Scripts: the selftests that read a `Reply` (`str(reply)` / `.result`), a `cmd_result`
envelope (`result` instead of `message`/`data`) or rows off the CLI's stdout (now the
answer's own result list, not streamed `row` lines) were updated; `server_dry_run_selftest`
and `handoff_selftest` honour `GONGGA_SHIP_URL` so a worktree without the submodule can
run them; `subagent_selftest` exports `GONGGA_HTTP`/`GONGGA_KEY` from its own home.

Docs: `protocol-message.md`, `server-net.md`, `server-commands.md`, `server-tools-mod.md`,
`server-agent.md`, `skill-package.md`, `python-client.md` -- the `Row`, `as_of`,
`first_index`/`last_index`-in-the-answer and `unescape` prose is gone.

## Evidence (build: `c68b50fd` + this diff; binaries from `cargo build` in the worktree)

Gates, all in the worktree unless noted:

| gate | exit |
|---|---|
| `cargo build` | 0 |
| `cargo fmt --check` | 0 |
| `comments-check --config comments-check.toml` | 0 |
| `test-layout-check --config test-layout.toml` | 0 |
| `bash scripts/git_check.sh` | 0 |
| `bash scripts/submodule_clean_check.sh` | 0 (no submodule installed here: skipped) |
| `GONGGA_SHIP_URL=C:/resource/gongga/ship bash scripts/server_dry_run_selftest.sh` | 0 |
| `bash scripts/skill_contract.sh` | 0 (1 skill: this checkout's own) |
| `GONGGA_SHIP_URL=... bash scripts/handoff_selftest.sh` | 0 |
| `bash scripts/migrate_chain_check.sh` | 0 (no VERSION bump) |
| `bash scripts/python_check.sh` (in the main checkout) | 0 (4 projects) |
| `GONGGA_SHIP_URL=... bash scripts/max_output_selftest.sh` | 0 |
| `bash .dev/cmdcap_verify.sh` | 0 |

`scripts/ship.sh --check` needs a checkout that holds the content submodule: run in the
main checkout after this branch merges (there the build manifest also reads 56).

Selftest verdicts:

- `.dev/cmdcap_verify.sh`: `PASS - command cap measures the result` -- the model is handed
  `{"ok": true, "result": "<notice>"}` (462 characters), the named file holds the whole
  result (60000 `Q` of 60831 characters, `[{"index":6,"event":{…`).
- `tool_selftest.sh`: `PASS · 45s` (exec replay, read replay, subscription news, wait).
- `async_skill_selftest.sh`: `PASS · async-skill · 28s` (the string answer is
  `<tool_result><ok>true</ok><result><![CDATA[…]]></result></tool_result>`; the capped one
  is the notice and never the discarded text).
- `max_output_selftest.sh`: `PASS - one cap, every call`.
- `channel_selftest.sh`: `PASS · 69s` (two fixes: a `last_index` assertion became a row
  index, and counting rows in the answer counts occurrences, since one line holds them all).
- `outline_selftest.sh`: `PASS · outline`.
- `server_dry_run_selftest.sh`: `PASS · server-dry-run` (with the content at protocol 56).
- `handoff_selftest.sh`: 9 tests ok, `FAILURES: none`.
- `subagent_selftest.sh`: **FAIL**, 4 checks, all one pre-existing cause unrelated to this
  shape: the server's config validator refuses `x-type` inside `#/$defs/Model` ("only type,
  properties, required, additionalProperties, items, enum, anyOf, $ref, $defs are read"),
  so `set_session` with `subagent_config` is refused. The counts of `x-type` in
  `subagent/schema.json` are 16 before and after this branch.

Updated but not re-run: `catalog_refresh_selftest`, `config_refresh_selftest`,
`providers_refresh_selftest`, `remotes_refresh_selftest`, `remote_skill_selftest`,
`remote_meta_selftest`, `channel_notice_selftest`, `channel_remote_selftest`,
`destructive_selftest`, `subscription_selftest`, `ptc_selftest`, `space_probe`.

## Left undone

- `subagent_selftest`'s `x-type` in `$defs` failure (above).
- `config_refresh_selftest` calls `gongga.connect(port=..., key=..., home=...)`, a
  signature `gongga.py` no longer has (`endpoint=`); that is older drift than this branch.
- The `[[command]]` rows of `read`/`run_code` no longer carry `unescape`; the harness
  had already stopped reading it, and no reader of it is left in either repository.
