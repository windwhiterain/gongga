# TUI streaming tail (2026-12-02)

## Objective

Active streaming blocks live outside each window's sealed-history `Vec`, render
separately, and remain visible at the newest position while history scrolls.

## Completed

- `Ledger.streaming` holds active stable block IDs; sealed `blocks` and its
  Fenwick index hold history only.
- `Log::split` reserves the active tail first and gives history the remaining
  pane height. History scroll bounds, anchoring, trimming and paging use that
  history height.
- Rendering, copying, clicks and box-wheel hit-testing all use the same split.
  The back-to-bottom hint is confined to history and cannot cover the tail.
- Late Newer pages retain their index-ordered insertion before live blocks.
- Window deletion, clear/rewind, layout and reflow include active blocks.

## Verification

- `cargo build`: pass.
- `cargo test -p gongga-client`: 7 passed.
- `cargo test -p gongga-tui`: 10 passed.
- `cargo fmt --check`: pass.
- `test-layout-check --config test-layout.toml`: 0 violations.
- `comments-check` on each changed Rust file: pass.
- Full-repo comments baseline: pre-existing violations outside this change.
- `scripts/skill_contract.sh`: pass.
- `scripts/ship.sh --check`: protocol 19 matches; pre-existing origin/main
  divergence remains.
- Real-process L3: `streaming-tail.script`, 245 frames, exit 0. Frames show the
  active answer at the pane bottom while the history above is scrolled to blank;
  scrolling down restores the newest user marker. See
  `.dev/verify/streaming-tail-frames.txt` and
  `.dev/verify/streaming-tail.json`.

The live harness's generated fake roster needed explicit zero pricing for this
build. That temporary harness edit was reverted; no test or harness workaround is
part of the change.

## Follow-up: one fixed-fold streaming block

The operator corrected the first shape: a window may have only one streaming
block, and its height must not grow with content. `Ledger.streaming` is now an
`Option<BlockId>`; starting a new stream seals the previous one. The active block
is collapsed to one summary row or expanded to the whole pane, with a separator
above it when history remains.

The operator also exposed a blank collapsed summary for client-rendered markdown:
the summary now reads the first styled document row rather than empty `text`.

The expanded active block now uses `inner = usize::MAX` as follow-newest state.
Appends clamp it to the new newest row; a wheel press stores the concrete row the
operator chose and later appends preserve that position. Switching sticky sessions
also pins the target to its newest rows.

The toolchain was restored. `cargo fmt`, `cargo build`, 7 client tests and 10 TUI
tests pass. A full-pane stream no longer trims or scrolls invisible history:
history is pinned while its height is zero, so collapsing the stream returns to
the newest rows instead of an old offset.

Real-process verification `.dev/verify/streaming-scroll.script` passed: the
expanded box scrolled its answer tail away and back (sentence occurrence count
2 -> 1 -> 2), collapsing it did not poison history scrolling, clicking the
session restored the newest marker, and the command row remained visible. See
`.dev/verify/streaming-scroll-frames.txt`.

## Follow-up: empty terminal document and pending Older page

The provider's terminal `Document` can use a fresh key with no rows. It now seals
the active answer rather than leaving that answer stranded in streaming and adding
an empty history block. A single-turn real run shows the complete answer once in
history.

Pinning a session cancels its pending Older/Newer requests. A late Older page also
keeps the pane at bottom when it was pinned before the page landed. The combined
click/user-event scenario passed: click restored the newest marker, the new user
event block rendered, and the command row remained visible.

The live client then exposed a separate cause: sticky `tui` had
`render_session = false`, so its events had no window. Layout now keeps the sticky
session in the shown set, and a live `User` row pins its own window to bottom.
Historical page replay does not pin because it uses finished page entries.
Deduplication was rejected by the operator. The fix must make requests ask only
for missing rows; journal and renderer apply paths remain append-only.

The streaming reservation is now fixed at `block_size` rows even when no block
is active. Collapsed content uses the bottom summary row; expanded content fills
the reservation and follows its newest row until the operator scrolls it. This
keeps history geometry stable across stream start, growth, fold and completion.
The combined real-process scenario verified user-row keep-bottom, command/event
visibility, fixed-height expansion and wheel scrolling. Repeated paging without
dedup kept every user marker at most once per frame.

The fold flag now belongs to the streaming region, not the active block. The
region reserves one row collapsed or `block_size` expanded even when empty, and
clicking anywhere in it toggles. Prose messages also echo the expanded
`send_message` command in the command row. Hidden windows keep renderer blocks
so local command echoes survive hide/show; transcript refill still clears before
replay, and the hide/show scenario kept each row at most once.
