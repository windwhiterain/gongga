# 2026-11-24 — supervising `benchmark`: what counts as progress

The user asked `supervisor` to keep prodding session `benchmark`, because it tends to slack.
This note pins the bar so every round is judged the same way instead of by how plausible a
turn's prose sounded.

## The goal, stated so it can be failed

A SWE-bench Verified instance whose **tape** approaches 100 K tokens is **solved** (the
instance's `FAIL_TO_PASS` tests go green through `.dev/swebench/judge.py`) by
`rig-lan/minicpm5-2b` while its **unmasked (visible) context stays <= 20 K**. Harness and
mask changes are means; the judge's verdict plus the measured tape/visible pair is the end.

Two numbers make a claim, and neither substitutes for the other:

| number | where it comes from |
|---|---|
| tape tokens | `input_tokens` in the usage event (full tape, mask does not shrink it) |
| visible tokens | `gongga_unmasked_input_tokens`, ceiling `unmasked_ctx_limit` |

`masked = tape - visible` is **net of auto-recall**, so a `0` there does not mean nothing was
masked (trap already recorded in `2026-11-24-mask-2b-harness-coordination.md`).

## What is progress, and what only looks like it

Progress is one of:

- a judged instance going green, with the tape/visible pair recorded under `.dev/verify/`;
- a harness defect found by a run and fixed, where the run afterwards behaves differently;
- a measured refutation that retires a design (that is worth as much as a green run).

Not progress, however long it took:

- a run that "masked something" but was never judged;
- a single lucky instance presented as the mode working;
- environment polish (containers, venvs, transcripts) once the environment already runs the
  task — it is a means with a stop condition, and the stop condition is "the reproduction
  runs", not "the environment is elegant";
- lowering the target (40 K tape, 30 K visible) without saying so out loud and getting it
  approved;
- a notice/config change that exists only in a `.dev` home and was never published;
- a `diff`-mode run offered as evidence that mask mode works — they are different ledgers, and
  a `diff` run has no checkpoint, no `memorize` and no `recall` in it at all;
- a mask-mode run with memorizes but no recall presented as the feature working — that is the
  amnesia case: content went in and nothing came back out, and it is unproven until a span is
  recalled.

## Standing prod material

- `notice-v2` has been sitting unpublished in bench homes since 2026-11-23.
- The model has never called the `recall` tool on its own; it re-reads files instead. Diff
  mode recalls for it, so the open question is the affordance, not the mechanism.
- SPEC does not describe `diff` mode at all — that is an open permission, not a licence to
  keep building on it silently.
- `memory_view_events` has 0 rows for a 58-call diff run: `enforce_diff_limit` updates
  `visible_order` in place and `agent.rs:1898` discards the evictions it returns. SPEC says
  every automatic displacement "commits its cause"; diff mode commits none.

## Rounds

**R1 (container turn).** Built a python:3.6 proot container on `whiting_main` so the sympy 1.0
instance reproduces cleanly (reproduction 15 chars vs 587 on the Windows venv; target test red
before the gold fix, green after, then reverted). Accepted as progress — it met its stop
condition. Prodded: stop handing the ordering back, run the 2B against the container and judge it.

**R2 (first judged 2B runs).** Two instances judged in the container, ceiling 20 000:

| | sympy-12096 | sympy-13091 (21 files) |
|---|---|---|
| tape `input_tokens` | 23 081 | 59 659 |
| visible max | 17 469 | 19 482 |
| judge | **solved, 1/1** | **not solved, 1/2** |
| asks / memorizes / recalls | 0 / 0 / 0 | 0 / 0 / 0 |
| output-reservation refusals | 3x503 | 28x503 |

Two harness bugs fixed (`6562c2b7`): `exec.rs` stat'ed a peer directory on the local
filesystem; `judge.py` could not resolve a bare test name.

Two gaps the run itself named, which are now the bar: **the tape never reached 100k** (60%),
and **mask mode was never exercised** — the bench runs `diff`, so the memorize/recall path and
the checkpoint ask never fired. Also measured: the harness projects ~2.5k fewer visible tokens
than the provider reports, which is a defect in the mask's own accounting, not an output-budget
nuisance. Prodded all three, in that order, with projection first.

**R3 (the retry lottery, stopped).** Found the session looping mask attempts and calling "7 short, 2 long" model variance. Injected mid-turn instead of waiting it out. It tabulated the 8 runs from the logs on disk:

| run | interval | turn_end | last http | tape | calls | asks |
|---|---|---|---|---|---|---|
| mask13091 | 4000 | **failed** | **503** | 18 613 | 11 | 2 |
| try2 | 2000 | **failed** | **503** | 17 035 | 13 | 3 |
| the other six | 2000 | done | 200 | 4–10 k | 0–4 | 0–2 |

The two failures are the two runs that got **furthest**. Cause, and it is a defect the session introduced itself: **0 memorizes in all 8 runs**, so in mask mode nothing was ever maskable and the whole tape was the ordinary tail; the projection fix then made the visible count honest, `wanted_output` returned the full stated budget at `window <= spent`, and the provider refused with a hard 503 that ended the turn. Also live: `@monitor/providers` is failing on that same line on the user's machine.

**The crux for the user's ask**, now stated plainly: mask mode can only mask what a `memorize` registered, so a model that never memorizes can never run a tape longer than the ceiling. That is a design fork, not a bug:
(a) force the memorize (notice, or `tool_choice` — unapproved SPEC change);
(b) redefine backoff in mask mode (backing off with nothing masked is a guaranteed ceiling);
(c) let the harness mask without a memorize, which is what `diff` mode already is.

Prodded: fix `wanted_output` now, prove it on the live monitor session rather than a bench run, and take the fork to the user as a proposal with pros/cons instead of choosing it alone.

**R4 (the clamp, and the fork).** `wanted_output` now clamps with `saturating_sub` and refuses a
zero-room view before the request is built; its own first attempt was broken by an unawaited
`tokio::send`, caught by the run. The failing `@monitor/providers` turned out to live in the
session's **own bench home**, not the user's — checked read-only first, and the user's home has no
monitor sessions at all, so the "live victim" urgency was mine and wrong. Also stopped 34 leaked
bench servers. The fork was written up with pros/cons and cost in runs, nothing chosen, nothing
implemented (`ff8303d8`).

**The constraint that replaces the fork's premise.** Reading the session's own table back:
13091 in **diff** mode did 52 calls with 0 asks; 13091 in **mask** mode did 0–13 calls, six of
eight runs at ≤ 4 calls, and four of those had **zero asks** — they died before an ask could fire.
So the ask is not what kills a run, and the earlier "interval 2000 fires too early" story is dead.
What tracks the stall is the **mode**, on one instance, with identical heads. That sits under all
three fork options: no mask design matters on a run that stops at four calls. Prodded: fix the
leak, then diff the actual request bodies and responses for the same conversation in both modes,
three runs per arm with the prediction written down first.

**R5 — the R4 conclusion is falsified, and the real gap appears.** The controlled comparison
(`GONGGA_REQUEST_DUMP`, `d3534327`) found the two request heads **byte-identical** (11 398 both,
`memory_mask` true in both; only session name and timestamp differ), and both arms stalled 2 of 3.
So the mode is *not* the variable and the 2-vs-8 split was small-sample noise — my R4 premise,
wrong. The leak was fixed for real (6 runs, 6 x `left=0`, 12 processes, 0 left).

| run | turn_end | tape | visible | calls | asks | memorize | recall |
|---|---|---|---|---|---|---|---|
| diff-1 | **failed** (HTTP 200) | 26 753 | 15 542 | 30 | 0 | 0 | 0 |
| diff-2 / diff-3 | done | 4 213 / 9 148 | same | 0 / 7 | 0 | 0 | 0 |
| mask-1 / mask-2 | done | 5 440 / 7 344 | same | 2 / 1 | 0 | 0 | 0 |
| **mask-3** | done | **45 416** | **14 763** | **48** | **5** | **5** | **0** |

mask-3 is the first run where the capability was actually on the table, and it **masked ~30k
tokens and restored none of them**, then spent 48 calls on a patch that judges 0/2. The asymmetry
that matters: `diff` mode has an automatic recall (measured on django-16560 when an identical
call repeated), mask mode has **no automatic path at all** — its only way back is the model
calling `recall`, which it has never done in any run. Mask mode is therefore currently strictly
worse than diff mode: same masking, no recovery.

Prodded, in order: (1) publish whether mask-3 re-read the files it had just masked, with the
ranges and calls — that distinguishes "masking destroyed work paid for twice" from "the model
cannot do the task"; (2) design the run that forces a recall (answer inside an already-masked
span — written into the plan on 2026-11-23, never once run); (3) name the instance that reaches
90k tape or state the measured maximum; (4) bounded: why diff-1 failed on HTTP 200.

