# Evolve handoff defects: proposal (2026-12-27)

Status: proposal only. No source, test, SPEC or invariant changed; no live process
touched. Written by session `history_outline/evolve-defects` on branch
`fix/evolve-defects` (worktree `.worktrees/evolve-defects`), based on read-only
inspection at `e9236aa9`.

The incident record is `.agents/notes/2026-12-27-ship-bump-delivery-order.md`.
The contract is `.agents/skills/evolve/SKILL.md`, `docs/notes/client-ui-evolve.md`
and `docs/notes/server-ship.md`. Line numbers below are from `e9236aa9`.

Evidence marks:

- **[code]** read directly in the source.
- **[log]** in the live home's `server.log` or the leftover stage artifacts.
- **[inferred]** reasoned from code but not directly observed.

The incident artifacts at
`.worktrees/history-outline/.dev/evolve-20261227-150401-*` show the sequence
(stamp `20261227-150401`, `parts=server,client,ui`, `old_pid=82384`,
`owner=51540`):

- 15:11:33Z dry run ok; 15:11:41Z waiter launched outside the old server's job.
- 15:12:04.810Z old server: `signal: asked to stop ... reason="the process this
  server follows (pid 51540) ended"` **[log]** — the old owner TUI died and the
  old server's `--parent` watchdog stopped the old server, not `evolve swap`.
- 15:12:05.907Z `launch.served` **[log/artifact]** — the waiter took the home.
- 15:12:06.067Z a successor (protocol 11) server started, then 15:12:10.984Z it
  stopped for the same reason: its carried `--parent 51540` was already dead
  **[log]**. The waiter had checked the parent before its wait loop, not before
  `take_home`.
- No `evolve-20261227-150401-receipt.json` was ever written **[artifact]**.
- 15:12:19.098Z: `ship validate failed; awaiting ship update error=... ship
  speaks protocol 53, and this build reads 52` **[log]** — the still-52 build
  could not start against the 53 content tree.
- 15:13:40Z after the user's restore and a rebuild, protocol 53 started
  **[log]**.

---

## Defect 1 — a cross-protocol server+client/ui swap can never satisfy its own receipt, and the waiting client floods the window

### Mechanism

1. `evolve swap` runs inside the **old** server. `swap::work` refuses a
   cross-protocol staged server only when no client part is selected
   (`crates/server/src/evolve/swap.rs:160-167`: `staged_protocol !=
   protocol::PROTOCOL_VERSION && !parts.client`). With `server,client` or
   `server,ui` it proceeds. **[code]**
2. It starts the waiter (`swap.rs:173-175`) and then publishes
   `request_evolve` to the old window (`swap.rs:177-193`). The old client
   receives the record; for `parts.ui` it sends `RenderMessage::Evolve` to its
   TUI and breaks out of its loop (`crates/client/src/runtime.rs:523-544`).
   `crates/tui/src/pipe.rs:145-155` breaks the pipe loop and calls
   `tui::handoff::run` (`crates/tui/src/handoff.rs:67-115`), which spawns the
   **staged** TUI with `--evolve-wait-server` and `--evolve-receipt`
   (`handoff.rs:86-92`) while the old server is still running. **[code]**
3. The successor client skips server start (`runtime.rs:223-231`,
   `268-271`; for the client-only path `--evolve-wait-server` is not passed but
   `--evolve-from` also skips start, `crates/client/src/evolve.rs:159`) and
   dials the **old** server.
4. The receipt is written on a **successful dial**:
   - client-only/client+server path: `runtime.rs:624-637` writes `ok` inside
     `Ok((open, greeting))`;
   - UI path: the successor TUI writes `ok` only on
     `RenderMessage::Server { label: Some(_) }` (`crates/tui/src/pipe.rs:132-143`),
     which the client sends only after a successful dial
     (`runtime.rs:619`, `crates/client/src/main.rs:481-487`).
5. `dial` rejects every greeting whose `Hello.protocol` differs from the
   client's `PROTOCOL_VERSION` as `DialFailure::Temporary("wire protocol
   mismatch ...")` (`crates/client/src/lib.rs:4774-4785`, raw
   `Hello.protocol` read at `4795-4801`). Therefore, when the staged server's
   protocol differs from the running server's, the successor client **cannot
   ever connect** to the old server, so the `ok` receipt that would authorize
   cancelling the old server **can never be written**. `swap`'s wait loop
   (`swap.rs:202-217`) then ends only when the owner dies. **[code]**
