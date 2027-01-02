# TUI streaming writer and transcript handoff (2026-12-03)

## Objective

Fix the user-visible TUI failures after the actual-interval refactor:

- history appears empty or only old body blocks after a transcript cut;
- opened details are replaced by a new stream;
- interleaved provider tool calls leave raw argument blocks in history;
- keep the existing continuous-interval, scrolling and overlay behavior intact.

Constraints: do not write tests without permission; no panicking code; build only with `cargo <cargo subcommand>`; do not edit `SPEC.md`; do not run servers against the user's live home; never kill by image name; do not hand-copy binaries into `target/`; do not commit the concurrent `seq -> index` rename WIP.

## Completed and committed

- `f5efde06` — `client: follow transcript cuts without stale range requests`
  - `apply_session` no longer keeps the old transcript watermark with `max`.
  - A whole-write `Transcript` announcement may lower the end and forget the window.
  - A range write below the end leaves the end alone.
  - A refill answer updates the end only when the stream has not already passed its snapshot.
- `8b3d23c1` — `tui: keep opened details over the streaming reservation`
  - `viewed` details take priority over `streaming`.
  - Collapsing the reservation clears `viewed`; expanding the stream never restores cleared details.
- `6edf1510` — `tui: keep one streaming writer per call key`
  - Interleaved provider deltas keep one open block per call key.
  - The reservation only switches which open block is displayed; it no longer seals another open call.
  - Structured completion seals and attaches that call's own block once.
  - Dropping a window also removes inactive open blocks.

Earlier fixes already on `main`: `c9d043ed` first-layout placement, `0a45f172` continuous paging, and `0735115a` the actual-interval refactor.

## Verification that passed

- `cargo test -j 1 -p gongga-client --lib`: 5 passed.
- `cargo test -j 1 -p gongga-tui --lib`: 10 passed.
- `python scripts/tui_gate.py`: 10 cases, 0 failures.
- `cargo build -j 1 -p gongga-client -p gongga-tui`: exit 0.
- `cargo fmt --check -p gongga-tui`: exit 0.
- `comments-check` on `crates/tui/src/log.rs`: 17 violations, equal to the HEAD baseline; no new violations.
- Raw-call L3 reproduction in `.dev/mock/20261203-201056-58784` before the single-writer fix showed `RAWCALL0(` and `RAWCALL1(` permanently beside structured rows. The same sequence in `.dev/mock/20261203-201641-42908` after the fix showed only `exec·bash·STRUCTURED0/1`; no `RAWCALL` text remained.
- Overlay L3 captures: `.dev/mock/20261203-194939-58756` kept `DETAILBODY` visible while `STREAMMARK` stayed hidden; `.dev/mock/20261203-194558-54732` showed the stream after details were cleared and never showed `DETAILBODY` again.

## Current state

- `main` HEAD: `6edf1510`.
- Touched files are clean: `crates/tui/src/log.rs`, `docs/notes/tui-log.md`, `crates/client/src/window_index.rs`.
- The worktree still contains many unrelated concurrent modifications, including `crates/client/src/lib.rs`, `crates/server/src/agent.rs`, `crates/server/src/chat.rs`, protocol files and scripts. Do not stage or commit them as part of this work.
- A live TUI is running as PID `118796` with client PID `118864`; its server children are PIDs `105448` and `100556`. Do not kill them.
- No mock/gate/test processes from this session remain.
- Temporary probe scripts were removed; captured verification data remains under `.dev/`.

## Failed attempts and why

- A dedicated transcript-cut L3 was attempted with a clean `seq` client and the main `index` server binary. It failed with `main: its transcript could not be read: 18 event(s) at index 2`. That was a mixed-protocol verification setup, not evidence that the client cut fix failed.
- A first raw-call patch removed duplicates after `describe`; it was rejected as treating the symptom. The final fix changes the writer invariant so duplicate raw blocks are never created.
- An overlay mock initially looked like details disappeared when a stream arrived. The script's second click had closed the details before the stream; splitting the scenarios confirmed the overlay priority.
- Full-workspace `cargo fmt --check` is red in concurrent `crates/server/src/chat.rs` and `crates/server/src/probe.rs`; the touched TUI package passes.
- Full-repository `comments-check` is baseline-red; the touched file remains at its 17-violation baseline.

## Summary-argument policy (not changed)

Folded tool-call rows include only fields the server marks `summary=true`. For `exec`, `summary_keys` is currently `["bin", "wait"]`; `args`, `cwd`, `max_output` and `id` are detail fields. The folded row already shows summary fields such as `bash` without clicking. Showing full `args` in the folded row would require changing `summary_keys("exec")`, which was not requested or done.

## Next actions

1. Observe the user's restarted window: folded rows show summary fields, full `args` appear only after opening, no raw tool-call blocks remain, details cover new streams, and collapsing the reservation clears details.
2. If the user wants full `args` in folded rows, change `crates/server/src/agent.rs::summary_keys("exec")` to include `"args"`; expect longer folded rows and truncation.
3. Finish the dedicated transcript-cut L3 with a server and client built from the same protocol generation. Criterion: an isolated session with a long transcript is cut by `live_compact`; the client lowers its watermark, forgets the old window, receives a non-empty `Replace`, and never requests the old range or renders an empty/old-only page.

## References

- @file(AGENTS.md)
- @file(SPEC.md)
- @file(.agents/notes/2026-12-03-actual-interval-handoff.md)
- @file(docs/notes/client-lib.md)
- @file(docs/notes/tui-log.md)
- @file(docs/notes/tui-panes.md)
- @file(crates/client/src/lib.rs)
- @file(crates/tui/src/log.rs)
- @file(scripts/tui_gate.py)
- @file(scripts/mock_ui.py)
- @skill(handoff)
