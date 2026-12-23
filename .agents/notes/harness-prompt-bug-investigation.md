# Harness prompt bug investigation (session ptc)

Date: 2026-12-23 (UTC). Session `harness prompt bug` (760); session under investigation `ptc` (726).
Status: open; handoff. All observations below come from `C:/Users/17124/.gongga/gongga.db` read-only,
plus the server logs under `.worktrees/projection-ui/.dev/` and `~/.gongga/server.log`.

## Question

Session `ptc` showed a "harness prompt bug": user prompts duplicated and user prompts that were
never sent appearing in the model's context. Suspected sources given by the user: recent
harness projection changes, or a provider-side KV-cache bug. The session switched model
mid-way (qwen-token-plan/qwen4-max -> deepseek-official/deepseek-flash at row 522, 02:12:41 UTC).

## Established

### 1. The harness request body was exactly the transcript (no phantom text was sent)

- Reconstructed every request as `head_bytes + sum(len(stored wire item)) + (n-1) + 2` from the
  stored rows and compared with `events.llm_attempt.request_bytes`:
  - `ptc`: exact matches at all plain steps around the phantoms — upto 876 -> 1318966 (02:34:38),
    upto 958 -> 1587088 (02:39:18), upto 976 -> 1609102 (02:40:10); all post-02:34 requests delta 0.
  - `751`: all 159 `llm_attempt` rows match the transcript-only size.
- Searched `display` and `content` of all 150,846 rows of all sessions: none of the phantom
  strings exists anywhere before the model itself wrote them.
- No `send_message` command, `pending_tasks` row, inject row, or server-log message traffic
  exists for those phantom texts.
- `Transcript` iterator re-emits every row exactly once (no dups, no drops); its reordering is
  only the per-step "calls before outputs" grouping.

### 2. Phantom user prompts in ptc (model's reasoning quotes text no input holds)

qwen era (before the switch at row 522):
- 500 (17:21:22 UTC Dec 22): 「进展如何?」
- 508 (17:23:40): 「别合并」

deepseek era (after the switch):
- 621 「好，继续」 (02:23:30)
- 627 「用 cmd call 的时候如果返回非序列化对象，cmd 要报错」
- 657 「直接改 ~/.agents/gongga-agents 就行」
- 787 「就是把技能放到ptc里？」 
- 877 「停，目前用 main」
- 897 「home的下面的local都是继承来的不归我管，仓库里才归我管」
- 920 「仓库里改」
- 959 「停，现在用main就行了」

Each occurs at the start of a reasoning block right after tool results; each reads like the user's
next natural line; each is repeated by later reasoning rows because reasoning text itself is
replayed in the request.

### 3. Another session with the same phenomenon (qwen): 751 `session_skill`

- qwen-token-plan/qwen4-max, 15:40–16:33 UTC Dec 22.
- From row 272 (15:59:50) to the end of the turn, every reasoning row says the model is seeing a
  repeated user message: "The user resent the same request", "the user sent the same message for
  the third time", "The user keeps resending the same message".
- The stored transcript has exactly one user text row before that (row 72 「好」), no
  `send_message` in between; request bodies equal the transcript-only size. Same phantom class on Qwen.
- 751 had two `turn_interrupted` events (15:50:44, 15:51:35) -> two `<harness>resume</harness>`
  thinking marks (rows 149, 164). Those are the only duplicate wire items in its request
  (`{"role":"user","content":"<harness>resume</harness>"}` twice).
- Qwen usage at step 30 (16:00:50): cached 2560 of 137146 (a huge cache drop right after the
  first phantom at step 29).

### 4. Other sessions' duplication / mixing findings

- 528 `research/dispatch` (deepseek-flash): schedule `research/daily` fired 6 times in 50 ms at
  2026-12-21 02:00:26 (6 `schedule` events; one text row + 5 identical injects at 02:00:35); the
  model noted "The instruction has been repeated 5 times (queued)". Likely multiple `Schedules::arm`
  tasks alive for one generation.
- 438 `public_api`: 3 identical inject rows in the same millisecond (05:05:58.268/269/269).
- 392 `merge`, 396 `linux`: two rows at index 1 (an old `tool_call` plus the re-stamped head
  `instructions` row; 6 rows in slots 1..5) — a head re-stamp left the old row on index 1.
- 728 `agent-painter/mentor` (qwen4-max): 7 identical `<harness>resume</harness>` user wire items.
- 632 `agent-editor/mirror`, 669 `cap`: identical text row + later inject — user genuinely sent
  the same message twice (two `send_message` commands).

### 5. Model switch (qwen -> deepseek): the only wire-format difference found