6. Every failed retry (250 ms, `runtime.rs:23`, `644-661`) raises a fresh
   `LineKind::Error` note with the attempt number (`runtime.rs:650-660`). The
   note reaches the TUI as `RenderMessage::Note` (`client/src/main.rs:379-384`,
   `run.rs:126`) and replaces the status line via `Tui::say`
   (`tui/src/lib.rs:1465-1468`, `Screen::note` at `242-245`) every 250 ms while
   the mismatch persists. The incident record describes this as the error
   spam the user saw. **[code + log/incident]**
7. The same deadlock exists for `parts = [server,client]` (not UI): its staged
   client is started with `--evolve-from` and writes its receipt only in
   `Ok((open, greeting))` (`runtime.rs:624-637`), which a protocol mismatch
   makes unreachable. This is not a UI-only defect. **[code]**
8. A non-server swap (`client` or `ui` only) has no protocol guard at all:
   `staged_protocol` is only queried when `parts.server` is true
   (`swap.rs:160`). A client/UI-only swap to a build of another wire protocol
   likewise spins a mismatch forever; with the owner alive, `swap` waits with no
   receipt and no end condition. **[code]**

### Why this happened in the incident

The second swap (`server,client,ui`) replaced the window's TUI and client
first, because that is what the receipt design requires. The new client then
faced the old protocol-10 server and could not connect; the receipt that would
have let swap cancel the old server was therefore impossible to write. Once the
old owner TUI (51540) exited, `swap` took the owner-exit branch
(`swap.rs:206-213`) and reported "not cancelling the server", although the old
server's own `--parent` watchdog had already stopped it (15:12:04). The waiter
then still took the home and started a successor whose `--parent` was dead
(15:12:06-10). **[log + code]**

### Options

#### Option 1A — Expected-mismatch readiness receipt (recommended)

Change what the **successor** writes before the old server is cancelled: a
successor of the staged protocol that dials the old server and sees the expected
different protocol proves it is alive, runs the staged protocol, and is facing
exactly the old server that the swap will replace. The receipt keeps its
existing shape `{ok, pid, message}` (`crates/protocol/src/evolve.rs:8-48`), so
the running **old** server's `swap` already accepts it: it only checks
`receipt.ok`, `alive(receipt.pid)` and the waiter's heartbeat
(`swap.rs:215-272`). No receipt-format change is required for the first
upgrade across the boundary. **[code]**

Mechanism:

- The successor client distinguishes "expected old protocol during a
  server+client/UI handoff" from an ordinary wrong-server mismatch by the
  `--evolve-wait-server` flag (already set for UI handoff, `handoff.rs:86-88`,
  and passed to the TUI's child client in `client/src/child.rs:87-89`; it must
  also be passed by `client/src/evolve.rs::run_handoff` when `parts.server` is
  true — today only `--evolve-from` is passed).
- On `DialFailure::ProtocolMismatch { server_protocol }` while that mode is on,
  the client:
  - does not emit a per-retry error note; it shows one stable waiting status and
    keeps retrying silently (bounded in practice by the cancellation/waiter
    sequence; no time budget is introduced);
  - for the client path, writes the `ok` receipt naming its own pid
    (`runtime.rs:624-637` branch becomes two cases: connected, or expected old
    protocol observed);
  - for the UI path, sends a new **local** client-to-TUI frame (both are the
    staged build; `RenderMessage` is not wire) reporting the mismatch and the
    server pid/protocol; the successor TUI writes the `ok` receipt with its own
    pid (`pipe.rs:132-143`).
- `swap` cancels the old server as today (`swap.rs:110-115`, `263-272`) once the
  receipt's pid is alive and the waiter is fresh. The waiter takes the home and
  starts the successor server. The successor client keeps retrying, now
  connects to the successor server (same protocol), and the window resumes. The
  final connection may write a second/ informational `ok` receipt, but swap no
  longer has to wait for it (its task runs in the old server and ends with the
  cancel).
