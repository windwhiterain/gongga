# Clickable paths and Markdown links in TUI and Desktop

User verdicts: TUI first, then Desktop (`Desktop的link也支持上`, and shared logic between the two UIs lives in `client` where possible); R3 for files on another machine (fetch to a local copy and open that copy); D1 (system default application, no configured editor or line-jump launcher); existence verdict **A**: local target paths must exist at recognition, while remote paths stay lexical and are not probed. **Content/layout separation (2026-12-24, `link是内容决定的，跟排版有什么关系`)**: recognition belongs to content and place, never to layout — a width change projects existing byte intervals onto new rows without scanning or probing, and a token the wrap breaks over several rows stays one link. `SPEC.md` is unchanged by links: transport reuses quiet native `read_path` and the `FetchPath`/`PathChunk` wire messages.

## Shared logic in `client::link`

`crates/client/src/link/` holds what both pipe front-ends share:

- `scan.rs`: lexical token scanning (`span_pieces`, `text_pieces`, and `*_cached` variants sharing a `LinkCache`) into `LinkPiece { text, target }`, filtered through `LinkCheck`; `content_links` scans a whole text once into `ContentLink { start, end, target }` byte intervals, so a token broken by any wrap stays one link. A `DocumentSpan` with semantic `target` links its whole text; otherwise `Text`, `Heading`, `Strong`, `Emphasis`, `Strike`, and `Code` spans are scanned for `http(s)://` URLs and path-like tokens. Whole trimmed inline-code paths (including spaces) link whole; fenced code and markers are not scanned. Pieces concatenate back to the input run, so byte and column ranges computed over pieces match the drawn text exactly.
- `resolve.rs`: `resolve(&LinkTarget, Option<&LinkPlace>, server_local, local_cwd) -> Result<ResolvedLink, String>` and `server_is_local`. `ResolvedLink` is `OpenUrl`, `OpenPath` (proven local machine only), or `FetchPath` (canonical `remote://<machine>/<abs>` plus safe basename and label). `server_is_local` is true only for omitted/loopback endpoints.
- `fetch.rs`: `SnapshotFetcher` owns sequential base64 chunk decoding, offset continuity checks, `create_new` snapshot files, next `UiIntent::FetchPath` intents, partial-file deletion on any error, and `cleanup()` (also on `Drop`) of only its own cache directory under `<local project>/.dev/opened-links`. Prefixes are `tui-links-` and `desktop-links-<pid>-<nanos>`. Fetchers touch disk only on `start`, never at construction.
- `mod.rs`: `LinkPlace`, `LinkCheck` (the window's place, server locality, and local cwd), `LinkRange` (terminal display columns), and binary-search `lookup` (`partition_point` checking `start <= col < end`).

## Target before display text

`DocumentSpan.target` (`Url` or `Path`) comes from client `document.rs` parsing. A Markdown link's label run and its printed `(url)` run carry the same target, so a label without an address is still a link. Neither front-end re-parses printed display text to recover a Markdown destination. Bare URLs and paths in prose, inline code, and plain rows or fold summaries are scanned from spans/row text via `client::link`. `:line[:col]` suffixes are split before opening and kept in the label/status; D1 opens the file itself.

## Existence check (verdict A)

`LinkCheck::allows` resolves each candidate before it becomes a link. `OpenUrl` is always allowed; `OpenPath` is allowed only when `path.exists()` is true now; `FetchPath` stays allowed without a peer probe; an unresolvable target is dropped. This covers bare and relative paths, inline code, semantic Markdown path targets, `file:` URLs, and `:line[:col]` suffixes (resolved and stripped before the check). A missing local path gets neither link ink nor a hit range; a rejected `SpanClass::Link` is drawn as plain `Text`.

Checks are lazy: a block arriving in a fetched page is wrapped for placement but **not** scanned or probed until a frame draws it (or a click hits it). `Entry::ensure_links` is the one recognition point, called by `ensure_history_links` for exactly the visible history blocks and `ensure_active_links` for the reservation's block — so an off-viewport block in a page of `keep_rows` objects costs no probe. A block already drawn keeps its links current incrementally on append (the growing tail); a stale block re-recognizes whole on its next draw. `LinkCheck::allows_cached` memoizes existence verdicts by resolved path in a `LinkCache` shared across one block's pass (`content_links`, `document_lines`, its fold rows), so a path repeated within the block probes once; "exists now" is judged at the draw. A place change marks the affected entries stale (`set_link_places` diffs per window — a new session adds a name no block wears yet, costing the rest nothing; `configure_links` moves every window); they re-recognize on their next draw. Desktop builds a `LinkCheck` from the window's `Listed` row, `state.server_local`, and `state.local_cwd` for each memoized entry view. A file created or removed later is observed on the next draw of the block. Remote missing files still appear as links under verdict A and report their error when fetched.

## Draw and hit in TUI

`Log` stores `body_links` and `fold_links` as display-column ranges, but they are projections, not recognitions. A plain block keeps `body_content: Vec<ContentLink>` — byte intervals over its canonical `text`, scanned by `client::link::content_links` only when `ensure_links` runs at a draw; `layout` wraps and then `project_ranges`/`project_ranges_from` cut those intervals onto the wrapped rows by pure byte-to-column arithmetic. Arrival (`rebuild`) and place change (`relink`) mark `links_stale` and clear the ranges without scanning; an append re-recognizes the growing tail (from `recognize_from`, the byte after the last separator) only for an already-drawn block, and projects only the rows it rebuilt. Fitted document rows are styled **plain** at arrival (`fit_document` → `document_lines_plain`, no I/O); `ensure_links` re-runs `document_lines` with one shared `LinkCache` to add link ink when the block is drawn. A width change is answered by the client's refit arriving as new rows; a place change by `relink` marking stale. Fold summaries are recognized in `ensure_links` with one shared cache (width-cut derived rows, at most two). The draw entry points (`window`, `split_with_min_history`, `streaming_overlay_frame`) and the hit lookups (`link_at`, `streaming_link_at`) ensure the blocks they draw/hit before reading ranges. `crates/tui/src/link/mod.rs` builds ratatui lines and document ranges together from `client::link::span_pieces_cached`. Label offsets and `text_width` use the same width function as `view_row`.

`Screen::link_at` reuses `cell_at`. A plain left click on a link glyph opens it and returns before `item_at` or `toggle_at`, never folding/unfolding the row. Link ink is `Indexed(117)` blue underlined.

## Draw and hit in Desktop

`crates/desktop/src/ink.rs` builds Rune `Span` and `rune::Link` byte ranges from `client::link::span_pieces` (`document`) and `text_pieces` (`plain_links`) under the entry's `LinkCheck`. Linked runs get `k.c.info.fg` underlined ink. `Link` ranges are attached with `.link(...)`, which is a primary hit owner in Rune (`owns_primary_press_at` includes `link_at`), so clicking a link inside a fold summary's `toggle_area` opens the link without toggling the fold; clicking elsewhere on the summary row still toggles.

Because Rune's `on_link` callback receives only the link's string `id`, `rune::Link.id` is `serde_json` of the semantic `LinkTarget` (contract in `state::open_link`), `.href(...)` is the clean URL or raw path for Rune's Copy Link menu and accessibility, and `.label(...)` is the visible label. Callbacks capture the pane's window name; `state::open_link` looks up `Listed.cwd`/`remote` from `state.model.sessions` and `resolve`s with `state.server_local` and `state.local_cwd`.

Links appear in Markdown prose (`prose_text`), non-foldable plain rows (`marked_text`), fold summary rows and tool tags, expanded plain bodies, call summary fields, and call field values. Code editor blocks and tables are not link-scanned.

## Machine placement and opening

A `Listed` row carries its session's `cwd` and `remote`. `resolve` applies SPEC path rules:

- `remote://local/...` (also `none` or an empty machine name) names the server's own machine; another `remote://<name>/...` names that peer and its tail must be absolute.
- A bare or relative path belongs to the session's `remote` machine (or the server's machine when `remote` is `None`), joined with the session's `cwd` in slash spelling without host `PathBuf` rules for a peer.
- `remote://local` is local on the UI machine only when `server_local` is true (`local == true`); a bare path is local only when the session has `remote: None` and `server_local` is true.
- Every other path is canonicalized as `remote://<machine>/<absolute>` and fetched. Non-local server or peer paths are never quietly opened on the UI host.