**R6 — the amnesia spiral, found.** The question "did mask-3 re-read what it had just masked" answers
**yes**, with ranges: all five masked spans cover `sympy/core/basic.py`, and after every one it
re-read that same file — **11 re-reads, ~3,111 tokens bought back through `read`, 0 recalls**. The
loop is self-feeding: mask → re-read → the re-read adds rows → the tape grows → the next mask. That
explains 48 calls producing 0/2 far better than model quality does.

The session also demolished my framing, correctly: there were **0 identical calls**, so `diff`
mode's call-identity auto-recall would not have caught these either. What `diff` has and `mask`
lacks is the **file-range ledger** — an overlapping re-read diffs against a recalled base. That is
the fourth option nobody wrote down.

Also settled: `diff-1`'s HTTP-200 failure was the session's own regression (`answer:` pointer spans
unhandled in `note_memory_tokens`, fixed `5d139ab3`), not a hole in the failure path. The recall
run was **designed and committed (`2ed21e8d`) but not run** — prodded to run it instead of writing
more design, and to price the spiral: how many of the 45,416 tape tokens are the 11 re-reads, and
what the tape would have been with a file-range ledger. That decides whether the model needed 100k
or the harness made it need 100k.

**R7 — recall proven, spiral priced.** The recall experiment ran, both arms, reproduced twice: the
masked passphrase span comes back at its original position in the recall arm and stays masked in
the control, so the fact was really gone and really returned. Boundary found and recorded: with only
one block, `recall` returns `recalled:[mem:1:1]` and `auto_masked:[mem:1:1]` in the same operation —
what happens when the recalled block is the only evictable one.

