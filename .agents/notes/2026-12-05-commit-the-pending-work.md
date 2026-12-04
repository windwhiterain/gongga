# The pending work of 2026-12-04, committed in pieces

Session `commit`, in the main checkout `C:\resource\gongga`. The tree held the work of
several sessions at once. It went in as one commit per piece, by hunk where two pieces
shared `agent.rs` and `docs/notes/server-agent.md`.

## The pieces

| commit | what |
| --- | --- |
| `f8fe695f` | `handoff(continue=false)` ends the running turn at the next boundary (store, commands, agent) |
| `51bf9f89` | a planned file is capped at `[tools] max_output_chars` (meta, space, agent) |
| `8c96bcdf` | three identical tool calls in a row queue a notice (agent) |
| `52f8a364` | AGENTS.md loses its empty Disk low heading; SPEC.md wording |
| `b9ad9fad` | the file skill states no cwd (`docs/notes/server-space.md`) |
| `0363171f` `3669feaf` `0aa27422` | three notes, one each |
| `9ba23a2c` | `scripts/target_managed_check.sh`; its header now names the AGENTS.md section that exists (`mbx 缓存`) |
| `0b30ea36` | local output leaves the index and is ignored |

`a3ba8af5` (session mode, the exec setup documents) landed from another session while
this was being read, so the exec documents are not among these.

## What stopped being tracked

Nothing refers to any of them. All stay in history at the commits named.

- `.dev-build.log` (`e89fc3c7`): a build log. Ignored as `*.log`.
- `.patch4.py`, `.patch6.py` (`d8b96efd`, `6eccfe02`): one-off edit scripts whose edits
  are long applied. Ignored as `/.patch*.py`.
- `.agents/notes/all-tasks.txt`, `live-20min.txt`, `raw-windows.txt` (`e89fc3c7`): captured
  window lists, the last of the captures that commit swept in. Ignored as
  `/.agents/notes/*.txt`.
- `crate` (`7d6b71b8`): an empty file at the root. Deleted, no rule: it is not a kind.
- `.agents/notes/classify.py` (`924df74f`): a one-off query with the live home's path in
  it. Deleted, no rule: a `.ps1` beside a note is kept when it has a reason to exist.

`.vscode/settings.json`, `.zed/settings.json` and `.cargo/config.toml` are content
(`18af0914`) and stay.

## Gates, at `8e9ffffc`

`8e9ffffc` is `0b30ea36` plus another session's `docs/notes/git-workflow.md`.

- `mbx build`: **exit 101**, and not for the code. bridge, client, protocol, relay,
  server, tui and webui compiled and linked (`target/debug/build/<crate>/<hash>/out/`,
  00:18); cargo then failed to remove `target\debug\gongga-tui.exe` (os error 5), which
  the live TUI runs from (pid 11076, started 23:53).
- `mbx fmt --check`: exit 0.
- `test-layout-check --config test-layout.toml`: 0 violations.
- `comments-check --config comments-check.toml`: 124 violations, and the baseline
  (`84116cae`) is the same 124 -- none added, none removed. `agent.rs` 6, `commands.rs` 4,
  `store.rs` 2, `meta.rs` and `space.rs` 0, before and after.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/handoff_selftest.sh`: PASS, no failures.
- `bash scripts/ship.sh --check`: exit 0.
- `mbx test -p gongga-server --lib -- agent::tests commands::tests`: 13 passed.
- No warning names a file these commits touch; the 36 in the server lib are in code
  they leave alone.

## Not run

- The process-level selftests for the three pieces (`meta_selftest`, `max_output_selftest`).
  A fresh test home now starts its sessions in `no-del-home` (`a3ba8af5`), and a channel
  there reaches the exec setup, whose UAC lands on the operator's desktop. The real-process
  evidence for the notice and for the handoff fix is in their own notes; the planned-file
  cap has no note of its own.
- `f8fe695f` and `51bf9f89` were not built on their own. Each names only what `HEAD`
  already had (`add_pending_task`, `tools.max_output_chars`) or what its own hunks define.

## Worth knowing

- The two checkers were gone: `.cargo` went with the profile incident
  (`2026-12-04-deleted-profile-remove-item.md`). The install line in `AGENTS.md` fails
  here as written, because the global `url.git@github.com:.insteadOf` sends cargo's own
  fetch over SSH and libgit2 has no credentials in a session. This works:
  `mbx install --config net.git-fetch-with-cli=true --git <url> <name> --locked`.
- These commits were made directly on `main`, in the checkout that held the changes.
  `docs/notes/git-workflow.md` asks for a feature branch and a merge. Not rewritten:
  merges from other sessions already sit on top.
