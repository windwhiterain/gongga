# TUI split-anchor and latency follow-up

Date: 2026-12-24
Branch: `main`
Status: WIP committed for handoff; split-anchor bug and new-session latency remain open.

## Objective

Fix two live TUI problems reported after the ledger-order fix:

1. Opening a second session pane makes the original scrolled pane jump to its
   newest message, so intermediate history disappears.
2. Opening or creating a session pauses the TUI for roughly one to two seconds.

## Ledger follow-up WIP

Review of `c196e7a2` found a reachable move-down defect in `Log::attach` and a hot
path that still removed/reinserted already ordered history blocks.

Uncommitted changes now present in `main`:

- New blocks skip the linear `position` scan.
- Already ordered history blocks return before remove/insert/reindex.
- Index-zero history blocks keep their suffix position.
- Moving an indexed block down closes the old gap correctly and does not shift the
  suffix twice.
- Ordered-block detection compares `partition_point(<= index) - 1`, so the last
  indexed block is not mistaken for a move every time.

Focused evidence:

- `.dev/ledger-order-final.log`: `[1,2,3,0]`, tops `[0,1,2,3]`.
- `.dev/ledger-move-down.log`: after moving existing `b` from index 2 to 4,
  ledger is `[a1,c3,b4,d5]` with tops `[0,10,20,30]`.
- Both focused mock runs exit 0.

These changes compile and the existing TUI 10 tests passed before the final
move-down correction. Full gates have not been rerun after the final correction.

## Split-anchor reproduction

The earlier two-pane script was invalid because PageUp ran with no sticky session.
The corrected `.dev/disappear-two-scrolled.script` now:

1. sets `/set_sticky session link`;
2. pages up ten times;
3. asserts an intermediate link message is visible;
4. adds the `escape` pane;
5. asserts the same intermediate message remains;
6. writes a new link message and asserts both markers.

Observed with the current trace build:

- Before split, the intermediate message is visible.
- After split, the link pane jumps to its latest output and the intermediate
  message is gone.
- The run exits 3 at the post-split intermediate assertion.
- Client interval traces remain contiguous; this is a TUI pane anchor/layout
  failure, not transcript deletion.

The relevant path is `Panes::layout` -> `Panes::resize` -> `Log::resize` ->
`drawn_anchor` / `resize_anchor` -> `Pane::settle`. Temporary `PANE_DEBUG`
instrumentation was added only in the diagnostic worktree and has been removed.
The next agent should re-add it around `Panes::layout`, `Panes::resize`, and
`remember_anchor` to determine whether the anchor is absent, cleared, or ignored.

## Latency measurements

Same disposable home, same 120x40 open-link script:

- live `c196e7a2` TUI: wall `10.44s`, driver reached leave at `+8.1s`;
- attach-optimized trace build: wall `11.42s`, driver reached leave at `+8.6s`.

The attach optimization is therefore faster in complexity but did not improve this
end-to-end measurement, so it is not the proven cause of the opening-session
pause. New-session latency still needs separate server-command timing and CPU/IO
sampling.

## Current state

- `main` HEAD: `b0744798`; uncommitted `crates/tui/src/log.rs` contains the ledger
  follow-up WIP described above.
- Live TUI/client: `73088` / `55988`, build `c196e7a27d01`; live does not contain the
  uncommitted follow-up.
- Diagnostic worktree `C:/resource/gongga/.worktrees/fix-scroll-refill` is clean at
  `b0744798`; no temporary tracing remains in source.
- No diagnostic server/client/TUI processes remain. Disposable homes were removed;
  small scripts, frames, and logs remain under `.dev/`.

## Next action

1. Commit the ledger follow-up WIP.
2. Re-add `PANE_DEBUG` in the diagnostic worktree and run the corrected two-pane
   script to capture link pane `follow`, `offset`, widths, `drawn_anchor`, and
   `resize_anchor` before/after split.
3. Fix the anchor/layout invariant so the intermediate marker remains visible after
   split; require the corrected script to exit 0.
4. Investigate new-session latency separately with real command timing and process
   CPU/IO sampling; do not assume attach is the cause.
5. Run full gates, commit, evolve, and record evidence.

## References

- `.dev/disappear-two-scrolled.script`
- `.dev/two-pane-final-frames.txt`
- `.dev/perf-old-frames.txt`, `.dev/perf-new-frames.txt`
- `.dev/ledger-order.mock`, `.dev/ledger-move-down.mock`
- `.agents/notes/2026-12-24-ledger-index-order.md`
- `docs/notes/tui-panes.md`, `docs/notes/tui-log.md`
