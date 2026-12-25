# Skill command environment unification (multi-device)

Session `remote_skill_cmd`, branch `feature/skill-env-unify` in worktree
`.worktrees/remote-skill-cmd`. Status: **implemented** (see "Implementation result" at
the end); only the SPEC sentence below is still open with the user.

## Open question for the user (not edited: SPEC.md needs permission)

SPEC.md line 308 says "A skill on a peer does not enter `ptc`." The approved design
makes every device build the union environment of all session-reachable skills and the
PTC kernel import from the set root, so a peer's skill copy does enter PTC there.
Options: (a) update/remove that sentence to match the approved design, or (b) keep it
and restrict the PTC import root to local-origin skills (which defeats most of the
unification, since the env would still install them). Awaiting the user's verdict.

## User's instruction and approved decisions

User: "现在做 skill cmd 的多 device 间的大统一，任意 device 都构建该 session 可达的
所有 skill 的 uv 环境，让不同路径对 agent 的 skill cmd call 做到无感" and
"ptc 给 cwd 参数，跟 channel 一样".

Decisions confirmed with the user:

- **B — execution device stays the skill's path machine**: harness/general/local
  import skills run on the local server; peer project/import skills run on their
  peer. The skill's path still decides the machine (SPEC line ~307).
- **lazy**: the environment is built on first need for a (device, session) pair and
  cached; not eager at session start.
- **PTC gets a `cwd` parameter like a channel**: `ptc` tool (`ship/skills/ptc`'s
  `run_code`) gains `cwd: optional[path]`, forwarded to `exec`'s `cwd`. Semantics are
  exactly `exec`'s channel `cwd`: `remote://<machine>/<abs path>` picks machine and
  start directory, a bare path follows the session's machine, omitted is the
  session's own directory and machine; the machine is fixed at channel creation.
- **Every device builds one union uv environment for all session-reachable skills**
  (reusing the PTC-env approach): `gongga_ptc_env.py`'s generation/fingerprint/
  `uv venv` + `uv pip install -e` union install, with per-skill failure reporting.
  The same set of skills is materialised on each device so whichever device runs a
  skill or PTC kernel has the same skill packages and dependencies.
- Peer-side `gongga.connect()` remains unavailable (HTTP binds loopback only, key
  stays on this machine); accepted limitation, unchanged from before.

## Current state (before this note's commit)

- Previous task is finished and merged on `main` (`db5ab383`): an async skill
  command is now refused on the peer with the same rule as locally; local refusal
  still names `exec bin="gongga_cli"`, peer refusal says a peer skill has no channel
  whose wait could hold it. See `@file(.agents/notes/2026-12-25-remote-skill-cmd.md)`.
  `scripts/remote_skill_selftest.sh` scenario updated.
- Main has moved past `db5ab383` (other sessions' commits; HEAD `bb92c29f` at branch
  creation). Worktree `.worktrees/remote-skill-cmd` is now on branch
  `feature/skill-env-unify` at that main commit, clean.
- **No Rust or content code was changed for the unification yet** — only design
  investigation (this note).
- Worktree's `ship` submodule checkout is detached at `d7093b1` (old gitlink); the
  main checkout's `ship` is on content `main` at `a8efb22` (newer). Before editing
  content in this worktree, sync the worktree ship to content main, e.g.
  `git -C .worktrees/remote-skill-cmd/ship fetch /c/resource/gongga/ship main` then
  `git -C .worktrees/remote-skill-cmd/ship checkout main && git -C
  .worktrees/remote-skill-cmd/ship reset --hard FETCH_HEAD`. Content is only edited
  and published from the ship source repo (`scripts/ship.sh -m "..."`), never in an
  installed home copy.
- No processes or temp files are left; `.dev/uvdup` from a uv experiment was removed.

## What the current code does (for orientation)

- Walk: `crates/server/src/tools/skill.rs` `installed_in` reads imports (session
  layer) > project layer on the session's machine > harness (`home/ship/skills`) >
  general (`~/.agents/skills`). `ship.rs`'s `machine_root()` currently ignores
  `GONGGA_AGENTS_HOME` (uses `dirs::home_dir()/.agents`), unlike `agents::Roots::of()`.
