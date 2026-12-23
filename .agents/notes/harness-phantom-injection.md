# Harness bug: user text reaching the model without a transcript row ("停" that was never typed)

Session `ptc`, 2026-12-23. Status: open; observed from gongga.db with `get_trajectory`.

## What the user reported

Twice in this session the model acted on 「停 …」 that the user never wrote:
「停，目前用 main」 and 「停，现在用main就行了」. The user said 「我没有说停」 both times.

## Evidence (session `ptc`, transcript ended at index 1000)

Stored `part: "input"` rows (17 total). Around the events:

    863 还有哪里在说local？
    882 我没有说停
    887 全改
    965 我没有说过“停”。你在哪里看到的“停”？harness出bug了？

No input row, no `send_message` tool_call, and no `part: "inject"` row carries the two
「停 …」 texts, nor several other messages the model saw in its context:

- 停，目前用 main
- 停，现在用main就行了
- 直接改 ~/.agents/gongga-agents 就行
- 用 cmd call 的时候如果返回非序列化对象，cmd 要报错
- home的下面的local都是继承来的不归我管，仓库里才归我管
- 仓库里改

Every user message that IS stored comes with a `send_message` tool_call (commands door).
All `part: "inject"` rows in the session (8): the five startup injections
(instructions/tools/agents.md/plan/info), `103 ptc咋没设置unescape?`,
`686 <harness>resume</harness>`, `790 AGENTS.md里不是写了吗？`.

Additional symptom: the inject row `103 ptc咋没设置unescape?` was delivered to the
model repeatedly (4 times in one context) — inject redelivery also looks wrong.

## Effect in the session

- First phantom 停: the model apologized but kept working.
- Second phantom 停: the model reverted 7 edited files (`git checkout -- ...`) and
  reported a stop. Everything was redone after the user asked for it.
- Lesson: a delivered 「停」 was trusted twice; the transcript should have been
  checked on the first contradiction (user already said 我没有说停 once).

## Where to look next (not investigated)

There is a path that puts user text into the provider context without writing a
transcript row (input/inject/cmd). Candidates: the mid-turn steering/pending-message
delivery (`agent.rs` around `deliver_pending` / `announce_injected`,
`ResponsePart::Inject`), or the TUI/client sending text on a door that bypasses
`send_message`. Check `agent.rs:294` ("Step boundary: a user line between a call and
its result is rejected, so inject here") and the pending-inbox wake (`nudge_inboxes`).
