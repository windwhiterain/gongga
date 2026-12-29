# Clickable paths and Markdown links in TUI and Desktop

User verdicts: TUI first, then Desktop (`Desktop的link也支持上`, and shared logic between the two UIs lives in `client` where possible); R3 for files on another machine (fetch to a local copy and open that copy); D1 (system default application, no configured editor or line-jump launcher). **Only what the producer wrote (2026-12-26, `干脆放弃所有路径都要识别这个目标，只识别显示的`)**: a link is what the server or the message itself declared as a path, never what a scanner guessed from text; a bare URL is no link either (`they are unambiguous, but where they end is not`); and **no existence verdict**: a declared target is a link whether or not the file is there now. **Content/layout separation (2026-12-24, `link是内容决定的，跟排版有什么关系`)**: recognition belongs to content, never to layout — a width change projects existing byte intervals onto new rows without re-recognizing, and a token the wrap breaks over several rows stays one link. `SPEC.md` is unchanged by links: transport reuses quiet native `read_path` and the `FetchPath`/`PathChunk` wire messages.

## Where a link comes from

Three sources, and nothing else:

- **A Markdown link** in a body: `document.rs` parses `[words](url)` into a span carrying `LinkTarget`, and the printed `(url)` carries the same target, so a label without an address is still a link.
- **A written reference** in prose: `@file(...)` and `@multimodal(...)` become one span with a `LinkTarget::Path`, read by `protocol::reference::written` — the same reader the server resolves with. `@skill(...)` and `@session(...)` name a skill and a session, not a file, so they stay prose. The value is a target in SPEC's path spelling (`notes.md`, `remote://p/notes.md`); for `@multimodal(<path>, fps = <float>)` `Written.value` is `<path>` alone, so the span covers the whole reference while the click target is the path alone.
- **A tool call's path argument**: `Field.marks` (`protocol`), the bytes of the field's value that draw a path plus the decoded path. The server marks the arguments whose declared type is `path` / `list[path]`: a tool's from its own row, `gongga_cli`'s routed `args` from the command's published row (`commands::command_row`, read from the generated package schema). `session_config` rows are `Field`s too, so a `cwd` row is a link by the same rule.

Everything else is text with no links: exec output, prose paths, `a/b` in a sentence, `github.com/foo`, `~/.config/x` outside a mark, a path a result printed. Nothing is probed: `LinkCheck`, `LinkCache`, `is_path_candidate`, `split_position`'s callers in a scanner, `text_pieces`, `span_pieces` and `content_links` are all gone.

## Shared logic in `client::link`

`crates/client/src/link/` holds what both pipe front-ends share:

- `marks.rs`: `field_links(field)` — one field's marks as `ContentLink { start, end, target }` byte intervals over its value; `summary_links(head)` — the same for the folded row, from `Head::summary_marks`, which places each summary field's marks in `Head::summary`'s own text.
- `resolve.rs`: `resolve(&LinkTarget, Option<&LinkPlace>, server_local, local_cwd) -> Result<ResolvedLink, String>` and `server_is_local`. `ResolvedLink` is `OpenUrl`, `OpenPath` (proven local machine only), or `FetchPath` (canonical `remote://<machine>/<abs>` plus safe basename and label). `server_is_local` is true only for omitted/loopback endpoints. It also holds `split_position` (`:line[:col]`, never mistaking `C:`) and `is_absolute_path` (SPEC's spelling, never this host's `Path`).
- `fetch.rs`: `SnapshotFetcher` owns sequential base64 chunk decoding, offset continuity checks, `create_new` snapshot files, next `UiIntent::FetchPath` intents, partial-file deletion on any error, and `cleanup()` (also on `Drop`) of only its own cache directory under `<local project>/.dev/opened-links`. Prefixes are `tui-links-` and `desktop-links-<pid>-<nanos>`. Fetchers touch disk only on `start`, never at construction.
- `mod.rs`: `LinkPlace`, `LinkRange` (terminal display columns), `ContentLink` and binary-search `lookup` (`partition_point` checking `start <= col < end`).

## Target before display text

