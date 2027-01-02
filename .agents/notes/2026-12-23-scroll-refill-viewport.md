# Scroll refill viewport invalidation

Date: 2026-12-23
Branch: `fix/scroll-refill`
Status: implemented, verified, merged to `main` at `7975d609`, and evolved live.

## Report

After scrolling up several batches and then down, newer messages were not
refetched; the history stopped around `TURN02`/`TURN03` and the lower area was
black. A three-batch `keep_rows=20` real client/TUI run reproduced it reliably.

## Root cause

The first `Replace` left the client with the TUI's empty viewport `(0,0,true)`.
After history landed, the real viewport often remained in page band zero, so
`same_view` suppressed the TUI's next report. `Client::update` then kept using
the empty viewport, trimmed newer rows, and requested older rows repeatedly.

The debug trace showed:

- `VIEWPORT [("main",0,0,true)]`
- client `held=[46,65]`, `view=(0,0,true)`, `target=[37,56]`
- repeated `Trim`/`Insert` older pages while `follows=true`
- later real viewports arrived only after the held interval had already collapsed.

A second, separate mapping hazard was then confirmed at runtime. Index-zero live
objects share the TUI ledger as a suffix newer than indexed history. Counting
them as history ordinals understated the viewport bottom and made `target_of`
shift a bounded interval one row per refill. The client `View` contract allows
`last` to name the next row not yet in the interval, so a following viewport or a
physical bottom that reaches the live suffix now reports the one-past-history
ordinal; `target_of` clamps it to `held.hi`.

## Fix

- `Client::settle_fill` sets `window.view = None` after `Replace`, `Insert`, and
  `Trim` changes the held interval.
- `Client::update` sets `window.view = None` after `Trim`.
- TUI `reset_viewport()` clears `viewed`; `Replace`, `Insert`, and `Trim` call it
  so the next loop reports geometry for the new ledger.
- `Log::visible` remains physical geometry. `Log::visible_history` maps only the
  indexed-history prefix into client ordinals and uses the one-past bottom for
  the live tail. `visible_history_anchor` keeps replacement anchors physical.
- Desktop `Replace`/`Insert`/`Trim` clear `views` but retain `ranges`; its initial
  viewport is sent only when both are absent. `report_visible` applies the same
  indexed-history and one-past mapping as the TUI.

## Verification

- `cargo build -p gongga-client -p gongga-tui -p gongga-desktop`: exit 0.
- `cargo build`: exit 0.
- `cargo test -p gongga-client render_wire::tests`: exit 0, 4 passed.
- `cargo test -p gongga-tui --lib`: exit 0, 10 passed.
- `scripts/uv-python.sh scripts/desktop_selftest.py`: exit 0, PASS.
- Fresh ten-turn real TUI populate-and-scroll script: exit 0. Three PageUp
  batches, three PageDown batches, then Ctrl+Down left `TURN10` and the newest
  assistant text visible with no black/missing lower region.
- `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `scripts/submodule_clean_check.sh`, `scripts/git_check.sh`,
  `scripts/server_dry_run_selftest.sh`, and `scripts/skill_contract.sh`: exit 0.

## Evidence files

- `.dev/scroll-final.script`: fresh ten-turn populate-and-scroll regression.
- `.dev/scroll-final-frames.txt`: passing real TUI frames.
- `.dev/scroll-home-final`, `.dev/scroll-client-final`: disposable test home.
- `.dev/scroll-client-onepast/client.log`: temporary trace showing the interval
  stabilize instead of shifting one row per refill; source instrumentation was
  removed afterward.

## Live evolve

- Stamp: `20261223-222231`; parts: `client,ui`; build: `7975d60943fd`.
- Old TUI/client/server: `10024` / `72184` / `73196`.
- Successor TUI/client: `17844` / `62220`; `client.lock=62220`.
- Successor server parent: `17844`; `server.lock=14052`.
- The successor server still uses `C:/resource/gongga/target/debug/gongga-server.exe`;
  UI evolution did not replace the server binary.
- Staged `gongga-tui --version` and `gongga-client --version` both report
  `7975d60943fd`.

## Delivery

The feature branch is merged and the live UI/client run the verified build.
Final machine-readable evidence is recorded at
`.dev/verify/7975d609-scroll-refill.json`.