- Skill call: `commands.rs::skill_command` resolves the skill, reads `schema.json`
  through the skill's `Space`, refuses async by schema, then calls
  `Skills::run_found(&space, found, function, args, ctx)`.
- `Skills::run_found` forks: local (`Skills::run` — `uv run --project <skill|ship/skills/gongga>
  python <home/ship/skills/gongga/gongga_skill.py>`, full session env, local cwd) vs
  peer (`run_remote` — places only `*.py` of `ship/skills/gongga` under
  `<peer home>/.gongga/skill/<hash>/`, `uv run --project <skill|--no-project> python
  <runtime>/gongga_skill.py`, minimal env, peer cwd). Both run through
  `words::run` (local) or `Space::run_remote` (peer).
- PTC: `[tool.ptc] cmd = "run_code"` → content skill `ship/skills/ptc`'s `run_code`
  (a harness skill; it calls `gongga.connect().call("exec", bin="gongga-ptc.cmd",
  input=json({"code": ...}), persistent=True, id=..., wait=..., session=...)`).
  `exec.rs` treats `gongga-ptc.cmd` as an ordinary channel program resolved on PATH
  (the home `bin/gongga-ptc` / `gongga-ptc.cmd` shim written by `shell_command.rs`);
  on a remote session the channel's default cwd is the peer, where the shim does not
  exist — currently broken. `gongga_repl.py` gets skills from `GONGGA_PTC_SKILLS`
  (default `home/ship/skills`) plus `GONGGA_AGENTS_HOME/skills` or `~/.agents/skills`.
- `gongga_ptc_env.py` (`ship/skills/ptc`) builds per-home env generations:
  `project_skills(project, skills)` scans `skills` root + machine root for dirs with
  `pyproject.toml`/`uv.lock`, fingerprint over paths + marker digests (skill digests
  include `sys.version_info[:2]`), `uv venv` + `uv pip install -e base` + batched
  `uv pip install -e` of all other projects (union), failures reported per skill as
  JSON on stderr, selection in `GONGGA_HOME/.ptc-environment.json` + `.ptc-environment`,
  generations in `GONGGA_HOME/.ptc-venvs/<fingerprint>-<uuid>`; prints env path.
  It calls the literal `"uv"` via subprocess (not found on a peer when uv was
  downloaded to `<peer home>/.gongga/bin`, since uv does not put its own dir on child
  PATH — verified).
- `Channels::start` (`tools/channel.rs`) builds `relay::Words { program: bin, ... }`
  and clears `env` for remote channels (`there = Words { env: Vec::new(), .. }`).
  Only caller: `exec.rs`. `grammar_of(bin)` looks up config channel aliases
  (`gongga-ptc`, `gongga-ptc.cmd` → `[channel.ptc]`).
- `ToolContext` (`tools/mod.rs`) has no `SessionManager` and no python timeout;
  built in exactly two places: `agent.rs` (~line 2179) and `tool_cmd.rs` (~line 69).
- SPEC line ~307-308 says: "A skill's package is on the machine its path names, and
  its function runs there; the harness and general layers remain this server's. A
  skill on a peer does not enter `ptc`." **Open question: see below.**

## Implementation plan

### Content changes (`ship/`, backward-compatible with protocol 44; do not bump protocol)

1. `ship/skills/ptc/__init__.py`: `run_code(code, id=None, wait=None,
   cwd: typing.Optional[gongga_types.Path] = None)`; `import gongga_types`; pass
   `"cwd": str(cwd)` into `exec` arguments only when given. `gongga_types.Path` is a
   `str` subclass with `SPEC = "path"`, so the manifest/schema type becomes
   `{"type": "string", "x-type": "path"}`.
2. Regenerate `ship/skills/ptc/schema.json` (`uv run --project ship/skills/gongga
   python ship/skills/gongga/schemas.py ship/skills`; `scripts/ship.sh` does this).
