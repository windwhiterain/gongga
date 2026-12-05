# Mentor handoff flag

Date: 2026-12-05

## Requirement

- A mentor session must be told that it is now a mentor and must only answer questions.
- A mentor session must refuse `handoff`: its transcript is already the archive.

## Design

- `sessions.mentor_of` is the existing persistent mentor flag described by `SPEC.md`; no second boolean is introduced.
- `handoff()` reads the caller's `mentor_of` before writing. A non-NULL value is refused with `a mentor cannot hand off`.
- A successful handoff appends one `inject` row to the mentor in the same transaction as the archive and source cut. The row says the mentor must only answer questions and must not work or hand off. It does not start a mentor turn.
- The in-flight handoff call still receives its closing `tool_result`, followed by the mentor role injection.
- The handoff guide and existing Python tests describe and verify both behaviors.

## Verification

- `python ship/skills/handoff/test_handoff.py --schema-source crates/server/src/store.rs`: exit 0, 7 tests passed.
- `python skills/handoff/test_handoff.py` from `ship/`: exit 0, 7 tests passed against the standalone fixture.
- `bash scripts/handoff_selftest.sh`: exit 0, 7 tests passed.
- `mbx build`: exit 0; `mbx[cache]: 213 hits, 47 misses, 1 not looked up, 70 bypassed`.
- `mbx fmt --check`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, `PASS 12 skill(s)`.
- `comments-check --config comments-check.toml`: exit 1 on the unchanged baseline, reporting 132 existing violations across Rust files; none are in this content-only change.
- `bash scripts/ship.sh --check`: exit 0, protocol 23 agrees and the commit is published.

## Publication

- Content commit: `12d932097597abae6aab4a3f6d94892bcdacf9db` (`handoff: make mentors answer-only`).
- Official `gongga-ship` `main`: `12d932097597abae6aab4a3f6d94892bcdacf9db`.
- The running server installs this content at its next start, as required by the content publication protocol.
