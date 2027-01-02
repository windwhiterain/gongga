# Desktop clickable links and shared `client::link`

- User requests: `Desktop的link也支持上` and `两边UI共用的逻辑能提取出来放client就放client`.
- Branch: `feat/desktop-links`; worktree: `.worktrees/desktop-links` (rebased on `main` = `ee43a6d2`, single squashed commit).
- Constraints kept: `SPEC.md` unchanged; no new Rust tests; no panicking code; no added budgets/limits; builds via `cargo`; install copies untouched.
- Shared `crates/client/src/link/` now holds lexical span/plain scanning (`span_pieces`, `text_pieces`), `LinkPlace`/`LinkTarget`, `resolve` + `server_is_local`, `LinkRange`/`lookup`, and `SnapshotFetcher` (R3 sequential writes, offset check, `create_new` snapshot, partial cleanup, Drop cleanup of own `.dev/opened-links/<tag>-links-*` dir).
- TUI uses `client::link` through thin ratatui adapters in `crates/tui/src/link/mod.rs`; TUI `scan.rs` and `resolve.rs` deleted; TUI `pipe.rs` uses shared `server_is_local`.
- Desktop: `ink.rs` uses shared scanner for document and plain link spans + `rune::Link` (`id` = serialized `LinkTarget`, `href` = clean URL/raw path, `label` = visible label); `transcript.rs` threads window into `on_link` closures for prose, plain rows, summaries, expanded bodies, call summaries and field values; Rune link hit ownership prevents summary fold toggle (verified).
- Desktop opening uses Rune `Tx::open_url` (`http`/`https`/`mailto`) and `Tx::open_path` (local paths and snapshots). Non-interactive/script runs record headless `open_url`/`open_path` requests without launching apps. `Model` emits `Effect::PathChunk`, `State::poll` feeds `SnapshotFetcher` and sends next `FetchPath`; pipe end cleans fetches.
- Verification: evidence JSONs in `.dev/verify/<sha>-desktop-links.json` and `<sha>-tui-links-refactor.json`; desktop drivers `.dev/verify_desktop_links.py`, TUI smoke `.dev/verify_tui_link_smoke.py` (worktree `.dev`).
- Worktree `ship` checkout was switched to `main` (`608b8d`, protocol 43 = `crates/server/ship.toml`) for repo gates; outer gitlink unchanged because `.gitmodules` ignores it.
- Worktree private `gongga-agents` checkout switched to `main` (`6ff9dd7` = `origin/main`, has `uv.lock`); outer gitlink ignored by `.gitmodules`.
