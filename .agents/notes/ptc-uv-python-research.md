# Interactive Python PTC on uv — research

Session `ptc`, 2026-12-22. Status: research, awaiting the user's verdict before any implementation.
Request: an interactive Python PTC (programmatic tool calling) based on uv's Python, where the
Python projects inside skills are imported as packages. References named by the user:
`c:/resource/deepseek-harness` (pull updates first) and Prime Agent.

## Sources examined

- Prime Agent: shallow clone at `.dev/prime-agent`, commit `b386e18e8d4f` (2026-12-21, MIT,
  Rust workspace `crates/pa-*` + Python kernel runtime `prime-agent-runtime/`).
  Paper: arXiv 2608.23552 "Prime Agent: A Self-Improving RLM Harness".
- DeepSeek Harness: `c:/resource/deepseek-harness`, branch `local/master`, fast-forwarded
  this session from `39163dd30f` (0.2.2-rc.3) to `9e7a095561` (0.3.0-rc.4, 4833 commits).
  The facts below were re-verified on the updated tree.
- Web: Anthropic advanced tool use (2025-11-24) and code execution tool docs; Cloudflare
  Code Mode (cited by the DeepSeek PTC note).
- This repository: SPEC.md, `docs/notes/skill-package.md`, `docs/notes/skill-lib.md`,
  `docs/notes/server-tools-python.md`, `docs/notes/python-client.md`,
  `docs/notes/server-retired-python.md`, `crates/skill/src/package.rs`,
  `crates/server/src/config.rs`, `crates/server/src/lib.rs` (base env),
  `crates/server/src/session.rs` (session vars), `ship/ship.toml`,
  `ship/config/config.toml`, `ship/skills/harness-python/`.

## What PTC buys (the shared observation)

LLMs write code better than they emit tool-call traces. Instead of one tool call per model
step, the model writes a program against an API over the tools; the program runs locally;
only what it prints or returns re-enters context. Loops, branches, fan-out and
post-processing happen without a model round-trip per call, and intermediate results stay
out of context unless the model asks for them ("prompt as a variable").

Prior art: Cloudflare Code Mode; Anthropic's Programmatic Tool Calling beta (2025-11-24)
and `code_execution_20260120` (REPL state persistence + PTC, provider-side sandbox — not
usable for our local tools, but it validates the shape); DeepSeek Harness `run_code`;
Prime Agent's persistent REPL as the whole tool surface.

## Prime Agent — the closest shape to the request

Everything is programmatic: a persistent Python REPL is the built-in model tool; file
operations, shell, subagents (`rlm.spawn(...)`) and context management are function calls
inside it. Python skills in user configuration are imported into the kernel; repository
skills are Markdown instructions without code execution.

### Kernel runtime (`prime-agent-runtime/src/rlm/repl.md`, protocol v3)

`python -m rlm.repl`: one persistent `__main__` namespace, one asyncio event loop,
newline-delimited JSON on stdio.

- Requests: `execute {id, code}`, `interrupt`, `host_reply`, `snapshot`, `restore`,
  `list_names`, `mcp_status`, `bash_activity`, `shutdown`. Strictly one at a time in
  order, except `interrupt`/`host_reply`/`bash_activity` which are routed out of band.
- Cells compile with `PyCF_ALLOW_TOP_LEVEL_AWAIT` and run as tasks on the persistent
  loop: top-level `await` works, and background tasks a cell spawned keep running
  between cells. Cell source is registered in `linecache` as `<cell-N>` so tracebacks
  show the offending line.
- Output attribution: Python-level `sys.stdout`/`stderr` writes are intercepted and
  tagged with the writing cell's id (asyncio tasks inherit it); fds 1/2 are redirected
  into pipes whose pump threads ship raw bytes (C extensions, subprocesses, `os.write`)
  as `id: null` events. Protocol frames leave on a private dup of the original fd 1, so
  user code cannot corrupt framing. fd 0 is rebound to null after the reader takes it,
  so user `input()` sees EOF instead of eating protocol frames.
