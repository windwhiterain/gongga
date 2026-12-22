# The tool set is a stored row

A request is `stored prompt + stored tool set + stored messages`. The tool list is
part of the context, and the context is append-only -- SPEC's `context is append
only, context that has been sent must not be change` -- so a request does not
assemble one.

## The row

`messages.kind = 'tools'`, `content` NULL like the prompt row's, `display` holding
a `store::ToolSet`: the block exactly as it goes on the wire, plus the facts it was
stamped from. `store::tool_set` reads the newest row of that kind, the way
`store::prompt` reads `kind = 'system'`.

What is stored is the rendered block, not the names of the tools: the schema text,
the parameter shapes and the presence of the `remote` argument are all part of the
request, so a request that stored only names would invent them again. `LlmClient::
wire_tools` renders it for the client's face and `Tools::stamp` renders the
definitions -- these two functions are the only renderers, and both are called only
from a stored change.

The block holds the harness's own tools, which every provider takes. A provider's
own tool types (`builtin_tools`, e.g. `deepseek_web_search`) are not stored in it.
Stored entries keep the face that first wrote them, so `LlmClient::offered_tool`
normalizes both Chat Completions' `function` wrapper and Anthropic's `input_schema`
before projecting the serving face; a model switch never sends another face's schema
unchanged.
On the Responses, Anthropic, and Chat Completions faces, each request projects the
serving model's builtin types into function schemas in `LlmClient::offered`, so
the model has a callable `name` and `parameters`/`input_schema` instead of an
opaque provider type. The provider-native type is kept for the isolated
builtin-only request that executes a projected call. A stored entry with no `name`
-- a type an older build stamped -- is dropped there. Without that, a session whose
head was stamped under a model with `builtin_tools` carried them to whatever model
it moved to: `2026-11-23` session `35ba3b`, moved from `deepseek-flash` to
`kimi-coding/k3.1-pro-highspeed`, was refused with `400 Invalid request Error` for
declaring `deepseek_web_search`. Measurements:
`.dev/verify/3a63d5101e94-kimi-builtin-tools.json`.

## Written once

The head is written once, when the session first asks for it, and only read
afterwards. `Store::write_head_once` refuses a second write, so no code path -- a
setting, a skill, a tool, a command -- can append another schema. The row is the
record; `store::tool_set` reads it back and a request sends those bytes.

The schema is the full set for the life of the session. A remote tool and the
`remote` argument are always declared, and `live_compact`, `memorize` and `recall`
are declared too -- always, whatever a session's own switch says, because the switch is a setting and this head
is context: a schema that followed it would have to be re-stamped at every toggle,
and a toggle after the head was written would reach nobody. Whether a call is
honoured is decided when it runs: it commits whatever the transcript holds at the
call, and one with nothing to fold answers so rather than as an error. See
`docs/notes/server-live-compact.md`.

This is the append-only rule made structural. The schema used to be re-stamped when
an origin opened or a session moved, and each re-stamp was a second set of bytes for
a prefix the provider had already cached -- measured at 85k-98k tokens cold-started
at one explore -> work boundary, more than every summary of a run put together.
Settings are not context: `set_session` may change the model, the peer or the mode
freely, and none of them re-renders these bytes.

## Chat refuses without changing the row

`chat` is deliberately not a smaller stored tool set. The request sends the same tool head,
shared parameter text and provider-builtin projection in every mode, because changing them
would invalidate the prefix cache. `ToolRegistry::run` reads the session's mode before tool
lookup and refuses every call in `chat`, including an unregistered name that would otherwise
reach the command layer. The refusal names the tool and comes from `chat_refusal`. Every
mode transition, including one into or out of `chat`, queues one explanatory notice through
the same path. The notice is appended after the head; the head itself stays byte-for-byte
unchanged.

## Cost

The schema sits in every request (a few hundred cached tokens) and the head never moves. The measured effect is in
`.dev/verify/<sha>-live-compact-head.json` and `.dev/verify/<sha>-live-compact-ratio.json`.
