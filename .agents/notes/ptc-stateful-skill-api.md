# PTC hands-on verification + stateful skill API survey

Session `ptc`, 2026-12-23. Status: survey done, proposal awaiting the user's scope verdict.
Predecessor: `ptc-http-cmd-plan.md` (feature landed, protocol 38, content ffc4210).

## Hands-on test (live server, real observations)

Live server: build `edf963601e38-dirty`, pid 33036, home `C:\Users\17124\.gongga`
(another session's evolve build; PTC works on it). Kernel venv: per-home generation
`~/.gongga/.ptc-venvs/<fingerprint>-<uuid>`, CPython 3.13.14.

| scenario | observation |
| --- | --- |
| first cell | wait cut at ~4s while uv built the venv; answer arrived later via notice + `exec(id=gongga-ptc.cmd/default)` poll — wait-cut continuation works |
| cell result | stdout captured + trailing expression `result: "5"` |
| namespace persistence | `marker` dict from cell 1 read and mutated in cell 2 |
| top-level await | `await asyncio.sleep(0.05)` ran |
| error cell | `AttributeError` returned as structured error with traceback; kernel kept serving |
| HTTP as session | `gongga.connect()` -> `c.ls_skill()` ok, 29 skills; rows travel in `message` as JSON text, `events` empty for this cmd |
| skill dispatch over HTTP | `c.read(path="AGENTS.md", limit=2)` ok (catalog row carries `skill`) |
| in-process skill import | 15 packages import; `file.read(path="AGENTS.md", limit=2)` returned the dict directly, `total_lines=165` |

Client API shape (gotcha): commands hang on the `Client` itself (`c.ls_skill()`);
`c.server` is the server-info dict, not a command namespace.

## Skill inventory inside the kernel (measured by `inspect.getsource` + live calls)

Three classes:

1. **In-process, return data, stateless functions** — ready for an object layer:
   `file` (read/write/edit), `image` (show), `research` (disk-backed index, topic name
   threaded through every call), `lsp` (create/close, fire-and-forget), `computer_use`
   (cu -> cuwin, real data; `window=` repeated on every call), `model_pool`, `proxy`,
   `latency`.
2. **Subprocess wrappers — broken in PTC today**: `browser`, `polity`. Every function
   returns the child's **exit code**, and the child's stdout goes to fd 1, which is the
   protocol stream, outside the cell capture. Demonstrated: `browser.status()` returned
   `1` and the raw line `not started` leaked before the JSON answer. Browser also keeps
   implicit state on disk (recorded port, "the tab the next action means") — stateless
   functions over hidden global state, the worst shape for PTC.
3. **Import failures** (`unavailable` map): every hyphen-named directory.
   Root cause in `gongga_repl.skill_imports`: only identifier-named directories with
   `__init__.py` import as packages; the fallback globs top-level `*.py` but the skill
   directory itself is not on `sys.path`, so `import read` (web-search), `import
   ask_session` (self-control), daily-signin's modules all fail. `computer_use`'s own
   comment documents this exact trap and solves it with `sys.path.insert(0, HERE)`.
   Prose-only hyphen skills (whiting-dev, windows-dev, ...) have no code to import.

Also: the driver scans harness + machine roots only; **project-bucket skills are not
imported** (`evolve` failed with ModuleNotFoundError).

## Proposal (awaiting approval)

Principle: keep every function's JSON contract (server dispatch + schema unchanged);
add an object layer beside it for PTC. Objects carry the handle/state; methods return
data or further objects. Additive, no compatibility fallback, no schema shape change
expected -> likely no protocol bump (verify with `scripts/ship.sh --check`).

Prerequisite fixes (small, unblock everything):
- P1 `gongga_repl.skill_imports` (ship/skills/ptc): load hyphen-named packages under a
  sanitized alias via `importlib.util.spec_from_file_location` (web-search ->
  `web_search`), or put the skill directory on `sys.path`. Fixes web-search,
  self-control, daily-signin at once.
- P2 browser/polity (community source repo): capture the child's output and return it
  as data; stop returning bare exit codes; stop leaking stdout into the protocol stream.

Stateful API candidates, in priority order:
1. **browser -> Browser/Tab** (community repo): `b = browser.start()`;
   `tab = b.open(url)`; `tab.text()/click(sel)/shot()/find()`; explicit tab handle
   replaces the hidden current-tab file state. Biggest win: unusable in PTC today.
2. **computer_use -> Window** (community repo): `w = computer_use.find(title)`;
   `w.shot()/tree()/click(x, y)/focus()`; holds id/pid/geometry, drops the repeated
   `window=` argument.
3. **file -> File handle** (ship): `f = file.open(path)`; `f.read()/edit()/write()`;
   cached text + line offsets for multi-edit work. Contract to state: freshness —
   a handle must say when it re-stats, or edits anchor on stale bytes.
4. **research -> Topic/Paper** (community repo): `t = research.topic(name)`;
   `t.find()/round()/read(id) -> Paper`. The disk index is already the state; the
   object only carries the topic name and paper handles.
5. **web-search -> Search/Document** (community repo, after P1): `s = search(q)`;
   `s[i].fetch() -> Document(markdown, title, url)`.
6. **lsp -> Server handle** (community repo): create() is fire-and-forget today; a
   handle with ready()/request()/close() needs gongga_lsp protocol work — defer.

Repo split: file/image/ptc driver live in `ship/`; browser/computer_use/web-search/
research/lsp live in the community source repo (`~/.agents/gongga-agents`), never in
the installed copies.

## unescape fix (published this turn)

Why ptc answers stayed double-escaped: `[tool.ptc]` forwards to `run_code`, and
unescape follows the command's declaration (`tools/mod.rs:730`). exec declares
`/output` natively, `read` declares `/output/text` in the manifest, but run_code's
`[[command]]` entry declared none. The channel-notice path hardcodes `/output`
(`lib.rs:457`, `store.rs:4716`), which is why wait-cut continuations arrived readable
while in-wait answers did not.

Fix: `unescape = "/output/output"` on run_code in `ship/ship.toml` (run_code returns
exec's Result; the frame is that result's output). Content commit `68f13a0` pushed to
origin/main; the main checkout's ship `main` mirror (the live home's `[ship] url`)
fast-forwarded 444cc79 -> 68f13a0. No protocol bump: unescape is protocol-37 behavior,
content minimum stays 39. Gates: `ship.sh --check` exit 0 (39=39, published),
skill_contract 0, submodule_clean_check 0, git_check 0. No Rust edits this round;
Rust gates not run. Takes effect at the live server's next evolve.