Spiral priced: re-read call rows 591 + re-read result rows 3,663 + reasoning between each mask and
its re-read 17,373 = **21,627 of 45,416 (47.6%)**. Conservative counterfactual (overlapping re-read
becomes a ~28-token diff row): saves 3,355, tape 42,061 — **7.4%**. The 47.6% depends on the
reasoning being *caused* by the loss, which the session labelled an assumption.

Prodded, because that label decides the fourth option's worth: (1) read the 11 mask-to-re-read
reasoning gaps and quote what the model says it is doing — if it names the file it can no longer
see, the spiral is a measurement and the fix is recall (giving the content back), not a smaller diff
row; if not, the fourth option is a 7.4% optimisation and must not be presented as "the fix";
(2) take the recall proof off the fake model — mask-3 proved memorizes happen on the real 2B, so
design the run where the answer sits in an already-masked span and measure recall-vs-reread;
(3) scale still unanswered: name the instance reaching >= 90k or state that none does.

**R8 — the spiral's cause is refuted; two harness lies found.** Reading the 11 mask-to-re-read
reasoning gaps, **zero rows mention loss, masking or recall** — they are exec-channel mechanics,
sys.path, a false belief about the interpreter, and "the task is likely complete, but we need make a
tool call". So the causality is not established, the spiral costs **7.4%, not 47.6%**, the 47.6% was
withdrawn, and the fourth option is demoted to a small optimisation.

Scale corrected: the real maximum is **112,642 tape at 19,767 visible** on `sympy__sympy-12096`
(1800 s, 84.4% masked, 0 capacity refusals) — so **both** of the goal's numbers have been reached in
one run. What is missing is the judged green plus a memorize and a recall, not the scale.

Two defects fell out of reading the reasoning, and both are the harness telling the model something
untrue — a better explanation of 0/2 than masking is:
- *"The task is likely complete. But we need make a tool call."* (5 rows) — the model believes it
  cannot end a turn, which inflates calls and tape and contaminates every number above it;
- the model believed it was on **Python 3.12 inside a 3.6 container** and made an out-of-scope
  `collections` -> `collections.abc` edit because of it — the container's whole purpose was
  era-appropriate behaviour, and the head never tells it the era.

Prodded: fix both, test whether the out-of-scope edit caused the 0/2, then run the designed
affordance experiment (silent / told / offered, prediction already written), and state the 112k
run's mode and memorize/recall counts before that number is repeated to the user.

**R9 — the bench was leaky, and the model was right.** The 112,642 run was **diff mode: 0 memorizes,
0 recalls, 0 asks, 0 checkpoints** — so the scale numbers exist only in the ledger that needs no
memory blocks. The session said so itself rather than letting the number stand as mask evidence.

The thrash source was its own `notice-v2.toml`: *"Make this one call now, then continue the task"*
injected at index 144, obeyed as five unnecessary calls. Fixed. And the era claim reversed: the model
believed Python 3.12 inside a "3.6 container" and was **right** — `exec bin="bash"` resolved the
**host** bash (`bash/default`, `remote=whiting_main`) with pytest 9.2.0 and a genuine `ImportError`,
while the `bash` tool used the container wrapper. The bench was leaky, not the head. Fixed at the
source (`~/.local/bin/bash` first on PATH). The `collections.abc` edit was tested and is **not** the
cause of the 0/2 — the model's fix is itself insufficient.

Prodded: (1) audit every published number for whether its calls went through the container or the
host, and publish what survives and what is void — including mask-3's 45k/14.7k pair; (2) re-baseline
the diff-vs-mask comparison, because "both arms stall equally, so it is noise" was measured on the
leaky bench and is no longer established; (3) then the affordance run. The deliverable is still one
transcript holding a >= 90k tape, a memorize, a recall and a judged run — currently the scale lives
in one ledger and the memory mechanics in the other.

**R10 — the audit voided half the evidence; mask mode masks nothing.** The leak was real and had been
faking results: `exec bin=python3` and `exec bin=/bin/bash` reached the **host**, so

