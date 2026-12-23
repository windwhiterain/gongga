# Skill result unescape: complete default and explicit paths

Date: 2026-12-23
Branch: `fix/skill-unescape-all`
Worktree: `C:/resource/gongga/.worktrees/projection-ui`

## Decision

A skill call (`Cmd.skill`) now has a default provider projection of `/output`.
That default is safe for every result shape:

- a top-level string answer is replaced by `<unescape>` and appended below the JSON envelope;
- an object or array answer keeps its ordinary JSON projection because `/output` names a non-string.

A package may narrow the path with a module global:

```python
RESULT_UNESCAPE = {
    "read": "/output/text",
    "handoff": "/output/you",
}
```

`gongga_skill.py::result_unescape_schema` validates the mapping:

- it must be a dict;
- each key must name a public function;
- each value must be an absolute JSON Pointer;
- a typo is refused at schema generation, not silently dropped.

`schemas.py` writes:

- `"/output"` for every generated function by default;
- the declared path for functions named in `RESULT_UNESCAPE`.

## Current explicit paths

Ship:

- `file.read` -> `/output/text`
- `ptc.run_code` -> `/output/output`
- `dreamer.dream` -> `/output/you`
- `handoff.handoff` -> `/output/you`
- `remote.install` -> `/output/config`

Community:

- `daily-signin.status` -> `/output/report`
- `daily-signin.claim` -> `/output/report`
- `daily-signin.install_task` -> `/output/report`
- `daily-signin.ls_task` -> `/output/report`
- `daily-signin.remove_task` -> `/output/report`

Every other public function in the generated schemas carries `/output`.

## Why a default is needed

Before this change, only a schema entry with `unescape` was projected. Most
package skills had no schema at all, so their `Cmd.skill` answers stayed escaped
inside the JSON envelope. `web-search` was the visible example: all four
functions return a top-level string, but the package published no schema.

The server also now applies the same default in `skill_commands::rows`, so a
catalog row published from a schema-less package still projects its top-level
string.

## Published

- Content: `03db9f1` (`skill: default result unescape and keep explicit paths`).
- Community: `c8ce9de` (`skills: publish schemas with default result unescape`).

## Verified so far

- `mbx fmt --check`: exit 0.
- `mbx build`: exit 0, with `mbx[cache]: 0 hits, 4 misses, ...` on the post-rebase build.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0 (source still dirty at the time it ran).
- `bash scripts/skill_contract.sh`: `PASS 15 skill(s)`.
- `bash scripts/ship.sh --check`: exit 0, content `03db9f1`, protocol 41 on both sides.
- `bash scripts/async_skill_selftest.sh`: `PASS 19s`; its new real-turn scenario checked
  `messages.content` for `"output":"<unescape>"` followed by raw `SYNC_ANSWER:via-model`.
- `bash scripts/tool_selftest.sh`: `PASS 38s` after fixing the test's HTTP endpoint argument.
- `bash scripts/handoff_selftest.sh`: `FAILURES: none`.
- `bash scripts/skill_call_selftest.sh`: `PASS 10s`.
- `bash scripts/catalog_refresh_selftest.sh`: unrelated pre-existing failure; its fixture
  `ship.toml` lacks the required `ptc` field and the server never listens.

## Selftest fixes

Both `async_skill_selftest.sh` and `tool_selftest.sh` passed the UDP `$port` as
`--server` while `GONGGA_HTTP` held the actual HTTP endpoint. `gongga-cli` treats
`--server` as `GONGGA_HTTP`, so the CLI calls failed before reaching the server.
Both now pass `$GONGGA_HTTP`.

## Pending

- Commit the parent source changes on `fix/skill-unescape-all`.
- Write `.dev/verify/<sha>-skill-unescape.json` with the final evidence.
- Merge the feature branch into `main` and remove the branch/worktree per session rules.
