# evolve visibility and the client-door regression (2026-12-25)

User report: "其他agent说无法evolve". Diagnosed against the live server.

- Regression culprit `cc86c3b5` (client watch filter): client door used
  `is_some_and` for body events, dropping session-less `Record`s (evolve,
  server_stop); the server uses `is_none_or` and forwards them. Bisected with
  `scripts/client_ui_evolve_selftest.sh` (green `ed9d22f7`, red `cc86c3b5`).
  Fixed to mirror the server.
- `events` implicit caller-session filter hid session-less rows from every
  session shell (agents read that as "log never advanced"). `events_after`
  gained `include_unscoped`; the implicit caller keeps harness-wide rows, an
  explicit `--session` excludes them.
- `request_evolve` now refuses a dead owner or a non-`gongga-tui` owner
  instead of a silent no-op.
- Open design: evolve requests are one-shot broadcasts; no replay on redial
  (`sync_session` resends transcript rows only). Not implemented; proposed.

Verification: client_ui_evolve_selftest PASS, evolve_selftest PASS (now with
owner-refusal and visibility scenarios), gates green.
