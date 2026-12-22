# handoff continue=false must end the keepalive chain

## Symptom

After a keepalive notice chooses `handoff(continue=false)`, the session receives
another keepalive notice. The handoff correctly opens no continuation turn, but
the turn that ran the handoff still arms the next keepalive timer.

## Root cause

A keepalive notice no longer mutes the session before delivery because the model
may instead continue its current work, which must re-arm the timer. Handoff then
empties the transcript and writes its note as `first_prompt=true` with
`continue=false`. `Store::append_user_conn` currently treats that row like every
other user-role row and clears `keepalive_handoff_at`; the turn epilogue then
calls `arm_keepalive` unconditionally.

## Approved fix

Treat a context-only first prompt as the terminal handoff context. In the same
SQLite transaction that writes the note, set `keepalive_handoff_at` instead of
clearing it. Cover both the idle `append_context` path and the busy
`deliver_pending` path. Ordinary delivered messages still clear the mute, so a
later user prompt starts a fresh chain.

Update the dream and handover design notes and extend the existing real-process
`dream_selftest.sh` scenario. Do not add Rust tests or change SPEC, schema, or the
content protocol.

## Verification

Build head: `34954168c446cabbae3da102b7879073a3fd103a`.

- `mbx build`: exit 0, 20.07s; `mbx[cache]: 0 hits, 1 misses, 4 not looked up, 5 incremental, 6 bypassed`.
- `mbx fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0, no violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 14 skills passed.
- `bash scripts/dream_selftest.sh -v`: exit 0, `PASS · dream · 49s · 34954168`.
- `bash scripts/handoff_selftest.sh`: exit 0, `FAILURES: none`.
- `bash scripts/keepalive_turn_selftest.sh -v`: exit 0, `PASS · keepalive-turn · 14s · 34954168`; observed newest-timer delta `3492ms`.
- `bash scripts/ship.sh --check`: exit 0, content and build both protocol 33, published.

The dream selftest cuts the transcript from tail to head, then sends the
context-only first prompt while the keepalive turn is still running. It observes
the note in SQLite, a non-NULL `keepalive_handoff_at`, no owed continuation turn,
no second notice across two cache windows, and a fresh chain after an ordinary
message. An earlier test invocation called the handoff package through the CLI,
which started a separate turn and did not reproduce the in-flight handoff path;
the final scenario exercises the same two server-visible effects directly.

No Rust tests were added or changed. The build reports only pre-existing warnings.
