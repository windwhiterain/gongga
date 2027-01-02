# `read` is not capped: no `max_output`, no notice, no cut

Date: 2026-12-26
Branch: `fix/read-exempt`
Worktree: `C:/resource/gongga/.worktrees/read-exempt`

## Symptom

`40749824` kept `read` under the universal cap: over it the cap cut the page to
whole lines (with `next`). That is still a constraint -- `max_output` (or the home
default) was the read page's budget -- and the user asked for `read` to be
exempt from `max_output` and the cap, like Claude Code's FileReadTool / DeepSeek
Harness's spill policy leave `read` out. Content 51 (`62d2f37`) described the
cut and `next`, which this correction retires.

## Change

- `crates/server/src/tools/laws.rs`: `max_output` sentence is notice-only again;
  added `laws::capped(cmd)` -- `cmd != "read"`.
- `crates/server/src/tools/mod.rs`:
  - `general_parameters` removes `max_output` from the offered schema when
    `!laws::capped(cmd)`, so `read` is offered no `max_output`;
  - `ToolRegistry::call` gives a non-capped tool cap `0`, so `read`'s answer is
    neither cut nor replaced by a notice; the other tools keep the one cap.
- `crates/server/src/tools/spill.rs`: restored to `e300c65c` (before `40749824`);
  `cut_page`, `python_lines` and the `next` field are gone.
- Content (protocol **52** on both sides, `ship/ship.toml` and
  `crates/server/ship.toml`), published as `a324e9b` on content main:
  - `ship/skills/file/__init__.py` `read` description: "A read is not capped:
    the page is what `offset` and `limit` ask for."
  - `ship/skills/file/SKILL.md`: the `## read` section says the same and names
    `first`, `returned`, `total_lines`, `whole`.
  - `ship/skills/file/schema.json` regenerated.
  - `ship/config/config.toml` `[tools]` comment says `read` is not capped.
- Docs: `docs/notes/server-tools-mod.md`, `docs/notes/server-config.md`.

## Verified

- `cargo build`: exit 0; `cargo fmt --check`: exit 0; `comments-check`: 0;
  `test-layout-check`: 0; `submodule_clean_check`, `git_check`,
  `skill_contract`, `migrate_chain_check`, `python_check`,
  `ship.sh --check` (`in agreement, and published`),
  `server_dry_run_selftest`: all exit 0.
- `bash scripts/max_output_selftest.sh`: `PASS - one cap, every call`.
- `bash scripts/tool_selftest.sh`: `PASS · 48s · 16fc66d9`.
- `bash scripts/evolve_selftest.sh`: `PASS · evolve · 115s · 16fc66d9`.
- Real turn on a disposable home (`.dev/read-exempt-check.sh`):
  - a 500-line / 23,500-byte file read with no `max_output`:
    `whole:true, returned:500, text_chars:23500`, no notice, no `next`;
  - the same read with `max_output: 1000`: identical whole page (ignored);
  - the session's stored tools head: `read: false`, `exec/edit/gongga_cli/ptc/wait/write: true`
    for offering `max_output`;
  - `offset:100, limit:50`: `first:100, returned:50, whole:false`, no notice.

## Pending

- Commit, merge to main, delete this branch and worktree.
- Live home still runs the protocol-50 build and old content; it needs an
  `evolve` to a protocol-52 build for the live read description/schema.
