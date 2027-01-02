# HANDOFF (2026-11-26, context threshold)

OBJECTIVE: the rig 2B (`rig-lan/minicpm5-2b`) autonomously solves a ~100k-tape sympy SWE
task (sympy__sympy-12419) with visible (unmasked) context <= 20k. User wants a GREEN judge.

WORKTREE: C:/resource/gongga/.worktrees/mask-2b, branch feature/mask-2b. Bench harness:
`.dev/probe/bench_target.sh` (BENCH_INSTANCE/BENCH_WORK=f-sympy__sympy-12419/BENCH_BIN=binns/
BENCH_MODE=diff/BENCH_HEAD=1). Real container = systemd-nspawn `binns/bash` wrapper on peer
whiting_main (root via /etc/sudoers.d/whting-nopasswd). Judge: `.dev/swebench/judge.py`.

INFRASTRUCTURE BUILT + VALIDATED (commits, oldest->newest): 3f83764 rig deadlock fix;
91f6f3b5+02228fce masking (semantic call_key, maskable call bodies+compact handle, duplicate-
later-masked, recall composition, 10% supersede, independent step-keyed reasoning); 97d39ea9
reasoning-cut resume + total-tape display; 9c5dc2ff progress tool (RETIRED b33d2b03 -- it looped
the 2B); b33d2b03+8ef4229e live compact ORTHOGONAL to mask (live compact = canonical CUT deletes
old source; mask = view eviction; never interact); cd1164e8+363bb4b6 RAG recall (BM25 + exact/
near-description fallback + length-normalized floor 0.15); 78b7e8fc resume-infinite (home
[agent] solve_check at turn end, unsolved->resume no bound); 16ae60c5 zero-diff recall owes one
more action (CallEnd::Recalled); 0b40e02c diff ONLY on MASKED hit (visible base->full result).
Probe-verified throughout. bench9 held tape 74751/visible 15820 no floor.

KEY FINDINGS: (1) masking regime works; the 2B solve is blocked by MODEL BEHAVIOR, not harness.
(2) mask-exp: masking loses the answer (3/3 amnesia), summary-visible keeps only topic, recall
recovers (2/2). (3) transcript-analysis: loop is intrinsic (77% same-path repetition), not mask.
(4) RAG zero-hint was progress-refusal-loop + BM25 idf->0 on identical desc (fixed). (5) bench18
loop = model chasing NON-EXISTENT identity.py (Identity class is in matexpr.py, already read) --
model navigation error. (6) anti-narration head with quoted examples PRIMED narration; positive
head (head-v1.toml now) restores tool calling.

RUNNING SUBAGENTS (check their notes): benchmark/mask-fix COMMITTED bd67240e (tracing); found
live compact asks QUEUE but are DROPPED at delivery: (A) ordinary_round None gate drops every ask
in reasoning loops (home-35268: 77 notices, 0 requests); (B) when delivered the 2B ignores the
notice + doubling backoff stops asking after ~2. REMAINS: relax round gate (store.rs ~3531),
gentler backoff (agent.rs ~775, SPEC 'doubles' deviation needs user ok), real-bench verify.
notice-lc.toml strengthened (imperative literal command). benchmark/tui-resume WIP UNSTAGED
(crates/bridge/chat.rs, client/lib.rs, protocol/message.rs, agent.rs, commands.rs, tui/render.rs):
resume mark now a prominent banner (frames .dev/probe/resume-before.txt vs resume-after.txt);
commit pending. Idle subagents: rag-recall, resume-infinite, transcript-analysis, mask-exp,
progress-tool, container-build, rig-fix (notes under .dev/probe/).

CLEANUP OWED: target-side/ (rag-recall side build, rebuildable, ~1.5G); old bench homes under
.dev/verify/bench-ctn/; ship drift (8440106 progress row + offered=false unpushed; scripts/ship.sh
--check exits 1). Disk ~11G. feature/mask-2b NOT merged to main; ship content NOT published.

