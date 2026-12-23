# Product-grade desktop parity — handoff state (2026-12-23)

Session `desktop/cool` (kimi-coding/k3.2-flash). Handing off on Context notice (not user-stopped).
**All work happens in worktree `C:/resource/gongga/.worktrees/desktop-product`, branch
`feature/desktop-product`. Do not edit main checkout directly. Do not touch live home.**

## Objective (user request)

User asked (Chinese): "参考TUI，将desktop未能完全展现的信息展现完，并将desktop打造为能够正式发布的产品级desktop"
with `@skill(image)` for viewing screenshots.
Standing rules: `@skill(whiting-dev)` + `AGENTS.md` — no Rust tests written, no panicking code
(no unwrap/expect/panic, safe indexing), no compatibility fallback, invariants in comments,
no limits/budgets on product data, builds via `mbx <cargo subcommand>` only (never cargo directly),
temp writes only inside project (`.dev/`), own worktree per feature, merge to main at checkpoints
and delete feature branch after final merge. Never modify installed home copies.

## Branch / commit state

Worktree `.worktrees/desktop-product` (mbx-managed target symlink exists; Rune graph is compiled
and cached in mbx, incremental `gongga-desktop` rebuild takes ~20-30s).
Commits on `feature/desktop-product`:
- `19fb2e0e` — merge of prior unmerged `feature/desktop-fix` (`0de793ee`) into `main` (`6264835e`)
  plus moving pure `tree.rs` and `clipboard.rs` from `tui` to `client` (`client::tree`, `client::clipboard`;
  TUI re-imports via `use client::... as ...`), windowless clipboard `Command` helper via `console::apply`,
  clipboard paste image dir renamed `gongga-clipboard`, `client::child::spawn_program` added
  (and Windows client spawn `creation_flags(console::flags(0))`). Notes moved `tui-tree.md` -> `client-tree.md`,
  `tui-clipboard.md` -> `client-clipboard.md` with `docs/notes/README.md` updated.
- `02fc830f` — desktop rewrite: `model.rs` TUI-faithful render-wire state machine; new `state.rs`,
  `transcript.rs`, `session_list.rs`, `chrome.rs`, `view.rs`; `ink.rs` on OpenCode theme; `pipe.rs`
  single-thread owner loop with sequential client swap (`restart_client`) for `RenderMessage::Evolve`;
  `main.rs` windows_subsystem windows + AttachConsole + early `--help`/`--version` (exit 0) and clap
  errors (exit 2 without opening window). Dependencies added in `crates/desktop/Cargo.toml`:
  `rune-kit` (same pinned rev `3ed4d2b...`, `default-features=false`, `features=["syntax","code-editor","menu"]`),
  `rune-theme-opencode` (same rev), `console`, `windows-sys` (Win32 Console).
- Uncommitted WIP (commit this handoff snapshot right after formatting):
  `state.rs` (initial `Viewport` sent in `poll` for any shown window not yet in `views` — CRITICAL FIX,
  plus `entry_menu`, `last_draft` poll-diff draft sync, `session_menu` generic anchor, Ctrl+V only in
  `completion_physical` physical `KeyV`), `transcript.rs` (fold row `.key("fold-row-{entry.key}")`,
  memo version includes `(revision, open, block_size, box_edge, advance_bits, clock_label)`,
  result marks `kind.symbol()` except plain Call heads, inline `▌` caret in last row, ghost copy,
  context menu, `.items_stretch()` added to `document_rows` col and `assistant_view` col,
  bottom button `.key("bottom-btn-{window}")`), `chrome.rs` (`on_edit` is pure accessor
  `|state| &mut state.draft` — do NOT call mutating code in on_edit, Rune invokes it as borrow accessor;
  completion popup renders ALL candidates in `.max_h(318).scroll` with Up/Down `scroll_into_view`,
  anchored `.anchored("composer", Side::Top, ...)`), `ink.rs` (heading size 16.5, `Link::new(...).href(url)`),
  `scripts/desktop_mock_frames.txt` (real `c:<id>`/`t:<id>` wire shapes, rich transcript),
  `scripts/desktop_selftest.sh` (thin bash wrapper) + `scripts/desktop_selftest.py` (17 mock checks),
  new `scripts/desktop_live_selftest.sh` + `scripts/desktop_live_selftest.py` (real server e2e).

## What is verified (exit codes observed)

1. CLI: `gongga-desktop.exe --version` exit 0 prints `client::protocol::version_line()`; `--help` exit 0;
   `--bogus-flag` exit 2 with stderr error and NO window.