3. `ship/config/config.toml` `[tool.ptc]`: add a `[[tool.ptc.parameters]]` row
   `name = "cwd"`, `type = "optional[path]"`, `hint = "path"`, with a sentence
   matching `exec`'s cwd (starts the kernel and picks its machine like a channel;
   `remote://<machine>/<abs>` runs there, bare follows the session's machine,
   omitted = session's own directory and machine; fixed at channel creation).
   Optionally mention cwd in the tool summary.
4. `ship/skills/ptc/gongga_ptc_env.py`:
   - make uv resolvable from `GONGGA_UV` (`os.environ.get("GONGGA_UV") or "uv"`),
     used by every `run([...])` call (currently literal `"uv"`); old callers leave
     it unset → unchanged behaviour.
   - (optional, small) before creating a new uuid generation, reuse an existing
     `<generations>/<fingerprint>-*` dir whose python exists, so sessions flipping
     the shared selection file do not rebuild venvs.
5. `ship/skills/ptc/SKILL.md`: note the `cwd` parameter and `GONGGA_UV` (and that
   the kernel can run on a device other than the server).
   Do **not** change `gongga_repl.py` `GONGGA_PTC_SKILLS`/machine-root handling: we
   keep the old semantics so old protocol-44 builds remain compatible with the new
   content (no protocol bump). New server sets `GONGGA_PTC_SKILLS` to the session
   skill-set root and, on peers only, suppresses the machine root by setting
   `GONGGA_AGENTS_HOME=<device root>` (device root has no `skills/` child).

### Rust changes

- `crates/server/src/ship.rs` `machine_root()`: return
  `crate::agents::Roots::of().private` instead of `dirs::home_dir()/.agents` so the
  walk's general layer honours `GONGGA_AGENTS_HOME` (production default unchanged;
  needed so `scripts/ptc_selftest.py`'s fixture skills under
  `GONGGA_AGENTS_HOME/skills` enter the session skill set).
- `crates/server/src/tools/mod.rs` `ToolContext`: add
  `pub sessions: crate::session::SessionManager` and
  `pub python_timeout: std::time::Duration`; fill in `agent.rs` (~2179:
  `self.sessions.clone()`, `self.config.now().python.timeout`) and `tool_cmd.rs`
  (~69: `sessions.clone()`, `config.python.timeout`).