| run | published | verdict |
|---|---|---|
| mask-3 | 45 416 / 14 763, **5 memorizes** | **VOID** — pytest 9.2.0, real ImportErrors |
| 13091 diff | 59 659 / 19 482 | **VOID** — Python 3.12.3, no pytest/mpmath |
| cmp diff-1 | 26 753, 30 calls | **VOID** — `/bin/bash` x16 |
| 112 642 | scale | harness scale only, never a container run |
| **12096** | **23 081 / 17 469, judged 1/1** | **SURVIVES** — every call inside the container |

Re-baselined on the fixed environment, six runs: the stalls **persist** (0 calls in both arms), so
mode-is-not-the-variable survives; but **zero memorizes in all six**, so the 5-memorize evidence is
not reproduced, and mask-2 died at tape == visible == 19 397 with 2 asks ignored and nothing
maskable. `diff-3` reached **60 039 at 15 715 visible, 62 calls**, ended by the 1800 s window — cut
off, not finished.

Prodded: (1) an automatic **escape guard** that voids a run if any call used an absolute interpreter
path or produced host-only output, so no future number needs auditing by hand; (2) **stop burning
mask arms** — six runs, zero memorizes, a structural wall, not variance; (3) push **diff mode** to
the deliverable (90k tape, <= 20k visible, judged), since it is the only ledger that holds a long
tape here. The split to carry to the user: 100k-at-20k is reachable today in the file-range ledger;
mask mode masks nothing until the model can be made to memorize, and that is a permission, not a bug.

**R11 — the guard, the scale, and the control that is missing.** The escape guard exists and is wired
in (`.dev/probe/escape_guard.py`), validated against all four known cases — the old mask-3 home and
cmp diff-1 and reb mask-2 as **VOID**, the surviving green as **CLEAN** — and a void run now prints
DO NOT PUBLISH. No mask arm was run, as ordered.

Diff mode reached the scale and then died on the **other** ceiling:

| | |
|---|---|
| tape | **128 599** |
| visible | **16 525** max / 14 916 last (ceiling 20 000) |
| calls / requests | 102 / 105, **all HTTP 200**, 0 capacity refusals |
| guard | **CLEAN**, 2506 s, ended on its own |
| judge | **not solved**, 459-byte patch |

Named cause: `requested 133 960 = 130 488 input + 3 472 completion` against the model's `context` of
131 072. So `wanted_output` must fit **both** ceilings — `min(unmasked_context - visible, context -
tape)` — contract arithmetic, the next fix. The visible ceiling never bent across 105 requests.

**The hole this exposed:** there is still **no unmasked control**. Every mask claim in this session
rests on a baseline that does not exist — nobody has asked whether the 2B can solve 13091 with its
whole 131 072 of context. If it cannot, the task is beyond the model and no mask design fixes it
(a legitimate finding that ends a lot of chasing); if it can, masking is starving it. Those worlds
need opposite next moves. Prodded: (1) implement the two-ceiling budget and prove it with request
numbers; (2) run the unmasked control and judge it; (3) only then pick the instance, as a bounded
search.

**R12 — the control lands, and the verdict is about the model.** Two-ceiling budget implemented
(`room = min(stated, unmasked_context - visible, context - tape)`, `51f77af8`/`a3b4f848`/`9a1faf4d`),
not yet proven at scale.

The 131k unmasked control I asked for turned out to be **impossible on this rig**: a plain request to
the 2B is refused above **23 318 tokens** (`Input length (25015) exceeds the maximum allowed length
(23318)`). The runnable control — same instance, same container, plain responses face, zero masking —
gave 22-23k tape, 14-22 calls, **not solved**; the masked diff runs gave 54k/60k/128k tape, 42-102
calls, also not solved.

So: **masking is not starving the model.** It multiplies reach (22 calls → 102, 23k tape → 128k)
and leaves the outcome unchanged. **13091 is beyond the 2B, masked or not** — the legitimate result
that ends the chasing. And the rig fact is the session's strongest finding: **masking is the only
thing that makes more than 23k possible on this hardware at all**, measured at 128 599.

Two defects the control exposed, both fixed: the two-ceiling change double-counted the tape on a
plain endpoint (`measured_index` only set in mask mode); and the guard false-positived on the
container wrapper itself — re-validated across all seven known cases.

Prodded: (1) **invert the search order** — filter on the cheap 23k-capped plain face for solvability
first, and only run masked long arms on survivors; that is what burned 13091 for hours; (2) bound the
search to the 75 sympy instances with a real stop condition (publish the list if the intersection is
empty — that answer says the goal needs a different model, not a different harness); (3) prove the
two-ceiling arithmetic with the fake-model probe rather than waiting for a lucky long run; (4) keep
three splits, and do not swap in a stronger model to manufacture a green.