- Guard non-server swaps: `stage` copies all four binaries
  (`stage.rs:25-30`), so even for `parts = [client]` or `[ui]` the manifest has
  a staged server binary. `swap` should always query its `--protocol-version`;
  if `parts.server` is false and the staged protocol differs from
  `protocol::PROTOCOL_VERSION`, refuse at once with a clear message (a
  client/UI-only swap cannot cross wire protocols).
- Verify the expected old protocol when the payload states it: `request_evolve`
  is a free-form event record; an optional `old_protocol` field can travel from
  a new server's swap to the new client. When absent (first upgrade from the
  old server), any differing protocol is accepted as the old one. The old
  server's `running_pid(home)` check before cancel (`swap.rs:255-260`) still
  ties the cancellation to the home's own server.

Pros:

- Minimal surface: changes the staged client/TUI and one guard in swap; the
  TUI handoff order, window lifetime, draft/cover machinery, `client.lock`
  handoff and client-only flow stay as they are.
- Fixes the liveness deadlock directly: receipt proves the successor side is
  ready instead of requiring the impossible old-server connection.
- Works when upgrading from the currently deployed old build, because the old
  swap only reads `{ok, pid, message}`.
- Removes the error storm at its source (silent wait during the expected
  mismatch) and also coalesces the ordinary mismatch note.
- Bounds the mixed-protocol window to the cancel/waiter interval; no client
  ever decodes a server greeting from the wrong protocol (dial reads raw
  `Hello.protocol` first).

Cons:

- Still replaces the window before the old server is gone, so a cancel that
  never completes leaves a new client waiting on an old server. Mitigation: the
  cancel is the old server's own in-process `commands::cancel(keep_alive=true)`
  (the same stop path as every normal stop); the waiter's existing hung shape
  (pid alive + port free for one grace) already force-ends a stopped-but-alive
  server. A server that stays alive and bound after its own cancel is a broader
  stop-path failure not made worse here; I would not add a new bounded deadline
  for it without a separate decision (AGENTS forbids total deadlines).
- The receipt's meaning becomes phase-specific ("successor ready, old server
  observed") rather than "connected". The wording in `docs/notes/client-ui-evolve.md`,
  `swap.rs`'s invariant comment and the `evolve` skill must change — the user's
  approval is needed because it alters a stated safety invariant.

#### Option 1B — Ordered handoff: keep the old window until the successor server is serving

Mechanism: `swap` publishes a prepare request, the window validates the staged
pair and answers ready without replacing itself; `swap` then cancels the old
server; the waiter starts the successor server; only after the successor server
is confirmed serving does the old TUI spawn the staged TUI/client, whose new
client connects and writes `ok`.

Pros:

- No mixed-protocol window at all; if cancel is refused or never happens, the
  old window and old server are still a consistent pair.
- The final receipt proves connection to the successor server, not readiness.

Cons:

- The swap task runs in the old server (`swap.rs:108-136`) and dies with it, so
  the post-cancel step cannot be coordinated by swap. A surviving coordinator
  (extended waiter or a new detached helper) must watch for successor-server
  readiness and signal the old TUI. The old TUI cannot talk to the new server
  (old protocol); it needs a local trigger (marker file/polling, or a waiter
  signal), which is new machinery and a new kind of filesystem-driven state.
- If the successor server fails to bind after cancel, the old window is left
  waiting for a trigger that never comes unless the coordinator reports the
  failure; the old server is already gone (same residual risk as today's
  post-cancel step, but harder to observe).
- The old client/TUI stays alive across the cancel; its link loss itself is
  protocol-independent, but how promptly a UDP client observes server death is
  not a reliable trigger, so an explicit trigger is needed anyway.
- Larger change to the TUI lifecycle that the present design keeps deliberately
  small (`pipe.rs` stops input, keeps alternate screen, supervisor waits child).

#### Option 1C — Refuse cross-protocol swaps; require the operator to reopen the window

Mechanism: at `evolve swap`, refuse when the staged protocol differs and the
window is local, telling the operator to close the window, let the server stop
(or cancel), and reopen from the staged/new build.

Pros: simple; no mixed window; no new control frame.

Cons: manual order as the mechanism (AGENTS explicitly rejects "先发哪个" as a
mechanism); breaks the UI handoff promise and the `evolve` skill's usability;
turns a normal protocol bump into downtime. Reject as the primary design;
perhaps keep as a last-resort refusal if 1A/1B are both declined.

