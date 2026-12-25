# GONGGA_CLI symmetry and local uv auto-install

Session `remote_skill_cmd`, branch `feature/gongga-cli-symmetry` in worktree
`.worktrees/remote-skill-cmd`. Status: implemented; all gates exit 0.

## Context (what is already on main, f5fce1cf)

- `feature/remote-gongga-cmd` is merged (`ce34bfbf`, merge `f5fce1cf`):
  peer skills and the peer PTC kernel get `GONGGA_HTTP` and `GONGGA_KEY` for the
  runner's loopback HTTP door, so `gongga.connect()` on a peer works. See
  `@file(.agents/notes/2026-12-25-remote-gongga-cmd.md)`.
- It did NOT set `GONGGA_CLI` for a peer. `GONGGA_CLI` is set only in the local server
  `base_env` (`crates/server/src/lib.rs` ~405) and points at `<home>/bin/gongga-cli`.
  The peer skill env is the explicit list in `crates/server/src/tools/skill.rs::run_found`
  (PYTHONPATH, GONGGA_SKILL_LIB, GONGGA_SKILL, GONGGA_SESSION, GONGGA_HTTP, GONGGA_KEY);
  `Op::Open` also clears inherited `GONGGA_*` when env is non-empty. So a peer skill that
  reads `$GONGGA_CLI` (handoff/dreamer `_command_layer`) gets "GONGGA_CLI is not set".
  `gongga_cli.py` is in the peer set root (`<GONGGA_SKILL_LIB>/gongga_cli.py`) and can be
  run directly with the environment interpreter, but the env var itself is absent.

## The approved symmetric design (user: "好，就按照对称的方案来， 改runner，本地也用同样的逻辑自动装uv")

The user pushed back on a bespoke peer launcher and on asymmetric uv handling. The
symmetric design to implement:

1. **Peer GONGGA_CLI is the local shim shape, copied.** Local: `crates/server/src/shell_command.rs`
   `command_in(home)` writes `<home>/bin/gongga-cli` (`#!/bin/sh`; `here=$(dirname "$0")`;
   `home=${GONGGA_HOME:-$here/..}`; `exec uv run --project "$home/<project>" python
   "$home/<contract>" "$@"`) and `<home>/bin/gongga-cli.cmd`; `command_in` returns
   `<home>/bin/gongga-cli` (no extension - same on Windows; `handoff._command_words`
   reads the `#!` via `_posix_script` to branch on Windows).
   Peer: write the same pair under the peer device root's `bin/` (`<peer home>/.gongga/bin`
   or wherever the device root's bin is chosen), from a shared/parameterized builder
   (not a new template). `GONGGA_CLI` points to the no-extension `.../bin/gongga-cli`
   on both platforms. Shim body: same `uv run --project <set root>/gongga python
   <set root>/gongga/gongga_cli.py "$@"`; `<set root>` is the peer skill set root
   (`GONGGA_SKILL_LIB` is `<set root>/gongga`). Push GONGGA_CLI in the peer env in
   `tools/skill.rs::run_found` and `tools/skill_env.rs::ptc_kernel`.
2. **Runner puts the managed uv directory on the child PATH.** `crates/server/src/remote/uv.rs`
   has the explicit Invariant "nothing is modified on PATH"; `locate()` does
   `which("uv")` -> candidate dirs -> download standalone to
   `<peer home>/.gongga/bin/uv(.exe)`, and does not add its directory to PATH. That is
   why the local shim text (`uv run ...`) could not be used on a peer. Fix is in the
   runner's `Op::Open` child env construction: prepend the uv directory (the directory
   of the path `uv::ensure` returns; normally `<peer home>/.gongga/bin`) to the child
   PATH, ahead of the inherited PATH (same shape as local `shell_command::path` puts
   `<home>/bin` first), Windows uses `std::env::join_paths`' separator, POSIX `:`.
   Only the child env, never the runner's own global env. Then the local `gongga-cli`
   shim text works on the peer and `gongga_skill.python_command`'s `shutil.which("uv")`
   works too.