- Events: `ready` handshake; `stdout`/`stderr`; `result` = repr of the trailing
  expression (also bound to `_`); `display` = MIME dict via `emit()`; `host_request` /
  `host_reply` bridge (runtime code asks the host, host answers on the same id);
  `error` with ename/evalue/traceback; exactly one `done {id, status}` per id'd request,
  after both output channels are drained and fenced.
- Interrupt: SIGINT to the main thread; on Windows `_thread.interrupt_main()` plus a
  loop wake. A blocking synchronous call is interrupted only once it returns (Windows
  limitation, stated explicitly). When the loop is idle at an await, the active cell
  task is cancelled and reported as `KeyboardInterrupt`. The runtime keeps serving.
- Snapshot/restore: `dill` per-name serialization of the user namespace with per-variable
  and aggregate byte caps, atomic write + JSON manifest; file handles revive as closed
  stubs (never reopened, a "w" handle would truncate); per-name failures reported.
- Shutdown kills live `rlm.bash` child process groups, answers `done`, exits 0.

### Environment bootstrap (`crates/pa-core/src/kernel/bootstrap/`)

One machine-wide kernel venv (home `kernel-venv`), built and cached by uv:

- `uv python install 3.11` into a dir beside the venv, then `uv venv` on it.
- `uv pip install --python <venv python> <runtime source dir> <snapshot requirement>
  <13 default extras>` (requests, httpx, pyyaml, tomli, python-dotenv, pandas, numpy,
  scipy, beautifulsoup4, lxml, pydantic, tyro, pillow) — the extras are promised to the
  model in the system prompt.