#### Option 1D — Make the server/client speak both protocols or negotiate down

Rejected: a compatibility fallback is forbidden; the wire protocol's shape is
exact and a cross-protocol greeting may not even decode.

### Recommendation

**Option 1A**, combined with the non-server protocol guard and note
coalescing. It closes the deadlock, the error storm and the silent hang of
non-server protocol swaps with the smallest change, and it is deployable across
the old-build boundary. Option 1B is the safer architecture if the user is
willing to move post-cancel coordination into the detached process and re-state
the invariant; I would treat 1B as a follow-up after 1A stabilizes, not a
blocker.

Invariants/contracts that change if 1A is approved:

- `swap.rs` module invariant ("A client part is also confirmed by its `ok`
  handoff receipt (naming a live pid) before any server cancel") becomes: a
  cross-protocol successor proves readiness by reporting the expected old
  protocol with a live pid, before cancel; a same-protocol successor still
  proves a live connection.
- `docs/notes/client-ui-evolve.md` §Cross-protocol protection and §Failure
  direction and `.agents/skills/evolve/SKILL.md` must state the new receipt
  meaning and that non-server swaps cannot cross wire protocols.
- The client's mismatch note policy: one note per mismatch class, not one per
  250 ms attempt; during an expected handoff wait, no Error note at all (a
  waiting status line only).

---

## Defect 2 — the handoff is not an interruption-safe sequence: the coordinator lives inside the server it replaces, and owner death / single-phase receipt leave a mixed state with no owner

### Mechanism

1. **Coordinator lifetime is the old server's lifetime.** `evolve swap`'s work
   runs in a `tokio::spawn` inside the old server process
   (`swap.rs:108-136`). The waiter is detached and survives
   (`swap.rs:381-408`, `waiter.rs`), but it only waits for the old pid/port,
   takes the home and spawns the successor; it does not know about the window
   handoff. Any stop of the old server during the wait (owner/parent death,
   operator quit, signal) aborts the swap task before its `notice`, failure
   cleanup or `cancel` can run. In the incident the old server stopped itself
   at 15:12:04.810Z because its `--parent 51540` died **[log]**, while the
   waiter kept going and started an orphan successor at 15:12:06
   (`--parent` already dead) that died 4 s later **[log]**.
2. **Owner death is treated as "no handoff", but owner death is also what stops
   the old server.** `swap` watches the owner pid resolved before the handoff
   (`swap.rs:182`, resolved by `active_tui_owner`, `evolve.rs:439-476`) and
   aborts when it is gone (`swap.rs:206-213`). The old server follows the same
   pid via `--parent` (`crates/server/src/signal.rs:140-150`; the log line at
   15:12:04.810Z). So "owner exited" and "old server alive" are contradictory:
   the abort says "not cancelling the server", yet the server is already
   stopping. After a UI handoff the old TUI stays only as console supervisor
   while the successor leaf TUI is the active owner; the pre-handoff owner pid
   is not the successor's pid. If the old supervisor is killed while the
   successor TUI is alive, `swap` aborts even though the handoff may be in
   progress. **[code + log]**
3. **One-phase receipt cannot describe an interrupted handoff.** The receipt is
   `{ok, pid, message}`, written once, first-writer-wins
   (`crates/protocol/src/evolve.rs:30-48`). It is only written on connection
   (client) or on child exit (failure, `tui/handoff.rs:130-139`,
   `client/evolve.rs:119-125`). A successor that is alive but cannot connect
   (defect 1) writes nothing; `swap` waits until the owner dies or forever.
   There is no `requested`/`prepared`/`committed`/`connected` state, so no
   observer can tell "the window is mid-handoff" from "nothing happened".
4. **No rollback once the window has replaced itself.** For `parts.ui`, the old
   client sends `RenderMessage::Evolve` and exits
   (`runtime.rs:523-544`), the old TUI stops input, waits for the client and
   spawns the successor TUI (`pipe.rs:145-210`). If the successor fails after
   that, the old TUI returns the error and exits rather than restoring a serving
   window; `restored` is deliberately `None` for a handover (`pipe.rs:184`).
   For a client-only handoff the failure direction is the opposite and good:
   `handoff_client` writes `ok:false`, reclaims the lock, and the predecessor
   keeps serving (`client/evolve.rs:110-133`, `runtime.rs:552-561`).
5. **Known lock-failure shape (verified by code, not observed in this
   incident).** In the UI path the successor client is spawned by the successor
   TUI without `--evolve-from` (`tui/handoff.rs:76-92`, `client/child.rs:83-92`
   passes only `--evolve-wait-server`), so it takes `HomeLock::acquire`
   (`runtime.rs:223-231`). `acquire` refuses a live holder
   (`crates/lock/src/lib.rs:61-80`), and the client exits before it ever
   dials; no client-side receipt is written (the client has no receipt path in
   that path anyway; the receipt path lives on the TUI args). Today the UI
   ordering awaits the old client's exit (`pipe.rs:186`) before spawning the
   successor TUI (`pipe.rs:203`), which masks this, but it is not an expressed
   invariant and any interruption or chain variant exposes it.
6. **Waiter does not re-check the parent before `take_home`.** The parent check
   is made once before the wait loop (`waiter.rs:69-83`); `take_home`
   (`waiter.rs:205-300`) spawns the successor with the old argv including the
   possibly-dead `--parent`. The successor server immediately stops itself; the
   window has no server. **[code + log at 15:12:06/10]**
7. **Swap's own failure cleanup only releases the lease when no server part is
   selected** (`swap.rs:118-128`); for `parts.server` an aborted swap leaves
   the lease to the waiter/next stage, and an abandoned waiter that already
   took the home removes it, so the visible result is no server until the next
   window start.

### Options

#### Option 2A — Durable phase files + waiter as the surviving coordinator (recommended)

Make the handoff a small state machine recorded under the stamp directory
(`.dev/evolve-<stamp>/` or beside the current `receipt` path) whose transitions
only ever name a live process or a fact already on disk:

- `requested` — swap wrote the `request_evolve` payload and the staged
  paths/receipt path (swap, before publishing or immediately after).
- `ready` — the successor client/TUI is alive at the staged protocol; this is
  the decision point for cancellation (written by successor; in 1A this is the
  same `ok` receipt).
- `committed` — swap has called (or is about to call) `cancel(keep_alive=true)`;
  written by swap immediately before `commands::cancel`. This is the fact the
  waiter and the window need to know whether the cancel was intentional.
- `served` — waiter took the home and spawned the successor server (today's
  `launch.served`, `waiter.rs:257`, already has the same meaning).
- `settled`/`failed` — successor connected (written by successor TUI/client) or
  a named refusal with reason (any participant).

Decision rules:

- **Before `ready`**: owner death means the window is gone; abort cleanly —
  supersede the waiter (write a superseding pointer or remove the lease and
  make the waiter leave on a missing/other pointer), release the lease, write
  `failed`, do not take the home. **No server cancel.**
- **After `ready`**: successor client/TUI liveness, not the pre-handoff owner
  pid, is what `swap` watches. Owner death (old supervisor exiting) does not
  abort; only the successor pid dying does. Re-resolve the active leaf TUI
  (`active_tui_owner`) at each check; do not pin the first leaf.
- **Waiter**: before `take_home`, require either `committed` (swap asked for the
  cancel) or a live parent/owner and a `ready` successor; if neither, withdraw
  without taking the home (fixes the 15:12:06 orphan). Keep its existing
  no-total-deadline rule and its single hung escalation (pid alive + port free
  for one grace).
- **After cancel**: the waiter (not the old server) is the surviving actor. On
  taking the home it should also record `served` and, if spawning the
  successor server fails or the successor exits early, write `failed:<reason>`
  (the waiter currently exits after Windows spawn and cannot observe bind
  failure; at minimum the successor server can read the manifest/phase file at
  startup and notice the session once it is up — a follow-up; for this proposal
  the durable `failed` file plus the next window start is the recovery path).
- **Lock handoff unification**: pass the predecessor client pid to the
  successor client on the UI path too (`--evolve-from`), so it uses
  `acquire_inherited` (`lock/src/lib.rs:168-230`) instead of exiting on a live
  holder; write `ready` only after the lock is adopted. The successor TUI
  passes its client's `--evolve-from` from the old client pid it knows (the
  request payload can carry it; both ends are staged build, local JSON only).