NEXT ACTION: (1) collect mask-fix + tui-resume commits; rebuild server+relay together (cargo build).
(2) get live compact firing (the ask + imperative notice) so the 2B settles the root cause.
(3) re-bench with positive head + visibility gate + resume-infinite. (4) the autonomous solve of
12419 by this 2B is a model-capability wall (narration, phantom paths, won't edit); to show a green
run, guide the edit or use a stronger model. User's last asks: live compact prompt optimization,
TUI resume visibility, diff-only-on-masked (done 0b40e02c).

REFERENCES: @file(.agents/notes/2026-11-25-rig-deadlock-and-head-arm.md) (this note, full log
below); @file(.dev/probe/livecompact-orthogonal-wip.md); @file(.dev/probe/rag/diff0-resume-wip.md);
@file(.dev/probe/txanalysis/rag-why.md); @file(.dev/probe/maskexp/REPORT.md); @skill(whiting-dev).

---

# 2026-11-25 — rig decode deadlock root-caused; bench head arm prepared

Goal (user): the rig's 2B (`rig-lan/minicpm5-2b`) solves a ~100k-tape sympy SWE task
with visible (unmasked) context <= 20k. This round's state.

## The blocker found: a decode-time load-back deadlocks the scheduler

The wide target run (`.worktrees/mask-2b/.dev/verify/wide-target-1.log`, home-50245)
froze at tape ~57754 / visible ~12727, view_generation 172. Diagnosis:

- Two day-old runaway `pytest -q` orphans in the peer container `work13091`
  (pids 150664, 145950, 15h CPU each) were stealing 2 cores. Killed by pid, confirmed
  cmdline. Killing them did NOT unwedge the scheduler -> not starvation.
- The scheduler (`sglang::scheduler`, pid 239539) spins at 100% CPU permanently.
  Request `kvmask-ba5e2d6f...` (tape 57870, visible ~11268) prefilled, decoded ~13
  tokens, froze; stats mtime stuck 10:54:05. A second identical request
  `kvmask-c537656b...` was queued but never admitted.

Subagent `benchmark/rig-fix` confirmed the mechanism from the fork code
(`~/kv-mask/.worktrees/2b/sglang`, branch `gongga/memory-view`; note
`gongga-memory-deadlock-wip.md` on the peer):
- `load_back` registers `ongoing_load_back` at admission; `start_loading` (the only
  place that submits the H2D transfer and produces its ack) runs only when
  `get_new_batch_prefill` builds a new prefill batch. A decode-time load-back thus
  never completes.
- `is_fully_idle` is pinned false by non-empty `ongoing_load_back`/`ongoing_write_through`
  (scheduler.py ~5418-5421); the idle path only `time.sleep(0)` -> permanent busy-spin.
- It added a gated `_kv_stall_dump` scaffold (KVMASK_SCHED_DEBUG), uncommitted, to remove.
- Next: restart rig-2b, reproduce, structural fix preserving mask semantics, verify, commit.

## Bench side prepared (no rig needed)

- Head-change arm for the 52% opening-null rate (R23): `.dev/probe/head-v1.toml`
  (fills the empty shipped `instructions` head with the one-call-per-response protocol,
  ending still legal) + `.dev/probe/set_head.py` (mirrors set_notice.py). Applied via
  `BENCH_HEAD=1` in `bench_target.sh`. Dry-tested on a config copy: applies + idempotent.
- Target `sympy__sympy-12419` verified: tree populated (23 entries), imports
  sympy 1.0.1.dev FROM THE CHECKOUT (import_assert OK), reproduction red at base
  (total sum prints `0`, expected `n`). Peer tree
  `/home/whting/gongga-container-probe/rootfs-py36/f-sympy__sympy-12419`, wrapper `binany/bash`.
- `calls-to-first-edit` is a post-hoc transcript query (first edit/write call index), not
  new machinery.

## Process correction (user)

A local session reaches the peer through `remote://` paths in its tools (read/write/edit,
exec cwd=remote://whiting_main//home/...); the relay runs them on the peer, no MSYS rewrite.
The bug was the subagent using bare `ssh` inside a local bash (peer path rode local argv,
MSYS rewrote it). Locality is not the issue; bare ssh is. The subagent stays local and uses
remote:// paths. (I briefly moved its workspace to the peer, then reverted — unnecessary.)

## Next

1. Subagent fixes + verifies the rig deadlock, commits on gongga/memory-view, reports sha.
2. Run wide target 12419 full-length with BENCH_HEAD=1, judge, record tape/visible/
   calls-to-first-edit/solved under `.dev/verify/`.

## First instrumented bench (home-55811): no wedge, guard VOID

Wide diff baseline 12419 against the instrumented rig: completed on its own, 879s,
72 calls, tape 68291 / visible 13431, gen 160, KVSTALL=0. Did NOT wedge: attempt=0 on
every request (no retry) -> no concurrent duplicate. The ORIGINAL wedge (home-50245)
had its last two requests.jsonl entries identical (a harness retry created concurrency).
That retry-concurrency + retraction-under-pressure is the trigger combination.
Also guard=VOID: the model escaped the container to the peer's Python 3.12 (index 200/206)
and made no edit (patch bytes 0) -- environment chasing, a separate bench defect.
Relayed to the subagent: force retry-concurrency for the dump, or fix from the confirmed
mechanism. Standing TUI launch now added to bench_target.sh (pid to $home/tui.pid,
pid-only cleanup by port).

## FINAL conclusion (13 benches)

resume-infinite committed 78b7e8fc (home [agent] solve_check runs at turn end; unsolved ->
resume notice, no bound; probe 18/18; sympy-12096 real bench 20 resumes, turn never ended).
bench13 (sympy-12419, home-35268): 0 TOOL CALLS in 101 steps, 35 resume notices. The 2B
narrates 'I'll start by reproducing' as TEXT, never emits a tool call; solve check fails,
resume-infinite injects 'not solved continue', model narrates again. resume-infinite works
perfectly but the 2B NARRATES INTENT AS TEXT instead of acting -- the fundamental blocker.

All infrastructure built + validated: masking regime (tape 74751/visible 15820 no floor),
live compact orthogonal cut (8ef4229e), RAG exact-fallback+normalized floor (363bb4b6),
resume-infinite (78b7e8fc), real nspawn container, rig fix (3f83764), resume+display
(97d39ea9). The 2B solve is blocked by MODEL BEHAVIOR (narration instead of tool calls,
refusal to commit to an edit), not by any harness defect. Context machinery cannot make the
model emit a tool call / choose the edit.

HEAD feature/mask-2b = 78b7e8fc. Ship drift: 8440106 progress row + offered=false unpushed
(scripts/ship.sh --check exits 1, pre-existing). Disk freed target-side (11 GiB).

## RAG zero-hint root cause (.dev/probe/txanalysis/rag-why.md)

User intuition RIGHT: 47 masked blocks + heavy repetition in bench10. Zero hints overdetermined:
1. progress-first law DEADLOCKS one-call-per-response: bash first -> refused -> progress ->
   bash refused again (flag resets per request). No bash/exec/read ever ran (call_answers=0);
   only progress(64). rag_hint lives in run_one_call, never reached. Removing progress fixes it.
2. BM25 idf->0 for identical descriptions (df=N): perfect match scores 0.042; even N=1 perfect
   4-token match = 1.15 < 2.0 floor. BM25 punishes the exact repetition it should catch.
3. Contrast: bench9 real content (68 masked, 66 distinct desc) scores 6.6-13.1 (clears 2.0).
Fixes (rag-recall): exact/near-description fallback independent of idf; lower/length-normalize
the 2.0 floor for short descriptions. mask-fix removing progress + live compact orthogonal.

## Progress loops the 2B -> remove progress, add live compact (orthogonal to mask)

bench10 (home-18277, all features): progress,bash loop, 62 degenerate 'Step' notes, 0 edits
at 112 steps, tape 23430, 0 RAG hints. Progress tool counterproductive for the 2B.
USER: "去掉progress, 加上live compact。（live compact 和mask应当是正交的）".
Dispatched mask-fix: (1) disable progress (offered=false + remove first-call enforcement);
(2) live compact ORTHOGONAL to mask -- checkpoint summary (canonical fold, settled stays
visible anchor) composes with mask (view eviction) independently, not exclusive modes;
(3) enable live compact checkpoint asks in the bench (the anchor progress failed to give).

10-bench conclusion: masking regime validated (bench9 tape 74751/visible 15820, no floor);
the 2B won't commit to a source edit (explores bash, reaches correct diagnosis, confused I
identity vs imaginary). Solve blocked by model behavior, not masking.

## mask-exp experiment (mask-then-restate, .dev/probe/maskexp/)

FINAL (real 2B, full harness mask; problem: tank A10h/B15h/drainC30h -> 7.5h; 11 filler
turns ~13k pad the answer back; restate ask carries no problem content):
| condition | n | correct | partial | amnesia |
| unmasked same pad | 3 | 3 | 0 | 0 |
| masked answer+pad | 3 | 0 | 0 | 3 |
| masked summary-visible (SPEC) | 2 | 0 | 2 | 0 |
| masked+recall | 2 | 2 | 0 | 0 |
=> masking loses the answer; summary-visible preserves only the TOPIC (number lost);
recall recovers fully. No sliding-window interference. Strong validation of RAG/recall.
Findings: (1) summary-sweep bug segment_after=prior cutoff masks earlier memorize summary
(contradicts SPEC). (2) per-connection wedge after long evicted admin turn (3x). (3) thinking
none -> markup in reasoning. (4) PROGRESS TOOL LOOPS THE 2B (observed mid-experiment) --
force-progress-first enforcement needs checking. Data .dev/verify/97d39ea9-maskexp.json.

## Transcript-analysis verdicts (bench9 home-2152, .dev/probe/txanalysis/)

Q1 mask caused the loop? NO -- intrinsic model looping. Masking begins step 11; the loop
runs before any masking. Model diagnosed root cause at step 5 (full visibility) then chose
to explore. Fatal error: treats I as the IMAGINARY unit, not identity (index49 step10, full
visibility). 77% (46/60) bash calls probe the same MatMul(I) path; 48% re-run repro -- with
content VISIBLE. Masking only evicted the step-5 diagnosis by step13 (removed a stopping
anchor): secondary aggravator, not cause.
Q2 any bash recall? NO -- 0 recall events, 0 duplicate call_key (63 distinct). call_key hashes
exact canonical args; the 2B varies every command -> distinct keys -> recall never fires.
CONTRAST: bench6 byte-identical commands -> keys collided -> recall fired -> EDITED + finished.
Implication: exact-arg recall too narrow for a weak model's SEMANTIC loop -> RAG-over-descriptions
(P@1=0.904) is the right lever. progress tool supplies the stopping anchor masking removed.
Observability gap: diff-mode FIFO eviction not logged to memory_view_events (mask-mode only).

bench9 final: tape 74751 / visible ~15820 / gen 181, 81 bash 0 edits -- masking holds the
100k regime fully; the solve is blocked by intrinsic model looping, not masking.

Path forward: progress tool (force visible summary each step, benchmark/progress-tool building)
+ semantic RAG recall (rag-recall prototype done; integration pending user decision).

## Landed commits + all-fixes bench

- 91f6f3b5 (mask-fix subagent): semantic call_key (strip description/max_output, canonical
  JSON, gongga_cli envelope); call body joins result+reasoning mask group, compact handle
  (name+call_id) stays visible (MemoryMaskSpan.handle, llm.rs:137); later duplicate masked
  at registration; recall_or_supersede = earliest result owner + file diffs + latest thought;
  call_memories.superseded column; config [agent] diff_supersede_tokens (unset=never fires).
  Probes mask_fix_probe.sh + diff_mode_probe.sh EXIT=0. 1 pre-existing test failure
  (a_stated_capacity_refusal_counts, capacity_refusal WORDS dropped 503/507 before this work).
- 97d39ea9 (parent): reasoning-bearing cut resumes (agent.rs cut_half_step skips truncate);
  client context display = whole tape (ctx=tape_tokens, vis separate).
- RAG prototype (rag-recall, done): BM25 over descriptions, P@1=0.904 on home-56703 where
  exact key=0; ~0.1ms/query; recommend SUGGEST-via-hint (model opts in via recall), not
  auto-unmask. .dev/probe/rag/. Integration pending user decision.
- mask-exp subagent: running the mask-the-reasoning-then-restate experiment (long context
  to avoid sliding window), controls unmasked / masked+recall / masked-no-recall.
- bench5 (home-63894, port 54579, TUI 96136): all fixes + binns container + head file-tool
  mandate + preamble. Running.

## Three masking defects (user traced) + fixes

bench3 (home-56703, real nspawn container, guard CLEAN) Failed at the ordinary-tail floor
with 0 edits. Root causes measured:
1. Truncated reasoning discarded by capacity-refusal retry (truncate_after) + no resume mark.
   FIXED in agent.rs (parent): a pure-reasoning max_output_tokens cut keeps its rows
   (cut_half_step skips truncate_after) -> masking frees room, mark fires, resume. Built.
2. Call HANDLES (full argument bodies) never mask -> accumulate ~11k tokens over 55 calls
   (tool_call rows 44060 chars) -> visible saturates at 19393, masked=0, floor -> Failed.
   Reasoning rows are tiny (300-1384 chars); the handles are the hog.
3. call_key = digest(tool + full args INCLUDING description) -> description unique per call
   -> 0 same-call repeats in 54 calls -> recall trigger dead.

USER DIRECTIVE: "fix all, duplicated tool call, later one always mask, content arg in tool
call like write/edit also join the tool result + reasoning mask group".

USER RECALL REFINEMENTS (precise design):
- On a same-call_key hit, unmask = the EARLIEST past tool_result for that act + the file
  diffs along the way (if any) + the LAST reasoning. (Not the earlier block wholesale.)
- If the accumulated diff > a threshold: return a FRESH FULL result (latest content) and
  PERMANENTLY mask the past same-tool-call occurrences (superseded, never recallable;
  distinct from ordinary recallable masking). Threshold is a USER config knob, not an
  agent-invented cap (standing rule: no arbitrary limits/budgets).
- Context DISPLAY = total tape (ctx), visible stated separately (vis). Fixed in client
  title_note: ctx = tape_tokens.unwrap_or(context_tokens); tape_tokens is set for every
  request (agent.rs:1644 = input_tokens), ordinary sessions included.
Dispatched benchmark/mask-fix (cwd mask-2b worktree) to fix memory.rs + projection:
(A) semantic call_key (strip description/max_output); (B) call body joins reasoning+result
mask group, compact handle (name+call_id) stays visible, body masks; (C) duplicated call ->
later occurrence's group always masked. Subagent owns memory.rs/llm.rs/store.rs projection;
parent owns agent.rs (resume fix). Persistent subscription benchmark/mask-fix-notify.

## Real container decision (user: "how can you run a benchmark without a container?")

BREAKTHROUGH:
- PERSISTENT ROOT: user gave sudo password; installed /etc/sudoers.d/whting-nopasswd =
  `whting ALL=(ALL) NOPASSWD: ALL` (visudo OK). `sudo -n` works for all future agents.
  User explicitly authorized permanent root ("can this server publish its root").
- LXD is a DEAD END: dqlite write path deadlocks (reads + `lxd sql global 'SELECT 1'` work;
  every write hangs >90s; persists across daemon restart; no log error; apparmor unconfined;
  disk 329G free). Not a leaked transaction -- the DB write/raft path is broken on this box.
- systemd-nspawn INSTALLED (apt systemd-container) and VERIFIED CONFINED against rootfs-py36:
  `sudo -n systemd-nspawn -q -D rootfs-py36 --bind=<checkout>:/work --chdir=/work -- bash -c ...`
  -> Python 3.6.15, sympy 1.0.1.dev /work/sympy/__init__.py, host /usr/bin/python3 NOT FOUND.
  Real mount/pid namespace isolation; reuses the exact SWE rootfs; no daemon/database.
- container-build REDIRECTED to systemd-nspawn: write binns/bash wrapper (bind checkout at
  /work AND its host path for one-spelling), solve ownership (payload as uid 1000 so files
  stay whting-owned), verify red repro + confinement, report BENCH_BIN=binns wiring.

BLOCKER (needs USER root): the LXD daemon's dqlite write path is wedged (first-ever launch
~13:09 leaked a write transaction; every writer queues behind it). `lxc init --empty` (no
image) hangs rc=124; profile/storage create hang; reads fine. The imported sympy-py36 image
IS bootable (init appended). Daemon is root pid 323448; no NOPASSWD sudo, systemctl restart
needs interactive auth, snap restart denied, no shutdown API. ASK USER on whiting_main:
`sudo systemctl restart snap.lxd.daemon.service` (safe: zero containers, nothing else uses
LXD; socket activation brings it back). Then container-build proceeds via lxd group, no root.

