# The live home now runs the protocol-50 build

2026-12-26, session `high toolcall error rate`, worktree
`.worktrees/tool-single-source` fast-forwarded to main `ded67803`.

## What was done

After `feature/cmd-answer` merged into main as `ded67803` (content main `f831799`,
protocol 50 both sides), the live home `C:/Users/17124/.gongga` — still running the
old `95d9e3de` build with content protocol 44 — was evolved to a build of `ded67803`.

- Gates on the worktree at `ded67803`: `cargo build`, `cargo fmt --check`,
  `comments-check`, `test-layout-check`, `submodule_clean_check`, `git_check`,
  `migrate_chain_check`, `skill_contract`, `ship.sh --check`, `cargo test -q -p
  gongga-server --lib` (52 passed), `python_check`, `server_dry_run_selftest` — all
  exit 0 (`.dev/verify/ded67803-main-50-gates.json`).
- `evolve stage` (`parts: ["server","ui"]`) built `ded67803bca4`; the first
  `evolve swap 20261226-063711` was refused in the successor's dry run (see below).
- After the user said `fix`, the home's ship `local` branch was rebased onto `f831799`
  and `evolve swap 20261226-063711` succeeded: old server 51152 → new server 13868
  (staged exe under `.dev/evolve-20261226-063711/`), new TUI 76268 and client 36744;
  old TUI 62564 stays as the console supervisor. The successor log says
  `resuming turns left pending by the last run resumed=2`.

## Why the first swap was refused

The live home's ship checkout is on its personal branch `local`, which had two
commits on top of the protocol-44 content main: `e860900` (`home: point ship url at
local content checkout`, appending `[ship] url = "C:/resource/gongga/ship"` to
`config/config.toml`) and `8219f28` (this machine's `disk_low_mb = 10240`). Content
main `f831799` rewrote the `config/config.toml` tail (declared tool rows lost their
`sentence` lines), so rebasing `e860900` conflicted.

`fork::rebase_personal` undoes a conflicted rebase and leaves the checkout where it
was: "a person resolves it when they are ready, never the server". The user
explicitly asked for the fix; the resolution keeps upstream's new tail and appends
the `[ship]` table after the last line; the `disk_low_mb`
hunk applies cleanly. `local` is now `22547e1` on `f831799`; the `main` mirror is
`f831799`; `protocol = 50`; the tree is clean and the TOML parses.

## Note for the next person

A home's personal `local` commits in `<home>/ship/config/config.toml` conflict
whenever upstream edits the same region; the server will not resolve them, and a
protocol bump that needs content updates will sit refused until someone rebases
`local` onto the new main. `git -C <home>/ship log --oneline <official>..local` is the
list to rebase.