Pros:

- Every interruption has a defined state and a live actor to inspect it; no
  mixed state without an owner.
- Fixes the incident's orphan successor (waiter parent re-check + `committed`).
- Makes owner death a phase-dependent fact instead of a global abort.
- Unifies client-only and UI lock adoption; removes the silent lock-exit shape.
- No deadline, no compatibility fallback, no new wire message.

Cons:

- Several new local files/fields and cross-process handshakes; must be
  carefully documented and each transition must be atomic (write-temp + hard
  link or rename). First upgrade across the boundary runs the old swap, so
  2A's coordinator improvements only take effect after the first successful
  handoff; 1A makes that first handoff succeed.
- The post-cancel successor-server startup notice is not solved by phases
  alone; optional follow-up.

#### Option 2B — Minimal patch set without a full phase machine

- Re-check `--parent` in `take_home` (small, verified bug).
- Re-resolve `active_tui_owner` in the receipt wait and treat owner death as
  failure only when the receipt's pid is also dead; if the receipt is `ok` and
  its pid alive, proceed to cancel (fixes the supervisor-death race).
- Add `committed` marker before cancel so waiter knows a cancel was asked.
- Pass `--evolve-from` on the UI path's successor client (fixes lock shape).
- Always write a failure receipt on every early exit.