2. `bash scripts/desktop_selftest.sh`: **PASS (exit 0)** before the latest `items_stretch` / light-script
   edits (17/17 checks: SPEC vertical chrome geometry order, marks/results/quota/hotkeys, code card
   syntax highlight + clean source, inline caret, live clock, click unfolds call fields + result body,
   group fold + PageUp shows bottom button, bottom button returns to newest, physical Tab completion
   and follow-up popup, `Older`/`Newer at`/`Drop` counts ordering via y positions, `Draft` not overwriting
   non-empty composer, Shift+Up recall, Ctrl+V real OS clipboard paste once, light theme). Must re-run
   after next fix. Screenshots saved `.dev/desktop-selftest/last/`, verify JSON `.dev/verify/<sha>-desktop-selftest.json`.
3. `bash scripts/desktop_live_selftest.sh` latest run (before `items_stretch` compile? `items_stretch`
   WAS built in that run): 13 of 16 checks PASS, 3 FAIL (details below). Passing real evidence:
   - Fake local LLM HTTP server (`scripts/fake_llm.py`) + real `gongga-server` in worktree `.dev` home,
     `GONGGA_KEY` explicit, `GONGGA_HTTP_BIND` dynamic, `GONGGA_SHIP_URL` pointing to a local mirror
     branch `main` at commit `d64bfac9dc...` (`protocol = 40`, matching `crates/server/ship.toml`).
     Do NOT clone main's current `ship` HEAD (protocol 41 -> server refuses startup exit 2).
   - HTTP `/hello` with `Authorization: Bearer <GONGGA_KEY>` works; server command RPC is HTTP
     `POST http://<server.http>/cmd` body `{"name":...,"args":...,"skill":null}`. `set_session` takes
     `config` = `{"model_config":{"model":"fake/flash-fake"}}` (NOT top-level `model` arg; roster model
     needs `price = { input=0.0, cache_read=0.0, output=0.0 }`).
   - Live native window with `--window-script` (wall-clock; live replay SKIPS `AwaitKey` and does NOT
     reliably replay `physical` kinds — use `tap`/`focus_key`/`type`/`key` kinds only, and use
     `{"type":"key","name":"q","cmd":true}` for Ctrl+Q, not `physical`):
     sticky header click sets sticky, typing pure text + Enter runs a REAL turn where fake LLM calls
     real `read` tool -> `tool_calls` row `finished_at` set and output contains
     `DESKTOP_LIVE_READ_MARKER_42`, `messages.display` has markdown answer. Live OS window PNG captured
     via PowerShell `PrintWindow` (`capture.ps1`), Ctrl+Q exits desktop code 0, child `gongga-client`
     pids all reaped (no orphans).
   - Second scenario group: headless `--script` + `--realtime` + `--snap` + `--tree` with REAL
     `gongga-client` child (`--client_only --server <udp> --key <key>`). Expanded real tool result body
     (`DESKTOP_LIVE_READ_MARKER_42`) and head fields drawn; Ctrl+Click (`hold:"ctrl"` then tap then
     `hold:""`) adds `pane-e2e/beta` side by side horizontally with `pane-e2e/alpha`; typing
     `/set_session{"id":"e2e/from_window","config":{"model_config":{"model":"fake/flash-fake"}}}`
     with `"every":0.01` and Enter at `t=2.5` (type starts 0.3, string ~95 chars -> ~1s to type; earlier
     failure was Enter at t=3.5 with default `every=0.035` = 3.3s typing, cutting string in half!)
     created real SQLite `sessions` row `e2e/from_window` with model `fake/flash-fake`.

## Three still-failing checks in `desktop_live_selftest.py` (exact failure)

In `run_real_headless("real-markdown", ...)` (first headless run after live window):
script = tap `pane-e2e/alpha` at t=0 (`wait_s:25`), trailing move at t=4.5.
- `real-client markdown answer drawn as document spans` FAIL: no tree element `text` contains
  substring `"Live desktop answer"`.
- `real-client user message drawn` FAIL: no tree element `text` contains `"Read the sample file and answer"`.
- `markdown prose spans full pane width` FAIL (`prose_wide` false, width < 200px).

