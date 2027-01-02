# HTTP cmd door — landing plan (PTC transport)

Status: design, awaiting approval to implement Phase 1. Direction approved by the user
("好", 2026-12-22): cmds are RPC over HTTP; the reliable UDP channel stays only for state
sync. Research and the A/B/C analysis: `ptc-uv-python-research.md`.

## Decisive facts (verified this session)

- A skill's uv process ALWAYS runs on the server's machine: `let at = ctx.dir(Machine::Local)`
  with the comment "The contract and the package are this machine's files, whatever machine
  the session works on" (`crates/server/src/tools/skill.rs:73-75`). So every skill call —
  `gongga.py`'s designed consumer — is local; the CLI runs beside the server. Hence all
  `gongga.py` callers are local and Phase 1 can retire the Python UDP transport for them.
  The only remote cmd caller is the Rust UI client (Phase 2).
- Shared dispatch seam: `dispatch(d: &Dispatch, cmd: &protocol::Cmd, origin: &Origin) ->
  Outcome` (`commands.rs:2096`); `Outcome { ok, message, data, events }` (`commands.rs:503`).
  Storage happens in dispatch, so "everything must store and send" is transport-independent.
- UDP serve: `net::serve(cfg, socket, dispatch, bus)` (`net.rs:152`), awaited at `lib.rs:738`;
  bind at `lib.rs:708`. An HTTP serve task spawns beside it, sharing `dispatch` + `bus`.
- `Origin::Client { label, peer, session, parent }` (`commands.rs:83`); the session is read
  from the caller's env (the `ClientInfo` invariant). Key: `cfg.home/server.key`,
  `key_matches` (`net.rs:662`). Catalog: `Dispatch::catalog()` (`commands.rs:2266`) /
  `catalog_value` (`commands.rs:4869`); an unauthenticated peer must not see it (`net.rs:291`).
- `Config.bind` (`config.rs:116`; `GONGGA_BIND` / `file.server.bind`). `base_env`
  `GONGGA_SERVER = cfg.bind` (`lib.rs:344`).
- HTTP server wheels mostly in `Cargo.lock` via `reqwest`: `hyper` 1.12, `hyper-util`,
  `http`, `http-body`, `http-body-util`, `tokio`. Add `hyper`/`hyper-util`/`http-body-util`
  as direct server deps. Caveat (measured): hyper's mandatory `server` feature pulls
  `httpdate` 1.0.4, which was not previously locked — one small new transitive wheel, not
  zero. HTTP/2 (`h2`) is not enabled.
  No HTTP server exists in the workspace today.
- Protocol is 36 in both `ship/ship.toml:126` and `crates/server/ship.toml:99`.

## Wire (HTTP/1.1)

- `POST /cmd`: headers `Authorization: Bearer <key>`, `X-Gongga-Session: <caller>`,
  `X-Gongga-Label: <name/pid>`; body `{name, args, skill}`. Response `200` +
  `Reply {ok, message, data}`. A refusal is `ok:false` with the server's own words (a result,
  not a transport error). Wrong key = `401`; malformed request = `400`.
