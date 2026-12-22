# Session chat mode

## User verdict

`chat` is a session mode that refuses every tool call and states the refusal reason.
It must not change the model request head: the stored tool head, shared parameter
text, and provider-builtin projection stay byte-for-byte unchanged so prefix caches
keep working. Every mode change, including a transition into or out of `chat`,
injects one explanatory message through the same pending-task path. That message is
appended after the head; it does not re-render the head.

## Design

- Mode ladder: `all < read < chat`; a session may only tighten its own mode.
- `ToolRegistry::run` refuses before tool lookup, argument binding, command routing,
  or process startup.
- Native server commands are not tools and remain available.
- `chat` has no workspace watch and opens no live-compact starting checkpoint.
  Only `all` opens that checkpoint; `read -> all` still does.
- The refusal prose and the chat mode-change explanation are required shipped
  prompts, so content protocol moves from 34 to 35 and then to 36 for `chat_notice`.

## Verification constraint

No Rust tests may be added. Use existing affected tests plus a real temporary-home
server check, record the result under `.dev/verify/<sha>-session-chat-mode.json`, and
remove every process and temporary home before the turn ends.
