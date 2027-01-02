# The desktop transcript is drawn, not flattened (2026-12-21)

Session `desktop/fix`, worktree `.worktrees/desktop-fix`, branch `feature/desktop-fix`.
The user's verdict: the desktop was "一坨狗屎" -- make it good.

## What was wrong (read in the code, not guessed)

- Every object drew as the same gray card: `kind` was stored but never used for ink.
- Markdown was flattened to plain text (`document_text`), dropping headings, code,
  links, lists; Rune has a full span API.
- A tool call kept only `name · description`; `Head.fields`, the output and the run
  state were dropped, and `PastRow::Call` lost its body.
- Paging was a guess: `page()` sent `(0,0)` / `(last,last)` from entry counts, and the
  measurement pass sent a fixed `(0, room-1, true)` -- not the visible objects.
- The completion popup sat inline and shifted the page; history was pushed but never
  recalled; the composer was a fixed single line; key lookup was O(n) per delta.

## What changed

- `f68e39dc` -- the model keeps the wire's structure (typed `LineKind`, document rows,
  code blocks, the full `Head`); `ink.rs` maps kind/span to colour and face mirroring
  the TUI; `view.rs` draws roles, markdown spans, folded calls, a portal completion
  overlay, a growing multiline composer and Shift+Up/Down history recall.
- `8fc22792` -- per-window storage with a key index (O(1) deltas, stable row keys);
  the pane draws Rune virtual rows and reports the visible object range + follows as
  `Viewport`, so wheel paging asks the client for the right page.
- `6338f7c1` -- a fenced block draws as its own mono card with a copy of the clean
  source (`code_blocks`); the command window draws its echoes and results; a live
  answer shows a caret; a focused session row selects with Enter.

Architecture kept: one `gongga-client` child, the render wire, `UiIntent`. No second
semantics layer, no server state in the window.

## Evidence

`bash scripts/desktop_selftest.sh` -> PASS (3 consecutive runs). It stages
`gongga-mock-client` as the spawned client and replays real frames; the headless
snapshot shows coloured roles, a bold heading, inline code with a background, italic,
an underlined link, a bullet, a mono code block, folded calls with summary arguments,
status dots, green result and red error, a code-block copy button, the command
window and a live caret. Gates green: `cargo build`, `cargo fmt --check`,
`comments-check`, `test-layout-check`, `scripts/skill_contract.sh`.

### The selftest timing lesson

`--settle` races the stand-in's startup: with a warm GPU the window settles on the
empty chrome before the mock process delivers a frame. `--frames N` alone also races,
because the headless runner runs frames at CPU speed (200 frames in ~0.1 s wall) while
the mock's `#wait` gaps are wall-clock. The fix is a burst of frames (no gaps) plus
`--realtime --frames 200`: real-time pacing spans ~3.3 s, well past startup, and the
fixed count captures the finished transcript deterministically.

## Still open

- Full arrow-key traversal of the session list (Enter selects a focused row today;
  Tab/click focus works, arrow roving is Rune's focus path, not wired here).
- Merge `feature/desktop-fix` to main is deferred: other sessions hold main with WIP.

## Environment note

The shared C: drive filled to 100% mid-work from concurrent sessions' builds; a cache
cleanup reclaimed it (the sanctioned route, not `rm -rf target`). A transient `no space on
device` during a build was this, not a code fault.
Superseded by `.agents/notes/2026-12-23-desktop-product.md` and `docs/notes/desktop-main.md` (desktop parity rewrite and release verification).