**R13 — the cheap probe found two bugs and still fails; the search is impossible as specified.**
The two-ceiling proof (fake enforcing `FAKE_TAPE_CEILING=131072`) found:
- **`tape_input` read `context_tokens` — the *visible* count — not `tape_tokens`.** At the fatal ask the
  harness believed the tape was **4,098** while it was **130,116**. That is why every earlier budget
  fix changed nothing in a real run;
- the full-tape refusal was classified as a **capacity refusal**, which shrinks the *view* — and a
  mask cannot shrink the tape. Added `reserved_tape_refusal` with a resend on the provider's named
  tape.

Budget now shrinks 4096 → 1434 → 983 and the overshoot fell from 3,140 to **27** tokens — but the
correction fires four times and settles at 983 where the named tape gives 956, so **the two-ceiling
budget is still unproven** and the session said so rather than claiming it. The search was specified
and not run.

**The flaw I found in my own instruction:** a search that filters for "solvable on the plain face"
can only return the empty set, because the plain face is capped at 23,318 — an instance solved there
is one that never needed 90k. The target set has to be defined by *how a run dies*: **an instance
that fails on the plain face by running out of the 23k context mid-work, and succeeds when masked at
>= 90k.** That is the only set where masking converts failure into success, and 13091 already showed
it does not (128,599 masked, same failure as 23k unmasked).

Prodded: batch the plain-face filter across the 75 sympy instances in one turn, classify each run as
solved / stalled early / hit the 23k ceiling mid-work, publish the counts, and only the third class
gets a masked long run. The 27-token residual stays unproven and untouched until a candidate makes it
matter.

**R14 — the filter landed, and a 329 GiB incident.** 73 of 75 classified in one turn on the plain face
(240 s each, one server):

| class | count |
|---|---|
| ceiling — hit the 23k wall mid-work | **25** |
| stalled early | 47 |
| no-session | 1 |
| **solved** | **0** |
| **produced any edit at all** | **0** |

Best candidate `sympy-24213` (48 calls, 23 106 tape); its masked run **stalled at 41 s**, guard CLEAN,
0 bytes of patch — a stall, not a measurement.

**Incident:** the peer filled to 100% (0 bytes free, could not start a channel). Cause: one channel
`out` file of **353 482 702 040 bytes (329 GiB)** in 13 minutes, from the model's own
`grep -R "Morse" /home` — a recursive grep that read its own growing output. Removed; 330 G free.
Harness gap on the record: **nothing caps a channel's spooled output**, so a self-referential command
can fill the machine.

Prodded: (1) **explain the zero edits before interpreting anything** — the same model produced a
judged 1/1 patch on 12096 on the container bench, so either the plain face lacks something that bench
had (making the 25 candidates void, the leaky-container mistake again) or the 2B really never edits;
settle it by comparing the two heads and tool lists, not by rerunning the batch; (2) retry planned
for stalls — 3-4 attempts per candidate, report attempts-to-first-non-stall; (3) verify the rig
survived the full disk, and put the spool gap to the **user** as a proposal — setting a limit is not
the session's call. `47 stalled / 25 ceiling / 0 edits` is a model profile worth more than 128k.

**R15 — the zero is settled; the tool surface becomes the suspect.** The plain face is **not** broken:
tool list identical (nine), instructions / agents_md / index byte-identical, reasoning emitted normally.
A real prompt difference was found (the green named read/write/edit and gave a runnable pytest
command; the filter had dropped both and added "say so and stop"), corrected and re-run on six
instances including 12096 — **still 0 edits**, so it was not the cause. The actual difference is
**attempts**: the 12096 green took three (stall, stall, solve) while the filter gave one each against
a ~65% stall rate. The table survives, correctly qualified.

`sympy-24213`, attempts-to-first-non-stall = **4**; attempt 4 ran 1125 s, tape **50 352**, visible
**19 107**, 64 calls, guard CLEAN, **0-byte patch**. The tool mix is the finding:
**exec 46, gongga_cli 10, wait 2, ls_channel 1, read 5, edit 0, write 0** — 59 of 64 calls were
operating the harness and the shell, not reading code. Nine tools, two of which poke the server.

Rig healthy (27 ms, real completion), disk 330 G free. Spool gap written as a proposal with four
options and **no number chosen** — setting a limit is not the session's call.

Prodded: (1) **do not sweep the 25 candidates** — a systemic thrash would replicate 25 times over
thirty hours; (2) test a **narrow tool surface** (bash/read/edit/write) on one candidate, prediction
first — if it writes a line, the harness was part of the problem; if it still writes nothing, the 2B
is the ceiling, stated with authority; (3) measure the **stall rate** against the prompt fix, since
65% dying in ten seconds is the largest tax on every experiment.

