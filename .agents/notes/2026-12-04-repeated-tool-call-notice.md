# Repeated tool call notice

2026-12-04. User requested a harness response to repeated tool calls after `tui/mentor/11`
repeated one search command: do not interrupt the turn; inject a prompt after three
identical calls.

## Landed behavior

- A turn tracks consecutive tool calls by the same identity used for call memory:
  tool name plus exact arguments.
- Every third identical call queues one context-only harness notice for the next step
  boundary. The third call still runs and the turn continues.
- A different call resets the run. The counter is local to one turn.
- The pending inject carries `continue = false`, so it cannot wake an idle session if
  the turn ends before delivery.
- A `repeated_tool_call` event records the tool and consecutive count.

Files:
- `crates/server/src/agent.rs`
- `docs/notes/server-agent.md`

## Verification

Build sha: `9d9fc4ba`.

- `cargo build -p gongga-server`: PASS.
- Real-process probe: PASS. Three identical `exec` calls produced one inject at index
  13, one `repeated_tool_call` event, and the fourth provider request carried the notice;
  `turn_end` was `done` with answer `done after repeat notice`.
- Evidence: `.dev/verify/9d9fc4ba-repeated-tool-call.json`.
- Probe: `.dev/verify/repeated-tool-call/probe.sh`.
- `cargo fmt --check`: PASS.
- `test-layout-check --config test-layout.toml`: PASS, 0 violations.
- `bash scripts/skill_contract.sh`: PASS, 11 skills.
- `git diff --check`: PASS.

## Red gates and concurrent work

- Full `cargo build` remains blocked by the live TUI holding
  `target/debug/gongga-tui.exe` (`os error 5`). The user's live TUI was not killed.
- `comments-check --config comments-check.toml` remains red on the existing baseline:
  113 violations across 27 files. `agent.rs` has 7; the new one at `deliver_inbox` is
  from a concurrent change, and none of this feature's added comments is named.
- The checkout contains concurrent edits in `agent.rs`, `commands.rs`, `meta.rs`,
  `space.rs`, `store.rs`, and several notes. They were preserved and the feature was
  adapted to the current `deliver_inbox` / `deliver_pending` tuple shape.
- No `ship/` content changed, so `ship.sh --check` was not required. No handoff schema
  changed, so `handoff_selftest.sh` was not required.
- No commit or branch mutation was performed.
