# handoff continue=false stopped opening a continuation turn

## Symptom

`handoff(note, continue=false)` in a busy session archived and emptied the
transcript, wrote the note, and then still sent another model request. The user
reported this in session `pcg`.

## Root cause

`send_message(continue=false)` queued the handoff note as an inbox inject with
`first_prompt=true`. `Store::deliver_pending` appended that note at the next step
boundary, but `Agent::turn_inner` treated every delivered inbox row as a reason to
continue. The flag only prevented opening a new turn; it did not end the turn
already running the handoff.

## Fix

- `Store::deliver_pending` prioritizes a context-only first prompt, appends it,
  and returns `end_turn=true`.
- `Agent::turn_inner` ends with `Done` at that boundary, or in the
  `StepResult::Finished` branch, without another model request.
- The written note leaves a durable `context_written` marker in `pending_tasks`.
  A normal turn end deletes it; a resumable cancel keeps it with the turn row so
  the next start consumes the marker and ends without requesting. An idle inbox
  sweep clears the marker itself.
- Other operator rows stay pending. Context notices and live-compact asks made
  stale by the handoff reset are discarded with it.

## Verification

Build head: `daa8c0da` (dirty worktree).

Real server + fake LLM + real SQLite:

- Before the fix: the handoff turn made `2` model requests.
- After the fix, handoff phase: `requests=1`, `note_written=true`,
  `context_written markers=0`, `pending=0`, `mentors=1`.
- A manual follow-up message then made request `2` and ended with `pending=0`,
  proving the session remains usable.
- Crash-recovery state (note row plus `turn` row plus `context_written` marker):
  after a real server restart, `requests=0`, `pending=0`, `marker=0`, and the
  note row remained.

Commands:

- `cargo build -p gongga-server`: exit 0.
- `cargo fmt --check`: exit 0.
- `git diff --check`: exit 0.
- `bash scripts/handoff_selftest.sh`: PASS, no failures.
- `cargo test -p gongga-server commands::tests::a_message_to_a_session_with_no_prompt_row_is_its_first_prompt`: 1 passed.
- `test-layout-check --config test-layout.toml`: 0 violations.
- `bash scripts/skill_contract.sh`: PASS, 11 skills.
- `comments-check` on changed Rust files against HEAD: no new violations.
  `agent.rs` 6 before/after, `store.rs` 2 before/after, `commands.rs` 0 before/after.
  The full-tree check remains red on pre-existing violations.

## Gates that did not pass

- Full `cargo build`: exit 101 because Windows would not replace
  `target/debug/gongga-tui.exe` (`os error 5`); the file is held by a running TUI.
  No user process was killed. The server-only build passed.
- `bash scripts/dream_selftest.sh`: exit 1. The script still uses the removed flat
  `set_session` arguments (`keep_alive`, `model`, `cache_tier`) instead of the
  current required `config` object, so its session was never created and the
  downstream scenarios failed. This is a stale selftest, not a regression from
  the handoff change.

No Rust tests were added.