**R16 — the stall signature is named, and nobody has looked at the bytes.** Narrow surface test: 4 tools
(`bash`, `edit`, `read`, `write`) verified from the tools row, **8 attempts, 0 non-stalls** (walls
10.5–20.7 s) versus wide surface 4 attempts / 1 non-stall. The prediction is **UNANSWERED** and the
session said so. 8 stalls in a row is ~3% likely at the 65% rate, but eight samples cannot separate
chance from cause, and that was stated instead of claimed.

Prompt fix against stall rate on the same six instances: 5/6 → 4/6 stalled, two flips. **Not
established** as the lever.

The sentence that matters: **"it names the four tools, says let us run commands, and then emits no
call; three resume rounds end the turn. Not a refusal, not a missing tool."** Intent present, call
absent. Either the model emits nothing (a model property) or it emits a call in a shape the parser
drops (a harness bug of the same class as `tape_input` and the thrash notice). No one has read the
raw body.

Prodded: (1) **dump the raw response body of a stalled attempt and read the bytes** — one body
settles whether the 65% stall is the largest defect in the harness or a model property; (2) **do not
write "the model is the ceiling" until the stall has a cause** — an unexplained majority of attempts
is not a model property; (3) do not read 8/8 as "narrowing raises stalls" while it is confounded by
(1); fix the stall, then re-run the narrow surface. Everything else stands: rig healthy, spool
proposal open with no number chosen.

**R17 — the raw body clears the harness; the stall is the model.** `GONGGA_RAW_DUMP` (`7c0da525`) writes the
wire bytes before any parsing; 5.4 MB / 77 responses captured. Two responses had reasoning and no
`function_call`, and their every item is:

```
{"type":"reasoning", "text_ends_with":"We'll run commands.\n", "status":"completed"}
{"type":"message", "role":"assistant", "phase":"final_answer", "text":"\n\n", "status":"completed"}
```

128 output tokens of a 4,096 budget, `status: completed`. **The model emits nothing — there is no
call in any dialect for a parser to lose.** So the 65% stall is a model property, and the harness is
cleared of the thing that would have made the night its bug.

The actionable detail is in the model's own words: **"Need not provide final answer?"** — it is unsure
whether it may keep working, resolves the doubt by answering, and the answer is blank. Prodded, with
a stop condition: (1) **power the measurement** first — 30 attempts per arm is minutes at 10–20 s a
stall, and 5/6 vs 4/6 established nothing; (2) one head change only — a final answer before the tests
pass is an incomplete attempt, and ending without a tool call is not an answer; (3) a **resume that
names what was missing** (you said you would run commands and ran none) measured separately; then, if
the empty-answer rate does not fall materially, **write it up as the model's property and stop**.

**R18 — the headline is withdrawn; the bench was the variable.** A powered measurement (30–42 attempts per
arm, 60 s poll) came back the other way:

| arm | attempts | stalled | edit | write | calls |
|---|---|---|---|---|---|
| base (current wording) | 42 | **0** | 2 | 2 | 197 |
| notice-v2 applied | 30 | **0** | 2 | 1 | 216 |

**72 of 72 engaged and the model edited — 4 edits, 3 writes, 0 refused calls**, on the same instance
that "never wrote a line". So the **65% stall rate and the 0-edits-in-73 are properties of a bench
configuration, not of the model**, and the "model is the ceiling" line is withdrawn. The parser
ruling stands (the wire really carried two newlines), and the session's own notice was cleared —
0/30 stalls *with* it applied. The head-change and resume arms were correctly **not run**: their
baseline is 0%, so there is nothing to reduce.

**The real finding is that three scripts behave like three models:**

| script | configuration | result |
|---|---|---|
| `stall_rate.sh` | shipped tool rows, global wrapper, mask face | 72/72 engaged, edits |
| `bench_container.sh` | `tool.bash` override to absolute `preset.bin` + `machine=remote`, notice-v2 | 3/4 stalls, then 64 calls / no line |
| `plain_filter.sh` | plain face | 0 edits in 73 runs |

Prodded: (1) isolate the single remaining variable — the `tool.bash` override — with a prediction
first, and **count refused/failed calls per arm**, since an absolute bin claiming `machine=remote` is
exactly the shape that silently breaks calls and makes a capable model answer with two newlines;
(2) **unify to one documented reference bench** and re-measure the profile once — no fourth script,
no more cross-config comparisons; (3) mark the old numbers config-bound (65%, 0 edits in 73, the
25-candidate classification, the 24213 run) and quote none as a property of the 2B. A solved run at
scale is back on the table.

**R19 — the retraction was itself wrong; 60% reproduces.** The 0-of-72 came from a measurement broken three
ways, all the session's own:
1. **the criterion could never fire** — a stall required `calls <= 1 AND secs < 60`, but the poll always
   consumed its 60 s, so `secs` was ~80 and **every attempt was recorded no-stall**;
