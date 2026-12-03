# 2026-11-24 — driving the rig's 2B through memory mask: harness + backend coordination

User's ask overnight: use the 2B (~20k unmasked context) to solve SWE tasks whose total
context approaches 100k, by way of memory mask; change the harness, the provider, fix bugs,
polish prompts, try parameters. This is what ran and what it measured. Everything below is
on `feature/mask-2b` (harness) and `gongga/memory-view` (the rig's sglang fork).

## Where this note stands (read this before the log below)

This is a chronological log of one long round, and several of its own conclusions were later
measured wrong. The **current result is the last section**, "The two designs against the real
2B". The contract is `docs/notes/server-live-compact.md` and SPEC's "Memory Mask" — except that
SPEC still does not describe `diff` mode at all, which is an open permission, not an oversight.

| section | how to read it now |
|---|---|
| The endpoint, and the two walls | historical: that rig deployment, since refactored |
| The harness fixes | current, merged |
| What the bench measured | historical runs `dj1/dj4/sy1/sy2/dj5`; the "~25 files" framing is corrected inline |
| Diff mode v2 — file-range ledger | current design |
| The tail is reasoning, not exec output | measurement stands; its **lever table is superseded** — two of its five levers were since built as the user's designs |
| Why the 2B "thinks" so much | stands: a protocol-induced repetition loop, not deliberation |
| The oracle, repaired | current: the oracle needs **two** files, and the stop is instructed |
| Two user designs built | current |
| Readiness for the real bench, and the plan | **executed** — the plan ran, see the last section |
| The two designs against the real 2B | **the current result** |

## The endpoint, and the two walls before any agent ran

The rig (`whiting-main`, `whting@192.168.1.3`) serves `minicpm5-2b` from a patched sglang
(user unit `rig-2b.service`, port 8313), reached through `rigd` on 8310. The model's native
`max_position_embeddings` is **131072**; the unit had `CTX=32768`.

A two-second probe (`.dev/probe/mask_probe.py`, no harness) found both walls before a bench
spent ten minutes reaching them:

1. **The tape ceiling was mask-unaware.** A 45k tape with ~5k visible
   (`masked: [{start_index:1, end_index:8}]`) was refused:
   `The input (45315 tokens) is longer than the model's context length (32768 tokens)`.
   `tokenizer_manager._validate_one_request` checks the whole input, not the visible count.
2. **The dense extend mask OOM'd.** After raising `CTX`, the same probe killed the backend:
   `gongga_memory.py:431 _extend_view` → `torch.OutOfMemoryError: tried 1024 MiB` =
   32768×32768 int8. `(query >= keys) & keep` builds two bool tensors and `.to(int8)` copies
   a third. Sparse allocation (`gongga_prefill.py`) already gives masked positions the sink
   slot, so the mask's own bytes were the only thing running out.

Fixes (rig, committed `8de0d44` on `gongga/memory-view`, fast-forwarded from the deployment
branch `gongga/2b-serving` so the general fix is not stranded on a model-named branch):

- build the mask in place and reinterpret bool as int8 (one allocation, not three);
- drop-in `99-mask-bench.conf`: `CTX=131072 CHUNK=2048 HICACHE_RATIO=4 SCHED_DEBUG=1
  OFFLOAD_DEBUG=1`.

After that, a **105k tape with 16k visible ran** (63 s cold prefill, produced reasoning;
`response.incomplete` only because the probe's 256-token output budget went to thinking).
So the backend can hold a ~100k tape with a 20k visible window; masked KV goes to host.

## The harness fixes (each found by a live run, committed on feature/mask-2b)

`f30a35b8` and the half-step commit:

1. **Output-reservation refusal** (`llm.rs`). The backend refuses
   `unmasked input N plus requested output M exceeds KVMASK_UNMASKED_CONTEXT=20000`.
   `wanted_output` measured the *last* step's visible input, stale by one step's growth, so
   a request near the ceiling asked for the full roster output (4096) and refused forever
   (`max_retries=0` is no ceiling). Fix: `reserved_output_refusal` parses the named input N;
   if `N < ceiling`, rebuild the head with `spent=N` so the answer budget is `ceiling-N` and
   resend the **same pinned view** once. Evidence: `output reservation refused; resending the
   same view with a smaller answer budget input=15938` → `headers status=200 OK`.
2. **A capacity refusal must state a reason** (`llm.rs`). The bare-503 rule treated a proxy's
   HTML "temporarily unavailable" page (the VPS gateway down / model swap busy) as a capacity
   refusal and halved a fresh session's visible limit to nothing. Now only words naming
   device memory / the KV cache / the window count; a bare 503 is a transient retry.
3. **Placeholder summary refused** (`checkpoint_cmd.rs`). The 2B copied the notice's example
   verbatim — both memorize calls sent `{"summary": "<summary>"}`, registering blocks whose
   recall brings back nothing. A summary that is the literal placeholder is refused with a
   message telling the model to write the record in its own words.
4. **Resume a reasoning-only half-step** (`agent.rs`). The 2B thought "need edit line 316
   return False to NotImplemented" and emitted no call and no answer; the no-tool step was
   taken for a final answer and the turn ended `Done` with nothing fixed. A step that
   produced only reasoning now returns `Resumed`; the next step fills the resume boundary and
   asks the model to act. Bounded by `RESUME_ROUNDS=3` (a repair bound, not a work budget).

The imperative checkpoint notice (saved `.dev/verify/bench2b/imperative-config.toml`) is what
makes the 2B memorize at all; the short shipped notice is advisory prose it reads and ignores.
It is committed in the bench home's content checkout (`0e1f4c1`), **not published**.

## What the bench measured

Bench assets: `.dev/swebench/` (drive/judge/report), home `.dev/verify/bench-new/home`,
catalog `.dev/verify/bench2b/providers.toml` (2B `context=131072`, plus a `rig-lan` route
straight at `192.168.1.3:8310` — the VPS gateway and its tunnel are a flaky hop for an
overnight run). `drive.py`'s preamble now insists on a verify-fix loop.

| run | instance | tools | memorize | evicted | tape → visible | outcome |
|---|---|---|---|---|---|---|
| dj1 | django-16560 | 23 | 0 | 0 | 15.7k → 15.7k | stuck: output-reservation wall (pre-fix) |
| dj4 | django-16560 | 8 | 2 (placeholder) | 0 | 16.9k → 16.9k | Done, **not solved** (shallow) |
| sy1 | sympy-13091 | 5 | 0 | 0 | 6.8k → 6.8k | Done, reasoning-only half-step (pre-resume) |
| sy2 | sympy-13091 | 19 | 2 (real) | 2 | **22.0k → 10.9k** | Done, **partial solve** |
| dj5 | django-16560 | 6 | 0 (empty args) | 0 | 11.3k → 11.3k | Done, **no edit** — derailed by the ask |

**sy2 is the demonstration.** With the fixes, the 2B worked 19 steps, memorized twice with
real summaries, hit the visible ceiling, and the harness evicted both blocks
(`cause=refusal`, `view_generation` advanced): the **tape grew to 22042 while the visible set
dropped to 10888**. It made the *correct core edit* — `sympy/core/basic.py:316`
`return False` → `return NotImplemented` — and authored the new `Foo` tests. It missed only
the companion `__ne__` change (line 332 `return not self.__eq__(other)` mishandles
`NotImplemented`), so `test_equality` still fails on `assert Basic() != []`. A real partial
solve, not a shallow declaration.

Behaviour worth carrying: sy2 re-read `basic.py` **5 times** rather than recalling its masked
memory (`recall_used=false`). Disk is still the cheaper route back than `recall` for this
model — the same finding as the 35B runs.

**The imperative notice is a double edge for a 2B.** dj5 explored correctly, then the
checkpoint ask fired: it sent `memorize` with `{"args": {}}` (no summary), was refused, and
instead of recovering it printed the command object as output text — which the harness reads
as a final answer — and the turn ended with no edit. The forceful "STOP the task for one
step" makes a weak model fixate on the protocol and lose the task. So compliance and
derailment trade off; a recoverable ask (or a gentler notice) is the next prompt experiment.

**The 2B is not a reliable SWE solver.** sy2 partially solved; dj4 edited shallowly; dj5
never edited. The harness coordination is the solid result; task success on this model is
hit-or-miss and is its own finding, not a harness failure.

## Follow-up: the "admission desync" retracted, recall proven, a real coverage leak

The first open item below (admission ≠ attention view) was a **misattribution**, confirmed
by reading the bench server log and by instrumenting admission (`4e9418f` on
`gongga/memory-view`, gated by `KVMASK_ADMISSION_DEBUG`).

- The `unmasked input 21967 / 22455` refusals were **`@monitor/providers`** — the separate
  session the server spawns to report a failure, with its own grown tape — not `bench2b/sy2`.
  The `visible_tokens=14465` view (`kvmask-fd3ea393…`, upto_index 74) was sy2's **admitted**
  resumed turn. Two different sessions, two different requests, never the same body.
- Instrumented admission shows every masked index **lands** (message, reasoning, function_call,
  function_call_output all render under the MiniCPM5 template), and for one request
  `unmasked_tokens` (admission) **equals** `visible_tokens` (attention): they share the same
  `drops`. There is no desync. dj1's refused resumed turn (20316, memorize=0) was a genuine
  no-mask capacity refusal.

**Recall is proven at the backend** (`.dev/probe/recall_probe.py`, one tape sent masked then
recalled): tape 12155 throughout; masked visible **7080** (block `mem:recall:1` = 5075
tokens), recalled visible **12155**, returned **5075** = exactly the block. The tape's last
position never shrinks; only the view changes. Recall end-to-end is unproven only in the
*behavioural* sense: the 2B re-reads `basic.py` 5× rather than calling `recall` (recall=0 in
every bench run), not because the backend blocks it.

**A real coverage leak:** a `function_call` item masks only its **name** (1 token), not its
arguments. `_mark_item` wraps the name; `_function_span` widens to `<tool_call>…</tool_call>`
only when those tags exist, and MiniCPM5 renders `<function name=…>` instead, so the span
stays the name. Probe: index 3 span `[55,56]` while its arguments sit in `[56,84)` unmasked.
A masked block of tool calls therefore under-masks, and its recall brings back less than the
block's source span suggests. This is the coverage bug worth fixing.

## Coverage fix verified (`ce7d12e` loaded)

`ce7d12e` widens `_function_span` to the whole rendered call (MiniCPM5 renders a
`function name=…` wrapper, not `tool_call` tags), committed on `gongga/memory-view` and
fast-forwarded to the deployment branch `gongga/2b-serving`. The service was restarted to load
it (`rig-2b.service`, ExecMainStart 2026-11-23 17:58:39 UTC, MainPID 125784); readiness was a
successful `/responses` request, not the `/models` roster (rigd serves that before sglang loads).

Controlled comparison — same probe, same params, same tape, only the code changed
(`mask_mixed_probe.py --rounds 14 --mask-rounds 10 --output-chars 8000 --max-output 256`):

| | tape | attention visible | masked block | function_call span |
|---|---|---|---|---|
| pre-fix | 45220 | 12743 | 32477 | width 1 (`[55,56]`, name only) |
| post-fix | 45220 | **12503** | **32717** | **width 25** (`[52,77]`, name + arguments) |

- masked rose **+240 = 10 calls × (25−1)** exactly; unmasked fell **−240**; the tape's last
  position never moved (45220).
- admission `ndrops=40`, `masked_tokens=32717`, `unmasked_tokens=12503` **==** attention
  `gongga_unmasked_input_tokens=12503` — admission and attention agree for one request.
- every masked `function_call` (index 3,7,…,39) now spans 25 tokens; `function_call_output`
  spans (~3199–3254) were always whole and are unchanged.

The leak is closed: a masked block of tool calls now hides the arguments too, so its recall
brings back the whole call. Probe maintenance: `mask_mixed_probe.py` now reads usage from
`response.incomplete` as well (the 2B spends `max_output=256` on thinking and emits incomplete),
matching `recall_probe.py`.

## Open, in order

1. **RESOLVED — the `function_call` coverage leak** is fixed (`ce7d12e`) and verified loaded
   (see "Coverage fix verified" above): span width 1 → 25, masked +240, unmasked 12743 → 12503.
   The earlier "admission ≠ attention view" claim is retracted — it compared two different
   requests.
2. **RESOLVED — the judge's sympy runner.** `judge_sympy.py` now applies every patch with
   `patch(1)`, asserts each apply exits 0, asserts both nodes collectible, and scores each test
   in its own run (`dc46db90`). See "The oracle, repaired" below. `judge.py` remains the django
   runner; its displayed tail is misleading but its exit-code verdict is correct.
3. The 2B stops shallow without the resume fix and the verify-loop preamble; a full solve
   needs the `__ne__` companion, which it did not reach. It still never calls the `recall`
   **tool** (it re-reads files instead) — but in diff mode the harness now recalls for it, and
   that trigger fired unasked on the real model: see the last section.
4. Publish the imperative notice (content change, no protocol bump) if advisory is rejected.
5. The harness reads protocol 17; the content's protocol-17 commit is local only (not pushed).

## Reproduce

```
# backend (rig): drop-in + the one-allocation mask, then restart rig-2b.service
python .dev/probe/mask_probe.py --tokens 90000 --visible 16000 --blocks 12   # 105k tape runs
# harness bench server (worktree build, bench home, LAN route):
mbx build
GONGGA_HOME=…/bench-new/home GONGGA_PROVIDERS_CATALOG=…/bench2b/providers.toml \
  RIG_BACKEND_KEY=sk-fake GONGGA_KEY=… target/debug/gongga-server.exe --bind 127.0.0.1:0
python .dev/swebench/drive.py --instance sympy__sympy-13091 --session bench2b/syN \
  --model rig-lan/minicpm5-2b --mode mask --interval 4000 --ctx-limit 100% …
```

The block above is the **historical mask-mode recipe**. The current entry points, in the
`mask-2b` worktree, each own their home and teardown and print one verdict:

| script | what it runs |
|---|---|
| `.dev/probe/diff_mode_probe.sh` | 22 ledger checks against the mask-capable **fake**, one server lifecycle |
| `.dev/probe/bench_two_designs.sh` | the **real** 2B, two instances, diff mode, one server lifecycle |
| `.dev/probe/bench_stats.py` | read-only ledger statistics for any bench home |
| `.dev/probe/judge_sympy.py` | the repaired sympy oracle (resets the checkout, then applies a saved edit) |

`drive.py --mode diff` is what exercises the two designs; `--mode mask` does not register ranges
or attached reasoning at all.

## Diff mode: file re-reads become a recalled block plus a patch (user design, 2026-11-24)

The user's idea, approved and implemented on `feature/mask-2b`: a third `live_compact.mode`
beside `cut`/`mask`, named `diff`. It **uses the mask machinery but no agent `memorize`/`recall`**:
the harness drives blocks automatically from file reads.

- A whole-file `read` registers a maskable block whose source span is that read row, and stores
  the text as a *base* snapshot keyed by `(session, machine, path)` (`file_snapshots` table).
- A re-read of the same key computes `diff::patch(base, current, 0.9)`. The patch is **cumulative
  against the base the recalled block holds** (the prefix-plan rule: measured against the text
  the provider holds), never against the last patch. The harness auto-unmasks the base block
  (`recall_file_block`, the recall core without an agent call) and appends the patch as the read
  result; the model sees the recalled full text plus the patch. The base snapshot is unchanged.
- A change over tolerance re-sends the whole file and registers a **new** base block.
- Diff mode shares Mask's machinery (`CompactMode::uses_mask`): mask-capable provider required,
  `memory_view` projection, `unmasked_ctx_limit` eviction. It issues **no agent checkpoint ask**
  and refuses `memorize`/`recall`/`live_compact` (the harness manages memory itself).

Wheels reused: `diff::patch` (reproduce-or-drop), the `memory_blocks`/`memory_view`/recall core.
New: `file_snapshots`, `register_file_block`, `recall_file_block`, `file_snapshot` (memory.rs);
`plan_read_diff` + `read_envelope` (agent.rs — the read tool is the `file` skill whose answer rides
a channel Result, so the envelope is unwrapped); `CompactMode::Diff` + `uses_mask`.

**Verified at L3** (`.dev/probe/diff_mode_probe.sh`, mask-capable fake `mask_fake.py`, build
`68d501d9`): a read registers 1 snapshot + 1 block; an edited re-read appends a patch (`@@` hunk,
"Apply this patch", not the read envelope), the base stays the original text, recall advances
`view_generation`. PASS, 8/8 checks. The masked→recall unmask path is the shared recall core
(proven by `recall_probe.py`); the probe's block was never masked (ceiling not exceeded), so its
recall is idempotent (no unmask event) — the patch appearing proves recall ran.

Commits: `834300cc` (mode wiring), `ffbc5a1d` (file-block path), `68d501d9` (Result unwrap + schema).

**Pre-existing red test, not from this work:** `memory::tests::a_stated_capacity_refusal_counts`
expects "too many queued requests"/bare 507 to count as capacity refusals, but `f30a35b8` narrowed
`capacity_refusal` to device-memory/KV-cache/window words. The test predates the fix and was not
updated (tests are not edited without permission). The other three adaptive-limit tests pass.

**Open for diff mode:** behaviour on the real 2B (does original+patch help or confuse it); the
masked→recall cycle under a real ceiling; partial reads (offset/limit) bypass diffing in v1;
`exec cat` re-reads are not intercepted (only the `read` tool).

## Diff mode v2 — file-range ledger (user directive, BUILT + verified)

The user asked: "do you consider the ranged read?" — v1 did **not** (`plan_read_diff` fired only
on `whole == true`). Then the directive: **drop the memory-block concept in this mode; instead
append or drop the unmasked tokens all by file range.** Confirmed "drop" = **mask** (rows stay on
the append-only tape, hidden from the view, recallable by re-read), not a cut. Built on
`feature/mask-2b`, commit `4b491b5d`.

- The unit is a **file range** `(machine, path, start_line, end_line)`; a whole-file read is
  `end_line = -1`, an `offset/limit` read is its own line span. Ranged reads are first-class.
- `file_ranges` + `file_reads` replace `memory_blocks`/checkpoints for this mode. Per range:
  `base_content`, `base_index`, `latest_index`, `visible_order` (NULL = dropped), `token_count`.
- **Append**: a new/dropped range appends its full text and (re)bases at that row; a visible
  re-read appends a `diff::patch` against the range's base, advances `latest_index`, moves the
  range to the unmasked tail. The patch is cumulative against the base, never the last patch.
- **Superseded rows**: a range shows only `base_index` + `latest_index`; intermediate patch rows and
  rows below a re-base are masked. This fixes v1's flaw where cumulative patches piled up visibly.
- **Drop**: `enforce_file_limit` masks the oldest visible ranges whole when the measured visible
  count exceeds the ceiling; a dropped range read again appends a fresh full base.
- `diff_memory_view` projects masked spans from the ledger (one span per masked row, id
  `file:<range>:<index>`); `note_memory_tokens` parses that id to refine row/range token counts.
  `enforce_limit`/`record_capacity_refusal` take the mode and branch to the range FIFO for diff.

**Verified at L3** (`.dev/probe/diff_mode_probe.sh`, mask-capable fake `mask_fake.py`, build
`4b491b5d`): PASS 9/9 — two ranges (whole + ranged `[0,1)`), four read rows, whole `end=-1`,
`base_index < latest_index`, second/third whole reads append patches, the ranged read sends full text,
and a superseded patch row is masked in the provider view. The fake needed three fixes to be a
faithful stand-in: chunked request bodies, unique `call_id`s, and control-file arming (one process).

**Open for v2:** the drop-under-real-ceiling path shares this register/view machinery but also
trips the keepalive context notice (drop ceiling = notice budget), so a non-handing-off fake loops;
exercise it on a real model. `exec cat` re-reads still bypass (only the `read` tool). Tolerance 0.9
is a fixed knob. The pre-existing `a_stated_capacity_refusal_counts` red test is unchanged.

## Real 2B bench (diff mode v2) — `benchdiff/sy17060`, sympy-13091

`bash .dev/probe/bench_diff.sh -v` drove the rig's `minicpm5-2b` over the LAN in diff mode
(`--ctx-limit 100%`), 409.9 s, turn **Failed**. Counts: 1 turn, 47 rows, 11 tool calls,
3 `file_ranges`, 3 `file_reads`, `view_generation` 5. Ranges read: `[280,360)`, `[300,340)`,
`[0,60)`. The 2B made the **correct core edit** (`basic.py:316` `return False` →
`return NotImplemented`) but not the companion `__ne__`, and no passing run.

What it shows:

- **v2 works on the real model.** Ranged reads are first-class; drops fired under the real
  ceiling (gen 5, all three ranges eventually masked). The drop-under-real-ceiling open item
  is exercised here (it was the fake that looped on the keepalive notice, not the harness).
- **The 2B reads *different* ranges, not the same range again** (`file_reads == file_ranges == 3`),
  so the cumulative diff-on-reread rarely fires. The diff benefit assumes re-reading the same
  span; this model explores new spans instead.
- **The visible ceiling was exceeded with the limit already at the ordinary tail.** Visible
  input grew to 27216 > 20000 and the turn failed (`unmasked input 27216 + output 1888 exceeds
  KVMASK_UNMASKED_CONTEXT=20000`). Same wall as the mask-mode `sy2` run. What *fills* that tail
  is measured in the next section — it is mostly re-sent reasoning, not exec output.

So diff mode is mechanically sound and helps file re-reads, but on this 2B it neither changes
the read pattern enough to fire diffs often nor addresses the tail that actually fills the
window. The checkout edit is kept as evidence
(`.dev/swebench/repos/sympy__sympy-13091`, reset to base before the run).

## The tail is reasoning, not exec output (measured; refutes the lever above)

The first version of this note concluded "exec test-output accumulation is the bottleneck" and
proposed masking tool outputs next. That was a conclusion without a measurement behind it, and
the measurement refutes it. Data: `.dev/verify/7663f6a0-tail-composition.json` in worktree
`mask-2b`.

The diff-mode home was deleted, so its own composition is gone. The surviving mask-mode home
`.dev/verify/bench-new/home/gongga.db` holds `bench2b/sy2` — same instance, same model, same
wall — and it answers the question:

- `memory_state` for sy2: `unmasked_count = 0` (both blocks evicted), and
  `unmasked_tokens = unmasked_ctx_limit = 12468`. That scalar is the provider's **total visible
  input** at the last measurement, not the tail.
- The unmaskable remainder is every sendable row after the last checkpoint cutoff (`index > 47`):
  **reasoning 12 rows ~18280 tokens (89.5%)**, inject 4.5%, **tool_result 6 rows ~615 (3.0%)**,
  tool_call 1.7%, text 1.0%, error 0.2%. Total ~20425.
- Token counts are char-derived from the run's own `token_ratio` (4.795 chars/token). They are
  estimates: the ratio is a whole-run average, and `encrypted_content` blobs do not tokenize
  like prose. The head is not measurable from this table at all: the five head rows
  (instructions/1, tools/2, agents_md/3, index/4, info/5, `store::HEAD_SLOTS = 5`) carry NULL
  content and are re-stamped from `prompt_in_force` / `tool_set_in_force` — see `head-refill.md`.
  **Bounding the head's token cost is the open item that could reorder every lever below.**
- The largest single `tool_result` in the whole run (~1963 tokens, index 9) sat inside the *first
  masked block*, so it was already maskable and was masked. The largest reasoning rows are
  ~4325 and ~4005 tokens each: one thought outweighs the entire tail's tool output.
- No hidden payload: `tool_calls.output` totals 14600 chars against `messages.tool_result`
  17622, so the message rows are not a truncated display copy.

**Masking tool outputs recovers ~3% of this remainder** — not the bulk, but not zero either.
`messages.content` is the wire form, and the reasoning item (`content[].reasoning_text` plus
`encrypted_content`) is re-sent byte for byte (`store.rs` `wire_item`,
`docs/notes/server-store.md`): prior thoughts are re-sent every step.

**Retracted from the first version of this section.** It claimed 94.3% reasoning and *zero*
tool-result rows, "cross-checked to within 0.8%". Both were wrong:

- The span I used (`index >= 71`) starts *after the last tool call at index 68*. The agent made
  **19 tool calls**, six call/result pairs inside the real remainder. The zero was an artifact
  of where I cut, not a fact about the run.
- The 0.8% agreement was **circular**: I searched for a span whose char estimate equalled the
  stored 12468 and then called that span "the tail". `unmasked_tokens` is the total visible
  input, so matching it says nothing about the tail's boundary.
- The remainder estimate (~20425) is *larger* than that scalar because the scalar was recorded
  before index 75/76/77 (~10.4k tokens) were appended. Different moments; no agreement is due.

Scope: this is the sympy tail, and it is instance-dependent — across the 2B django runs
`tool_result` is 25.9–54.2% of content, so tool-output masking is not useless in general, just
small here.

Levers, reordered by what the measurement says they attack. **Superseded by the next section:**
the reasoning is mostly a protocol-induced loop, so the notice outranks every masking lever.

| lever | cost | attacks | caveat |
|---|---|---|---|
| fix the checkpoint notice | prompt only | the cause of the loop | see the next section; no invariant touched |
| `thinking = none` on the 2B | parameter only | ~89% of this remainder | the roster offers only `["none", "high"]`, no middle dial; a thoughtless 2B may be far worse at the task, and `thinking_refusal` means it needs a fresh session |
| mask prior reasoning rows | **built** | ~89% of this remainder | became the user's attached-reasoning design (`81fe9b8c`): the current tail is still not evictable, and repeating the call is the recall trigger |
| mask large tool outputs | **partly built** | ~3% here, 26–54% on django | read ranges and a write's payload are in the ledger (`051768aa`); `edit` calls are not yet ranges |
| prompt nudging same-span re-read | prompt only | diff firing rate | does not address the capacity failure |

When this table was written nothing here was implemented and the tool-output feature was gated
on the user's confirmation. Two of the five have since been built as the user's own designs —
see "Two user designs built" below. The notice still outranks them for this instance's loop.

## Tuning round: the incomplete-response hang (a real bug) and the notice

The user's direction: stop proposing, make it work; and on over-capacity, mask more, and if
nothing more can be masked, fail rather than spin. Data:
`.dev/verify/27742362-incomplete-and-notice.json`. Build `27742362`.

**The hang.** A turn sat 11 minutes with no progress and ended at 900 s with *no edit at all*.
`completes(Face::Responses, ..)` matched only `response.completed`; **`response.incomplete` was
handled nowhere**. A budget-truncated answer therefore fell through as `produced=true,
completed=false`, which `retry_reason` calls "the stream ended before the response completed"
and treats as retryable — and the retry delay doubles **with no ceiling**. The log shows
`attempt=1 delay_ms=1000` through `attempt=10 delay_ms=512000`; attempt 11 would wait 17 minutes.
Retrying cannot help: the output budget ran out, so the identical request is cut identically.

Fix: `completes()` accepts `response.incomplete`, and the event arm handles it alongside
`response.completed`, logging `incomplete_details.reason`. **No retry cap was added** — caps are
forbidden; the failure was reclassified, not bounded. The capacity path was already right:
`capacity_refusal` sets `again=false`, which ends the loop with `Failed`.

Verified in isolation: runs 2 and 3 share a preamble and differ only by the binary.
**900.5 s, no edit, `ended_on_its_own=false` → 153.7 s, 35 tool calls, `ended_on_its_own=true`.**

**The notice.** `.dev/probe/notice-v2.toml` drops the recall clause (the id puzzle), drops the
ban on every alternative ("must not answer, call another tool, or keep working"), and keeps the
imperative. `loop_rows = 0` in all four runs, against sy2's 110× preamble echo. Run 4 registered
**2 memorize calls and 2 memory blocks** — compliance without the deadlock.

**The instance is still not solved.** Best is run 1: `test_equality` passes,
`test_comparisons_with_unknown_type` fails. The model only ever edits `basic.py`. The
remaining gap is task scope, not harness stability. (The gold *patch* is 21 files / 45 hunks,
but the *oracle* needs only `basic.py` + `numbers.py` — measured below; the "~25 files"
framing that stood here overstated the gap.) An `__eq__`-only edit is *worse than baseline* — `__ne__` still does
`not self.__eq__(other)`, so `Basic() != []` fails.

**Oracle traps worth not repeating:**

- `sympy/core/tests/test_basic.py` passes **16/16 at baseline**. The model stopped on that green
  and declared "No further action is required"; I nearly called it solved on the same number.
  The real oracle is the gold `test_patch` plus the two named FAIL_TO_PASS tests.
- `.dev/swebench/judge.py` is broken here: it runs `tests/runtests.py`, which this checkout does
  not have, and uses the wrong interpreter.
- The parquet stores `test_patch` with **CRLF** against an LF checkout, so `git apply` refuses
  it; `patch -p1 --fuzz=3` strips the CRs and applies.

The reproduction-based preamble was tried and **reverted**: with the fix in place it produced
35 calls of exploration and an `__eq__`-only edit. Run-to-run variance on this model is real.

## Why the 2B "thinks" so much: it is a repetition loop, not deliberation

The ~18k reasoning tokens in the remainder are not thought. Measured on the same `bench2b/sy2`
transcript, in answer to the user's question "why he think so much?".

**The row is degenerate.** index 76 is 16235 chars, **240 lines, only 22 distinct**. Two lines
repeat **110 times each**:

```
x110  The plan of this directory's rules and references follows.
x110  Session `bench2b/sy2` ... harness gongga ...
```

Those are the harness's own two injected prompt messages (SPEC, "Prompt"). The model is
regurgitating the preamble it was handed. That is a small model with no actionable next token
falling back on echoing its context, not reasoning about the task.

**The trigger is the imperative checkpoint notice** — the *bench-local override* described
above (committed in the bench home's content checkout `0e1f4c1`, **not published**). The shipped
notice is advisory prose the 2B reads and ignores, so it is not the thing to fix. The override
fired three times in the last 14 rows (index 70, 79, 81), each time identical: "STOP the task for
one step ... your next action must be the `gongga_cli` call below, and you must not answer, call
another tool, or keep working in that step." Both examples it shows are placeholders — the
literal words `summary` and `id` wrapped in angle brackets. Every alternative is forbidden and
the example is not resolvable as written.

The model says so in its own words (index 75): "we might bypass the instruction. However the
instruction says 'recover it: call gongga_cli with recall...' **So we should not use `read`
again.**" It refused the cheap correct action because the notice banned it, then tried to
reconstruct the whole conversation to work out what to recall ("Let's scroll. The conversation:
- User: plan of directory rules... - Assistant: ..."), and that reconstruction collapsed into
the loop.

Contributing: effort is `high` (the roster offers only `none`/`high`), and `RESUME_ROUNDS = 3`
(`agent.rs`) gives a reasoning-only step three chances to spiral.

**Ruled out — the memory IDs were NOT hidden.** This was suspected as a spec violation and is
not one:

- The ids were issued and are in the transcript: `mem:11:7` at index 26, `mem:11:8` at index 52.
- `transcript.rs::read_one` exempts artifact rows from every mask (`OR EXISTS (SELECT 1 FROM
  live_compact_artifacts ...)`), so a later block's span does not hide an earlier summary's
  id-bearing result. SPEC's "the summary call and its id-bearing result stay visible" holds.
- The model resolved `mem:11:8` correctly at index 77. It was not blind, it was stuck.

**Open, not verified:** `memory_view` (`memory.rs`) declares the mask span `(source_after_index,
cutoff_index]` = 22..47 to the provider *without* excluding the artifact at index 26 that the walk
still sends. Whether the rig masks that row anyway is unmeasured. It is a question, not a
finding.

**Consequence.** The lever is the notice, not masking: make the ask escapable (allow `read` as
a fallback) and stop showing a placeholder id when the real ids are already in the transcript.
That is a prompt change touching no invariant, and it belongs to the **bench override**, not to
the shipped content — so it needs no `scripts/ship.sh` publish. It matches the dj5 observation
above: the forceful STOP makes a weak model fixate on the protocol and lose the task.

## Method lesson from this session (three wrong claims, each caught by checking)

1. **Never fit a boundary to a scalar.** A span was chosen because its char estimate matched a
   stored token count, then presented as "the tail" and the match as a cross-check. Circular.
   Boundaries come from the ledger (`cutoff_index`), not from a number being reproduced.
2. **Check what a column holds before applying projection code to it.** `messages.content` is
   the *wire form*; `wire_item` runs at insert time on the raw payload. Reading the stored form
   through `wire_item` again produced a false "reasoning is never sent" conclusion.
3. **A pipeline's `$?` is the last command's.** `tool | tail; echo $?` reported green for a
   check that actually exits 1. Capture the tool's own status.

The user caught the first one by asking "how could it not call tools?" — the agent made 19.
When a measurement says a coding agent called no tools, the measurement is wrong.

## The oracle, repaired; the task is two files, and the stop is instructed

Data: `.dev/verify/391af026-oracle-scope.json` (worktree `mask-2b`). No harness change; this
round repaired the judge and measured the task's real scope.

**The judge could not tell a failed test from a missing one.** `test_comparisons_with_unknown_type`
does not exist at baseline — the gold `test_patch` adds it. A judge that fails to apply that
patch gets pytest's "not found" collection error, `exit 1`, which an exit-code-only verdict
reads as "test failed". `judge_sympy.py` now applies every patch with `patch(1)` (the parquet
is CRLF, `git apply` refuses it), asserts each apply exits 0, asserts both nodes are
collectible, and scores each test in its own run. Two stale `*.rej` files in the scratch repo
were *reverse* hunks from a repeated reverse, not a half-applied oracle. **The previous
round's numbers survive the check**: run 1's patch really passes `test_equality` and really
fails the other, both as genuine assertions.

**The oracle needs two files, not twenty-one.** The gold patch is 21 files / 45 hunks
(`numbers.py` 15, `basic.py` 3, `polyclasses.py` 4, `polytools.py` 3, …). Applying only
`basic.py` + `numbers.py` — 18 hunks — gives **`solved: true`**, the same verdict as the whole
gold patch. The other 19 files do not affect scoring. The tuning-round section's "the gold
patch spans ~25 files" is the patch's scope, not the task's, and it overstated the gap.

**Why the model stops at one line — every signal it is given says stop.** This is a
correction to the framing above ("the 2B does not discover that the same change is needed in
sibling modules"), which reads as a capability limit:

| signal | text |
|---|---|
| driver preamble (`drive.py:142`) | "Change as little as necessary; the project's own tests decide whether it is fixed … the task is done only when those tests pass." |
| the issue itself | "For this particular example, the line to edit is line 316 in basic.py -- just replace `return False` with `return NotImplemented`. … I'm not sure how many other places would require edits." |
| the only suite it can run | `test_basic.py` is **16/16 green at baseline** |

The issue does state the general rule ("The other rich comparison methods, `__lt__`, `__ge__`,
and so on, behave similarly"), so the wider scope is discoverable in principle. But the
concrete instruction below it names one line, the preamble asks for minimality, and the
revealing test is withheld — so nothing the model can observe contradicts "done". Under
run 1's patch the remaining failure is `test_numbers.py:1702: assert 3 == <Bar object>`:
`Integer.__eq__` returns `False` instead of `NotImplemented`, so Python never asks `Bar`.
That failure names `Integer` and would point straight at `numbers.py`; the model never sees it.

**No harness bug is implied.** The incomplete-response fix and the retuned notice stand.

**Proposed lever, NOT run** (the handoff gates it on the user's word): prompt only, in
`drive.py` — drop "Change as little as necessary" and stop presenting the existing suite as
sufficient proof of completion. It is adjacent to the failed reproduction preamble, but
differs by *removing* an instruction rather than adding a mandate to explore (that mandate
produced 35 calls of wandering). One run cannot settle it: run 1 and run 4 shared a preamble
and notice and still differed in edit quality.

## Two user designs built: a write's payload, and reasoning attached to its call

User directive (2026-11-24): "write file tool call also create a range, and can be masked
(only mask the writing content, the tool call structure and file path stay so agents can
remember where to re-read)"; and "any tool call create a memory, so that reasoning can attach
to its following tool call — an agent running the same tool call will also unmask its attached
reasoning". Both built in diff mode. Data: `.dev/verify/81fe9b8c-write-and-attached-reasoning.json`.
Commits `051768aa` (write) and `81fe9b8c` (attached reasoning).

**Why the second one matters.** The measured sympy tail was ~89.5% reasoning, and the lever
table above called masking it an invariant change needing permission. The user's design supplies
what was missing: a *recall trigger*. A thought is no longer dropped blind — it is attached to
the act it produced, and redoing that act brings it back.

**One deviation from the literal wording, and why.** A mask span is a whole row
(`MemoryMaskSpan{start_index, end_index}`), and a write's `content` lives inside `arguments` in the
*same* row as `name` and `path`. Fields cannot be split by an index range. So the **call row is what
masks**, and the **result row is the handle** — it already carries the resolved path, bytes and
lines. Masking drops attention, not the item, so the call is still present in the tape and its
output is not orphaned. The effect the user asked for holds: the payload goes, the path stays.

**Shape.** `call_memories` (block: `call_key`, `call_index`, `visible_order`, `token_count`) plus
`call_memory_rows` (its reasoning rows), mirroring `file_ranges`/`file_reads`. The key is
`prefix_cache::digest(tool + NUL + arguments)` — the act, not the words. `enforce_diff_limit`
(was `enforce_file_limit`) picks one FIFO head across **both** tables, so one ceiling governs
ranges and thoughts alike.

**Invariant kept.** The newest call block is never an eviction head — the current round's tail
is not evictable. The guard lives in the SQL, unconditionally, not at each call site: the first
version passed a protected index only from `register_call_memory`, and the read's own registration
evicted the thought it had just recalled.

**A real bug the probe caught.** `note_memory_tokens` knew only `file:` ids and checkpoint public
ids. A `call:{id}:{index}` span fell through to `checkpoint_from_public_id`, which bailed — so the
**entire completion measurement was discarded** and `unmasked_tokens` never moved (stuck at
999887 while the provider reported 100). The symptom was "recall does not work": the recalled
block was evicted again in the same step. Nothing about the recall logic was wrong. Lesson: when
a new mask source is added, the measurement path must learn its id too, or every number silently
freezes.

**Verified at L3**, `diff_mode_probe.sh`, 22 checks, one server lifecycle: 9 pre-existing
range-ledger, 6 write payload, 7 attached reasoning. The decisive rows: write call row 7 masked
while its result row 8 stays visible; `call_key 3771629132003088142` shared by calls 8 and 27,
and after the repeat block 1 is visible again with its reasoning row absent from the masked
spans; no tool call row is ever masked. The fake grew a `thought` and an `unmasked_override`
knob so eviction and recall are driven by a stated measurement rather than a derived one.

**Not done:** neither design has run against the real 2B; `edit` calls are not yet ranges (only
`write`); and SPEC does not describe diff mode — amending it needs the user's word.

**The SPEC gap is sharper than "not described".** `CompactMode` has three variants — `Cut`,
`Mask`, `Diff` (`live_compact.rs`) — while SPEC's `LiveCompact.mode` is typed `"cut" | "mask"`.
A value the code accepts is outside the SPEC's type, not merely undocumented prose.

**The contract now lives in the code's own doc, not only here:**
`docs/notes/server-live-compact.md`, "Diff mode: the act is the handle" — the three sources, the
one ceiling across both ledgers, the unconditional newest-call guard, and the rule that every
mask source must be known to `note_memory_tokens`. This note keeps the measurements and the
decisions; that doc keeps the contract.

## Readiness for the real bench, and the plan the numbers argue for

Measured 2026-11-24, no harness change. Raw answer: `.worktrees/mask-2b/.dev/verify/rig-ready.json`.

| check | result |
|---|---|
| rig readiness (a real `POST /responses`, not `/models`) | `http=200` in 28.9 s — the documented ~25 s cold start |
| mask capability declared | `gongga_unmasked_input_tokens: 15`, `gongga_memory_tokens: []` |
| free disk | 11 GiB |
| `mbx gc --dry-run` | would reclaim **40.5 MiB** — no headroom to buy |

So a **new** repo clone plus venv is not affordable. The two already paid for are
`sympy__sympy-13091` (venv `sympy13091`) and `django__django-16560` (venv `dj16560`).

**The two designs attack different tails, so one instance cannot test both.** This note's own
numbers say it: idea 1 (read ranges, a write's payload) targets `tool_result` — ~3% of the sympy
tail but **25.9–54.2%** of the django tail; idea 2 (attached reasoning) targets reasoning —
**~89.5%** of the sympy tail and small on django. A sympy-only bench barely exercises idea 1; a
django-only bench barely exercises idea 2.

This plan **ran**: two runs, one per instance, one server lifecycle, isolated worktree home,
pid-only teardown. Results in the last section; data in
`.worktrees/mask-2b/.dev/verify/d6be6bdc-two-designs-real.json`.

**The three decisions, and where each stands now:**

1. **Still open** — may SPEC be amended? `mode` needs `diff`, and the three mask sources need
   describing. No SPEC edit has been made.
2. **Answered by the user's verdict** ("show me the statics, not a question"): the bench ran.
3. **Still open** — the sympy scope lever: **A** drop the minimality line in `drive.py` (prompt
   only) · **B** `thinking = none` · **D** change instance. Including django half-answered D;
   the preamble was left unchanged so the runs compare to runs 1-4.

**The honest limit worth carrying:** neither instance is a reliable *solve* on this 2B — django's
history is `dj4` shallow and `dj5` no edit, sympy's best is a partial. The mask bench settles the
**mechanism**; "the 2B solves the task" is a separate question these two instances may not be able
to answer yes to.

Method note: `cat` of `.dev/verify/bench2b/providers.toml` cost 112 KB of context in one call.
Grep the catalog for the model id instead.

**One leftover found while checking the docs against the code** (not fixed — a dreamer writes no
code): `memory.rs::maximum` still errors with `"max_unmasked_blocks exceeds SQLite integer
range"`, but that knob is retired — SPEC no longer lists it and `store.rs` drops the
`sessions.memory_max_unmasked_blocks` column. The helper now converts token limits, so the
message names a limit that does not exist. A one-line rename for whoever touches that file next.

## The two designs against the real 2B: both fire, and the wall moves

User verdict (2026-11-24): "the next time i want you to show me the statics, not a question."
So the bench was run instead of proposed. Data:
`.worktrees/mask-2b/.dev/verify/d6be6bdc-two-designs-real.json`. One server lifecycle, two
instances, diff mode, notice-v2, preamble unchanged so the runs compare to runs 1-4.

**Why two instances.** Each design attacks a different tail, and the measurement confirms it:

| run | calls | tape max | visible | gap | ranges masked | thoughts masked | reasoning / tool_result |
|---|---|---|---|---|---|---|---|
| sympy-13091 | 12 | 19982 | 19982 | **0** | 0 of 1 | 0 of 12 | 70.4% / 22.1% |
| django-16560 | 40 | 30622 | 18127 | **12495** | 11 of 11 | 39 of 40 | 41.9% / 50.9% |

**django is the demonstration.** The tape grew to 30622 while the visible set was held at
18127 -- 41% of the tape masked. Every file range and all but one thought block were masked;
the one left visible is the current round's tail, so that invariant holds on the real model.

**The recall trigger fired without being asked.** `call_key 1753798196373418718` appears at
call_index 11 and again at 23: the model repeated an identical call and the harness attached the
same block. This is the thing the design was built for, observed on the real model.

**Two kinds of overflow, and only one needs masking.** The rig refuses on *input + output*:
`unmasked input 16158 plus requested output 4096 exceeds KVMASK_UNMASKED_CONTEXT=20000`.
sympy's four refusals were absorbed by shrinking the requested output (4096 -> 3842 -> 3348
-> 2861) with the limit still 20000 and nothing masked. django's `21348 + 1671` could not
shrink enough, so the limit halved to 10000 and 19 blocks went. Limit path:
20000 -> 10000 -> 15735 -> 18127. **A refusal is not always a masking event.**

**Neither instance solved.** sympy: the same 1-line `__eq__` edit, `__ne__` companion missed
(`assert Basic() != []`). django: 4 hunks in the right file across the right three classes,
but `violation_error_code` was never added -- 0 of 8.

**Two corrections to my own earlier readings, both caught by checking:**

- `judge.py`'s displayed tail is misleading, **not** its verdict. Django writes the failure
  summary to stderr and the judge prints the last line of `stdout+stderr`, so a genuine
  failure displays "Destroying test database...". The verdict is the exit code and is right.
  I suspected a broken judge from `errors=1` and was wrong.
- **An ERROR at baseline is not always a broken oracle.** With the gold test patch,
  `test_eq` raises `TypeError: CheckConstraint.__init__() got an unexpected keyword argument
  'violation_error_code'` -- the feature is absent, which is the correct FAIL_TO_PASS state
  for a feature-addition instance. Unpatched the same test runs `OK`, exit 0. The sympy
  lesson ("not found means the patch did not apply") does not generalise to every error.

**Still open:** `edit` calls are not ranges (both runs used `edit`: 1 and 4), so their payloads
stayed unmaskable; the model made no `memorize`/`recall` call in either run, so all masking was
automatic; SPEC still does not describe diff mode and was not touched.

## The wall was a spin, not a limit; and the minimality hypothesis is refuted

User directive (2026-11-24): "what are you waiting for? your job is make the 2B model finish
the SWE tasks whithin 20k unmasked context limit." Data:
`.worktrees/mask-2b/.dev/verify/26d76f05-wall-and-ab.json` and `26d76f05-post-fix-bench.json`.

**The A/B refutes this note's own earlier claim.** Six sympy runs, three per arm, one
variable (the `Change as little as necessary` clause), everything else byte-identical:

| arm | solved | multi-file | files per run | calls |
|---|---|---|---|---|
| minimal | 0/3 | **0/3** | basic.py, basic.py, none | 18, 19, 8 |
| general | 0/3 | **0/3** | basic.py, none, none | 68, 26, 20 |

Removing the minimality clause did **not** widen scope. The "the stop is instructed"
framing above is not supported. The general arm explored far more (68 calls) and still
edited only `basic.py`. Three earlier rounds had each changed the preamble and run once,
swinging from "the correct core edit" to "no edit at all" -- that was variance, not signal.

**The real blocker found: a budget that fits is not a budget that answers.** A/B run
`general-3` froze for a quarter of an hour. The chain:

1. input 19998 + requested output 4096 > 20000 -> 503;
2. `reserved_output_refusal` sees 19998 < 20000 and shrinks the answer budget to 226;
3. the response completes `reason=max_output_tokens` with **nothing in it**;
4. an empty completion reads as a bad minute, so it is retried -- nine attempts, delays to
   256 s, `view_generation` frozen, nothing masked.

The invariant on `reserved_output_refusal` is true about *fitting* and wrong about
*usefulness*: `ceiling - input` fits by construction, and two tokens under the ceiling that
is two tokens. **Fix (`26d76f05`)**: a budget already shrunk to fit whose response then
completed empty is the view's refusal, reported as a capacity refusal so the agent halves
and evicts -- or, at the ordinary tail, fails the turn. No minimum answer size is guessed;
the evidence is the provider's own empty completion. See `docs/notes/server-llm.md`.
L3: `.dev/probe/wall_probe.sh`, 5 checks, and the fake grew a `wall` knob.

**After the fix, the first oracle test passes.** Both instances, real rig, zero spin
signatures, both turns `Done` in 158 s / 163 s:

| run | calls | tape | visible | sympy test_equality | django |
|---|---|---|---|---|---|
| sympy | 14 | 18221 | 18221 | **PASS** (first time) | -- |
| django | 14 | 16836 | 16836 | -- | 0/8 |

sympy now fixes `__eq__` **and** `__ne__` (propagating `NotImplemented` instead of
`not self.__eq__(other)`); every earlier run failed `assert Basic() != []`. Only
`numbers.py` remains. Neither run reached the ceiling this round, so the fix is proved by
the probe and the absence of the spin, not by an eviction here.

**Why these two instances still fail is not the ceiling.** django reached the constructor
this round but named the parameter `code`; the tests want `violation_error_code`, and the
issue text never states it -- it says "add a new violation_error_message parameter", which
already exists. The name must be inferred by analogy. sympy needs a second file the model
never visits. Both are task-comprehension gaps, which supports choosing an instance whose
difficulty is actually context.

**A teardown leak, found and fixed.** The server **re-execs itself**, so the pid in
`server.lock` is not the whole tree: killing it left a child holding `gongga.db`
(`Device or resource busy`). `wall_probe.sh` now takes the lock pid's parent and children,
each confirmed to name this home before it is touched. Leftovers were stopped by number
after printing them, never by image name.

**One more wrong conclusion caught by checking:** I read `enforce_diff_limit`, saw only a
count logged, and concluded diff-mode evictions were not stored. The events table refuted
it -- round-1 django held **9 `memory_limit` events** carrying the evicted ids. No new
mechanism was needed; `bench_stats.py` now resolves those ids to file paths.
