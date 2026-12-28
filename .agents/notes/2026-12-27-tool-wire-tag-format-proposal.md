# Tool wire format: tag structure instead of JSON projection (discussion, open)

User proposal (2026-12-27, session `unescape`): drop the JSON envelope + `<unescape>`
projection and structure tool answers with `<...> </...>` tags, on the observation that
many models are trained on tag-shaped tool calls.

## Findings from the current code

- Result direction is ours to shape: OpenAI `function_call_output.output` and Anthropic
  `tool_result.content` are plain strings; the JSON envelope is the harness's own choice,
  not a provider requirement. Tags are legal on the wire today.
- Argument direction is not ours: native tool calling on both faces carries arguments as
  a JSON string. Tag-shaped arguments mean leaving native function calling (text-based
  tool calls), which conflicts with SPEC's "standard OpenAI Response API/Anthropic API"
  stance and loses provider streaming deltas, schema enforcement and parallel-call shape.
- The concrete pain today is one: the ptc cell frame. `run_code` returns exec's Result
  whose `output` is the kernel's `json.dumps` frame (`ship/skills/ptc/gongga_repl.py`),
  so `<unescape /message/output>` appends a string that is itself JSON with escaped
  stdout/stderr/traceback. Observed live: `\n`, `\"`, `\\` inside the projected text;
  `PTC_READY` also leaks into the first cell's output.
- `repair_arguments` (`crates/server/src/llm.rs`) fixes trailing commas, bare values and
  cut tails, not invalid escapes; a valid-but-unintended escape (`C:\resource` -> CR)
  corrupts silently. Orthogonal to the envelope choice.

## The essential point

Escaping exists because a container delimiter can appear in its payload. Three fixes:
escape the payload (JSON `\"`, XML `&lt;` -- tags move the noise, they do not remove it;
HTML/XML output collides with fixed closing tags constantly), length framing (models
cannot count bytes), or a collision-free delimiter. The current `<unescape>` is the
third: verbatim text runs to the end of the answer, no terminator, zero collision
(`docs/notes/server-tools-mod.md`, "Command result unescape"). Fixed `</output>`
terminators would reintroduce exactly the collision the design avoids.

Existing wheels: MIME multipart nonce boundaries; CDATA (same `]]>` collision);
netstrings/HTTP chunked (length framing); Hermes/ChatML/Llama-3 text tool-call formats;
Anthropic's XML-tag prompting guidance; and this repo's own ptc marker protocol, which
already frames cells with base64 nonce markers (`crates/server/src/tools/channel.rs`).

## Options

A. Generalize the existing projection: ptc kernel emits its own unescape-style frame
   (content-only, no protocol bump), or the server re-projects frame fields; optionally
   extend to several pointers per answer. Keeps zero collision, client/store untouched.
B. Tag envelope for results: short fields as attributes, verbatim blocks closed by nonce
   delimiters (MIME-style) or one unclosed block to the end. Model-native, multi-field;
   costs a protocol bump and client/store/replay/cap rework, and every reader must learn
   the convention. Fixed-tag variant has real collisions.
C. Full tag tool calling including arguments: leave native function calling. Loses
   provider features, contradicts SPEC stance, makes the parser ours. Not recommended.

Agent recommendation: A now (ptc is the only concrete pain); B is the defensible form of
the proposal if a deeper change is wanted, but its gain over A is mostly model-native
feel for short fields, which are not the pain. C no.

## Clarification: who owns the parser (user question, same day)

User asked why a model can emit `<>` for the tool-call structure but not for the
argument interior. Answer: it can do both; the asymmetry is interface ownership, not
capability. On hosted native APIs the provider's tool parser sits between the model's
tokens and the harness, parses whatever the model emits and re-serializes arguments as
JSON; the escaping is added by that re-serialization, and the raw tokens are never
visible to us (`response.function_call_arguments.done`, `crates/server/src/llm.rs`).
Training formats: Hermes/ChatML wrap JSON in `<tool_call>` tags (values still escaped);
Anthropic's early XML tool use (`<parameters><input>raw</input>`) is the format with
unescaped tag-valued parameters. The result direction has no middle parser -- the API
carries our string verbatim -- so it is ours end to end. Raw tag-valued arguments
end to end require owning the parser (text completion, option C), as local stacks
(vLLM + Hermes parser) do. "Pinned" in the findings above means pinned by the native
interface choice, not by model capability.

## Who writes the escapes (user follow-up, same day)

Not universally the model; it depends on the serving template. Three cases:
(a) JSON-native templates (Qwen ChatML, Llama-3.1, Mistral): the model emits the escape
sequences as tokens itself. The published Qwen template wraps JSON in tool_call tags,
so argument values are escaped by the model, not by a parser. (b) XML-valued templates
(Anthropic early tool use): the model writes raw text and the serving parser adds the
escaping when it re-serializes to JSON. (c) Constrained decoding (strict structured
outputs): the JSON grammar forces valid escapes at decode time. Hosted APIs hide which
case applies; the harness only sees the final JSON. The earlier clarification above
described case (b) only.

Added cost for option C: a JSON-template-trained model is off-distribution for raw
tag-valued arguments; C needs a model trained or few-shot-anchored for that shape,
besides losing native features.

## Survey: Chinese open-model tool-call formats (web-search, same day)

Authoritative wheel: CanIToolCall (github.com/redd34/canitoolcall), docs/formats/ --
raw call text rendered locally from each official chat template, plus engine-parser
correctness matrix. Findings:

