# 2026-12-21 — tui_live.py never deletes a home

User verdict: **不允许删home；不许有删除home这个操作**. A home is never deleted;
no other behaviour is changed.

## Observed, before the fix

Session 702 (`clear`) drove the real TUI from `scripts/tui_live.py` with
`--home C:/Users/17124/.gongga` at 19:53:58, 20:10:58 and 20:30:23, and without
`--keep-home`. At the top of every run the harness wiped `options.home` and
`options.client_home` unless they were kept. Those three runs deleted the live
home's `ship`, `version`, `outputs`, `bin`, `migrate` and the rest of its
runtime files; `gongga.db` and `server.key` stayed because the running server
held them.

After each wipe the agent tools answered `unknown command "exec"` (the
commands come from the content checkout that was gone). The next server start
saw no `version`, read it as 0, ran 0-to-20 against the version-20 schema, and
`5-to-6.py` failed with `no such column: seq`; with `ship` gone it logged
`ship validate failed; awaiting ship update` and cloned the content again.

No external attack: no Defender detection, and every disappearance follows a
harness wipe. (`~/.agents/gongga-agents.git` missing earlier in the day is a
separate, unexplained disappearance; session 545 re-cloned it at 13:51.)

## The fix

- `scripts/tui_live.py` no longer wipes `options.home` or
  `options.client_home`. The two `wipe(...)` operations are gone: an existing
  directory is reused, a missing one is created.
- `--keep-home` / `--keep-client` are removed: there is no wipe left for them
  to opt out of.
- `wipe()` stays only for `seed_ship_checkout` inside a home's own `ship`
  checkout; no code deletes a home.
- Module docstring: a home is never deleted.

## Verification

- `python -m py_compile scripts/tui_live.py`: exit 0.
- `Select-String 'wipe\(' scripts/tui_live.py`: only `def wipe` and the
  `seed_ship_checkout` call remain; no `wipe(options.home)` or
  `wipe(options.client_home)`.
- `main()` with a fake `run_live` (no server started), against scratch
  directories carrying `marker.txt` in both homes: exit 0, `run_live` called,
  both markers survived. Same call with brand-new home/client-home paths:
  exit 0, both directories created.
- CLI with `--home` / `--client-home` on scratch directories and missing
  binaries still exits 2 at the binary check as before.
- `python scripts/tui_live.py --list-scenarios --keep-home`: argparse refuses
  the unknown argument, exit 2; no `keep-home` / `keep-client` / `keep_home` /
  `keep_client` string remains in `scripts/tui_live.py`.