`DocumentSpan.target` (`Url` or `Path`) comes from client `document.rs` parsing (a Markdown link or a written reference). Neither front-end re-parses printed display text to recover a target: the span carries it.

`:line[:col]` suffixes on a target path are split before opening and kept in the label/status; D1 opens the file itself.

## Machine placement and opening

A `Listed` row carries its session's `cwd` and `remote`; the place travels through `LinkPlace`. `resolve` applies SPEC path rules:

- `remote://local/...` (also `none` or an empty machine name) names the server's own machine; another `remote://<name>/...` names that peer and its tail must be absolute, and a refusal quotes the doubled-separator spelling (`remote://p//x`) when that is all it lacks.
- A bare or relative path belongs to the session's `remote` machine (or the server's machine when `remote` is `None`), joined with the session's `cwd` in slash spelling without host `PathBuf` rules for a peer.
- `remote://local` is local on the UI machine only when `server_local` is true (`local == true`); a bare path is local only when the session has `remote: None` and `server_local` is true.
- Every other path is canonicalized as `remote://<machine>/<absolute>` and fetched. Non-local server or peer paths are never quietly opened on the UI host.

HTTP, HTTPS, and `mailto:` pass `resolve`; `file:` goes through `url::Url::to_file_path`; other schemes are refused with a status error. The place is read when a link opens, never when a row draws: a place that moves re-links nothing, and `Log::set_link_places` only replaces the map.

- TUI opens URLs and local paths with `open::that_detached` on a Tokio blocking worker (`shellexecute-on-windows` -> `ShellExecuteExW`) and reports completion/error on the status line.
- Desktop opens `OpenUrl` with Rune `Tx::open_url` and `OpenPath` (and finished snapshots) with Rune `Tx::open_path` (desktop-shell feature: native default handler off the UI thread). In non-interactive/scripted runs Rune sets `open_urls_natively = false`, so requests are recorded headlessly (`rune: open_url ...` / `rune: open_path ... (headless: not opened)`) instead of launching apps. Status is reported through `model.note`.

## Draw and hit in TUI

`Log` stores `body_links` and `fold_links` as display-column ranges, but they are projections, not recognitions.

- A **document block** keeps `document_rows: Vec<Vec<DocumentSpan>>`; `link::document_lines` and `document_lines_plain` turn each span's own `target` into a range over the bytes it draws. `document_rows` is styled **plain** at arrival (`fit_document`, no ink); `ensure_links` re-runs `document_lines` to add link ink when the block is drawn.
- A **call block** keeps `call_links: Vec<ContentLink>` — the byte intervals of `Head`'s fields inside `call_detail(head)`'s body text, computed by the same walk that composes it — and `recognize_body` takes them as `body_content`. Its folded row's links are `link::fold_links(head, row)`: the summary's marks clipped to the row `cut` kept. Every other block's body has no links.
- `project_ranges`/`project_ranges_from` cut `body_content`'s byte intervals onto the wrapped rows by pure byte-to-column arithmetic. Arrival (`rebuild`) and an append mark `links_stale` without recognizing; the draw entry points (`window`, `split_with_min_history`, `streaming_overlay_frame`) and the hit lookups (`link_at`, `streaming_link_at`) ensure the blocks they draw/hit before reading ranges.
- `crates/tui/src/link/mod.rs` builds ratatui lines and their ranges together from the spans' targets (`document_row`) and the marks (`fold_links`); label offsets and `text_width` use the same width function as `view_row`.

`Screen::link_at` reuses `cell_at`. A plain left click on a link glyph opens it and returns before `item_at` or `toggle_at`, never folding/unfolding the row. Link ink is `Indexed(117)` blue underlined.

## Draw and hit in Desktop

`crates/desktop/src/ink.rs` builds Rune `Span` and `rune::Link` byte ranges from `document(rows)` (each span's `target`) and `marked_links(text, links)` (a field's `field_links`, or a summary line's marks shifted by the composition's own walk). Linked runs get `k.c.info.fg` underlined ink. `Link` ranges are attached with `.link(...)`, which is a primary hit owner in Rune (`owns_primary_press_at` includes `link_at`), so clicking a link inside a fold summary's `toggle_area` opens the link without toggling the fold; clicking elsewhere on the summary row still toggles.

