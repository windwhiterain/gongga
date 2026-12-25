# Lazy history load (2026-12-25, user: 为什么加载history这么卡 / 我不是让你lazy吗)

The watch subscription and the content/layout link separation were lazy about
*subscription* and *reflow*, but the history-load path still processed the whole
fetched page eagerly. The remaining lag was the TUI recognizing links — and probing
the filesystem (`path.exists()`) — for EVERY block in a fetched page at insertion,
viewport or not. A page is up to `keep_rows` (800) objects; tool outputs full of
paths meant hundreds of synchronous stats on the render thread (UNC-looking tokens
can block seconds each).

## What was still eager (found by reading the load path)

- TUI `insert_page` → `page_entry` → `rebuild`/`fit_document` recognized links and
  probed for every block at arrival.
- (Client `page_rows` markdown-parses every assistant block — measured 218µs for 30
  rows: pure CPU, negligible, NOT the bottleneck. Left as is; one parser, heights
  known for placement.)

## Fix: recognition is draw-lazy

- `Entry.links_stale`: arrival (`rebuild`) and place change (`relink`) wrap/style
  but mark stale and clear ranges — no scan, no probe. Documents style plain at
  arrival (`document_lines_plain`).
- `Entry::ensure_links` is the one recognition point. The draw entry points
  (`window`, `split_with_min_history`, `streaming_overlay_frame`) call
  `ensure_history_links` (exactly the visible history blocks) and
  `ensure_active_links` (the reservation's block); hit lookups (`link_at`,
  `streaming_link_at`) ensure the hit block. Off-viewport blocks never probe.
- A drawn block keeps links current incrementally on append (growing tail); a stale
  block re-recognizes whole on its next draw.

## Measurement (temporary instrumentation, removed)

- `insert_page ... probes=0` always (was: a probe per path token across the page);
  insertion ~150-700µs (pure wrap).
- `ensure_history window=main visible_blocks=10 probes=82` — probes scale with the
  VISIBLE blocks, not the page; scrolling to 16 visible probes only the new ones.
- Client `page_rows` 30 rows = 218µs; fresh-window load to first page frame ~15ms.

## Verification

- Full sweep 11/11 exit=0; head_refill/multi_client/client_notice/async_skill exit=0.
- Gates: build, fmt --check, comments-check, test-layout, git, submodule, dry-run,
  skill, handoff, python, migrate, ship --check --local: all exit=0.