Pros: small, targeted; each item independently reviewable; no new state
machine.

Cons: still leaves the coordinator inside the old server; if the old server
stops for a reason other than owner death (signal, manual stop) the swap task
dies and only the waiter's `committed`/parent checks remain; recovery is
implicit rather than stated. May fix this incident's exact inputs while leaving
other interruption shapes open.

#### Option 2C — Dedicated detached handoff coordinator

Spawn a detached coordinator (extending the waiter binary mode) that owns the
whole sequence: publish request via the old server's HTTP command door, wait
`ready`, cancel via the same door, wait old pid/port, start successor server,
verify connect/notice.

Pros: coordinator can never die with the old server; one process owns the
transaction.

Cons: needs HTTP/key access to the old server, a new long-lived mode and its
own refusal/failure reporting; the old server's event-log notice still has to
be written before cancel; larger than 2A for the same guarantees. Not
recommended now.

### Recommendation

**Option 2A** (with 2B's small fixes as the first implementation step if the
user wants staged delivery). The essential contract to state:

> A handoff is a sequence of recorded phases. Before `ready`, any failure
> restores the previous state (old window and server stay). After `ready`, the
> successor's live pid — not the replaced owner's — is what the coordinator
> tracks, and `cancel(keep_alive=true)` is the committed transition. The waiter
> takes the home only when the cancel was committed or the owner is still alive,
> and re-checks the parent immediately before taking it.

---

## Defect 3 — content protocol bumps are delivered by an uncoordinated auto-fetch, ahead of the build that reads them

### Mechanism

1. `ship::validate` reads the working tree's `ship.toml` and requires its
   `protocol` to equal the compiled `crates/server/ship.toml` protocol
   (`crates/server/src/ship.rs:340-357`, `resolve` at `456-471`). A mismatch
   refuses the start with "ship update can recover it".
2. Startup maps a validation failure to a synchronous `ship::update`
   (`crates/server/src/lib.rs:274-283`). `update` fetches, resolves the
   content branch's tip and requires that exact tip to speak this build's
   protocol — a forward mismatch is a refusal (`ship.rs:361-398`,
   `resolve_current` at `483-507`: "content protocol must match exactly").
3. Crucially, the checkout is moved **inside** the fetch, before any protocol
   check: `fork::sync` (`crates/server/src/fork.rs:82-103`) runs `git fetch`,
   `fast_forward_official` (`fork.rs:225-249`: `merge --ff-only origin/main`
   when `main` is checked out, or a refspec fetch into `refs/heads/main`) and
   `rebase_personal` (`fork.rs:277-305`). The home's working tree — which the
   server reads **in place** — therefore moves to the new content commit as
   part of the running build's own background update
   (`server/src/lib.rs:822-833`, spawned at every start) or `update_ship`
   (`server/src/commands.rs:4018-4030`), even though that build cannot read it.