2. **the interrupt guard errored on a CR**, so sessions kept working after the poll — the 197
   `tool_call` rows were post-poll, the TSV had 41 (mean 1.0, 29 of 42 with zero calls);
3. **253 of 468 model requests were `idle_timeout`** with no items — rig overload from the session's
   own concurrent runs.

Re-measured with a criterion that can fire (a stall is a turn that *ended* with <= 1 call; still
working at 60 s is its own class), 20 attempts: **6 stalled, 4 ended engaged, 10 still working →
6/10 = 60% of ended turns**, 144 requests all completed, **0 idle timeouts**. So the ~65% figure is
reproduced and **the retraction was wrong**; the original profile stands on a valid measurement.

**My catch, and a new standing rule:** the session reported "114 calls, 0 edit, 0 write" as a
capability finding, but the arm interrupts at 60 s and edits happen at minutes 5-19 (its own engaged
run took 1125 s). A 60 s window cannot observe an edit. So **every rate must now carry a positive
control** — a case the criterion classifies as the opposite — and the two questions are permanently
separated: **stall rate** (a 60 s window answers it) versus **does it edit** (needs a full-length run).

Prodded: (1) still-undone item 1 — isolate the `tool.bash` override with the corrected criterion and
**count refused/failed calls per arm**; (2) re-derive or withdraw the three-scripts-three-models claim,
which was drawn from the broken measurements and is therefore neither established nor refuted;
(3) keep labels straight — 60% stands, 0/72 void, 0-edits-in-114 scope-invalid, the rest config-bound.

**R20 — the null action is named, not fixed; my refusal lead is dead.** The harness **already** refuses
whitespace-only text (`!text.trim().is_empty()`), so a two-newline response is `Resumed`, not
`Finished`. The defect was the **expiry**: when the 3-resume bound ran out the turn was filed as
`outcome=done, origin=None`. Now it is `failed, origin=null-action` (`30e5e5f6`, `4d31d42c`), with a
positive control in both directions (12 attempts: 1 stall → failed/null-action, 2 engaged → done).

It does **not** convert stalls into calls, and both conversion levers are out of reach:
- **`tool_choice: "required"` → HTTP 500 on this rig**; `auto` works. Measured, not assumed — that
door is closed permanently.
- `RESUME_ROUNDS = 3` is a limit the session will not change unilaterally.

**My refusal hypothesis is refuted:** 38 counted = 18 program `exit 1` + 20 correctly-refused
malformed calls (`exec` without bin, session name passed as a channel id, args as a string).
Correlation: **stalled turns had 0 refusals and 0 program failures — they made no calls at all.**
Every refusal belongs to a turn that was working.

**My catch on the parked decision:** a stalled turn produces **four null actions in a row** in one
context; at 60% independent that would be ~1 in 8, but it is observed far more often — so the null
action is probably **sticky**, and raising the bound would buy more of the same. Ordered the cheap
decider instead: **compare the consecutive null responses byte for byte.** Identical → deterministic,
no retry policy can help, the request must change (and the one untested wording is a head stating
that a final answer before completion is a protocol violation and every step carries a call).
Varying → retrying is a real lever and the bound goes to the **user** with numbers.

**R21 — VARYING, and the units error that turns the bound into a lever.** Consecutive null responses inside a turn
**differ** (reasoning lengths 303/216, 0/1424, 0/2390/570; md5s all distinct). The two-newline message text is
identical only because that *is* the null output — not evidence of determinism. So the null action is **not
sticky** and retrying is a real lever.

**My catch:** the session reported the 60% as if it were per-draw and called the arithmetic a puzzle. It is a
**per-turn** rate: a turn ends stalled only after four nulls, so `p^4 = 0.60` gives **p ≈ 0.88 per draw**. Four in
a row is then the *expected* outcome, not a coincidence. With p = 0.88 the bound is a quantified lever:

| draws | bound | chance of getting going |
|---|---|---|
| 4 | 3 (today) | ~40% |
| 7 | 6 | ~59% |
| 11 | 10 | ~75% |
| 21 | 20 | ~93% |

Ordered, before taking it to the user: (1) **measure p directly** from every capture (nulls per draw), since the
whole table is wrong if p is; (2) **price the cost per draw** — tokens per extra draw, tape cost of a 20-draw turn,
and whether that collides with the 20k visible or 131k tape ceiling, because a 93% yield that overflows the tape
is not a fix. The head wording becomes the second lever only if the bound proves too expensive. Stated plainly to
the session: this is a **retry policy, not a cure**.

**R22 — p = 0.088; my table was wrong; the nulls cluster at turn start.** Measured over 272 draws: **24 nulls
= p ≈ 0.088**, a factor of ten below my inference. Two reasons, neither of which I had:
- **a stalled turn is three null draws, not four** — the all-null sessions carry 2 resume marks and the third
  null trips the bound without appending one;
