# A reference is read where its call ran, and a miss is told

Date: 2026-12-28
Branch: `feature/printed-refs`

## What the benchmark session showed

Session `agent-animation/benchmark/matrix/20261228T051131/kimi-k3.2-flash/bro-storyboard`
(`kimi-coding/k3.2-flash`, standing on peer `bench-…`, cwd `/workspace`) wrote three
kinds of `@multimodal(...)` in tool output:

- `remote://bench-…/workspace/…` (one slash -- a relative tail): refused silently, the
  text left as it was;
- `exec` printing a bare `/workspace/…`: **not attached**, although the `exec` ran on
  that peer -- `Specd::machine` fell back to `row.machine` (`Side::Local`), so the
  bare path was looked for on this machine;
- `show` printing `remote://bench-…//workspace/…`: attached.

The session's own reasoning read the first two as "the harness does not expand
@multimodal".

## What changed

- `crates/server/src/tools/mod.rs`: `Printed { remote: Option<String>, dir: PathBuf }`
  replaces `Machine` as "where this call ran"; `Tool::printed` / `Cmd::printed` /
  `ToolSet::printed_of`. The default is the session's own machine and directory.
  `Side::machine` went with its last caller.
- `crates/server/src/tools/exec.rs`: `ExecTool::printed` answers the channel's own
  recorded machine and directory for an existing channel, the command route's home
  for `gongga_cli`, and `channel_directory(cwd, …)` for a start -- the same reading
  the start uses (`channel_named` is one helper for both). `Forward::printed` reads a
  stated `cwd`, which is `ptc`'s `run_code`.
- `crates/server/src/agent.rs` `attach_references`: reads on the printed space and
  directory, validates a prefixed spelling through `space::stated` (so a relative
  tail gets its "Did you mean `remote://p//abs`?" sentence), resolves a named peer
  through the session manager (no silent fallback to the session's own), and returns
  notes: a reference that became no attachment is said in the same wire text the
  model reads, wrapped in `<harness>`. `meta::names_a_path` keeps prose about the
  spelling (`@multimodal(<path>)`, `@multimodal(...)`) silent.
- `ship/skills/multimodal/__init__.py` + `SKILL.md`: `show` verifies a remote file
  too (`space.stat` + `read_bytes(limit=32)` through the runner), so a wrong name on
  a peer is reported on stderr and prints no reference.

## Verification

- `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `scripts/git_check.sh`, `scripts/submodule_clean_check.sh`: exit 0.
- `scripts/prompt_selftest.sh` with the worktree binary: PASS.
- Throwaway servers (deleted): a tool result echoing four references attached the
  readable PNG (`attachments: [(…/shot.png, image/png)]`); the wire text carried
  `<harness>@multimodal(remote://nosuchpeer/x.png) was not attached: … Did you mean
  \`remote://nosuchpeer//x.png\`? …` and `… remote://local/C:/no/such/file.png was not
  attached: nothing readable at C:/no/such/file.png on this machine`; `@multimodal(<path>)`
  got no note.
- Remote `show` against peer `whiting_main` (192.168.1.3): an existing file printed
  `@multimodal(remote://whiting_main//tmp/printed-refs-check/shot.png)`; a missing one
  answered `cannot read nope.png: no file at /tmp/printed-refs-check/nope.png on
  remote whiting_main` and printed no reference.

## Not run

- `scripts/remote_meta_selftest.sh`: its peer (the first `[remotes.*]`, `lichen-vm`) is
  unreachable from here (ssh: connection timed out); the peer checks above were made
  against `whiting_main` instead.