4. The result: a running build N auto-fetches content N+1, its checkout now
   speaks N+1; the running process may keep serving from files whose shape it
   does not understand, and the next start refuses in both `validate` and
   `update` (as happened at 15:12:19 **[log]**). The home has no server until
   content reverts or a build N+1 replaces it. `ship.sh --check` only verifies
   the two repositories' protocols agree; it cannot see which build a home is
   running.
5. `docs/notes/server-ship.md` states "a protocol mismatch refuses start; the
   server never walks history to find older content", while SPEC
   `## Git Managed Config` says "auto choose the latest commit at the exact
   same protocol; a mismatch refuses to start, personal(local) change rebase on
   official(remote)". The implementation resolves the tip only (refuses a
   forward mismatch) and moves the tree before resolving, which satisfies
   neither reading safely: it both refuses and poisons the working tree.
   **[code + docs]**

### What "lockstep with build takeover" must mean

The home's content protocol is a property of the pair (build, content tree).
The only event that should change which content protocol a home reads is the
build of that protocol starting (a window start after `evolve swap`, or any
start of the new binary). Publishing a content bump is then safe in either
order:

- **content N+1 first**: build N's fetch sees N+1, does not move the tree, and
  keeps serving N; build N+1, once swapped in, accepts N+1 and moves the tree.
- **build N+1 first**: without N+1 content, `evolve swap`'s successor
   `--dry-run` on the home snapshot fails (`validate` fails, `update` resolves
   tip N and refuses exact match), so the swap is refused before any cancel and
   build N keeps running. `evolve`'s dry-run guard (`swap.rs:311-371`) already
   gives this half of the lockstep.
The missing half is that build N must **not** be poisoned by content N+1.

### Options

#### Option 3A — Hold-back gate in `ship::update` (recommended)

Split fetch from fast-forward: `fork::sync` fetches remote refs and returns
the fetched tip without moving local `main` or rebasing `local`; `ship::update`
reads `ship.toml` at the fetched tip (`Fork::blob` already exists,
`fork.rs:190-196`, used by `declared_at` at `ship.rs:616-630`) and compares its
`protocol` with the build's compiled protocol.

- Match: fast-forward official, rebase personal, settle, tidy as today.
- Mismatch and the current working tree validates for this build: hold — leave
  the checkout exactly where it is, return the current `Paths`, and log/report
  "held at content <sha>; origin speaks protocol N+1, this build reads N".
  `update_ship` reports held, not an error. Startup's background update is a
  no-op with a log line.
- Mismatch and the current tree is also invalid: refuse (as today; no matching
  content could be found without history).
- When a build N+1 starts, its `validate` fails on the old tree, its `update`
  sees the tip speaks N+1, and settles the same way as any content update.

Pros:

- Directly realizes the lockstep: the content protocol of a home never changes
  under the running build; only a build of that protocol may move the tree to
  it. No history walk, no content-repository workflow change, no new branch
  discipline; works with the current single `main` and the home's personal
  `local` branch.
- Small, localized change (`fork.rs`/`ship.rs`/`update_ship` reporting); fixes
  the incident exactly: old build N keeps starting while content N+1 sits on
  `main`; the swap to build N+1 later settles N+1.
- Keeps the existing dry-run guard: publishing content first can no longer
  break the old build; swapping a build first is refused by the dry run.

Cons:

- A home that is behind its own protocol (tree protocol older than the build)
  cannot recover from a repository whose tip has already moved ahead; that is
  today's behavior too (no regression), but SPEC's "latest commit at exact same
  protocol" could be read to require more. Per-protocol refs (3B) close that
  if wanted.
- `update_ship`'s answer changes from "error" to "held" for a forward mismatch;
  the skill/API wording should say content newer than the build is held, not
  failed.
- Must update `docs/notes/server-ship.md` and `ship/ship.toml` comments: the
  "mismatch refuses start" wording becomes "a forward mismatch holds the tree;
  a build without matching content refuses".

#### Option 3B — Per-protocol content refs in the content repository

Content publish (`scripts/ship.sh`) maintains `refs/heads/protocol/<N>` (or a
tag) for the newest commit speaking protocol N; the server fetches and resolves
`protocol/<N>` for its compiled protocol instead of `main`.