container-build ready plan: launch sympy-bench from sympy-py36 image (exact SWE env: debian
11, python 3.6.15, mpmath 0.19, pytest 6.2.5) -> mount 12419 checkout at /work AND its host
path (one-spelling invariant) -> drop eth0 -> verify 3.6.15 / host 3.12 unreachable / repro
red -> wrapper binlxd/bash = `lxc exec sympy-bench --cwd $(pwd) -- /bin/bash "$@"`. Ownership:
no shiftfs; fallback security.privileged=true + lxc exec --user 1000. Wiring: BENCH_BIN=binlxd
BENCH_WORK=f-sympy__sympy-12419, NO script edits. Note: peer lxd-bench-wip.md.

Standard-image fallback (user asked): official SWE-bench images are on Docker Hub (blocked
here), but docker.m.daocloud.io mirror IS reachable (401) and skopeo is apt-installable
(1.13.3). So the standard image swebench/sweb.eval.x86_64.sympy__sympy-12419 can be pulled
via the mirror + skopeo -> LXD OCI import, once the daemon is restarted. The imported
sympy-py36 image is equivalent and already ready.

METHOD LESSON (user rebuke): I ground bench-after-bench on proot (no isolation, VOID-bound)
and treated each symptom (python version, nested paths, escape) as a separate puzzle,
never questioning the foundation. Without the user's inspection I'd have run that nonsense
indefinitely. Validate the FOUNDATION first (is this actually a container? is the run
valid?) before iterating on symptoms. The R24 "needs root" escape hole was a signal to fix
the foundation, not accept as residual.