Because Rune's `on_link` callback receives only the link's string `id`, `rune::Link.id` is `serde_json` of the semantic `LinkTarget` (contract in `state::open_link`), `.href(...)` is the clean URL or raw path for Rune's Copy Link menu and accessibility, and `.label(...)` is the visible label. Callbacks capture the pane's window name; `state::open_link` looks up `Listed.cwd`/`remote` from `state.model.sessions` and `resolve`s with `state.server_local` and `state.local_cwd`.

## R3 lifecycle and transport

Both UIs use `client::link::SnapshotFetcher` for another machine's regular file:

1. `start` creates `<local project>/.dev/opened-links/<ui>-links-<pid>-<nanos>/` and a new `<request>-<sanitized basename>` file with `create_new`, preserving the extension.
2. The UI sends `UiIntent::FetchPath { request, path: canonical, offset }` for one chunk and sends the next only after `RenderMessage::PathChunk` arrives. `client` maps it to quiet `read_path` (`list_paths` pattern, no command echo row; `SPEC.md` unchanged) and streams answers via `Sink::path_chunk`. Server disconnect drains outstanding reads into error chunks.
3. `Space::read_chunk` / `read_path` use the runner's `READ_CHUNK` size, refuse non-regular files before reading, and return base64 `data`, next `offset`, `eof`, `error`. `SnapshotFetcher` checks `next_offset == offset + decoded_len` and non-empty non-EOF chunks before `write_all`.
4. On EOF it flushes and closes the file and returns `FetchProgress::Open`; the UI then opens the local snapshot. On any error it drops the handle, deletes the partial file, and returns `Failed(message)` for the UI's status/error note. Desktop also calls `cleanup()` when its client pipe ends.
5. On normal UI exit (`Drop`), the fetcher closes open file handles and removes only its own `{tui,desktop}-links-*` directory after verifying its parent chain `.dev/opened-links`. External editors holding the snapshot lose it on exit, and forced termination can leave a stale directory; that is the documented R3 lifetime.

Desktop transport path: `Model::apply_frame` returns `Effect::PathChunk` (never stored in `Model`), and `state::poll` passes it to `State::receive_path_chunk` -> `SnapshotFetcher::receive`; `Next` sends `UiIntent::FetchPath` through `state.send`, `Open` calls `tx.open_path`, `Failed` writes an error status note.

## Left out on purpose

- **A path in prose**: `crates/client/src/link/scan.rs` and its token scanner are gone (`只识别显示的`).
- **A bare URL**: where it ends is ambiguous in prose (`https://x/a(b)`), and a wrong end is a wrong link.
- **An existence verdict**: the server's mark is a statement about a type, not a claim about a disk; `@file(x)` pointing at a peer's file, an `exec` `cwd` not created yet, and a `bin` that is a program name all link, and a click that finds nothing says so on the status line.
- **A result row's paths** are the command's declared shape's: `run_command` walks the function's `returns` (`$ref` into the package's `$defs`, `properties`, `items`, `anyOf`, `additionalProperties`) and marks every leaf whose `x-type` is `path` in the answer's own text. The marks ride `ToolAnswerEvent.links`, the stored result row's `"links"`, and `RenderMessage::Stream.links`; the TUI keeps them as `Entry::result_links` and Desktop as `Entry::links`. A command that declares no return shape links nothing.

## Verification boundary

No new Rust tests were added. `gongga-mock-client` keeps `#reply <path_chunk frame>` (popped one per `fetch_path` intent with real request id filled in) and `GONGGA_MOCK_INTENT_LOG` / `GONGGA_MOCK_PID_FILE`. Rune headless/script runs record `open_url` and `open_path` requests without launching browsers or apps, and link nodes appear in `--tree` output with `role: "link"`, `rect`, `label`, and `key` (serialized `LinkTarget`), allowing real click scripts to tap exact link glyph centers.
