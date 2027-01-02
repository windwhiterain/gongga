# A step is named by its row, not by a seq it predicted

Date: 2026-12-02
Branch: `fix/step-no-start-seq`, merged to main at `282fb45d`
Content: `73d7cde` on `gongga-ship` main, published

## User verdict

- `seq` is a seq of a row; a step has no `start_seq`. Do not store one.
- Fix the user's TUI first.

## Failure

`~/.gongga/server.log` 21:57:11, session `tui`: `failed to opening a step: UNIQUE constraint
failed: steps.session_id, steps.turn, steps.step, steps.start_seq`. The refused key was
`(533, 8, 6, 487)`; a row with that key was already there, backfilled by `9-to-10.py`.
`turn` restarts with the server, `step` restarts with each turn, and `start_seq` was
`MAX(seq) + 1`, computed again once rows were removed.

## Change

- `steps` loses `start_seq` and the `UNIQUE` that held it; `steps_one_incomplete` stays.
- `begin_step` inserts `(session_id, turn, step, completed, created_at)`.
- `repair_step_conn` selects a step's rows by the label they carry (`messages.turn`,
  `messages.step`, and the same two on `drafts`), not by a seq range. The in-range
  backfill of `turn`/`step` from `display` is gone with the range: a row the step wrote
  already carries both.
- `migrate::VERSION` is 13; `12-to-13.py` rebuilds the table.
- `docs/notes/server-store.md` records the changed scope: a later run with the same label
  also sees the earlier run's rows, which is safe because a completed step holds no row a
  repair changes.

## Verification

- `cargo build`: pass. `cargo fmt --check`: pass. `skill_contract.sh`: PASS.
  `test-layout-check`: 0 violations. `comments-check`: whole tree baseline-red; `store.rs`
  and `migrate.rs` are not among the violating files.
- A copy of the real database (955 MB): `10-to-11`, `11-to-12`, `12-to-13` exit 0; 27,990
  rows before and after the rebuild; a second `12-to-13` run exits 0 and changes nothing.
- On the copy, session 557 opened step `(turn 8, step 6)`, completed it and opened it again:
  two rows, no refusal.
- Not yet observed: a real server on a migrated home. The user's TUI runs from
  `C:\resource\gongga\target\debug`, which needs a rebuild after the TUI closes.