- `sync_python_skills`: each Python skill is a record `{name, import_name, package_path,
  pyproject_path, pyproject_hash}`. Only missing/changed skills install; one batched
  `uv pip install` (editable) for the batch, per-skill fallback loop on batch failure;
  per-skill failures warn and continue. Displacement rules: uv replaces distributions by
  project name, and a different package with the same import name shadows on sys.path —
  shadowing distributions are uninstalled first; records of displaced installs are
  dropped. A `.bootstrap-version` file (runtime source hash + skill records) is the
  cross-session cache; the venv is rebuilt beside the live one and the old one retired,
  never deleted under a running kernel (commit "fix(kernel): rebuild the venv beside the
  live one and never delete it").
- Bootstrap code injected after start/restore: bind `rlm`/`bash`/`mcp`, then pre-import
  every Python skill. A selected-source loader (`spec_from_file_location` + purging
  `sys.modules` of the name and its children) makes the chosen skill source win over any
  installed shadow. Import failures print a marker + JSON object; the host parses it and
  publishes "unavailable skills" (import name -> error) once the kernel is usable.
- Provisioner: semaphore-bounded concurrent boots, namespace restore before runtime
  bootstrap, dispose flushes a final snapshot; weak references so no kernel outlives its
  provisioner. Daemon-backed sessions keep the kernel alive across terminal detach.

### Model-facing tool (`crates/pa-core/src/tools/ipython.rs`)

One `ipython` tool; a result carries stdout, stderr, trailing-expression result,
background output (writes without this cell's id), structured error, image/video
attachments, file diffs, sent agent messages, bash command summaries, transcript reads,
inbox messages, and a `detached` marker when the wait returned early (interrupt or wait
budget) while the cell keeps running — its completion arrives as a notice.

## DeepSeek Harness — PTC as a presentation mode, and a verdict to record

- PTC is a first-class presentation mode of the tool registry (`mode: native | ptc`).
  In `ptc` the wire tool list is only the reserved `run_code {code, description}`; the
  system prompt gains a generated TypeScript SDK (`.d.ts` via `jsonSchemaToTs` over the
  visible tools' JSON schemas). Native schemas are not contributed in that mode.
- Execution is a capability seam (`ctx.ptcRuntime`): the runtime knows nothing about
  tools; it receives a program plus named async host bindings and reports output,
  completion value and failure. Shipped provider: sandboxed Node, fresh process per
  program; optional retained REPL state keyed by a `stateOwner` object identity;
  program formats `function-body | repl | scoped-repl | script`.
- Lossless-JSON boundary: binding arguments and results, and the completion value, must
  be lossless JSON; an invalid completion fails the run instead of being rendered.
  Program failures are fields on a resolved result, never rejections of `run()`.
- Sub-calls keep their own identity (`<parent>:ptc:<n>`), traverse the full tool
  pipeline, dispatch through a bounded parallel pool (exclusive calls drain it), and
  their additional contexts are deferred and appended after the outer result so
  parent call/result adjacency holds. Settlement aborts and drains outstanding work;
  no sub-call can append after `run_code` settles. Dispatch is observable via log-only
  `tool/ptc-dispatch` events outside model history.
- **Verdict (2026-11-12, `typescript-only-ptc.md`): the experimental Python PTC runtime
  was removed; tool execution is TypeScript-only.** Reasons: no repository-owned Python
  execution provider remained, maintaining a second language (renderers, output
  semantics, binding-name restrictions) without a consumer, no profile replay. The
  Python SDK (`python/sdk`, NDJSON JSON-RPC over stdio) stays as a supported *client*.
  `packages/experimental/ptc-runtime-python/` is still build output only on 0.3.0-rc.4
  (no source). The 79 PTC-touching commits in the update refine the Node provider
  (`disableNodeApi`: sealed globals, no module loading, no string codegen; binding calls
  carry the evaluation's AbortSignal and are aborted before revoke) — no Python revival.
  Relevance to us: their tool surface is TypeScript-native, so Python PTC was a second
  language there. Gongga's skill surface is already Python — a Python PTC here adds no
  second language, it is the interactive form of the existing skill contract. Their
  removal is not an argument against this feature in gongga, but their seam/boundary/
  settlement rules are worth borrowing.

## Gongga today — the wheels this feature stands on

- A skill is a Python package (`__init__.py`, public functions are the API). One call
  is one process: `uv run --project <skill dir if it has pyproject.toml, else the
  harness-python runtime> python <home>/ship/skills/harness-python/gongga_skill.py`,
  request as one JSON line on stdin (protocol 31 gave skills their own uv projects).
  The contract loads the package by path (`importlib.util.spec_from_file_location`),
  binds keyword arguments without conversion, drives coroutines to completion, and
  answers string/int/JSON. Manifest comes from `inspect.signature`; `schema.json` is
  publisher-generated and read, never re-derived.
- `gongga.py` client: `gongga.connect()` reads `GONGGA_SERVER`/`GONGGA_KEY` or the
  home's `server.key`; the greeting carries the command catalog; `server.<cmd>(...)`
  raises `GonggaError` on refusal, `server.call(...)` answers a `Reply`. Skill calls
  are `server.call(name, skill=..., ...)`.
- Every child the server starts already receives `GONGGA_SERVER`, `GONGGA_HOME`,
  `GONGGA_CLI`, a PATH beginning with the home's `bin/`, plus the session's
  `GONGGA_SESSION`/`GONGGA_MODEL`/`GONGGA_REMOTE(_CWD)` (`lib.rs` base env,
  `session.rs::session_vars`). Skill calls additionally get `GONGGA_SKILL_LIB` (the
  harness-python dir on `sys.path`) and `GONGGA_SKILL` (state namespace). So a Python
  channel can already `import gongga` and act as its session once the lib dir is on
  `sys.path` — the missing piece is the environment and the import bootstrap, not the
  wire.
- Channels (`exec` + `[channel.<name>]` presets): spawn words, input spelling, reply
  marker, `exit_from_marker`; session-scoped ids; wait flag + end notice; detach/adopt
  across server restart (`cancel keep_alive`); output cap + spill file; `cwd` names the
  machine (`remote://`). `[channel.python]` today is raw `python -u -i` framed by
  `>>> ` — no uv, no skill imports, and prompt-framing is fragile for multi-line code
  and prints that contain the prompt.
- Tool rows can pin exec arguments (`preset = { bin, args }`, protocol 18) — `bash` is
  `exec` with the line assembled. A PTC tool can be content-declared the same way
  without a new harness verb.
- History to respect: a native persistent `python` tool once existed
  (`docs/notes/server-tools-python.md`) and is gone; the Python surface moved out of the
  harness into content at protocol 12; `retired_python.rs` deletes the old build-written
  `lib/*.py` by whole-byte identity. The lesson: the REPL belongs in content; the
  harness provides the channel, not the interpreter.
- SPEC already declares the direction: "Skill: provider uv python package, API can be
  called by harness cmd or python import", and "Python Cmd: provided by a shipped uv
  python package". An interactive import surface is the unfinished half of that
  sentence, not a new direction.

## Design options

### Where the REPL runs

- **A. Content REPL driver behind a channel preset (recommended).** A shipped skill
  (e.g. `ship/skills/ptc/`, its own uv project) publishes a driver module
  (`python -m gongga_repl`): one JSON request per stdin line (`{code, ...}`), captured
  output + trailing-expression repr + structured error, then the channel's sentinel
  line (`exit_from_marker` carries ok/error). `[channel.ptc]` in the shipped config
  spawns `uv run --project <ptc skill> python -m gongga_repl`; a tool row (`python` or
  `run_code`) can pin that preset. Inherits wait/notice/detach/adopt/cap/remote from
  the channel machinery; the REPL process survives server restart exactly like any
  channel. Harness change is zero or minimal; content carries the feature, protocol
  bumps only if the config shape demands it.
- B. Native server tool with a managed interpreter (the retired shape). More control
  over busy-refusal and interrupt, but rebuilds what channels already do and puts the
  Python surface back into the binary against the protocol-12 direction.
- C. Keep raw `python -u -i` and bootstrap `sys.path`. Cheapest, but `>>> ` framing
  breaks on multi-line blocks and embedded prompts, and there is no structured
  result/error channel. Rejected.

### How skill projects become importable

- **A. One PTC venv, editable installs (Prime Agent's shape, recommended).** A venv per
  home (beside the ptc skill, content-ignored like every `.venv`); `uv pip install
  --python <venv> -e <skill dir>` for every package skill with a `pyproject.toml`;
  skills without one load by path (the contract's existing loader). One resolver sees
  the union of dependencies; a version file keyed on skill pyproject hashes decides
  what reinstalling needs; rebuild beside the live venv, retire the old. Import
  failures are reported per skill (name + error), never silently skipped; a skill that
  cannot import stays reachable through the ordinary skill-call route, which is
  unchanged. This is what "import the skill's python project as a package" literally
  means: the project's own dependencies are installed and `import <skill>` works.
- B. Path-load only into the shared runtime env. No installs, but any skill with
  third-party dependencies fails to import; does not meet the request.
- C. Per-session venv from the union of the session's skill projects (a generated uv
  workspace). Isolation between sessions, but a build per session and no reuse of the
  per-skill `.venv`s that already exist.
- Conflict policy (needs the user's verdict): when two skills pin incompatible versions
  of one dependency, uv's resolver fails the batch. Options: report the conflicting
  skills as unavailable in the PTC env (they keep the ordinary route), or refuse the
  whole env build. No silent downgrade, no compatibility fallback.

### Framing and launcher — verified against today's code

The channel grammar already carries everything a request/response REPL needs
(`crates/server/src/tools/channel.rs`): per write the server generates a fresh
`__gongga-<uuid>__` sentinel, substitutes `{{input}}` and `{{sentinel}}` into the
`write` spelling, matches `until` with the same substitution, and `exit_from_marker`
reads the status digits after the marker. So a PTC channel is:

```toml
[channel.ptc]
write = "{{input}}\n{{sentinel}}\n"   # request line, then the marker line
until = "{{sentinel}}"
exit_from_marker = true
```

The driver reads one JSON request line plus its marker line, runs the cell, streams
captured output, and prints `<marker><status>` on a line of its own. Pairing is by
order (the retired driver's rule), but the channel buffers stdin, so a write while a
cell runs queues behind it and its own sentinel still ends its own reply — a wait cut
leaves the cell running and the next read collects it, which is the channel's existing
wait-flag/notice behavior, not the retired tool's kill-on-cut.

The launcher follows the `gongga-cli` shim pattern (`crates/server/src/shell_command.rs`):
the server writes a POSIX `sh` and a Windows `.cmd` into the home's `bin`, both running
`uv run --project "$home/<content project>" python "$home/<content entry>"`, with the
home expanded from `GONGGA_HOME` or the shim's own location. A second shim
(`gongga-ptc`) pointing at the content's REPL driver gives `[channel.ptc]` a program
name on the child's PATH (home `bin` leads it) with no absolute path in the shipped
config — the shipped config is copied as-is and fills no placeholder. This is the one
place a small harness addition is needed: the shim writer learns to place the REPL
shim beside the CLI shim, and the content's `ship.toml` names the REPL entry/project
(a new key there is a protocol step). Everything else — driver, bootstrap, venv sync,
prompt prose, the tool row — is content.

### What a cell returns to the model

Printed stdout/stderr, the trailing expression's repr, and a structured error
(name/value/traceback) — nothing else. Intermediate values stay in the namespace.
Borrow from Prime Agent: cell ids on output, one `done` per request after a drain,
`_` bound to the last value, `linecache` registration for tracebacks. Borrow from
DeepSeek: the completion value crosses a lossless-JSON boundary or the cell fails;
failures are result fields, not transport errors.

### Lifecycle

- The channel's existing detach/adopt keeps the namespace across server restart; no
  dill snapshot is needed for that. Snapshot/restore (Prime Agent's) is a later option
  for kernel crash/revival, not a first step.
- Interrupt: a protocol-level `interrupt` request is the honest way to stop a cell
  (Windows: `_thread.interrupt_main()`, blocking calls interrupt only on return).
  First step can refuse a busy kernel the way the retired tool did (one call at a
  time per name) and add interrupt when the user asks.
- No new budgets or limits: waits stay the channel's existing mechanism; output stays
  under the existing `max_output_chars` cap and spill.

## Minimal probe — measured 2026-12-22, zero harness changes

The user's simplification: install the skills into one uv project and run interactive
Python in it. Built and ran it: `.dev/ptc-min` (removed after) with
`uv add --editable ship/skills/harness-python` plus `tree-sitter`/`tree-sitter-rust`
(the `file` skill's own dependencies), channel
`exec bin=uv args=[run, --project, .dev/ptc-min, python, -u, -i] until=">>> "`.

What worked, with real frames:

- `import gongga; s = gongga.connect(); s.ls_skill(path="/")` answered from the live
  server as this session — the channel's inherited `GONGGA_SERVER`/`GONGGA_HOME`/
  `GONGGA_SESSION` are sufficient; rows travel in `Reply.message` (JSON), `data` is None.
- `sys.path.insert(0, "ship/skills"); import file; file.read(path="SPEC.md", limit=2)`
  answered the structured dict in-process, tree-sitter resolved from the shared venv.
- Namespace persists across cells (`x = 6*7` then `print(x)` → 42).
- Tracebacks are visible in replies: the relay merges stderr into `out` unless
  `split_streams` is set (`relay.rs`, default false).
- A wait cut leaves the cell running and its answer arrives as a notice — observed
  live when a 30s wait ended before the cell's traceback arrived.

What broke, and is the real design delta:

1. **An idle client connection dies.** A second `ls_skill` on a connection idle for
   ~30s raised `Unreachable: sent and never answered`; a fresh `connect()` worked at
   once. The client acknowledges only while receiving (`gongga.py::_acknowledge`), and
   the server gives up retransmitting to a silent client (the lesson already in
   `python-client.md`). PTC needs a background reader/ack thread in the client, or a
   reconnect per call. Content-side fix.
2. **Prompt framing mis-attributes output.** A write carrying `print(x)` plus a
   multi-line `for` block ended its reply at the first idle `>>> `; the block's output
   (`0 42 / 1 42 / 2 42`) leaked into a later cell's reply, and the block needed a
   separate blank-line write to complete. Output containing a literal `>>> ` would
   truncate a reply the same way. The per-write sentinel driver is the fix.
3. **Only two shipped skills are uv projects** (`file`, `harness-python`); the rest
   are bare packages with no `pyproject.toml`. "Install every skill into the project"
   means editable installs for the projects and path injection for the rest (their
   dependencies, if any, declared in the PTC project). Most have no third-party
   dependencies, so path injection alone serves them.

Verdict: the minimal form **is** Python PTC and runs today; the productized form is
that plus the sentinel driver (framing), the client keepalive (idle survival), and a
sync step for the environment when skills change.

## Client lifecycle and the disconnect root cause (design discussion, continued)

### gongga.py's designed scope — one invocation, not long-lived

- Verified: a skill call is one process (`uv run … gongga_skill.py`, one JSON request on
  stdin → function → answer → exit); the connection lives inside that process. The only
  shipped skill using `gongga.connect()` is `subagent` (`__init__.py:135` caches a
  module-level `_CONNECTION` singleton, reused within the call, dies with the process).
- The CLI is a consumer of the library, not its predecessor: `gongga_cli.py:37 import
  gongga`, `:87 return gongga.connect()`. The CLI adds the process contract (exit codes
  0/1/2/3, `--home/--server/--key` flags, events one per line, the async-skill
  local-execution door — "one contract, two doors"). The actual legacy is
  `crates/server/src/retired/python/` (build-written copies replaced by content shipping
  at protocol 12).
- Three speakers of one wire protocol: Rust crate `client` (UI, continuous reader loop),
  Python CLI (one Cmd per process, never idles), Python library `gongga.py` (blocking,
  single-threaded, socket I/O only inside `call()`).

### The disconnect, reframed

- The probe's idle-death is NOT a skill-path bug: within one call commands flow
  back-to-back, no model round-trip inside, so the connection never idles into the death
  window. It appears only when PTC holds `s` across cells (= across model turns) — a
  usage `gongga.py` was never designed for.
- Process alive ≠ connection alive. The protocol defines liveness as bidirectional
  packet flow, not process existence. Between cells the REPL blocks on stdin; the OS
  buffers the server's keepalives/events into the socket receive buffer, but no thread
  reads them, so no acks flow back. The server cannot distinguish "alive but unread"
  from "dead" — both are silence — and retires the connection.
- Verified constants (`crates/protocol/src/channel.rs` `ChannelConfig`): keepalive 2s,
  idle_timeout 60s (no inbound packet → dead), max_retransmits 12 (RTO 200ms doubling,
  capped 5s → ~40s). `gongga.py` has no `threading` import; per-command timeout=30.0.
  The probe's "30s" was the inter-cell gap (incidental) and the client command timeout
  (a constant), not the server death window.

### The decision on the table (my judgment, UNCONFIRMED by the user)

User's question: make `gongga.py` concurrent, or make the server tolerate long-silent
clients?

- **A — concurrent gongga.py** (background reader/ack thread): honors the protocol's
  "client is a continuous participant" contract, as the Rust UI client already does;
  content-only, no protocol/server change; enables live event receipt in the REPL and
  fixes the rare >40s-gap-within-a-call case. Cost: the Python transport hand-copy grows
  (the duplication worsens).
- **B — server tolerates silence**: argued against. Death detection bounds the
  unacked-event queue; tolerating silence forces an unbounded queue (leak), bounded
  drops (wrong client state), or retained-forever state (leak). It either weakens a
  transport invariant for everyone or carves a per-connection "sparse caller" variant
  (a special case). It reduces to a leak or to reconnect-in-disguise; no clean landing.
- **C — Python stops speaking reliable UDP**: a trivial local JSON-lines dialect to a
  Rust-owned bridge (server loopback endpoint / relay / REPL-driver host bridge). The
  Rust bridge is the continuous participant; Python does blocking request/response over
  a local pipe where silence is harmless. Dissolves the A/B dilemma AND the duplication;
  `gongga.py` shrinks to a JSON client, the skill `import gongga` API unchanged. This is
  what prime-agent (host_request/host_reply over NDJSON) and dsh (Python SDK JSON-RPC to
  a bundled runtime) do. Cost: a new harness surface + a protocol step.
- Recommendation: **A > B**; **C is the cleaner destination** and retires the "Python
  speaks the transport" choice itself. Minimal PTC can meanwhile reconnect-per-cell
  (zero changes, within the library's designed lifecycle).
- Status: awaiting the user's verdict. No implementation started.

### Next action

The user chooses: (1) a direction — A vs C (B not recommended) — or (2) asks for concrete
A/C改造 plans (landing point, protocol impact, verification script). Minimal PTC
reconnect-per-cell is available regardless of that choice.

## Open questions for the user

1. Tool surface: a `[channel.ptc]` preset spoken through `exec`, or a dedicated tool
   row (`python` / `run_code`) pinned over exec? Both are content-declarable.
2. Venv scope: per-home shared (recommended) or per-session? Conflict policy: per-skill
   unavailable report, or whole-build refusal?
3. Pre-import scope: every package skill, or only the ones the session names?
   (Prime Agent pre-imports all user Python skills and reports the unavailable ones.)
4. Interrupt semantics now or later? Busy-kernel refusal is the cheap first step.
5. Replace `[channel.python]` or sit beside it?
6. Is `gongga` (the server client) pre-bound in the namespace at startup, or imported
   by the model on demand?

## Verification plan (once approved)

L3 script in the shape of `scripts/handoff_selftest.sh`: temp home with a session
doorplate, kernel-assigned port, explicit key, scrubbed env; scenarios over one server
lifetime: start PTC channel -> ready handshake; cell with top-level await; import a
fixture skill with its own dependency; persistent namespace across cells; skill call
through `gongga` as the session; error cell keeps serving; detach/adopt across restart;
busy refusal; output cap spill. Evidence: exit codes, real frames, real sqlite rows.
Content changes go through `scripts/ship.sh -m` and `--check`; protocol bump only if an
old build could not read the new content.

## Constraints honored

No Rust tests written; no panicking code; no compatibility fallback; no new limits or
budgets; content edited only in the source repo's `ship/`; installed home copies are
read-only for diagnosis; SPEC untouched (amendments need the user's permission).

Reference checkout: `.dev/prime-agent` (shallow, `b386e18e8d4f`) stays while this feature
is open and is removed when the feature ends, per the `.dev/` cleanup rule.

## Transport split proposal (user, 2026-12-22): cmds are RPC everywhere, UDP is only state sync

The user's refinement of direction C: the reliable-UDP protocol was built to sync the
client's state replica (deltas, positions, gap recovery); a skill/cmd call is just
request/response IPC and does not need that machinery. Proposal: give cmds a simple RPC
channel (local AND remote), and keep the reliable UDP channel only for the two-sided
DB/state sync.

Grounding facts verified this turn:

- SPEC already separates the two: "a command's own answer has no position: it belongs to
  its connection" vs "every event on the stream carries its position." Replies are
  connection-scoped RPC; events are the positioned sync stream. The proposal makes that
  conceptual seam physical.
- The runner link (`crates/server/src/remote/protocol.rs`, PROTOCOL 5) already speaks the
  target dialect: one JSON line per frame, `{id, op}` request, `Reply{id, ok|err}` with the
  id repeated, a version handshake, streaming via Write/Append, cross-machine over SSH
  stdio. A cmd-RPC door is this dialect pointed at `commands::dispatch`, not a third
  invention.
- The Rust UI client today sends `ClientMessage::Command` and reads `cmd_result` on the SAME
  UDP connection (`crates/client/src/lib.rs:2795`). So the split is a client refactor too,
  not only a server addition.
- Skill calls run under a local uv runner (`crates/server/src/tools/skill.rs`); remote is
  for channels/shells via the runner. So skills/CLI/PTC are local cmd callers; remote UI
  clients are the ones that need both doors.

Resulting shape:

- Cmd RPC door (local + remote): a TCP stream endpoint speaking JSON-lines, id-matched
  request/reply, key+session handshake, streaming output on the same connection. One
  mechanism for both: local callers hit loopback, remote callers reach the same port over
  the network (as they already reach UDP). No ack/retransmit/keepalive; silence is harmless;
  a blocking single-threaded client is correct by construction. Retires the Python
  hand-copied transport (`gongga.py` -> JSON client) for local and remote alike.
- State-sync channel (UDP, unchanged): only replica-holding clients (UI). Greeting once,
  positioned deltas after; the reliability stays because this is the one thing that must
  not miss events.
- Shared seam: both doors call `commands::dispatch` with an `Origin`; storage happens in
  dispatch, not in the transport, so "everything must store and send" is untouched. Events
  publish to the bus -> sync subscribers; the cmd's own reply returns on the RPC connection
  that asked.

Hard parts / open items:

- The UI client must speak two channels and correlate its own cmd echoes with the event
  stream.
- Streaming cmd output (exec's ToolStream) stays on the issuing RPC connection (the runner
  Write/Append shape); stored events go to the sync stream; correlation is by cmd id, which
  already exists.
- Remote cmd RPC is a direct TCP connection to the RPC port for a remote UI client; the
  runner relay stays for channels/shells. Pin down the exact route a peer's skill call
  takes today (direct TCP vs relay) before retiring the UDP cmd door.
- Protocol step + clean cutover (no compatibility fallback): the UDP cmd door retires rather
  than lingering as a fallback.

Status: proposal recorded, awaiting the user's verdict. It subsumes option C (its "server
loopback endpoint" landing point, generalized). Bigger than local-IPC-only C, but it is the
destination where the Python transport duplication dies for good and every cmd caller gets
the same trivial dialect.

## HTTP as the cmd-RPC wire (user, 2026-12-22)

The user's refinement: use HTTP for cmd calls instead of a custom JSON-lines dialect.

Verified wheels:

- `reqwest` (HTTP client) is already a direct dep of `server` + `bridge` for the LLM API; it
  pulls `hyper` 1.12, `hyper-util`, `http`, `http-body`, `tokio` into `Cargo.lock`. An HTTP
  server (hyper + hyper-util over tokio) therefore adds NO new wheel to the tree — only a
  direct dependency. No HTTP server exists in the workspace today.
- The LLM client already speaks HTTP streaming (reqwest "stream" feature), so chunked/SSE is
  familiar territory, not foreign.
- Python stdlib `http.client` / `urllib` means `gongga.py` needs ZERO third-party deps as an
  HTTP client.

Mapping:

- Server binds an HTTP endpoint (hyper over tokio): loopback for local, network for remote —
  one mechanism. Each cmd call = one HTTP request: `POST /cmd`, JSON body `{name, args,
  skill}`; key in an Authorization header, caller session in a header read from the caller's
  env (the same `ClientInfo` invariant). Response = the `Reply` as JSON; keep-alive reuses one
  TCP connection across calls.
- Streaming cmd output (exec's ToolStream) = chunked transfer / SSE, one JSON event per chunk,
  final chunk the Reply. Events/deltas stay on the UDP sync stream (HTTP is pull-only, which
  is exactly right for a cmd door).
- Dispatch seam unchanged: both doors call `commands::dispatch` with an `Origin`; storage in
  dispatch, so "everything must store and send" is untouched.

HTTP vs the runner JSON-lines dialect:

- HTTP: standard request/response = cmd semantics; stdlib client in every language (Python
  zero-dep); curl-debuggable; server stack already present; streaming a solved standard.
  Cost: heavier per call than a bare line (headers/parsing); streaming needs chunked/SSE.
- JSON-lines (runner dialect): minimal, already exists, but custom — Python still hand-rolls
  a line client. It stays for the runner's SSH-stdio channel IO (a pipe, not a socket
  server), a different seam.
- "Simpler" here means standard + already-built, not fewer bytes.

Status: refinement recorded, awaiting verdict. Open: HTTP/1.1 only (no h2); whether streaming
cmd output rides chunked/SSE on the RPC connection or moves to the sync stream.