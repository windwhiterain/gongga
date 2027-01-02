# animation-benchmark: protocol-7 server vs the old whiting_main runner

2026-12-26, session `remote_skill_cmd`, worktree `.worktrees/remote-payload-7`.

## The report

`run_benchmark_matrix.py` calls `server.new_session(... workspace cwd
remote://whiting_main//workspace)` and gets `remote "whiting_main" did not answer about
/workspace` before authoring starts. The benchmark's `authoring_isolation` also swaps
`/home/whting/.gongga/payload/55fd5abc83e5a289/gongga-runner` for a docker-exec wrapper.

## Reproduced

- `C:/Users/17124/.gongga/bin/gongga-runner.exe runner` greets
  `{"event":"hello","protocol":7,...,"http":{...}}`.
- `ssh whting@192.168.1.3 'timeout 3 .../55fd5abc83e5a289/gongga-runner runner </dev/null'`
  greets `{"event":"hello","protocol":5,"pid":111448}`.
- `gongga_cli list_paths remote://whiting_main//home/whting` → exit 1,
  `remote Some("whiting_main") did not list "/home/whting"`.
- `~/.gongga/payload` on whiting_main: `5` (Dec 6, 160 MB debug pair) and
  `55fd5abc83e5a289` (the Nov 22 bundle stamp; five files) — no `7`.
- `C:\resource\gongga\target\debug\gongga-runner.linux-x86_64.exe` and
  `gongga-relay.linux-x86_64.exe` do not exist (the build has no other-platform pair).
- server.log, 2026-12-25T15:31:35.907715Z:
  `WARN gongga_server::tools::channel: a channel could not be started ... why=remote
  whiting_main: this build cannot place itself on a linux/x86_64 peer:
  C:\resource\gongga\target\debug\gongga-runner.linux-x86_64.exe is not beside it, and
  this build carries no other platform's programs: install one made with --features remote`

## The cause chain

1. The gongga update moved the runner protocol 5 → 6 → 7 (38d8b8e2, ce34bfbf). whiting_main's
   configured runner (`remotes.toml`: `/home/whting/.gongga/payload/55fd5abc83e5a289/gongga-runner
   runner`) is a protocol-5 ELF. `remote::pick::runner` greets it, gets `ProtocolMismatch`,
   and is supposed to fall through to `place()`: names the payload by protocol
   (`<peer home>/.gongga/payload/7/`) and copies it.
2. `place()` cannot: `local_payload("linux/x86_64")` looks beside the running server's exe
   for `gongga-runner.linux-x86_64.exe` / `gongga-relay.linux-x86_64.exe` and neither is
   there (the dev build from `cargo build` carries no other-platform pair; only
   `scripts/build.sh --remote-only` makes it). It returns the “cannot place itself” error.
3. The callers that report this swallow it: `Space::stat` / `Space::list` end in
   `.ok()?`, so `check_placement` says only `did not answer about /workspace` — the real
   refusal is visible only in server.log. This is why the message looked like a dead peer.
4. The benchmark isolation path is still blocked after (2) is cured: its
   `benchmark/config.json` `authoring_isolation.runner_payload` is the old bundle-stamp
   dir `.../55fd5abc83e5a289`, so `isolated_authoring.prepare` copies that protocol-5
   runner into the container, and the wrapper greets protocol 5. The config's
   `original_runner` default is the same old path. It must point at the protocol-7 pair.

## Immediate repair performed (live machine, no source edit)

- In this worktree: `bash scripts/build.sh --remote-only --profile dev` →
  `target/payload/debug/gongga-runner.linux-x86_64.exe` 165794064 bytes
  sha256 58189d18de1ef0c0f3bda6938416f2445a511d19d78f04191a8b5966f9b7eee4;
  `gongga-relay.linux-x86_64.exe` 25615408 bytes
  sha256 94da3e593c7d5c9270725a87743fc538a724ffb78f00617a50a4d9f7046a5ca3.
- Copied both files to `C:\resource\gongga\target\debug\` (beside the live server exe,
  unchanged source). Then `gongga_cli list_paths remote://whiting_main//home/whting` →
  exit 0, 53 entries. server.log: `remote::pick: payload placed ... directory=
  /home/whting/.gongga/payload/7`; the peer now has `payload/7/gongga-runner` (165794064)
  and `payload/7/gongga-relay` (25615408).
- `~/.agents/remotes.toml` `[remotes.whiting_main].runner` was changed to
  `/home/whting/.gongga/payload/7/gongga-runner runner` and `update_remotes` ran (exit 0:
  "remotes re-read; the changed view was republished"): the next list_paths took 0.76 s
  (was 8.98 s including the one-time placement).
- The benchmark config was set (agent-animation working tree): `benchmark/config.json`
  `authoring_isolation.runner_payload` → `/home/whting/.gongga/payload/7`, plus
  `original_runner` → `/home/whting/.gongga/payload/7/gongga-runner runner`; and
  `scripts/isolated_authoring.py` no longer defaults to the old path: `runner_payload` is
  required and `original_runner` derives from it. `isolated_authoring.prepare` will now
  copy the protocol-7 runner/relay into the container.

