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

## Next actions

1. Compare 751 (qwen) with ptc: both show the model believing a user message repeated. Watch the
   `<harness>resume</harness>` ThinkingMark (a user-role wire item) — 751 had 2 (after two
   interrupts), 728 had 7. Does a resumed turn make the model treat the resume as a user nudge
   (or duplicate 用户 message)?
2. Check whether `Schedules::arm_all`/`set` can leave several tasks armed for one generation
   (528: 6 fires in 50 ms), and whether `nudge_inboxes`/`deliver_pending` can duplicate injects
   (438: 3 identical injects in one millisecond).
3. If the hypothesis is provider KV cache, verify whether the cross-provider reasoning items
   (`encrypted_content: null`, `rs_` ids) or the assistant `input_text` parts are the trigger;
   design a provider-side test to confirm.
