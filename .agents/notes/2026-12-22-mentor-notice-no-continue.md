# Mentor context notice does not continue a turn

Date: 2026-12-22

## Requirement

A mentor is an archive: it answers questions, but a context-size notice must not
start work or open another model request. The notice still belongs in the
mentor's context so the next real question sees the measurement.

## Root cause

`Agent::maybe_notify_context` queues every context notice as an `inject` without
`continue`. The pending-task default is `continue=true`, so an idle recovery
starts a turn for a mentor notice. A running turn also treats the delivered row
as news and makes another request.

## Design

- A mentor notice is queued with `continue=false`; an ordinary context notice
  remains `continue=true`.
- `Store::deliver_pending` treats a context notice with `continue=false` as a
  terminal inject, like the existing context-only first prompt. It is ordered
  before ordinary inbox rows, written at the next step boundary, and ends the
  turn without another request.
- The durable `context_written` marker protects the no-request guarantee across
  a restart. An idle inbox sweep writes the notice without waking the mentor.
- The handoff-only keepalive mute and stale-checkpoint cleanup stay restricted
  to a context-only first prompt; a mentor measurement does not pretend to be a
  handoff.

## Verification

- `mbx build`: exit 0; `mbx[cache]: 4 hits, 15 misses, 7 bypassed`.
- `mbx test -p gongga-server agent::tests`: exit 0, 12 passed.
- `mbx test -p gongga-server commands::tests::a_message_to_a_session_with_no_prompt_row_is_its_first_prompt`: exit 0, 1 passed.
- `bash scripts/handoff_selftest.sh`: exit 0, 9 cases passed.
- `bash scripts/dream_selftest.sh`: exit 0, `PASS · dream · 52s · 0673c99d`.
- `comments-check --config comments-check.toml`: exit 0, no violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, `PASS 14 skill(s)`.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- Real server + fake LLM + real SQLite probe: exit 0. The active mentor
  notice ended after one request; a later question made one request; an ordinary
  notice still made two; idle recovery made zero. Evidence:
  `.dev/verify/0673c99d-mentor-notice.json`.

The probe restarts after setting `mentor_of` directly because `SessionHandle`
caches that flag; the production handoff path calls `sync_session` instead. No
Rust tests were added.

## Publication

No `ship/` content changed, so no content publication or protocol bump is
required.
