# Evolve post-check and B1(1) streaming Document cadence (2027-01-02, session `perf`)

## Live evolve of `cc29bbe1` (done)

- Worktree `.worktrees/evolve-ui-latency` (detached at `cc29bbe1`) staged
  `20270102-113648` with `parts: ["server", "ui"]` and swapped on live home
  `C:\Users\17124\.gongga`. Phase chain reached `settled` (`noticed: true`);
  server pid 17608 (lock holder; supervisor 19528), leaf TUI 12656 (supervised by
  outer TUI 25520), client 24276. All successors run from
  `.worktrees/evolve-ui-latency/.dev/evolve-20270102-113648/`.
- **Keep `.worktrees/evolve-ui-latency`**: the running successor binaries live in
  its `.dev/`. Delete/clean only at a later evolve (`evolve clean --artifacts`).
- Turn `perf` was cancelled with `keep_alive` and resumed by the new server
  (`resuming turns left pending by the last run resumed=1`).
- Post-evolve checks: zero panics, zero ERROR lines, zero `client is not reading`
  on successor server log after 11:40 UTC.
- Full-stack probe (new staged client, isolated `--client-home`, live server
  UDP `127.0.0.1:9700`, exit 0, empty stderr):
  - `ls_outline` p50 16.1 ms (p90 16.7 ms, max 17.5 ms; answer ~102 KB pipe bytes).
  - `get_trajectory` on `agent-security-research`: `1:2` p50 12.5 ms, `1:25` p50
    27.4 ms, `1:50` p50 45.2 ms (p90 46.8 ms, max 47.4 ms; previously p90 260 ms
    and max >260 ms before batch), `1:80` p50 70.3 ms (max 71.9 ms, was 134+).
  - Replica on `agent-animation/fur`: replica max index 1333 == live server max
    index 1333, 160 rows in replica, 0 duplicate `(session_id, [index])` groups,
    0 stderr/state-copy errors. Previously stale at 1028 vs 816.
- Remaining server-side dispatch spikes (live `server.log` `command ran`):
  `ls_outline` `took` mostly 0.4–4.3 ms but spikes 70–77 ms; `get_trajectory`
  `took` mostly 0.4–2 ms but spikes 69.8 / 77.2 / 179.6 ms. `waited` on `ls_outline`
  78 ms coincided with a 76 ms `get_trajectory` on the same connection queue.
  Next server target: B2(1) `ContentCommands` state lock held across
  `commands()` fingerprint/discovery while every `run_now` awaits
  `declared.route(name)` on the same lock, and global store mutex during
  `replay_transcript` (keep `bus.as_of` snapshot ordering invariant).

## B1(1): coalesce streaming Assistant `Document` to paint cadence

Branch `perf/b1-doc-cadence`, worktree `.worktrees/perf-b1-doc-cadence`.

- Before: every non-final Assistant delta ran `document::parse` over the whole
  accumulated answer (`PipeFrontend::answer` -> `document_of`) and pushed a
  `Document` into that burst's `WireSink`. Per-burst adjacent coalescing only
  merged adjacent frames in one burst; CPU and pipe bytes stayed O(N^2) over a
  whole answer.
- Now (`crates/client/src/main.rs`):
  - `answer` accumulates plain text without parsing and returns no frame for a
    deferred intermediate delta; first snapshot of a body, `done`, or an elapsed
    `DOC_PAINT_INTERVAL` (50 ms) since that body's last paint parses once and
    emits `Document`. `done` never waits; Assistant never falls back to `Stream`.
  - Deferred keys go in `dirty_docs: BTreeMap<(window, key), due_instant>`;
    `next_event` races stdin `lines.recv()` (biased) against `sleep_until(min due)`
    and flushes due keys between sink lifetimes on the same `out` channel queue
    (`send` still applies `shows` filtering; `emit_document` pre-checks `shows`
    before parsing).
  - Stale-snapshot guards: `drop_answer` (non-Assistant reuse), `drop_window`
    (`Clear`/`Forget`), `trim`, `replace` (whole window), `rewrite` (fresh
    Document already queued), `page_rows` (per key in page) drop matching dirty
    entries; `Relabel` updates held tag; `replace_stream` ends `done` immediately.

### Real-process A/B evidence (`.dev/stream_ab.py`, report `.dev/stream-ab-report.json`)

One disposable server in worktree `.dev/` (home removed after run), fake LLM
emitting 200 markdown sections (~60 KB final answer, 4 ms pause per piece).
Old client = staged `cc29bbe1` client from `.dev/evolve-20270102-113648`;
new client = this worktree `target/debug/gongga-client.exe`; width 80.

- old: 144 `Document` frames (143 non-final), ~5.49 MB window pipe bytes, ~0.22 s
  client CPU during turn, final `done` Document arrived at ~971.7 ms.
- new: 18 `Document` frames (17 non-final timer snapshots + final `done`),
  ~0.93 MB window pipe bytes (~5.9x fewer bytes), ~0.0 s client CPU, final
  `done` Document arrived at ~936.6 ms.
- Final `Document` `rows` and `code_blocks` byte-identical; final span text
  identical and ends at `Section 199` (markdown markers stripped by parser as
  designed). Both clients exit 0 with empty stderr; 0 Assistant `Stream` frames
  (the single `stream` frame on the window was `kind: "result"` for both).