- New `crates/server/src/tools/skill_env.rs` (mod in `tools/mod.rs`):
  - `Device { space: Space, tag: String, root: String }`: local root =
    `ctx.home` spelling, tag `"local"`; peer through `sessions.space_for(Some(name))`,
    root = `<space.home()>/.gongga` (`Space::home()` is `pub(crate)`, errors when
    runner names no home).
  - `session_skills(sessions, session, session_space, cwd) -> Vec<Found>`:
    `skill::imported` then `skill::installed_in`, dedupe by `name` keeping the first
    (precedence already correct).
  - `prepare(sessions, home, session, skills: &[Found], machine: Option<&str>,
    full: bool, timeout: Duration) -> Result<Prepared, String>` where
    `Prepared { device, set_root, gongga, environment, python }`:
    - Serialize prepares with one global `tokio::sync::Mutex<()>` (the content
      script writes shared selection files).
    - `set_root = <device.root>/skill-set/<fnv16(session name)>/` (16-hex FNV hash
      helper like the old `runtime_key`).
    - Runtime sources read locally from `ship::python(home)` under `gongga/` and
      `ship::ptc(home)` under `ptc/`: top-level `.py`, `pyproject.toml`, `uv.lock`
      only; hash = runtime_hash.
    - Effective entries: origin space (`machine_of(found.dir)`: `None` → local,
      `Some(name)` → `sessions.space_for(Some(name))`), plain dir. Runtime-owned
      skills (local origin whose path normalises equal to `ship::python(home)` or
      `ship::ptc(home)`, case-insensitive on Windows, `\\?\` stripped) are not
      copied — the runtime seeds `<set_root>/gongga/` and `<set_root>/ptc/`. Other
      package skills (`__init__.py` exists) get a target dir name: sanitised
      basename of the origin dir, but names `gongga` and `ptc` are reserved
      (append `-<fnv8>`), duplicate basenames disambiguated the same way.
    - Markers: read `pyproject.toml` and `uv.lock` through the origin Space
      (bytes/absent) for every non-runtime entry; a skill is a project when either
      exists. markers_hash = hash(runtime_hash + sorted `(dir_name, markers digest)`).
    - In-memory cache keyed `(device tag, session key, markers_hash) -> Prepared`;
      verify by stat that `python` and `<set_root>/gongga/gongga_skill.py` exist.
    - `full = true` always syncs runtime (if runtime hash differs from manifest:
      rewrite `gongga/` and `ptc/` dirs in set root) and all package entries. When
      `full = false` and cache is valid (verified), return cached without sync.
    - Sync (on cache miss, or full): for each target skill read its origin tree
      recursively via `Space::list` / `Space::read_bytes` (skip `.venv`,
      `__pycache__`, `.git`, `node_modules`), hash content; compare with manifest
      `<set_root>/.gongga-skill-set.json` (`{runtime, skills: {dir: {name, hash,
      origin, markers}}}`); on change remove the target dir (local:
      `std::fs::remove_dir_all`; peer: `Space::run_remote` bash `rm -rf -- "$1"`)
      then write files with `device.space.write_bytes` (atomic per file, creates
      parents). Prune entries whose skill left the effective set. Write manifest
      atomically last (`write_bytes`). The manifest file sits in set root; the
      content scripts only look at directories, so it is ignored.
    - Build env (local uv = `crate::config::detect_uv()`, peer uv =
      `device.space.uv()` which may auto-download): run
      `<uv> run --no-project python <set_root>/ptc/gongga_ptc_env.py --project
      <set_root>/ptc --skills <set_root>` with env `GONGGA_HOME=<device.root>`,
      `GONGGA_AGENTS_HOME=<device.root>`, `GONGGA_UV=<uv path>` (local via
      `words::run`, peer via `space.run_remote(Path::new(""), uv, args, None, env,
      Some(timeout))`). stdout's last non-empty line is the env path; non-zero/missing
      is an error including stderr. Find python by stat: `<env>/Scripts/python.exe`
      then `<env>/bin/python`. Insert into cache; return.
    - `ptc_kernel(ctx, machine: Option<&str>, timeout) -> {program, args, env}`:
      `skills = session_skills(...)`, `prepare(..., machine, full=true, ...)`,
      program = `prepared.python`, args = `["-u", "-m", "gongga_repl"]`, env:
      local = `ctx.env.clone()` + `GONGGA_PTC_SKILLS=<set_root>` (do not override
      `GONGGA_AGENTS_HOME` locally; duplicates from machine root are harmless);
      peer = `GONGGA_PTC_SKILLS=<set_root>`, `GONGGA_AGENTS_HOME=<device.root>`,
      plus `GONGGA_SESSION` from `ctx.env` when present.
- `crates/server/src/tools/skill.rs`:
  - `run_found(&self, space, found, function, args, ctx, skills: &[Found])`:
    one path for local and peer. Resolve `(machine, plain)` from `found.dir` with
    `machine_of`. Package check: local `::skill::is_package(Path::new(plain))`;
    peer `space.stat(<plain>/__init__.py)` (`None` = transport error message,
    `exists == false` → `refusal_text(&found.name, &found.path)`).
    `prepare(..., machine, full=false, self.timeout)`.
    Env: local = `ctx.env.clone()` minus `PYTHONPATH`, push
    `PYTHONPATH=crate::agents::Roots::of().community`; peer = `PYTHONPATH=<set_root>/gongga`;
    both add `GONGGA_SKILL_LIB=<set_root>/gongga`, `GONGGA_SKILL=<name>`, and for
    peer add `GONGGA_SESSION` from `ctx.env` if present.
    cwd: local `ctx.dir(session::Machine::Local)`; peer `ctx.cwd` when
    `ctx.remote == space.name()`, else empty.
    Request = `::skill::request_at(plain_origin_dir, function, &arguments)` (the
    skill runs from its origin directory, so edits there are live).
    Run: local `words::run(Path::new(&python), &[contract], Some(&request), &cwd,
    &env, self.timeout)`; peer `space.run_remote(&cwd, &python, &[contract],
    Some(request.into_bytes()), &env, Some(self.timeout))`; `report(...)` as now.
  - Remove `Skills::run`, `run_remote`, `ensure_runtime`, `runtime_files`,
    `runtime_key`. Keep `args_for`, `python`, `skill_projects`, `lib`, `timeout`
    (`content_commands.rs` uses `args_for`/`python`/`lib`).
- `crates/server/src/commands.rs` `skill_command`: build the effective list
  (dedupe `roots` by name keeping first) and pass `&effective` to `run_found`;
  schema read and async refusal unchanged.
- `crates/server/src/tools/channel.rs`: `start`/`start_as` gain
  `program: Option<&str>`; `Words.program = program.unwrap_or(bin)`, grammar and
  channel row keep `bin`; delete the remote env-clearing block (caller passes the
  env appropriate to that machine).
- `crates/server/src/tools/exec.rs`:
  - Detect PTC bin: last path component, strip `.cmd`/`.exe`, case-insensitive ==
    `gongga-ptc` (covers `gongga-ptc` and `gongga-ptc.cmd`). `command_route`
    (`gongga_cli`) unchanged and still forced local.
  - New channel: resolve `(remote, cwd, from_session)` via `channel_directory` for
    ptc and ordinary bins; env: command route as before; ptc route =
    `skill_env::ptc_kernel(ctx, remote.as_deref(), ctx.python_timeout)` (error →
    `ToolOutcome::err`), `program = Some(kernel.program)`, `words = kernel.args`,
    `env = kernel.env`; ordinary local channel `ctx.env.clone()`; ordinary remote
    channel `Vec::new()` (peer still gets its own environment).
  - Call `ctx.channels.start(&ctx.session, &bin, program.as_deref(), &words,
    remote.as_deref(), &cwd, &env, persistent, &id)`.
  - Keep row identity `bin` (`gongga-ptc.cmd` as `run_code` sends); elsewhere
    unchanged. `gongga-ptc` shim in `shell_command.rs` stays for shell users.

### Docs / notes to update

- `docs/notes/server-tools-skill.md` ("Where it runs", env details, "What proves
  it"), `docs/notes/skill-package.md` (peer runtime paragraph no longer
  `.gongga/skill/<hash>`), `docs/notes/server-remote.md` (grep for the old
  placement/protocol notes), `docs/notes/server-tools-mod.md` (PTC env description),
  `docs/notes/server-space.md` maybe.
- `scripts/remote_skill_selftest.sh`: update the old assertions for
  `<peer_home>/.gongga/skill/.../.ready` and `|gongga=.*/.gongga/skill/` to the new
  `<peer_home>/.gongga/skill-set/<key>/` layout (`.gongga-skill-set.json`,
  `gongga/gongga_skill.py`).
- **SPEC line ~307-308** says "A skill on a peer does not enter `ptc`." This design
  makes the PTC kernel import all session-reachable skills (including peer copies)
  from the set root. Agents may not edit SPEC without user permission: ask the user
  whether to update that sentence (or, if they want it kept, restrict the PTC set
  root to local-origin skills, which defeats most of the unification).

### Verification plan

From the worktree: `mbx build`, `mbx fmt --check`,
`comments-check --config comments-check.toml`,
`test-layout-check --config test-layout.toml`,
`bash scripts/skill_call_selftest.sh`, `session_skill_selftest.sh`,
`async_skill_selftest.sh`, `remote_skill_selftest.sh`,
`scripts/uv-python.sh scripts/ptc_selftest.py`, `bash scripts/skill_contract.sh`,
`bash scripts/python_check.sh`, `bash scripts/submodule_clean_check.sh`,
`bash scripts/git_check.sh`, and `bash scripts/ship.sh --check` after content
publish. Record `.dev/verify/<sha>-skill-env.json`.

Known expectations to watch:
- `ptc_selftest.py` reads `home/.ptc-environment.json` — still written because the
  local device root is `home` and `GONGGA_HOME=home` is passed to the script; the
  fixture skill edit → fingerprint change → new generation still holds.
- `ptc_selftest.py` cells call `gongga.connect()` — works locally because the local
  PTC channel env includes `ctx.env` and inherits the server process env
  (`GONGGA_KEY`/`GONGGA_HOME`/`GONGGA_HTTP`).
- `remote_skill_selftest.sh` expects no `GONGGA_*` home/HTTP leak in the peer skill
  env — the unified peer env stays minimal (`GONGGA_SKILL_LIB`, `PYTHONPATH`,
  `GONGGA_SKILL`, optional `GONGGA_SESSION`).
- First skill call / PTC start in a test builds the union env; local dev has uv and
  its cache; `file` project brings tree-sitter deps via uv cache.
- `ptc_selftest.py`'s `fixture_ptc`/`bare_ptc` live in `GONGGA_AGENTS_HOME/skills`
  (linked from the community dir); the `ship.rs` `machine_root()` fix puts them in
  the session skill set so the PTC set root contains them once the machine root is
  suppressed on peers (local keeps machine root, duplicates are skipped by module
  name).

## Next action

1. Sync worktree `ship` to content main (see state above), then implement content
   changes 1-5 and check with `scripts/ship.sh --dry-run`/`--check`; publish with
   `scripts/ship.sh -m "..."` when the code is ready (protocol stays 44 on both
   `ship/ship.toml` and `crates/server/ship.toml`).
2. Implement Rust changes (ship.rs machine_root, ToolContext fields, skill_env.rs,
   skill.rs runner, commands.rs effective list, channel.rs program override/env,
   exec.rs ptc route).
3. Update docs and `scripts/remote_skill_selftest.sh`; ask the user about the SPEC
   sentence.
4. Run the gates above, fix reds, write the verify record, commit on
   `feature/skill-env-unify`, merge to main.

## Implementation result

Content (published from `ship/` main, commit `a9f1e78`, protocol stays 44):
`ptc/__init__.py` `run_code(..., cwd: Optional[gongga_types.Path])` forwarded to
`exec`; `ptc/schema.json` regenerated (`cwd` is `string`/`x-type: path`);
`config.toml` `[[tool.ptc.parameters]] cwd` row and summary sentence;
`gongga_ptc_env.py` reads `GONGGA_UV` and reuses an existing
`<generations>/<fingerprint>-*` with an interpreter; `ptc/SKILL.md` updated.

Rust: `tools/skill_env.rs` added (device, set root, manifest sync, env build,
`ptc_kernel`); `tools/skill.rs::run_found` is one path for local and peer (package
check where it lives, `prepare(..., full = false)`, union env interpreter, the
package runs from its origin dir, `GONGGA_SKILL_LIB=<set root>/gongga`); removed
`Skills::run`/`run_remote`/`ensure_runtime`/`runtime_files`/`runtime_key`, `row`,
`bucket_of`; `commands.rs::skill_command` and `monitor.rs::drawn` build the list with
`skill_env::session_skills`; `ToolContext` gained `sessions` + `python_timeout`
(filled in `agent.rs`, `tool_cmd.rs`); `channel.rs::start` takes `program`, remote
env cleared by the caller not the channel; `exec.rs` routes `gongga-ptc(.cmd)` to
`skill_env::ptc_kernel` and passes the machine's env; `ship.rs::machine_root` reads
`agents::Roots::of().private` (honours `GONGGA_AGENTS_HOME`).

Docs: `server-tools-skill.md`, `skill-package.md`, `server-channel.md` updated;
new `docs/notes/server-skill-env.md` + README index.

Selftests updated: `remote_skill_selftest.sh` (skill-set layout assertions),
`skill_call_selftest.sh` (gongga copy path), `async_skill_selftest.sh` (scratch
content now carries the ptc project as its real layout does).

Verified (see `.dev/verify/<sha>-skill-env.json`): all gates exit 0, and a one-off
probe (copy of `remote_skill_selftest.sh` in `.dev`) ran `run_code` with
`cwd=remote://directpeer/<project>`: the kernel ran on the peer (cwd = peer project,
`gongga` imported from `<peer home>/.gongga/skill-set/<key>/gongga/`, peer project
skill importable, `<peer home>/.gongga/.ptc-environment.json` written).

Still open: SPEC.md line 308 (see "Open question for the user").
