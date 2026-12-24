# Clickable paths and Markdown links in TUI

User verdicts: TUI first; R3 for files on another machine (fetch to a local copy and open that copy); D1 (system default application, no configured editor or line-jump launcher). Desktop is not given link handlers in this step; its model only ignores the shared fetch control frame.

## Target before display text

`DocumentSpan` carries an optional semantic `target` (`Url` or `Path`) from client parsing. A Markdown link's label run and its printed `(url)` run carry the same target, so a label whose text contains no address is still a link. The TUI never re-parses printed text to recover a Markdown destination. Bare URLs and paths in non-link prose, inline code, and plain tool output or summary rows are found once per row when rows are built or refolded.

Inline code whose whole trimmed text is a path is linked whole, which covers paths containing spaces. Fenced code blocks and syntax markers are not auto-linked. Path scanning is lexical and never touches the filesystem on a frame or click path. `:line[:col]` suffixes are split before opening and retained in the displayed label/status; D1 opens the file itself.

## Draw and hit read the same intervals

`Log` stores `body_links` and `fold_links` beside the rows it lays out, as display-column half-open ranges (`link/mod.rs`). A document row's spans and ranges are produced together by `link::document_row`. Label offsets (`kind.mark()` on folded rows and label/tag on labelled body rows) are added by the same width function used by `view_row`. Lookup is `partition_point` binary search and checks both bounds (`start <= column < end`).

`Screen::link_at` reuses `cell_at`, the same pane/overlay geometry `code_block_at` and `item_at` use. A plain left click on a link's glyph opens it and returns from `handle_mouse` before `item_at` or `toggle_at`, so it never folds/unfolds the enclosing row. Clicks anywhere else keep the existing fold, copy, and session-selection gestures. Link ink is `Indexed(117)` blue underlined, including paths found in plain or inline-code runs.

## Machine placement

A `Listed` row carries its session's `cwd` and `remote` to the window. `link::resolve` applies SPEC path rules:

- `remote://local/...` (also `none` or an empty machine name in `space`'s spelling) names the server's own machine; another `remote://<name>/...` names that peer and its tail must be absolute.
- A bare or relative path belongs to the session's `remote` machine (or the server's machine when `remote` is `None`), joined with the session's `cwd` in slash spelling without using the host's `PathBuf` rules for a peer.
- A path on the TUI machine (`local == true`, which requires the server endpoint to be loopback or omitted and the session not on a peer) is opened directly.
- Every other path is canonicalized as `remote://<machine>/<absolute>` and fetched through the server. An unknown peer or non-local server is never quietly opened on the UI host.

HTTP, HTTPS, and `mailto:` links open directly through the default application; `file:` URLs go through `url::Url::to_file_path`. Other URL schemes are refused with a status error rather than handed to a shell.

## R3 lifecycle and transport

Opening a local URL or path calls `open::that_detached` on a Tokio blocking worker (`shellexecute-on-windows` uses `ShellExecuteExW` directly on Windows, avoiding PowerShell and UI stalls); completion or launch error is reported on the status line through a pipe-loop channel.

For another machine's regular file, TUI writes into `<local project>/.dev/opened-links/tui-links-<pid>-<nanos>/` (`.dev` is gitignored and inside the project, never OS temp outside it):

1. A new unique file `<request>-<sanitized basename>` is created with `create_new`, so reopening never overwrites a snapshot an editor already holds. The original extension is preserved so the OS default association applies.
2. TUI sends `UiIntent::FetchPath { request, path: canonical, offset }` for one chunk and sends the next only after `RenderMessage::PathChunk` arrives. `client::Client` maps it to a quiet `read_path` native server command (same pattern as `list_paths`, never echoed as a command row, and `SPEC.md` is unchanged) and returns answers through `Sink::path_chunk`. Server disconnect drains all outstanding reads into error chunks, so a fetch never hangs silently.
3. `Space::read_chunk` and `read_path` read in the runner's existing `READ_CHUNK` size (no new file-size budget or cap), refuse non-regular files before reading, and carry base64 `data`, next `offset`, and `eof`. TUI checks that each chunk starts at the expected next offset and decodes/writes sequentially.
4. On EOF TUI flushes and closes the file, then calls the system default opener on the snapshot. On any read, decode, or write error it drops the handle and deletes the partial file. On TUI exit (`Drop`) it deletes only its own `tui-links-*` directory after checking its parent is `.dev/opened-links`. Live open editor windows lose the cached copy once TUI exits, which is the documented lifetime of R3 copies here.

## Verification boundary

No Rust tests were added. `gongga-mock-client` gained test-stand-in directives `#reply <path_chunk frame>` (popped one per `fetch_path` intent, with the real request id filled in) and optional `GONGGA_MOCK_INTENT_LOG` / `GONGGA_MOCK_PID_FILE` outputs so real ConPTY runs can observe fetch intents and answer them without opening a browser.