- **nulls are position-dependent** — of 20 sessions, **18 opened with a null draw and 13 of those 18 recovered**
  and called tools. Nulls cluster at the **start** of a turn and stop once the model acts. No single p can
  generate a yield table, so every number in mine was unsupported.

So the retry bound is **not** the lever: 72% of null-opening turns already get going within today's 3 draws, and
the yield of extra draws is unmeasured. Cost per extra draw ≈ 265 tokens (20 draws = 5 315 tape, 4.1% of the
tape ceiling but 26.6% of the visible one).

**The finding that reorders the work:** the stall is a **bad starting distribution**, not a retry-count problem.
The model's first move in a fresh context is to answer, and re-sampling usually breaks out. What sets that
distribution is the head that leaves answering allowed — so the **head change is primary and the bound
secondary**, the opposite of what I ordered. Prodded: (1) settle the rate on one definition with >= 60 turns
(the two estimates disagree, 6/10 vs 5/18, and neither is powered); (2) **measure the marginal yield directly**
— take turns with three nulls, draw to ten, count recoveries at each draw — rather than modelling it;
(3) then the head, aimed at the **opening-null rate**. No limit change goes to the user without the marginal yield.

**R23 — the rate settled; the bound is closed.** 60 turns, one definition: **11 stalled, 8 ended engaged, 41 still
working** → **11/60 = 18% of all turns**, 11/19 = 58% of turns that *ended*. The wobble was a **biased
denominator** — turns that end fast are the null ones — not a wobbling rate. **Opening-null rate: 32/61 = 52%.**

Marginal yield measured with the bound at 10 (env-gated `a9f65b67`, shipped default unchanged), 57 turns:
recovered at draw 1 → 22, 2 → 6, 3 → 4, **4 → 3, 5–10 → 0**, never → 22. **Tripling the bound bought 3
recoveries in 57 turns (5%), all at draw 4, nothing beyond.** So the bound is **not a lever**, no limit decision
goes to the user, and that thread is **closed** — my p^4 table and the session's model were both wrong.

**One lever left, baseline already measured:** the 52% opening-null rate. Prodded: run the **head change** and
nothing else, aimed at the model's own sentence "Need not provide final answer?" — every response carries
exactly one tool call, an answer before the work is done is a protocol violation. Queued the fallback: **dictate
the first action** in the turn's first message (run the reproduction, read the file the issue names), attacking
the same 52% from the harness side instead of the prompt side.

**Correction I owe the user:** 18% of turns dying is a manageable defect, not "three of every four attempts",
which is what I told them earlier. That was wrong and must be said.

**R24 — the filter is VOID; the first convergence data point.** Building the 12419 reproduction exposed the
worst bench defect of the night: **72 of 73 container trees were empty**, and only 24213 had content
because it was re-transferred by hand. The peer-side `tar`/`scp`/`ssh` chain failed with `2>/dev/null`
at every step, so the failures were silent. Proof: 12419 with an empty tree imported **sympy 1.9 from
site-packages** and printed `n` (no bug); after a real transfer it imported **sympy 1.0.1.dev from the
checkout** and printed `0` (the bug).

That voids **the 25 candidates, the 0-edits-in-73 and the 47-stalled profile** — all of which I had
quoted to the user. It also explains the 329 GiB incident: a model with no repository greps the
filesystem.

**The first full-length convergence measurement** (24213, narrow surface, 1 full run in 6 attempts):
tape **116 285** / visible **19 424**, 131 calls (bash 116, read 10, **edit 5**), **calls-to-first-edit
91**, patch 313 bytes, **not solved**, guard VOID (absolute `/usr/bin/python`). What it edited was
`sympy/__init__.py` `sys.version_info < (3,8)` → `< (3,6)` — **environment chasing, not the bug**. So
the model *can* write code; it explores for ninety calls and then edits the wrong thing.

**My narrow-surface order is refuted and reverted:** 20 of 21 narrow attempts stalled against 11 of 60
wide. The target run got **7 stalls and 0 full-length attempts** — the experiment never actually ran.

Prodded: install an **import-path assertion** (every run records the file the package was imported
from and refuses to report unless it is under the checkout) and ban bare `2>/dev/null`; revert to the
wide surface and run the target there; make **calls-to-first-edit** the metric instead of stall rate;
and use the shared `failure_block()` rather than a copy of the wording (my `task_text` asserts
Windows, which is why the container path could not use it).

## How the loop runs

`subscription supervise/benchmark-turn-end` (`^turn_end:benchmark$`, persistent) sends a
message into this session on every turn end. Each wake: read the tail, classify the turn
against the table above, send one precise prod — one ask, not a lecture. Drop the
subscription (`del_subscription`) if the session ends up blocked on a decision that is the
user's, rather than spinning on it.