XML-valued, string values verbatim and unescaped (only non-strings are tojson):
- Qwen3-Coder / Qwen3.5 / 3.6 / 3.8 (slug qwen3-xml): tool_call / function=NAME /
  parameter=KEY blocks, value raw between parameter tags.
- GLM-4.5/4.6/4.7/5.x (Zhipu): tool_call NAME arg_key K /arg_key arg_value V /arg_value.
- MiniMax M2/M2.1/M2.5/M2.7: minimax:tool_call / invoke name=N / parameter name=K V.
- DeepSeek V3.2 / V4 / V4.1: DSML XML (function_calls / tool_calls).
- ByteDance Seed-OSS: seed:tool_call / function=NAME / parameter=K V.
- Hunyuan HyV3 (Tencent): tool_call name tool_sep arg_key/arg_value (GLM-like).
- Kimi K3 (Moonshot): XTML, open call tool=... markers.

JSON-valued, model writes the escapes itself:
- Qwen2.5 / Qwen3-2504/2507 dense (slug qwen3-hermes): tool_call wrapping a JSON
  {name, arguments} object (Hermes style).
- DeepSeek V3/R1/V3.1: full-width special tokens tool calls begin + a json fenced block.
- Kimi K2.x: tool_call_begin functions.NAME:IDX tool_call_argument_begin + JSON.
- Baichuan: Hermes-style tool_call {name, arguments} (official chat_template).
- InternLM: action_start / plugin special tokens + JSON.
- Yi (01.ai): ChatML, no native FC originally; Hermes/JSON via serving stack.

Correction to the earlier "Who writes the escapes" section: the claim that Qwen writes
JSON escapes itself is true only for Qwen2.5 / Qwen3-2507. CanIToolCall states that from
Qwen3.5 the general Qwen models switched from Hermes JSON to the Coder XML format, whose
string values are inserted verbatim with no escaping (quotes, <, &, newlines literal).
The current Qwen family is XML-valued, not JSON-valued.

Design consequence: for the XML-trained majority of current Chinese open models, raw
tag-valued arguments are in-distribution, so option C's off-distribution cost largely
evaporates for them; the JSON escaping is re-imposed by the OpenAI/Anthropic-compatible
normalization layer, not written by the model. Two residues remain: (a) non-string
values are still tojson and coerced back by schema, so zero-escaping holds for string
values only; (b) delimiter collision is unprotected -- a string value containing the
closing parameter tag breaks parsing, these formats rely on the model not emitting it,
no nonce. This ties back to the collision-free-framing essence above.

## The model cannot introspect its own wire format (user question, same day)

Asked whether I (qwen4-max) can introspect whether my tool calls are JSON or XML: no,
not reliably. What I "see" as my own call in the transcript is the harness's normalized
JSON reconstruction, already past the provider parser -- the same wall described above
stands between me and my own raw output tokens. Reading the transcript's JSON shape and
concluding "I emit JSON" confuses the API artifact with the model's tokens. The serving
template is deployment-specific, not fixed by the weights or the model name; asserting
either format from introspection would be confabulation. The reliable path is external
observation of the raw stream (canitoolcall probe, or serving-side capture before the
parser), not introspection.

## Self-report vs mechanism, and the stability evidence (user finding + web-search)

User tested other models: many are verifiably XML-trained for tool calls (tech reports
note XML has less escaping and more stable output), yet the models' self-cognition
insists they output JSON. Explanation: a model's "I output JSON" is a generated belief,
not a readout of mechanism. Three forces bias it to JSON: (1) the tool-calling discourse
in training is overwhelmingly JSON (OpenAI API), so the question samples that prior;
(2) the agent transcript renders the model's past calls as normalized JSON, so induction
from visible history says JSON; (3) there is no introspective channel to the serving
template, which is deployment-side. Self-report is confabulation constrained by a
JSON-biased prior and JSON-rendered context. The finding is a clean demonstration that
self-report is not mechanism.

Corroborating sources found:
- HF discussion nightmedia/Qwen3.5-35B-A3B-Holodeck-qx86-hi-mlx (2026-03-11): switching
  tool descriptions from JSON to Qwen3-Coder-Next XML "stabilized the tool handling";
  reply: Qwen3.5 Coder was natively trained on the XML schema, "making JSON a foreign
  language". Matches the user's finding.
- langroid XMLToolMessage (langroid/agent/xml_tool_message.py): verbatim=True fields are
  preserved as-is with no escaping, enclosed in CDATA; "results can be far superior
  compared to sending code in JSON-formatted tools". Documents the stability benefit AND
  uses CDATA to solve delimiter collision -- an existing wheel for option B.
- Counter-evidence: COLM 2026 "The Format Tax" -- gpt-5.4-nano degrades under
  grammar-constrained decoding on XML (-59pp). The stability benefit is model-dependent
  and interacts with constrained decoding; not universal.
- mlxcel PR #1575: XML markup carries no type info; parsers coerce values by the request
  schema (Qwen3-Coder, MiniMax M2). Confirms the non-string-value residue.

Design consequence: the thesis now rests on (1) mainstream Chinese models are XML-trained
(canitoolcall renders), (2) less escaping -> more stable is documented and user-tested,
(3) collision has an existing solution (langroid CDATA). But the benefit depends on the
model's native format -- align with training, do not force a foreign format.

Open: pin the exact official tech-report sentence (Qwen3-Coder / GLM-4.5 arxiv:2508.06471)
if a primary source is wanted; fetch langroid CDATA implementation and the HF discussion
as reference wheels for option B's collision strategy.

Verdict: pending user decision.