3. **Local also uses the same auto-install logic for uv.** `crates/server/src/config.rs::detect_uv`
   today is just `which::which("uv").ok()` in a OnceLock: local requires uv preinstalled
   on PATH and has no download. The user said local should auto-install with the same
   logic as `remote::uv::ensure` (which first accepts a preinstalled uv on PATH, then
   candidates, then downloads the official standalone release, verifies sha256,
   checks `uv --version`, atomically renames it).
   Open implementation details (not decided in the conversation):
   - where the local managed uv lives: most symmetric is `<home>/bin/uv(.exe)`
     (local device root = home in skill_env; `<home>/bin` is already first on the
     local shell PATH via `shell_command::path`); remote's is `<peer home>/.gongga/bin`.
   - `detect_uv()` is synchronous and called from `Config::load` (config.rs ~846, 876),
     `migrate.rs`, `providers.rs`, `quota.rs`, `skill_env.rs`; an async download has to
     be arranged around that (e.g. an async ensure at startup in `lib.rs::run` after
     home is known / before `config_from(&args)`, then `detect_uv` checks the cached
     path; or move to a shared module). Need to inspect how to share `remote/uv.rs`'s
     download code (reqwest async; `remote::uv::ensure` takes a cache Mutex).

## Where to look (files)

- `crates/server/src/shell_command.rs` (local shim text; `command_in`, `sh`, `cmd`,
  `contract`, `project`).
- `crates/server/src/config.rs` `detect_uv` ~409-412, uses ~846/~876.
- `crates/server/src/remote/uv.rs` (`ensure`, `locate`, `managed`, `install`) and its
  module Invariant.
- `crates/server/src/remote/runner.rs` `open()` env/PATH handling (~line 220-330);
  `crates/server/src/tools/skill.rs::run_found` peer env block (~120-135);
  `crates/server/src/tools/skill_env.rs::ptc_kernel` peer env block (~766-790).
- docs: `docs/notes/server-remote.md` protocol 7 paragraph and uv paragraph (says
  "never edits PATH"), `docs/notes/server-skill-env.md`, `docs/notes/server-tools-skill.md`.

## Already answered (for continuity)

- Q: can remote call GONGGA_CLI? A: not via env today (GONGGA_CLI not in peer env / only
  local base_env / runner clears inherited GONGGA_*); `gongga.connect()` and direct
  `sys.executable <GONGGA_SKILL_LIB>/gongga_cli.py '<json>'` work.
- Q: is the peer launcher symmetric with local? A: no -- local uses `<home>/bin` shim
  pair + `uv run`, not absolute `prepared.python` launcher.
- Q: why not put remote uv in PATH? A: `remote/uv.rs` module Invariant says nothing
  modifies PATH; `locate` only reads `which` etc. This asymmetry is fixable in runner
  `Op::Open` child PATH.
- Q: is local uv copied to peer? A: no; local `detect_uv` = `which` only (requires
  preinstall); remote `uv::ensure` = `which` first, candidates, else downloads official
  standalone to `<peer home>/.gongga/bin/uv(.exe)`. Prior decision (note
  2026-12-25-remote-skill-cmd.md): runner auto-downloads when missing (per user).

## State / next action

- Implemented on `feature/gongga-cli-symmetry` from `15b41076`: `crates/server/src/uv.rs`
  is the shared find-or-fetch (the startup `uv::warm` runs before the config is read and
  `config::detect_uv` answers its path); the runner's `Op::Open` puts the uv directory
  first on the child PATH; `shell_command::peer_cli` and `skill_env::install_command`
  write `<device root>/bin/gongga-cli`, and the peer skill and PTC kernel environments
  push `GONGGA_CLI` (the kernel also gets `GONGGA_SKILL_LIB`); docs and
  `scripts/remote_skill_selftest.sh` updated (a peer `cli_call` function runs the shim).
- Verification: `.dev/verify/0c93403c-gongga-cli-symmetry.json` (all gates exit 0; merge 6e31e7f3).