Hypothesis from prior screenshots (`real-tree.png`, `live-transcript.png`):
Markdown answer WAS rendered by desktop (screenshots showed big bold `Live desktop answer` and
`The read result arrived...` and green `✓ 322ms`), BUT text was broken into tiny ~4-char lines
(`Live de` / `sk` / `top`) because desktop reported a too-small `Columns` value in `UiIntent::Columns`
to real `gongga-client` (`PipeFrontend` wraps `Document` rows at client `note_columns(width)`).
Because client rows are hard-wrapped into tiny pieces, `prose_text` joins them with `\n` so the
substring `"Live desktop answer"` has newlines inside it and fails `in t`, and prose width is tiny.
Next agent MUST inspect actual `Room` and `Columns` values sent by `State::report_measurements`
(`state.rs`): it computes `advance = measure[2] / 10.0` and `line_px = measure[3]` from
`cx.layout("measure-mono")` on hidden `.opacity(0.0)` text `"0000000000"`. Suspect `cx.layout` rect
width/height is physical px (scale 2.0) or wrong key width (or text element unmeasured/zero),
giving wrong `advance`/`line_px` and tiny `cols`/`room`. Fix robustly (e.g. compute mono advance via
Rune text measurement API or `.nowrap()` fixed-length mono string and clamp `Columns` sensibly to body
width; log/print sent `Room`/`Columns` in test run to verify real numbers). Also in `real-markdown`
assertion, compare whitespace-normalized concatenation of texts (or individual row words) and make
sure script waits long enough after refill for `Document` frames. After fixing, view
`.dev/desktop-live/last/real-markdown.png`, `live-transcript.png`, `real-expand.png`, `real-split.png`
with `image` skill `show` to visually confirm full-width clean markdown and two-pane split.

Also note live screenshot showed two markdown answer blocks and `↳ resume` between them — fake LLM
`FAKE_LLM_TOOL` emits tool call on first request of run; server/agent may run extra goal/resume step
because default `goal` or `resume` behavior — investigate only if relevant; SQLite turn check passes.

## Remaining work after live e2e green

1. Re-run BOTH `bash scripts/desktop_live_selftest.sh` and `bash scripts/desktop_selftest.sh`
   to green exit 0 (keep verdict lines and `.dev/verify/<sha>-*.json` evidence).
2. Sync docs (English, whiting rule "stale or rejected must be removed", doc rustdoc budgets):
   `docs/notes/desktop-main.md`, `desktop-model.md`, `desktop-pipe.md` still describe branch modules
   (`ink.rs`/`view.rs` only) and old behavior — update to current files (`state.rs`, `transcript.rs`,
   `session_list.rs`, `chrome.rs`, `ink.rs`, `model.rs`, `pipe.rs`), initial Viewport invariant,
   fold/`block_size`/`box_edge` semantics, completion and Evolve client-swap behavior; check
   `docs/notes/README.md` index entries for `desktop-*` notes match. Update `README.md` desktop
   install/use notes if bundle behavior changes. Update `.agents/notes/2026-12-23-desktop-product.md`
   final verdicts. Check `.agents/notes/2026-12-21-desktop-made-readable.md` historical note — can add
   line pointing to new note rather than rewriting history.
3. Verify distribution / release path ("产品级正式发布"):
   - `mbx build -p gongga-bundle --features desktop` (watch C: free space; mbx auto-gc guards 10 GiB;
     nested payload build goes through mbx cargo shim; earlier `mbx gc` freed ~14 GiB).
   - Verify bundle embeds `gongga-desktop.exe` alongside `gongga-client.exe` and `gongga desktop`
     route works (`gongga desktop --help` and `--version` exit 0, `--bogus` exit 2; use isolated
     `GONGGA_HOME` inside worktree `.dev/` for anything that touches a home). Bundle `main.rs` already
     has `desktop` word + `keeps_the_server` + `by_file_name` under `feature = "desktop"`, and
     `build.rs` passes `--desktop` to `scripts/build.sh`. Decide/confirm with user if asked whether
     `desktop` feature should stay opt-in (current README documents `--features desktop`) — do not
     change default-members without asking if ambiguous.