## Gaps left in gongga (not fixed here)

- `evolve stage` copies `PROGRAMS` = server, client, tui, relay only. A successor server
  runs from `.dev/evolve-<stamp>/`, whose directory has no `gongga-runner(.exe)` and no
  cross pair → `local_payload` cannot answer after any evolve. This is another way the
  same refusal appears.
- The `gongga-bundle` crate's `remote` feature exists (`crates/bundle/Cargo.toml`
  `remote = []`, default off: `default = ["payload"]`). `crates/bundle/build.rs` passes
  `--local-only` to `scripts/build.sh` unless `CARGO_FEATURE_REMOTE` is set; with it the
  bundle embeds the other-platform runner and relay. But it is not in effect for this
  live server: `gongga-bundle` is not in the workspace `default-members` (plain `cargo
  build` never builds it), and the process is `C:\resource\gongga\target\debug\gongga-server.exe`,
  a plain server build whose directory has no pair. A bundle built with
  `--features remote` and installed would carry the pair. Our `scripts/build.sh
  --remote-only` call is the same build work that feature path performs (build.rs runs
  exactly this script when the feature is on). After every protocol bump the pair must
  still be rebuilt somehow: no default build path does it.
- `Space::stat` / `list` turn every failure into `None`; the "did not answer" line names
  an answer that never was. `Space::directory_exists` is the Result-shaped sibling that
  keeps the reason; `check_placement` should use it.

Not a candidate: a compatibility fallback (AGENTS.md forbids it), or an operator editing
`<home>/ship`.

## Follow-up: a non-bundle build producing the pair

`bash scripts/cross_payload.sh` is the existing non-bundle entry (a wrapper for
`scripts/build.sh --remote-only --target x86_64-unknown-linux-musl --out target`): it writes
`target/debug/gongga-runner.linux-x86_64.exe` and `gongga-relay.linux-x86_64.exe`, the names
`pick::local_payload` reads. Nothing in `cargo build` calls it. Options discussed: a
`gongga-server` cargo feature + build.rs that runs the same script (opt-in, but a build
script writing next to the binary is fragile); a default-members payload crate whose
build.rs makes every `cargo build` carry the pair (costs a cross compile on every build,
which is why the bundle `remote` feature is off); or no code and a protocol-bump gate that
runs `scripts/cross_payload.sh` and checks the pair exists.

## User verdict (2026-12-26)

"远端版本出问题要报错，要让调用者知道，然后调用者去跑cross-payload evolve。"

So: no automatic cross build in a normal build. When the remote runner is the wrong
version, the server must return that as an error the caller can read (not `did not answer
about ...`), and the error tells the caller to run the cross-payload evolve (build the
peer pair for this build from the checkout with scripts/build.sh --remote-only, then the
next pick places it into <peer home>/.gongga/payload/<protocol>/).

### The whole remote-sync repair flow (user, 2026-12-26)

Not a lone cross-payload build: the full flow must let the agent repair itself when it
meets the problem, from diagnosis through verification, and must name every step:

1. The failed remote call says `the endpoint's runner speaks protocol N, and this server
   speaks protocol M` (not `did not answer ...`), and tells the agent which remote and
   which repair flow to run (`list_remotes(check=True)` gives `server.usable=false, reason=
   protocol, peer_protocol, server_protocol`).
2. From the session's checkout: `scripts/build.sh --remote-only --target <peer triple>`
   (same as scripts/cross_payload.sh) writes `gongga-runner.<os>-<arch>.exe` and
   `gongga-relay.<os>-<arch>.exe` beside the server exe where `pick::local_payload`
   reads them.
3. Call any remote path once: `pick::runner` greets the configured runner, sees the
   mismatch, falls to `place()` and writes `<peer home>/.gongga/payload/<protocol>/`.
4. Set `[remotes.<name>].runner` to `<peer home>/.gongga/payload/<protocol>/gongga-runner
   runner`; `update_remotes`.
5. Verify: `list_remotes(check=True)` -> `server.usable=true`, `list_paths` exit 0;
   retry the original call. Every step is idempotent.

## Implemented (2026-12-26)

- `crates/server/src/remote/pick.rs::runner`: when `place()` fails after a refused
  configured runner, the error now carries the refusal (`the configured runner was
  refused first: ... speaks protocol 5 ... this server speaks protocol 7; then this
  build could not place its payload: ...`) instead of only the placement error;
  `local_payload`'s refusal names the remote-sync repair (`scripts/build.sh
  --remote-only`, remote skill "When the peer is behind").
- `crates/server/src/session.rs::list_paths`/`check_placement`: call
  `Space::directory_exists` on the error path so the real answer (protocol numbers
  included) reaches the caller instead of `did not answer about ...`.
- `docs/notes/server-remote.md`: the wrong-version refusal and the full caller repair
  flow recorded; `ship/skills/remote/SKILL.md` "When the peer is behind" now states
  the whole flow (confirm verdict -> build pair -> call to place -> set runner and
  update_remotes -> verify and retry), shipped as `ship` commit 581cbae.
- Gates run: cargo fmt --check 0, cargo build 0, comments-check 0, test-layout-check 0.
