# Tool result clarity: a labeled projection and a timeout that says itself

Date: 2026-12-26
Branch: `feature/tool-result-clarity`
Worktree: `C:/resource/gongga/.worktrees/tool-result-clarity`

## Symptom

Models spent turns on two shapes of an ordinary tool answer:

- an answer whose field said `<unescape>` with nothing after it (an empty channel
  output, a failed command with no message): the model read the literal
  `<unescape>` as the tool's output, thought the channel was stuck, and reached for
  `del_channel` or a new id;
- a timed-out `exec` (`matched: false`, `exit: null`): `matched`, `time` and `waited`
  were defined nowhere the model could read, `time` read as this call's cost, and a
  `waited` shorter than the `wait` it asked for looked like a channel ignoring it.

Live-db evidence (read-only): sessions 882, 890, 847, 862 in `messages` reasoning
rows; `[tool.exec] summary` said "any non-empty `output` is partial output already
produced", which the projection itself made false.

## Decision

Four changes, none of them a change to SPEC's `Result` shape:

- A: `tools::unescaped_result` returns `None` for a blank string, so an empty value
  keeps its own spelling and no placeholder stands without text.
- B: `general_parameters` states the projection once for every tool: the field says
  `<unescape>`, the next line names it, the rest is the value.
- C: `[tool.exec] summary` defines the six fields, says `exit: null` is a still-running
  program and not a failure, and the `wait` parameter says the server shortens a wait
  to the model's cache window.
- D: the projection writes a line between the envelope and the text:
  `<unescape /output: the text below, to the end, is that field's value>`.

The placeholder literal `<unescape>` is unchanged, so `store::injected_tool_result`
and every stored row keep reading as they did; the label is additive.

Protocol goes 45 -> 46 on both sides: new content describes a shape a protocol-45
build does not write.

## Status

- [x] Code: `crates/server/src/tools/mod.rs::unescaped_result`.
- [x] Content: `ship/config/config.toml` (`general_parameters`, `[tool.exec]`).
- [x] Protocol: `crates/server/ship.toml` and `ship/ship.toml`.
- [x] Docs: `docs/notes/server-tools-mod.md`.
- [ ] Gates, commit, merge.

## channel_notice_selftest was stale before this change

It had four separate drifts from the current API, none of them from the projection;
all four are fixed in `2026-12-26-selftest-reds.md`:

1. `cli` passed the UDP `$port` as `--server`, which the CLI reads as `GONGGA_HTTP`;
   a restart binds another HTTP port, so the endpoint must be re-read after each
   `start_server` (`$home/server.http`).
2. `set_session` no longer takes `model`/`cwd`: it takes
   `config.model_config.model` and `config.workspace.cwd`.
3. the fake roster model states no `price`; a roster without one is refused.
4. the restart now delivers a queued notice as a row
   (`delivered queued messages at a step boundary session=quiet delivered=1`) without
   starting a turn, so the check `index_of quiet == quiet_idle` no longer measures
   "not woken"; the log shows no `turn start` for it until its own message.

With 1-3 fixed locally, nine of ten checks pass, including every notice-text check;
4 needed the test to read the log's `turn start` count instead of the transcript
index, which is what `2026-12-26-selftest-reds.md` does.