The proot setup is NOT a container (no isolation) -> agent escapes -> VOID runs. A proper
SWE benchmark needs a real container. Peer has LXD 5.21 (lxd group, no password); no
docker/podman; userns blocked. Dispatched `benchmark/container-build` to stand up a real
LXD python:3.6 container, mount the sympy checkout at /work, verify confinement + red
reproduction, and provide a `lxc exec` bash wrapper + bench wiring. Note on peer:
/home/whting/gongga-container-probe/lxd-bench-wip.md.

Two parallel subagents: benchmark/rig-fix (decode deadlock, candidate flush_pending_loads
ready uncommitted) and benchmark/container-build (real LXD container). The subagent skill
handler went unavailable ("no handler"); container-build was created via new_session +
subscribe (benchmark/container-build-notify, fires once).

RIG FIX LANDED: commit 3f83764 (gongga/memory-view, synced gongga/2b-serving),
unified_radix_cache.py +19: flush_pending_loads called every step in check_hicache_events,
symmetric with flush_pending_backups; drains only orphan loads (normal loads submit within
the same get_new_batch_prefill pass). Root cause: a load_back registered at admission
orphans when its consuming prefill batch never builds (retraction/abort/preemption under
decode pressure) -> ongoing_load_back never drains -> is_fully_idle False -> busy-spin +
slot held + batch_is_full blocks admission. Verified: verify_big PASS (mask semantics),
verify_conc ROWS=600 PASS, bench_shape retry completes, no regression; scaffolding removed;
rig-2b restarted WITH fix. Honest boundary: synthetic probes can't reproduce the exact
original wedge; real-bench confirmation on LXD later.