- `GET /hello`: key-gated; returns the catalog + server info (the greeting's catalog half).
  No session list / deltas — that is the sync stream's job.
- Streaming cmd output (exec's ToolStream): chunked transfer, one JSON event per chunk, the
  final chunk the Reply. [open: chunked vs SSE]
- Events/deltas stay on UDP. Harness-state writes go through UDP's `persist_command`,
  which stores their trajectory rows and publishes the corresponding bus events. A read
  command's `Outcome.events` are its answer rows, not state deltas: HTTP returns them in
  `rows: [{index, event}]` and never publishes them. HTTP is pull-only; the cmd door pushes
  nothing unsolicited.
- Keep-alive reuses one TCP connection across calls; no liveness contract; silence is
  harmless, so a blocking single-threaded client is correct by construction.

## Phase 1 — local HTTP cmd door + gongga.py HTTP + PTC

1. `crates/server/src/net_http.rs`: `serve_http(cfg, dispatch, bus)` on hyper + hyper-util
   over tokio, bound to loopback. Routes `POST /cmd`, `GET /hello`. Build `Cmd` +
   `Origin::Client` from headers/body, call `dispatch`, persist harness-state writes
   through UDP's `persist_command`, and serialize `Outcome` to
   `{ok, message, data, rows}`; read rows stay local to the HTTP answer. Every
   failure is a response/refusal — no unwrap/panic. No new timeout/cap: reuse dispatch's
   `COMMAND_TIMEOUT`.
2. `config.rs`: `Config.http_bind` + `FileConfig.server.http_bind` + `GONGGA_HTTP_BIND`.
   Default loopback. [open: fixed vs kernel-assigned port; publish in server.lock + env]
3. `lib.rs`: bind the HTTP listener beside `net::bind_address` (:708), spawn `serve_http`
   beside `net::serve` (:738); add `GONGGA_HTTP` to `base_env` (:343); publish the endpoint
   in `server.lock` / `instance`.
4. `gongga.py`: a stdlib `http.client` client reading `GONGGA_HTTP` + key + `GONGGA_SESSION`.
   `connect()` -> HTTPConnection; `call()` -> `POST /cmd`; catalog from `/hello`. The
   `server.<cmd>` / `server.call` API is unchanged; zero third-party deps. The UDP hand-copy
   retires (all callers local).
5. PTC content: `ship/skills/ptc` uv project REPL driver + `[channel.ptc]` preset +
   `gongga-ptc` shim (per the research note's framing/launcher design). `import gongga` is
   now HTTP. Skill projects editable-installed into the PTC venv.
6. Protocol 36 -> 37 in both `ship.toml` (a new required endpoint/env an old build cannot
   read). Content + build step together; `scripts/ship.sh -m` + `--check`.

## Phase 2 — remote + UI client split (the full destination)

- HTTP endpoint network-reachable (bind like UDP); a remote UI client's cmds = HTTP POST;
  deltas still UDP.
- Rust UI client refactor (`client/src/lib.rs:2795`, `ClientMessage::Command`): cmds via
  HTTP, sync via UDP; correlate its cmd echoes with the event stream by cmd id.
- A peer-side channel program importing `gongga` reaches the server via remote HTTP. The
  UDP cmd door retires (clean cutover, no compatibility fallback).

## Verification (L3, shape of handoff_selftest.sh)

Temp home + session doorplate, kernel-assigned port, explicit key, scrubbed env; one server
lifetime, scenarios:
- `/hello` returns the catalog only with the right key; wrong key refused.
- `POST /cmd` native `set_state` and a skill call (`skill=...`, function `add`) answer
  as Replies; the skill call answers as the session.
- A harness-state write is stored and readable through `get_trajectory`; the read's rows
  are returned in the HTTP response rather than broadcast.
- `gongga.connect()` over HTTP as the session; `ls_skill` rows.
- PTC: a cell, namespace persistence, import a fixture skill, an error cell keeps serving.
- exec streaming over chunked; a wait-cut leaves the cell running and answers via notice.
- a replica UDP client still sees the cmd's events (sync unchanged).
Evidence: exit codes, real frames, real sqlite rows. Content via `scripts/ship.sh -m` +
`--check`; protocol bump only because an old build cannot read the new endpoint/env.

## Open decisions (need the user)

1. Scope: Phase 1 only first (recommended), Phase 2 later?
2. Streaming: chunked vs SSE.
3. HTTP port: fixed vs kernel-assigned; publication (server.lock / env).
4. PTC venv scope + dependency-conflict policy (research note's open questions).

## Execution

Per `subagent/config`: dispatch worker subagents for the atomic pieces (net_http.rs;
config + lib wiring; gongga.py; PTC content), an explorer for any remaining read-only fact;
review each against this plan and the gates. No Rust tests; no panicking code; no
compatibility fallback; no new limits/budgets.

## Implementation status

Defaults approved by the user ("好"): Phase 1 first; streaming = chunked; HTTP port =
kernel-assigned, published via `server.http` + `GONGGA_HTTP`; PTC venv per-home shared with
conflicting skills reported unavailable.

- Piece 1 (server-side HTTP cmd door) DONE and reviewed: commit `4d2ec479` on `feature/ptc`
  (worker `ptc/http-door`). `net_http.rs` + config/instance/lib/net wiring; key-gated
  `/hello` + `/cmd`; harness-state writes via UDP's `persist_command` (stored + broadcast),
  read answer-rows returned in `rows`, never broadcast; `command_id` from an `AtomicU64`
  starting at `1<<63` to avoid UDP call_id collision. Endpoint in `server.http` +
  `GONGGA_HTTP` (server.lock stays pid-only). Gates exit 0: cargo build, cargo fmt --check,
  comments-check, test-layout-check, submodule_clean_check, skill_contract, git_check; a real
  temp-home curl probe (401/400/200, stored write readable via get_trajectory, read rows
  returned, skill call as the session) with full cleanup. Caveat: `httpdate` is a new wheel.
- Checkpoint merge to main DEFERRED: the main checkout holds another session's uncommitted
  WIP (AGENTS.md, scripts/*, untracked cmd_result); merging would disturb it. Work is safe on
  `feature/ptc`; merge + squash when main is clean / the feature is complete.
- Piece 2 (gongga.py -> stdlib HTTP client) DONE by worker `ptc/gongga-http`, committed in the
  nested `ship` source repo as `020d618` (detached, UNPUBLISHED; no protocol bump, no merge).
  `gongga.py` is HTTP-only (`http.client`, zero deps); `sessions`/`pump` removed;
  `subagent._published` calls `ls_session`; `gongga_cli.py` prints an HTTP-era `cmd_result`
  frame; `remote/_remote.py` no longer imports the removed `gongga._event`. Real temp-home
  probe exit 0 (connect/catalog, new_session, ls_skill, skill self_config, direct self_config,
  CLI). Gates exit 0: cargo build/fmt, comments-check, test-layout, submodule_clean,
  skill_contract; `ship.sh --check` exit 1 (expected: publication deferred, detached WIP, stale
  main).
- INCIDENT (worker probe, recorded honestly): one intermediate probe's cleanup matcher used
  PowerShell's automatic `$home` variable (the user profile), matched unrelated process command
  lines, and issued `taskkill /T` at them before terminating itself. The live server pid 38532
  survived and answers (verified read-only). The full impact on other processes cannot be
  determined from the available evidence. All later cleanup used an exact-home match plus a
  `gongga-server.exe` name filter and killed only the pid the home's `server.lock` names.
- REVIEW FINDING (regression, parent): `ls_session` returns a sparse row (name/status/model/cwd/
  context_limit/thinking_effort/timestamps), but `config_of_session` needs the full published row
  (`config` incl. `subagent_config`, `remote`, `cache_tier`, `dream`, `live_compact`). So
  `self_config` / `new_configured_subagent` lose those fields for configured sessions. Cause: the
  brief said "use ls_session" without checking its row shape. Disposition (user): `ls_session`'s
  row shape is NOT part of cmd RPC — the transport carries any cmd and its answer regardless of
  what `ls_session` returns. Do NOT change `ls_session` here. RESOLVED (user: "直接读db"):
  `subagent._published` now reads the stored session row read-only from the home's `gongga.db`
  (`mode=ro`), including the `extensions` column that holds `subagent_config` — the field no
  session-list command returns. `config_of_session` stays the one mapper. Verified: `self_config`
  on the configured `ptc` session returns the full config incl. `subagent_config` (step-5), no
  server connection. Content commit `94b3d4c`; skill_contract/comments/test-layout/diff exit 0.
  Trade-off accepted: reads stored settings (not live tuning) and couples to the schema columns.
- Piece 3 (PTC) DONE on `feature/ptc`, unpublished. Content HEAD `ac3f0ff` in the
  nested `ship` source repo; harness changes are in this worktree. Added the `ptc` uv
  project/driver, per-home generation environment, `gongga-ptc` shims, manifest `ptc`
  path, `[channel.ptc]` (aliases include the exact `.cmd` stem), `run_code`, and the
  model-facing `ptc` row. No protocol bump and no transport/greeting/session-info edits.
  Permanent probe: `UV_OFFLINE=1 uv run --no-project python scripts/ptc_selftest.py`.
  Real probe exit 0, 63.05s: direct sentinel channel (`matched=true, exit=0`), persistent
  namespace, top-level await, editable fixture project, bare fixture package,
  `gongga.connect().set_state/get_state` as `session probe`, `ZeroDivisionError` with
  `<ptc-cell-5>` traceback followed by a healthy cell, wait-cut (`matched=false`) collected
  as `'finished'`, and a second environment generation while the first remained on disk.
  Cleanup used exact-home dry passes for the lock pid and its watchdog, then removed the
  home. Gates: build/fmt/comments/test-layout/submodule/skill-contract/diff all exit 0;
  `ship.sh --check` exit 1 as expected because publication and real-main reconciliation are
  deliberately deferred.
- Harness WIP is committed on `feature/ptc`; content remains unpublished in the nested
  `ship` source repo. Publish only when the user asks. The `ls_session` shape /
  subagent config-loss remains a separate follow-up.
- REVIEWER CONFIRMATION (parent): re-ran `scripts/ptc_selftest.py` independently ->
  `PASS · 36.88s · build 99e208b4`. Verified the commits (harness `99e208b4`, ship `ac3f0ff` +
  `2d17bd3`), clean worktrees, the debug instrumentation removed (only the intentional
  `PTC_READY` readiness frame on the private protocol fd remains), and the cleanup is
  pid-only / exact-home / no `/T` (checked in code and in the re-run: it killed only the lock
  pid 55252 and its watchdog 63252, then removed the home). No stray temp servers. The
  feature (cmd RPC + PTC) is built and verified on `feature/ptc`.
- INTEGRATION — DONE (user: "发布"). Protocol collided: main had taken 37 for the other
  session's `unescape`, so PTC renumbered to **38**. Content rebased onto `unescape` (the two
  subagent changes — their `new_configured_subagent` config-fallback and our `_published` DB
  read — auto-merged, different functions), published to content `origin/main` `d4adab7`
  (protocol 38) via `scripts/ship.sh -m`; the temporary `local` branch was removed and the
  content checkout left on `main`. Harness: `feature/ptc` merged into main as `3d758651`
  (protocol 38), reconciling the other session's concurrent `8006ceb5` mentor-notice fix; the
  main-checkout WIP was stashed across the merge and popped back intact. Verified: `cargo build`
  exit 0 and `ptc_selftest.py` PASS on the merged build (`PASS · 38.22s · build 3d758651`).
  Remaining: deploy the new build to the live home (it installs content 38 at its next
  start/evolve; until its build reads 38 it keeps 37 — no break). The live home is being
  repeatedly evolved/restarted by another session — expected, not a defect.