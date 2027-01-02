# First-open viewport and client reconnect geometry

Date: 2026-12-23
Branch: `fix/first-open-viewport`
Status: implemented, verified, merged, and evolved live.

## Invariants

- A viewport report is scoped to one client process and one window identity.
- `same_view` compares window names exactly; identical ordinals in a different
  session are not the same viewport.
- A new client connection starts with no room, column, or viewport facts. The TUI
  clears its dedupe caches on every `Server` frame so the next loop reports all
  three again.
- Desktop client evolution clears model windows, viewport ranges, measurements,
  and follow state before the successor client starts.
- A newly shown or restored window must receive a Viewport without requiring a
  scroll gesture.

## Prior fix extended

`4994dfd9` kept a viewport reported before the greeting. That fixed a restored
layout inside one client process. It did not cover a new client process attaching
to a TUI that still held the previous connection's geometry cache, nor window
identity changes at identical ordinals.

## Verification

- `cargo check -p gongga-tui -p gongga-desktop`: exit 0.
- `cargo test -p gongga-tui --lib`: 10 passed.
- Full real TUI gate: 17 cases, 0 failures.
- Desktop selftest: all checks passed.
- Real reopen test with the same client home and existing history, no scroll:
  `expect The log is a window` passed, exit 0.
- `cargo fmt --check`, `comments-check`, `test-layout-check`, and
  `submodule_clean_check`: exit 0.
- Live UI evolve: build `063e88fd357b`, TUI `70188`, client `59248`,
  `client.lock=59248`, server parent `70188`; server replayed and resumed 2 turns.