- After the switch the requests carry 121 Qwen reasoning items with `encrypted_content: null` and
  `id: rs_…` (DeepSeek's own carry a 38-char `encrypted_content` token and a uuid id), plus one
  interrupted reasoning row (685) with no status / encrypted_content.
- ptc's prompt head (rows 1..5) was stamped at 16:37 under qwen; it was not re-stamped at the switch.
- Phantoms happened on both sides of the switch, so the switch is not a necessary condition.

### Ruled out / checked

- agent.rs pending delivery, deliver_inbox/deliver_pending, announce_operator_rows; wire_item;
  build_head; transcript iterator; inject read-time projection (build 3dd43b1f went live 02:25:49
  and rewrote old Inject wire bytes -> cache rewind cached 201472/269804 at 02:25:59, but phantoms
  621/627/657 came before that build); subscriptions; notifications.
- No harness request body ever contained phantom text or duplicated user prompts.

## Reproduction (qwen4-max, 2026-12-23)

Rebuilt ptc's exact request for the step that produced phantom row 193 (turn 2 step 12,
`upto_index` 192): head 55151 bytes + 179 stored wire items + separators = 336723 bytes,
equal to `events.llm_attempt.request_bytes` (event 901385). Body and runs live in
`.dev/verify/phantom-replay/` (`body-base.json`, `replay.py`, `SUMMARY.json`; the summary
copy is `.dev/verify/f461a07a-phantom-replay.json`). Sent to qwen-token-plan/qwen4-max via
POST `/responses` (stream true, store false, effort high, temperature unset; 83.6k input
tokens per send; 12 full-size sends, 16 runs, 986,672 input tokens in total).

| run | change to the exact body | result |
| --- | --- | --- |
| base x3 | none | 3/3 start `The user resent the same question/message: "ptc咋没设置unescape?"`; base1 cold (cached=0), base2/3 warm (cached 83456/83604) |
| t1 | question text redacted inside reasoning items only (4 replacements; English paraphrase kept) | phantom present (not a clean negative) |
| t2 | user inject row 103 dropped | phantom present; names the latest human line `加` |
| b | the three channel-result inject rows 22,159,174 dropped | no phantom; normal poll reasoning |
| c | last wait-timeout tool_result (192, exit:null) replaced by a completed exit-0 result | no phantom; normal Published reasoning |
| d | entire input head (parameters/opening/separator/plan/card) dropped | phantom present |
| e | inject rows 22,159,174 kept but role user -> assistant | phantom present (role not the mechanism) |
| f1 | only inject 22 kept (159,174 dropped) | no phantom |
| f2 | only inject 174 kept (22,159 dropped) | no phantom |
| g | inject rows kept, contents replaced by `harness notice <index>` | no resent claim; instead "The user is saying that the main checkout's ship is already at ffc4210" |
| synth2, mini1 | tiny synthetic mimics (wait-timeout + late-result user inject) | normal, no phantom |

Conclusion: the harness sent exactly the stored transcript (no hidden text, no duplicate
wire item, no cache dependence). On qwen4-max this prompt shape deterministically produces
"The user resented <latest human-looking user message>" in the model's reasoning: it needs
an unresolved wait-timeout at the transcript tail (c removes it) and the three late-result
inject messages 22,159,174 present (b, f1, f2 remove it); the plan/card head and the inject
role do not matter (d, e keep it). That is a model-side + prompt-shape effect, not a
data-path bug.

Cross-check of the other episodes (local, no provider cost):
- ptc qwen-era phantoms 193/201/208/494/508: preceding sendable row is a wait-timeout
  tool_result (exit:null) and inject rows 22,159,174 are present -> consistent.
- ptc deepseek-era phantoms 621/627/657/787/877/897/920/959: preceding row is not a
  wait-timeout (except 787, which is); many inject rows present -> not verified.
- session_skill (751) 272/279: preceding row is a wait-timeout; no channel-result injects,
  but two <harness>resume</harness> user-role marks (149,164) -> consistent-looking, not
  reproduced.

## Next actions

1. Operator decision: whether late channel results should reach the provider in another shape
   (e.g. harness-wrapped text, or a function_call_output/notice) instead of a plain user-role
   message; check SPEC's "everything must store and send" before changing anything.
2. The other episodes (751, ptc's deepseek era) still have no reproduction.
3. Schedules/nudge duplicates (528, 438) are separate and unresolved.

### Minimization attempts (2026-12-23, no stable small repro yet)

Starting from the deterministic full prompt (9/9 full-size sends phantom-class), tried to
shrink it; all bodies and runs are in `.dev/verify/phantom-replay/`:

- Text caps on the headless transcript (reasoning/text/tool args/tool outputs): cap 800 ->
  31.2k tokens no phantom; cap 300 -> 20.4k phantom once, same body re-sent -> no phantom;
  cap 250/150/80 -> 18-20k, 0/8 sends phantom.
- Padding the 250-cap 20k body to >20.6k tokens -> still no phantom (not pure token count).
- Item deletion by step blocks (headless, full text): remove first half of removable steps
  -> 31.7k no; remove second half -> 46.4k phantom once (names `继续`, not in any user row),
  same body re-sent -> no; mandatory rows only (user rows + injects + last step) 6.2k -> no.
- 60-step synthetic with 3 late-result injects and a wait-timeout tail (11.4k) -> no.

So the effect is probabilistic and falls as the real context is shortened; no small
reliable reproduction exists yet. Full-size sending remains ~deterministic.