Also this turn: feature/ptc rebased onto main edf96360 (docs commits d92abe54,
bfc6bc06 on top); merge to main + worktree/branch cleanup still pending.

## Continuation turn (2026-12-23, after the unescape fix)

- Workers deleted by exact path: ptc/http-door, ptc/gongga-http, ptc/repl (mentors kept
  as archives). `.dev/prime-agent` already gone.
- feature/ptc merge to main DEFERRED: the main checkout carries another session's
  staged WIP (AGENTS.md, README.md, scripts/*, cmd_result, ship gitlink; session `why`
  Running). No stash/merge/pop into an active checkout. feature/ptc holds the docs
  commits (d92abe54, bfc6bc06, ff827389) rebased onto edf96360.
- **One fetch per process**: `ship::update`'s `start_fetch` invariant
  (`crates/server/src/ship.rs`, "One round trip per process, shared through fetched")
  means `update_ship` within a running server settles the checkout it already has;
  it does not re-fetch. The live home therefore gets new content only at the next
  server start/evolve. Observed: update_ship answered "content settled at 8362282d
  (the home's local commit on 444cc79); catalog unchanged" while origin/main was
  already 68f13a0. AGENTS's "hourly fetch" claim has no code behind it in this build
  (lib.rs's 2s tick is nudge_inboxes + monitor::sweep; ship::update callers are the
  startup paths only) -- documentation/code drift, reported to the user, not fixed.
- Baseline selftest on the rebased worktree: PASS, 33.98s, build ff827389, content
  68f13a0.
- **P1 published: content c7a971d** -- `gongga_repl.skill_imports` rewritten: any
  directory with `__init__.py` loads as a package via spec under its name with
  hyphens -> underscores (web-search -> web_search), the directory on sys.path for
  absolute sibling imports (self-control's documented convention); non-package
  directories keep the module glob with their directory on sys.path; prose-only
  directories are silent. Verified with the venv interpreter against the live skill
  roots: `unavailable: {}` (was 10 failures), aliases web_search/self_control/
  daily_signin/clean_disk/theme_cli import, search/ask callable. Serving mirror
  fast-forwarded to c7a971d. No protocol bump (pure skill Python, minimum stays 39).
- Still open: the stateful API scope choice (file handle in ship vs browser in the
  community source repo); project-bucket skills are not scanned by the driver
  (evolve not importable) -- needs server-side env wiring, deferred.

## Pending from the previous handoff (not done this turn)

- merge docs commit `027b80cd` to main; delete `feature/ptc` + `.worktrees/ptc`;
  del worker sessions ptc/http-door, ptc/gongga-http, ptc/repl; `.dev/prime-agent`.
- main checkout carries another session's WIP — do not touch.