4. Merge latest `main` into feature branch if main advanced (check `git log main..origin/main`,
   `git fetch` optional — network may be slow; main ref locally moved twice during this session).
   Per `AGENTS.md` + `whiting-dev`: squash small step commits into one (user rule: "Squash the small
   step commits into one then merge") then merge to `main` in main worktree `C:/resource/gongga`
   (check main worktree clean first; do NOT disturb others' uncommitted WIP — stash only per
   whiting rule if blocking). Delete feature branch after final merge; worktree cleanup of our own
   `.worktrees/desktop-product` when done (note rule: session worktrees deleted by owner/parent).
   Leave prior `feature/desktop-fix` worktree untouched unless merging it to main makes branch
   deletion clean — it was already merged into ours.
5. Run ALL required gates with real exit codes (report any red honestly, never `--no-verify`):
   `mbx build`, `mbx fmt --check` (run `mbx fmt --all` before commits), `comments-check --config comments-check.toml`
   (compare to baseline; keep rustdoc root text <=120 chars before any heading, `# Invariant` <=400,
   inline `//` <=120 — several long doc comments written this session may exceed 120 root chars and
   need shortening into `# Invariant` sections), `test-layout-check --config test-layout.toml`,
   `bash scripts/submodule_clean_check.sh`, `bash scripts/git_check.sh`, `bash scripts/skill_contract.sh`,
   `bash scripts/migrate_chain_check.sh` (also runs in pre-commit), plus re-run
   `bash scripts/desktop_selftest.sh` and `bash scripts/desktop_live_selftest.sh` on final merged sha.
6. Clean `.dev` scratch we created (old mock runs, probe files `.dev/ws_*`, `.dev/tap_*`, etc. — `.dev`
   is gitignored; leave final `verify/` JSONs and last screenshots if useful, remove bulky run dirs).

## Safety / environment notes

- Live home is `C:/Users/17124/.gongga`; live server runs with many processes — NEVER connect a test
  to it and never kill by image name or broad CommandLine substring. Earlier ad-hoc run accidentally
  connected once via `--client_only --client-home` without `--home` (no server spawn/cancel occurred,
  read-only layout seen; mock staging now always passes isolated `--home` AND `--client_only` and
  stages mock as `gongga-client.exe`).
- Desktop debug runs with `windows_subsystem = "windows"` still print `--help`/`--version` via
  `AttachConsole` (verified exit 0 and output captured).
- Background `git gc` prints a harmless reflog lock warning on unrelated `worktrees/wt_recover/HEAD.lock`;
  commits themselves succeeded with all pre-commit hooks passing (no `--no-verify`).
- Disk C: fluctuates (other agents build concurrently; mbx auto-gc enforces 10 GiB floor). Check
  `df -h /c` before big builds; use `os.link` hardlinks in selftests to avoid binary copies.

## Continuation update (2026-12-23, post-compaction)

- Fixed narrow-column root cause: `measure-mono` was a direct child of root `col()` and stretched to full window width (1360pt), making `advance = 136pt` and `Columns = 7`. It now sits inside a `row()` with `k.ty.mono.lh(LINE_PX)`, measuring ~70pt (7.03pt advance) and `LINE_PX = 21` line height. `report_measurements` now reports only `Layout.shown` panes (matching TUI `Panes::rooms`/`columns`, no command-strip `body-cmd` overlap).
- Fixed non-head streamed rows dropping `entry.tag`: `entry_view` now draws `tag + text` for non-head rows (TUI `Entry::view_row`), fixing command results drawing a bare `→` without `session is now ...`.
- Live selftest prompt typing had default `every=0.035` and Enter at t=5.0 (0.8s after 4.2s start), which cut the user prompt to `Read the sample file an` IN THE STORED PROMPT ITSELF (SQLite `messages.content` proved it). Fixed script with `every: 0.01`.
- Observed exit codes: `bash scripts/desktop_selftest.sh` PASS exit 0 (17 checks); `bash scripts/desktop_live_selftest.sh` PASS exit 0 (15 checks, incl. new command result text check and full user message). Viewed all 4 live PNGs via image skill — full-width markdown, fields and split panes confirmed.
- Verified bundle release route: `mbx build -p gongga-bundle --features desktop` exit 0 (~4m18s). With isolated `GONGGA_HOME=.dev/bundle-home`, `gongga desktop --help` exit 0, `--version` exit 0, `--bogus-flag` exit 2; payload dir holds `gongga-desktop.exe`, `gongga-client.exe`, `gongga-server.exe` side by side.
- Docs synced in English: `docs/notes/desktop-main.md`, `desktop-model.md`, `desktop-pipe.md` rewritten to current files/owner loop/measurement/Evolve/selftests; `docs/notes/README.md` desktop sources updated; `README.md` local-build desktop note added; historical note linked forward. Shortened 3 desktop comment preambles to <=120 chars (transport.rs conflict resolved by taking main's already-short version); `comments-check` and `test-layout-check` both exit 0.
- Merged local `main` (incl. `6e586628` channel persistence opt-in, ship protocol 41) into `feature/desktop-product` -> `e6a05a14`. Rebuilt server/client/desktop/mock with `mbx build` (exit 0). On `e6a05a14`: `desktop_selftest.sh` PASS exit 0 (17 checks, 43.8s), `desktop_live_selftest.sh` PASS exit 0 (15 checks, 60.1s, ship mirror auto-found protocol 41 commit), `mbx fmt --check` exit 0, `comments-check` exit 0, `test-layout-check` exit 0, `submodule_clean_check.sh` exit 0, `skill_contract.sh` exit 0, `migrate_chain_check.sh` exit 0. Worktree's `ship`/`gongga-agents` submodules are uninitialized so `git_check.sh` and `handoff_selftest.sh` exit 1/2 on missing worktree submodule files (source line itself `ok`); both are run in main checkout after merging to main.
