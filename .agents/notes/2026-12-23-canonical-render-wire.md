# Canonical client render-wire operations

Date: 2026-12-23
Branch: `fix/canonical-render-wire`
Status: implemented, verified, merged, and evolved live.

## Invariants

- The client owns the transcript interval and is the only writer of canonical
  page order, deduplication, and trim bounds.
- Every `PastRow` carries its transcript index.
- `Insert.before` is the transcript index that must follow the inserted page.
- `Trim.[lo, hi]` is the client's new closed held interval.
- Index-zero live objects are newer than finished pages and survive `Trim`.
- Front-ends apply `Replace`, `Insert`, and `Trim`; they do not merge pages by
  ordinal, deduplicate transcript indexes, or count objects from an end.
- TUI page insertion keeps visible block tops and `offset` unchanged.
- Desktop uses the same canonical operations and stores each entry's index.

## Removed wire operations

`Older`, `Newer { at }`, and `Drop { first, last }` are removed. Their interval
semantics now live in `Client::settle_fill` and `Client::update`, which emit
`Insert { before }` and `Trim { lo, hi }`.

## Verification

- `cargo build` and `cargo check -p gongga-client -p gongga-tui -p gongga-desktop`:
  exit 0.
- `cargo test -p gongga-client render_wire::tests`: 4 passed.
- `cargo test -p gongga-tui --lib`: 10 passed.
- Full real TUI gate: 17 cases, 0 failures.
- Desktop selftest: all checks passed, including canonical Insert/Trim order.
- Concurrent client interval probe on the final staged build: 3158 frames;
  per-window indexes were unique, gap-free, and strictly increasing while live
  messages raced Older/Newer fills.
- Desktop selftest against the main Desktop binary: all checks passed.
- TUI resize replay: `ROW25` stayed on terminal row 12 from width 100 to 60.
- Second-session layout replay: the first pane's `ROW25` stayed on row 12.
- `cargo fmt --check`, `comments-check`, `test-layout-check`, and
  `submodule_clean_check`: exit 0.
- Live UI evolve: build `98f92d15671e`, TUI `66804`, client `42096`,
  `client.lock=42096`, server parent `66804`; server replayed and resumed 2 turns.
