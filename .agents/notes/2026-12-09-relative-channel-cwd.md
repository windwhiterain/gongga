# Relative channel cwd

2026-12-09. The user reported `toolcall`'s measurement that a relative `cwd` failed,
and settled the rule: **a relative path is relative to the session's cwd, with no
other base directory**.

`exec` validated a bare relative directory against the server's working directory,
then wrote it unchanged into the relay's `cmd`. The relay starts under
`<home>/channels`, so it resolved the same spelling against a different directory.
The live measurement was `cwd: docs` -> relay `os error 267`, while
`cwd: C:/resource/gongga/docs` -> `/c/resource/gongga/docs`, exit 0.

`new_channel` had the same unplaced path. Both now call `tools::channel_directory`,
which resolves a relative directory against the session cwd before validation and
before the relay command is written. A relative path on the session's peer is joined
in that peer's spelling. `space::stated` still refuses a relative tail carrying an
explicit `remote://` prefix, as SPEC requires.

No Rust test was added. Verification used a real server in a temporary home and
real channels, then removed them.

## Verification

`cargo build`, `cargo fmt --check`, `test-layout-check`, and `skill_contract.sh` all
exited 0. The focused existing subsets `cargo test -p gongga-server tools::tests`
(10 tests) and `commands::tests` (1 test) exited 0.

The real-process scenario used a fresh temporary home, a kernel-assigned port, an
explicit key, and a session cwd containing `docs/`. `exec` with `cwd: docs` ran
`pwd` in that directory. `new_channel` with the same relative cwd wrote the absolute
session-relative directory into its relay `cmd`. A missing relative directory was
refused before spawn. Verdict: PASS, exit 0.

`comments-check --config comments-check.toml` exited 1 on the checkout's existing
baseline (153 violations across 36 files). Focused checks found no new violation in
`tools/exec.rs` or `space.rs`; the reported sections in `tools/mod.rs` and
`commands.rs` are outside this change.