Pros:

- Fully satisfies "latest commit at the exact same protocol"; a home behind its
  protocol can recover; publishing N+1 never affects N builds even if N content
  also moves; content and build delivery are fully decoupled.
- Still no history walk: just a named ref; wrong/missing ref refuses.

Cons:

- Changes content release policy and `scripts/ship.sh`; `fork.rs`'s `OFFICIAL`
  is shared by the ship checkout and community clone and is hardcoded `main`
  (`fork.rs:9`), so the official branch name becomes per-root; one-time
  migration for existing homes (checkout moves from `main` to `protocol/N`);
  local personal branch rebases onto that ref; `ship.sh --check` gains a new
  invariant. More moving parts across two repositories.

#### Option 3C — Keep the manual delivery-order rule only

Document "publish the content bump during the swap quiet window" and do
nothing in code. Pros: none beyond no code. Cons: relies on operator memory,
has already failed once, and AGENTS explicitly rejects manual ordering as a
mechanism. Reject.

#### Option 3D — Build supports a protocol range / reads newer or older content

Rejected: compatibility fallback and relaxed exact-shape invariants are
forbidden; a build reading content of another shape is how a home ends up with
empty prompts or wrong rows.

### Recommendation

**Option 3A** now. It makes the build takeover the lockstep gate with a small
code change and no content-repo protocol change. If the user wants SPEC's
"latest commit at the exact same protocol" to also recover homes that are
behind when the tip has moved on, follow with 3B; 3A and 3B compose.

State the lockstep invariant explicitly in the docs:

> `ship::update` never changes the working tree's declared protocol. It moves
> the checkout onto a fetched tip only when the tip's `ship.toml` protocol
> equals the running/starting build's compiled protocol. A newer protocol on
> `origin` is held, not applied, and does not fail the running build; the build
> takeover is the only event that advances a home's content protocol.

---

## Recommended end-to-end sequence (for discussion)

For a `server,client`/`server,ui` swap after 1A + 2A:

1. `stage` builds all four binaries and records the manifest (as today).
2. `swap` checks the staged protocol: if `parts.server` is false and it differs
   from the running protocol, refuse. Otherwise prove snapshot + dry-run +
   waiter (as today).
3. `swap` publishes the request (with optional `old_protocol`, receipt path,
   stamp) and records `requested`.
4. The window validates the staged pair; the staged TUI/client starts against
   the old server. On the expected protocol mismatch it reports readiness and
   writes `ready`/`ok`; it retries silently; no error-note storm.
5. `swap` verifies the successor pid is alive, records `committed`, notices the
   session with `continue_turn=false`, calls `cancel(keep_alive=true)`. For a
   same-protocol swap the `ok` receipt still comes from a successful connect;
   for a cross-protocol swap it comes from the expected-mismatch readiness.
6. The waiter re-checks parent/owner liveness and `committed`, takes the home,
   spawns the successor server, records `served`.
7. The successor client (already alive) dials the successor server, connects,
   resumes the preserved turn; the successor TUI records `settled`/`ok`.
8. Any failure before step 5 leaves the old window/server intact; owner death
   before `ready` aborts and supersedes the waiter; owner death after `ready`
   does not abort while the successor pid is alive.

Content protocol coupling: under 3A, steps 1-7 may carry a content tree of
protocol N+1 only after the step-6 successor build starts; the old build N
holds N until then.

## Open questions for the superior

1. Approve the invariant wording change in Defect 1 (receipt means "successor
   ready at staged protocol and saw the old protocol" for cross-protocol
   swaps), or choose the ordered handoff (1B) which requires moving
   coordination out of the old server?
2. Approve the phase-file state machine (2A) and the waiter re-check of parent
   liveness; is the waiter allowed to inspect/clear the staged `evolve-current`
   pointer when it withdraws?
3. For defect 3, approve hold-back (3A), or prefer per-protocol content refs
   (3B)?
4. Should the successor server notice the handoff outcome to the session after
   it is up (currently only the old server's notice exists, written before
   cancel), or is the existing notice + `server.log` enough?

## Not done

- No source edits, no new tests, no SPEC.md edits, no changes to any home,
  no evolve/kill/build/run. Only read-only inspection and this note.
