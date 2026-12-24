# lazy-client (2026-12-24)

User report: TUI extremely slow creating sessions and loading messages, worse with
many concurrent sessions; attributed to recent link recognition/path probing
(c0d10def) and a client that is not lazy. User directives:

1. The client subscribes only to what it renders; accepts nothing else.
2. The client parses only what it renders; the rest is cheap local state sync.
3. `server就要过滤，流量要minimal` — filtering lives in the server, traffic minimal.
4. `link是内容决定的，跟排版有什么关系` — links are decided by content; layout only
   projects them.

## What landed (branch feature/lazy-client)

- Protocol 8: `ClientMessage::Watch { sessions }`; `Event::is_body`; per-connection
  stream counter (greeting cursor 0); server forwards bodies only for watched
  sessions, state always; `Lagged` burns a local number so loss still holes.
- `ConnStream.seen` initialized at subscribe (pre-subscribe deltas never arrive);
  snapshot `as_of` translated onto the connection counter via `local_as_of`
  (Notify catch-up). The first version waited for deltas that never come and hung
  every command behind the first fill on an idle server — fixed and observed.
- Client door in `handle_delta` refuses unshown bodies after the cursor steps;
  runtime states the watch after every step/greeting; one-shot CLI states its
  session (or all listed) before its command. Bridge needs no watch (it consumes
  roster + its own command rows only).
- TUI links: `body_content` byte intervals recognized once per content arrival /
  place change (`content_links`, `LinkCache` per pass); `layout` wraps and projects
  (`project_ranges[_from]`), never probes; append re-recognizes only the growing
  tail; fitted document rows recognized at arrival (`fit_document`); resize only
  projects; `set_link_places` diffs per window so a new session re-recognizes
  nothing old. Fixes the wrapped-token split as a side effect.
- SPEC `## Client` / `## Server Client Connection` updated (user-approved design);
  notes: tui-links, protocol-message, server-net, client-lib, client-runtime.

## Evidence

`.dev/verify/f150d94e-watch.json` (phase 1 gates + observation). Phase 2:
comments-check/test-layout/build green; `tui_live.py --scenario single-stream`
PASS (45 smooth frames); `.dev/watch-probe/observe.sh` PASS 7/7 with real daemons:
showing daemon draws bodies, silent daemon gets zero body frames, live roster
deltas reach both, turn end observed.

## Pre-existing failures found (NOT this change; reproduced on base ed9d22f7)

- `head_refill_selftest`, `multi_client_selftest`, `client_notice_selftest`: pass
  the UDP port as `--server`, which the HTTP-door CLI reads as GONGGA_HTTP →
  refused. Scripts predate the HTTP door (4d2ec479).
- `async_skill_selftest`: `dial_ready` imports gongga from `ship/skills/gongga`
  but its staged content puts the module in `ship/python`.
- `tui_live.py --scenario two-sessions`: fails on base too (base: `expect [main]`
  timeout, client status stuck at 0 session(s) while the server creates sessions;
  this build: gets further, `expect [peer]` timeout, TUI repaints stop mid-run
  while input still flows). Headless daemon roster delivery works (observe PASS),
  so the defect is in the TUI/ConPTY path — likely the user's felt "new session
  never shows" symptom, separate from the parse/probe storm. Asked user whether
  to pursue it next.

## Environment caution

Selftests must run with the harness env scrubbed (GONGGA_HOME/HTTP/SERVER/SESSION/
KEY...): the session shell carries the live home's values. One probe forgot and
dialed the live server's /hello (read-only, refused wrong key, no writes).