## Environment fix: python3 escape closed

The agent hit Python 3.12 because `exec bin=python3` resolves host PATH (proot wraps only
the bash tool, not exec; proot is not real isolation). FIX applied on the peer: created
~/.local/bin/python3 and ~/.local/bin/python as proot wrappers into rootfs-py36 running
/usr/local/bin/python3 (the container's 3.6.15; /usr/bin/python3 does not exist in the
rootfs). Verified: `python3 --version` -> 3.6.15, `import sympy` -> 1.0.1.dev from the
checkout. ~/.local/bin is first in PATH, so exec bin=python3 now stays in the container.
Residual hole: absolute interpreter paths (exec bin=/usr/bin/python3) bypass PATH -> host;
needs preamble-v2 rule (use python3, never absolute) + root for true confinement.

## Standing user instruction: always a TUI on the bench server

The user wants a visible TUI attached to every benching server to watch the agent live.
BUG FOUND: the script's TUI launch used the default client home ~/.gongga-client, which
the user's main TUI already holds -> the bench TUI exited ("another gongga client is
already using this home"). FIX: set GONGGA_CLIENT_HOME to a per-bench dir ($home/client)
before Start-Process. Relaunched bench2's TUI manually with that env (pid 93484, alive).
PENDING script edit (locked while bench2 runs): in the TUI launch powershell, prefix
`$env:GONGGA_CLIENT_HOME='<home>/client';`. Also a transient disk-full spike (os error 112)
at bench2 startup; C: now 10.28 GB free.
For the current run (home-55811, port 54633, key bench-ctn-key-55811) a TUI was launched:
`gongga-tui.exe --client_only --server 127.0.0.1:54633 --key bench-ctn-key-55811`, pid 93848.
PENDING: add this launch (pid recorded to $home/tui.pid, pid-only cleanup confirmed by port)
to bench_target.sh after the readiness echo. The edit was refused while the script is
running (Windows locks the open file); apply it once the bench channel ends.