HTTP, HTTPS, and `mailto:` pass `resolve`; `file:` goes through `url::Url::to_file_path`; other schemes are refused with a status error.

- TUI opens URLs and local paths with `open::that_detached` on a Tokio blocking worker (`shellexecute-on-windows` -> `ShellExecuteExW`) and reports completion/error on the status line.
- Desktop opens `OpenUrl` with Rune `Tx::open_url` and `OpenPath` (and finished snapshots) with Rune `Tx::open_path` (desktop-shell feature: native default handler off the UI thread). In non-interactive/scripted runs Rune sets `open_urls_natively = false`, so requests are recorded headlessly (`rune: open_url ...` / `rune: open_path ... (headless: not opened)`) instead of launching apps. Status is reported through `model.note`.

## R3 lifecycle and transport

Both UIs use `client::link::SnapshotFetcher` for another machine's regular file:

1. `start` creates `<local project>/.dev/opened-links/<ui>-links-<pid>-<nanos>/` and a new `<request>-<sanitized basename>` file with `create_new`, preserving the extension.
2. The UI sends `UiIntent::FetchPath { request, path: canonical, offset }` for one chunk and sends the next only after `RenderMessage::PathChunk` arrives. `client` maps it to quiet `read_path` (`list_paths` pattern, no command echo row; `SPEC.md` unchanged) and streams answers via `Sink::path_chunk`. Server disconnect drains outstanding reads into error chunks.
3. `Space::read_chunk` / `read_path` use the runner's `READ_CHUNK` size (no added budget), refuse non-regular files before reading, and return base64 `data`, next `offset`, `eof`, `error`. `SnapshotFetcher` checks `next_offset == offset + decoded_len` and non-empty non-EOF chunks before `write_all`.
4. On EOF it flushes and closes the file and returns `FetchProgress::Open`; the UI then opens the local snapshot. On any error it drops the handle, deletes the partial file, and returns `Failed(message)` for the UI's status/error note. Desktop also calls `cleanup()` when its client pipe ends.
5. On normal UI exit (`Drop`), the fetcher closes open file handles and removes only its own `{tui,desktop}-links-*` directory after verifying its parent chain `.dev/opened-links`. External editors holding the snapshot lose it on exit, and forced termination can leave a stale directory; that is the documented R3 lifetime.

Desktop transport path: `Model::apply_frame` returns `Effect::PathChunk` (never stored in `Model`), and `state::poll` passes it to `State::receive_path_chunk` -> `SnapshotFetcher::receive`; `Next` sends `UiIntent::FetchPath` through `state.send`, `Open` calls `tx.open_path`, `Failed` writes an error status note.

## Verification boundary

No new Rust tests were added. `gongga-mock-client` keeps `#reply <path_chunk frame>` (popped one per `fetch_path` intent with real request id filled in) and `GONGGA_MOCK_INTENT_LOG` / `GONGGA_MOCK_PID_FILE`. Rune headless/script runs record `open_url` and `open_path` requests without launching browsers or apps, and link nodes appear in `--tree` output with `role: "link"`, `rect`, `label`, and `key` (serialized `LinkTarget`), allowing real click scripts to tap exact link glyph centers.
