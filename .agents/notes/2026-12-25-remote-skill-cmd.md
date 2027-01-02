# Remote skill command execution

Session `remote_skill_cmd`, branch `feature/remote-skill-cmd`.

## Approved design

- A skill runs on the machine its package path names:
  - local project/harness/general and local imports stay here;
  - a peer project skill (`<peer cwd>/.agents/skills/...`) or remote import
    (`remote://<peer>/...`) runs on that peer;
  - an unknown peer is refused, never quietly local.
- Search layers do not change: harness and general remain this server's; only project
  and explicit imports can be a peer's.
- Read the skill's `schema.json`, `__init__.py` and `pyproject.toml` through the path's
  `Space`; keep the peer's spelling as a string (never a local `PathBuf`).
- Place the content's Python runtime (the `.py` files of `ship/skills/gongga`) on the
  peer under `~/.gongga/skill/<content-hash>/` once; atomic writes through the runner
  (`Append` + `mv`), completion marker last.
- The peer runs:
  - `uv run --project <skill dir> python <runtime>/gongga_skill.py` when the skill has
    `pyproject.toml`;
  - otherwise `uv run --no-project python <runtime>/gongga_skill.py`.
  - Request stays one JSON line on stdin.
  - Minimal env only: `GONGGA_SKILL`, `GONGGA_SKILL_LIB`, `PYTHONPATH`, optional
    `GONGGA_SESSION`; never server home/key/HTTP/REMOTE vars.
  - Session cwd when the session is on that machine; otherwise the peer runner's start
    directory.
  - Timeout ends and confirms the remote shell; stdout/stderr/exit semantics are the
    local skill runner's.
- The runner auto-downloads `uv` when it is missing (per user), into
  `~/.gongga/bin/uv(.exe)`; `Open` resolves `uv` through that helper.
- Remote skill functions do not enter PTC (per user). PTC roots stay local; no remote
  package is installed into the PTC environment.
- An async skill command is refused on any machine (per user, superseding the earlier
  peer-contract drive): local names `exec` `bin="gongga_cli"`, and a peer skill is
  refused with its own reason -- it has no channel whose wait could hold the call.
- Remote skills cannot call back into this server (`gongga.connect()`): the HTTP door
  is loopback-only and the key never leaves this machine. Accepted for now.
- Update the existing invariant in `docs/notes/server-tools-skill.md` and the related
  notes/SPEC wording; add a real-process L3 selftest if approved.

## Status

Implemented in `feature/remote-skill-cmd`:

- `space::Space` gained `home`, `uv`, `write_bytes` and `run_remote`; the runner
  protocol is 6 (`Open.env`, `Op::Uv`, `Hello.home`).
- `tools::skill::Skills::run_found` chooses local vs peer from the skill path: local
  packages keep the old local runner, peer packages read schema/package/project through
  the path's `Space`, place the content's `.py` runtime under
  `<peer home>/.gongga/skill/<content-hash>/`, and launch it on the peer with `uv`
  (failing over to the runner's standalone uv download in `.gongga/bin`). Inherited
  `GONGGA_*` variables are removed for that child; only the contract facts and the
  placed runtime are passed.
- Async skill commands are refused on any machine; a peer skill's refusal states it has
  no channel whose wait could hold the call. PTC stays local and does not read remote
  skills.
- Follow-up `fix/remote-skill-async`: the async refusal no longer checks
  `space.is_local()`; the peer refusal reason is its own sentence.
- SPEC and notes updated; `scripts/remote_skill_selftest.sh` added.

Evidence (verification at `HEAD` before the note commit):

- `cargo build` exit 0; `cargo fmt --check` exit 0.
- `comments-check --config comments-check.toml` exit 0; `test-layout-check` 0 violations.
- `scripts/remote_skill_selftest.sh`: PASS · 11 scenarios · 20s (direct runner, own peer
  home): peer cwd, no leaked harness env, runtime marker, remote schema typing, remote
  async, exit status, body refusal, ls_skill, session creation.
- Runner download probe with `uv` removed from `PATH`: `Op::Uv` fetched uv 0.14.0
  (33,031,472 bytes) into `<temp peer>/.gongga/bin/uv.exe`, checksum verified by the
  runner, and the downloaded binary ran `--version`.
- `skill_call_selftest.sh`, `session_skill_selftest.sh`, `async_skill_selftest.sh`,
  `server_dry_run_selftest.sh`, `skill_contract.sh`, `python_check.sh`,
  `submodule_clean_check.sh`, `git_check.sh` all exit 0.

