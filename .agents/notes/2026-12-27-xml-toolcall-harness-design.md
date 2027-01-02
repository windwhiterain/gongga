# Pure-XML tool-call harness: design proposal

Status: APPROVED to implement. Author: session unescape, 2026-12-27.
Superior verdict (2026-12-27): D1 = wire-only XML (internal stays JSON Value);
D2 = CDATA with the langroid split rule; section 9 SPEC/invariant changes permitted
(Raw mode acknowledged in SPEC LLM API, protocol bump on both ship.toml, new XXE safety
invariant, quick-xml dependency). D3 = yes (Phase 1 result-only before Phase 2 Raw).
Streaming correction accepted (section 7): batch-parse-at-close, no incremental
structured parser. Remaining open: D4 (probe qwen4-max first), D5 (dialect set), D6
(retire JsonUnescape or keep).
Supersedes nothing yet. Companion to 2026-12-27-tool-wire-tag-format-proposal.md
(the survey, the self-report-vs-mechanism finding, and the stability evidence).

Directive: "toolcall 走向 xml 是大势所趋。我们的 harness 应当面向未来。直接开始设计
纯 xml 化的 toolcall harness 框架。" This document is the design. Implementation, and
every SPEC/invariant change listed in section 9, still needs explicit approval.


## 1. Goal and stance

Make XML a first-class, native tool-call wire format in the harness, aligned with how
current open models are actually trained (Qwen3.5+/Coder, GLM, MiniMax, DeepSeek V3.2+,
Seed-OSS emit XML with raw, unescaped string values). The harness should speak the
model's native format rather than force JSON through a compatibility layer that
re-introduces the escaping instability XML training avoids.

Scope interpretation (a decision to confirm, section 10): "pure XML" applies to the
MODEL-FACING WIRE -- both tool calls (model to harness) and tool results (harness to
model). The harness's INTERNAL representation stays structured JSON Value
(Cmd.args, ToolOutcome.output, store rows). JSON Value is compute and storage: O(1)
field access, schema validation, replay. Rewriting internals to XML buys nothing and
enlarges the blast radius. This mirrors langroid: Pydantic model internal, XML on the
wire. If the superior wants XML internals too, that is a separate, larger decision.

Native JSON tool calling is NOT removed. It becomes one wire mode among several. A
model served behind an OpenAI/Anthropic compatibility parser still arrives as JSON;
the harness keeps that path. XML is added, not swapped in by force.


## 2. Evidence base (why this is future-oriented, not aesthetic)

- canitoolcall (github.com/redd34/canitoolcall), docs/formats/: raw call text rendered
  from official templates. qwen3-xml, glm, minimax, deepseek (V3.2+ DSML), seed-oss are
  XML-valued; string values verbatim, unescaped; only non-strings are tojson.
- langroid XMLToolMessage: verbatim fields preserved as-is, no escaping, in CDATA;
  "results can be far superior compared to sending code in JSON-formatted tools".
- HF discussion (Qwen3.5 Holodeck, 2026-03-11): XML tool descriptions "stabilized the
  tool handling"; Qwen3.5 Coder natively trained on XML, "making JSON a foreign language".
- User's own multi-model tests: XML-trained models still self-report JSON (confabulation
  from a JSON-biased prior and JSON-rendered transcript), confirming self-report is not
  mechanism and external evidence must lead.
- Counter-evidence kept honest: COLM 2026 "The Format Tax" -- grammar-constrained decoding
  on XML degrades some models (gpt-5.4-nano -59pp). The benefit is model-dependent; align
  with the model's native format, do not force a foreign one.


## 3. Current architecture seams (where the change lands)

Inbound call (model to harness):
- Provider faces stream arguments; llm.rs response.function_call_arguments.done ->
  repair_arguments (llm.rs:2699) -> JSON string -> Value -> tools.call(name, args).
- anthropic.rs tool_use input is JSON (anthropic.rs:218-223).
- repair_arguments fixes trailing commas / bare values / cut tails, NOT invalid escapes.

Tool declaration:
- ToolSpec (tools/spec.rs): schema() -> canonical JSON Schema; offered_schema();
  filled() coerces args by the row.
- Offered to provider as JSON Schema function tools: anthropic::tool, chat::tool,
  Responses parameters (llm.rs:885-900).

Outbound result (harness to model):
- ToolOutcome (tools/mod.rs): output Value, wire_output Option<String>, capped,
  unescape Option<pointer>, ok, end_turn, result_index, links.
- unescaped_result (tools/mod.rs:386): the JSON-plus-unescape projection.
- agent.rs: answer_text(output) -> said; wire_output projection; content row stored.
- Face rendering: chat.rs tool_content (chat.rs:155 function_call_output -> role tool);
  anthropic.rs tool_result_content (anthropic.rs:323 -> tool_result block).
- store.rs WIRE_OUTPUT persistence and re-projection (store.rs:4974).

Internal representation: protocol::Cmd {name, args: Args(BTreeMap<String,Value>), skill};
ToolOutcome.output Value; store rows JSON. These stay.

Streaming: channel.rs Tail publishes tool_answer chunks; llm.rs streams arguments deltas.

No XML crate exists in the workspace today (checked Cargo.toml / crates/*/Cargo.toml /
Cargo.lock). A new dependency is required (section 11).


## 4. Core abstraction: an explicit wire codec boundary

Today the boundary between the internal structured protocol and the model-facing wire is
implicit and JSON-only. Make it explicit and pluggable. New module family
crates/server/src/wire/ (mod.rs, call.rs, result.rs, dialect.rs, xml.rs, stream.rs).

Four seams, each a trait with a JSON implementation (current behavior) and an XML one:

- CallCodec: model output -> Cmd.
    NativeJson: provider already parsed; arguments JSON (current path, unchanged).
    XmlDialect: harness owns the parser; model emits XML in assistant text; parse per
    dialect; coerce values by ToolSpec.schema().

- ResultCodec: ToolOutcome -> wire text.
    JsonUnescape: current JSON envelope plus unescape projection.
    Xml: XML envelope plus verbatim text blocks (section 5).

- ToolDeclaration: how tools are offered.
    NativeSchema: JSON Schema function tools (current).
    XmlPrompt: tool schemas rendered into the system prompt as XML (langroid
    format_instructions style); the model emits XML calls in text.

- WireMode (per provider/model, configured in the roster):
    Native: provider parses tool calls; JSON at the boundary; native streaming deltas.
    Raw: text completion; harness sends XmlPrompt declarations and parses XML calls
    itself; harness owns streaming parse. This is the mode that removes the provider's
    JSON re-serialization for XML-trained models.

The internal Tool trait, ToolOutcome, Cmd, store, and client rendering are unchanged in
shape. The codec sits at the two face boundaries (inbound parse, outbound render) and at
declaration rendering. This keeps the change bounded and honors "everything must store
and send": store the canonical structured row, send the codec's wire text.


## 5. The XML wire format

Result envelope (harness to model), illustrative:

    <tool_result call_id="..." ok="true" elapsed_ms="123" tool="exec">
      <output>...verbatim text...</output>
      <data>...structured fields as child elements...</data>
    </tool_result>

Short scalar fields are attributes or small elements. Long text (output, code, file
pages, tracebacks) is a verbatim block: raw, unescaped, exactly the bytes the tool said.
Structured data (the data object) renders as nested elements driven by its JSON Schema;
non-string scalars keep their JSON spelling inside their element (the XML formats' rule).

Call envelope (model to harness), per dialect. The harness accepts the model's native
dialect (section 6); the canonical internal form is Cmd. A generic harness dialect for
Raw mode, illustrative:

    <tool_call name="exec">
      <arg name="bin">bash</arg>
      <arg name="input">...raw code, unescaped...</arg>
    </tool_call>

Collision strategy (DECISION, section 10). A verbatim block's terminator can appear in
its payload. Options:
  (a) CDATA (langroid-proven): wrap verbatim text in CDATA; split any literal "]]>" in
      the payload into "]]]]><![CDATA[>". Standard XML; models trained on langroid-style
      output expect it. Residue: the split is a small escaping of one rare sequence.
  (b) Nonce-terminated blocks (our own ptc marker wheel, channel.rs base64 markers):
      each block closes with a per-answer random nonce tag; collision probability
      negligible; no payload editing at all. Residue: a nonce line per block; not
      standard XML, so a generic XML parser will not read it without our reader.
  (c) Unclosed-to-end (the current unescape trick): zero collision, but only one block
      per answer, last position. Cannot do multi-field.
Recommendation: (a) CDATA for standards compatibility and model familiarity, with the
langroid split rule; keep (b) as the fallback if CDATA proves fragile in streaming.
This is the superior's call.

Security invariant (NEW, must be written in code comments): the XML parser disables
DTD loading, entity resolution, and network access (XXE, billion-laughs, external
entity). langroid sets resolve_entities=False, load_dtd=False, no_network=True,
strip_cdata=False. Our Rust parser must enforce the same. Untrusted model output and
untrusted tool output both pass through it; neither may expand entities or fetch.

No new size limits or budgets (forbidden by standing rules). Long output uses the
EXISTING spill/cap mechanism (tools/spill.rs), unchanged; the XML codec renders the cap
notice as it does today, projected.


## 6. Dialect registry

A Dialect describes one model family's call syntax: start/end markers, argument framing,
scalar serialization, reasoning markers. Sources: canitoolcall docs/formats (rendered
from official templates) and oh-my-pi toolconv. Initial registry:

- qwen3-xml: tool_call / function=NAME / parameter=KEY, value raw between parameter
  tags, wrapping newlines stripped (exactly one leading/trailing). Qwen3-Coder/3.5/3.6/3.8.
- glm: tool_call NAME arg_key K /arg_key arg_value V /arg_value. GLM-4.5/4.6/4.7/5.x.
- minimax: minimax:tool_call / invoke name=N / parameter name=K V. MiniMax M2.x.
- hermes-json: tool_call wrapping a JSON {name, arguments} object. Qwen2.5/Qwen3-2507,
  Baichuan, Yi. (JSON inside tags -- the JSON-valued minority.)
- native: provider-parsed JSON (the current Native mode boundary).

Each dialect: a parser (text -> Cmd) and a renderer (Cmd -> text, for replay/few-shot).
Values are coerced to the tool's declared JSON Schema types (the markup carries no type
info; mlxcel PR #1575 confirms parsers must coerce by request schema). A dialect is
selected per model in the roster; auto-detection is a later convenience, not a mechanism.


## 7. Streaming

CORRECTION (superior, same day): streaming is an API-layer concern, and parsing a tool
call's arguments happens after they have fully streamed. The earlier "streaming is the
hard part" imported a SERVING-side problem into the harness. canitoolcall's streaming
failures (split invariance, marker leakage, merged parallel calls) are bugs in ENGINE
parsers (vLLM/SGLang) that must turn the model's raw token stream into incremental
structured tool_call deltas for their clients. That is the serving stack's job, not ours.

What the harness actually does:
- Native mode already buffers the provider's arguments deltas and parses once at
  response.function_call_arguments.done (llm.rs:3130). Streaming is the provider's;
  we batch-parse at .done. Unchanged.
- Raw mode likewise buffers the completion text and batch-parses XML at each call's
  close (the dialect end marker) or at end of completion. A tool cannot execute until
  its arguments are complete, so parse-at-close is sufficient for correctness. No
  incremental split-invariant XML parser is required.

The only incremental work, both existing patterns in this repo:
1. End-marker detection in the stream -- to know when a call is complete (parse/execute)
   and to delimit UI blocks. This is the ptc marker scan: channel.rs marker_prefix_tail
   already handles a marker split across deltas.
2. Raw-text forwarding to the UI as it arrives -- native already streams the call building
   up; Raw forwards the raw completion text the same way. Structured Field rendering
   happens at parse time (call close).

Consequence: Raw mode with batch-parse-at-close SIDESTEPS the engine streaming-parser
bugs canitoolcall documents -- we do not depend on a serving parser that might drop or
merge arguments; we parse the complete text ourselves. More robust, not less.

The real Phase 2 work is therefore the BATCH dialect parser (text -> Cmd, schema-driven
value coercion, collision handling), not a streaming parser. wire/stream.rs reduces to
end-marker detection plus raw forwarding. quick-xml (or roxmltree for the batch cut)
parses the complete call text; no stateful partial-tag machine is needed for correctness.


## 7b. Replay byte-fidelity (KV cache invariant, superior question)

Prefix cache keys on cross-request byte stability, not on matching the original
generation: prefix_cache.rs -- "a provider caches bytes, not conversations", "the
identity is the text", "never against a version this server did not send".

repair_arguments does NOT break cache in steady state: it runs once at ingestion
(llm.rs:3133/3243/3257), the repaired string is stored, and replay (chat.rs:140) sends
it byte-identically forever. Cross-request bytes are stable. The only cost is a
one-time local generation-time miss when repair actually modifies malformed JSON
(rare); valid JSON passes through as identity. Traded for avoiding outright rejection.

NEW invariant for the XML framework: REPLAY BYTE-FIDELITY. An assistant call and a tool
result are replayed exactly as stored, never re-rendered through the codec. The codec
parses for execution and renders NEW results; it must not rewrite historical prefix
bytes. Concretely: store the raw wire bytes of a call separately from the parsed Cmd;
replay the raw bytes, do not re-render Cmd to XML (which could differ and break cache).
Historical JSON results keep their stored bytes, not rewritten to XML. This generalizes
the existing "old rows read without rewrite" and the prefix_cache "text the provider
holds is the item's own" invariant.


## 8. Persistence, replay, client

- Store the canonical structured row (output Value, ok, call_id, links, elapsed) as
  today, PLUS the wire text the codec produced (the existing WIRE_OUTPUT slot). Replay
  re-renders via the codec when the wire text is absent; old JSON rows are recognized
  and read without rewrite (the existing store.rs:4974 behavior generalizes).
- Client/TUI render from the structured row, never by parsing the wire. The wire is for
  the model; the window draws structured state. This keeps restyling a one-crate change
  (the existing Head/Field invariant).
- PathMark scanning (protocol::json_path_marks) runs on the rendered text as today; the
  codec's text is what the marks index.


## 9. SPEC and invariant changes requiring approval

These are the points where the design touches standing truth. None is edited without
explicit permission (SPEC is the source of truth; invariant/safety changes forbidden
without permission).

1. SPEC "## LLM API: standard OpenAI Response API/Anthropic API". Raw mode uses the
   completion face of these same APIs, not native tool calling. SPEC must acknowledge a
   raw XML wire mode beside native tool calling. Stance change -> approval.
2. SPEC "## Tool" Result shape and the exec/gongga_cli schemas. Internal Result stays;
   only wire rendering changes. The unescape convention in ship/config/config.toml
   general_parameters is superseded for XML mode. Needs a SPEC note.
3. Protocol bump: ship/ship.toml AND crates/server/ship.toml both +1 (the standing
   one-step rule). The XML wire is a new protocol档; an old build must not be handed
   XML results it cannot read.
4. NEW safety invariant: XML parser XXE/entity/DTD/network disabled (section 5). Must
   be written in comments and enforced.
5. "Invariant: everything must store and send" -- preserved: canonical structured row
   stored, XML wire sent. State this explicitly in the codec comments.
6. New dependency (quick-xml) -- a supply-chain addition; confirm acceptable.

The discription/#summary tool-parameter convention, the channel semantics, and the
command layer are unchanged.


## 10. Open decisions for the superior

- D1 Scope: wire-only XML (recommended) vs XML internals too. Section 1.
- D2 Collision: CDATA-with-split (recommended) vs nonce-terminated vs unclosed-to-end.
  Section 5.
- D3 First ship: result-only XML (Phase 1, cheap, no provider change) before call-side
  Raw mode (Phase 2). Recommended yes.
- D4 Raw-mode provider face: which completion endpoint(s) to support first; whether to
  probe qwen4-max's actual format with canitoolcall probe before committing dialects.
- D5 Dialect set for v1: qwen3-xml + glm + minimax + hermes-json + native, or narrower.
- D6 Whether to keep JsonUnescape as a permanent mode or retire it once XML is proven.


## 11. Wheels and dependencies

- langroid XMLToolMessage (Python, MIT): the reference design for schema-to-XML mapping,
  verbatim CDATA fields, XXE-safe parsing, schema-driven coercion. Port the design to
  Rust; do not take a Python dependency into the server.
- canitoolcall (Apache-2.0): dialect format specs and a fixture corpus (raw output +
  expected parse, per engine). Use its fixtures to test our parsers, streaming included.
- oh-my-pi toolconv: per-dialect converter architecture reference.
- quick-xml (Rust, MIT): pull-based streaming XML reader/writer with CDATA support. New
  workspace dependency. Verify it can disable DTD/entities (it does not resolve external
  entities by default; confirm and pin). Alternative: roxmltree (non-streaming, simpler)
  for the non-streaming first cut.


## 12. Phasing and verification

Phase 0 -- extract the seam (no behavior change). Refactor the current JSON+unescape
path behind CallCodec/ResultCodec/ToolDeclaration traits with a NativeJson/JsonUnescape
implementation. Gates: cargo build, cargo fmt --check, comments-check, test-layout-check,
git_check, server_dry_run_selftest, skill_contract, python_check, ship --check. Existing
behavior must be byte-identical (real-frame replay comparison).

Phase 1 -- XML ResultCodec (result direction only). Ship XML tool results; keep native
JSON calls. Fixes the ptc double-escape (the kernel frame becomes structured XML with a
verbatim stdout block) and gives model-native reading. No provider change, no Raw mode.
Protocol bump. Verify with real frames: a ptc cell, an exec with quotes/newlines, a read
page; assert the model receives raw unescaped text and the store keeps the structured row.

Phase 2 -- XML CallCodec + Raw WireMode. Dialect registry, XmlPrompt declarations,
batch-parse-at-call-close (section 7 correction: no incremental split-invariant parser
needed; end-marker detection + raw forwarding only). The core work is the batch dialect
parser: text -> Cmd, schema coercion, collision handling. Verify against canitoolcall
fixtures (expected_match, no_leakage, arguments_schema, parallel_order; split_invariance
applies to the end-marker scan, not to a structured streaming parser) and a real-model
e2e on an XML-trained model. Probe the target model's format first (D4).

Phase 3 -- dialect auto-detection, per-model roster config, retire-or-keep JsonUnescape
(D6), documentation sync.

Every phase: the full gate list from AGENTS.md, evidence as exit codes and real frames,
results landed in .dev/verify/<sha>-<area>.json. L3 e2e as a self-contained script with
its own temp home (handoff_selftest.sh pattern), pid from server.lock, dial readiness,
trap kill+rm. No new Rust tests without permission; reuse fixture replay where possible.


## 12b. Progress log

Worktree: .worktrees/xml-toolcall, branch feature/xml-toolcall-wire (base main d1d49b6f).

- P0.1 DONE, commit 48ccf497: extracted result rendering behind wire::ResultCodec trait
  with JsonUnescape impl (crates/server/src/wire/mod.rs). tools::answer_text and
  tools::unescaped_result are now thin adapters delegating to the codec; logic moved
  verbatim (byte-identical behavior). mod wire registered in lib.rs. Gates: cargo build
  -p gongga-server exit 0 (no new warnings), cargo fmt --check clean, comments-check clean
  (module preamble trimmed to <=120 chars), test-layout-check 0 violations. Not yet
  merged to main (feature incomplete; merge at a coherent checkpoint, squash first).

- P0.2 DONE, commit 0c58eb02: extracted argument repair behind wire::CallCodec trait
  with NativeJson impl (crates/server/src/wire/call.rs, repair_arguments + 4 helpers
  moved verbatim). llm::repair_arguments is a thin adapter; callers (anthropic.rs:612,
  chat.rs:862, llm.rs) unchanged. Gates green (build exit 0, fmt/comments/layout clean).

D4 DROPPED by superior ("不要管 qwen4-max 的格式了，继续 feature 实现"). Proceed without
probing; dialect set defaults to the canitoolcall registry when Phase 2 needs it.

KEY outbound insight (grounds Phase 1): store::wire_item(Kind::ToolResult)
(store.rs:5336) is FORMAT-AGNOSTIC -- it sends the stored WIRE_OUTPUT string verbatim as
function_call_output.output; the faces (chat.rs:155, anthropic.rs:234) just wrap that
string. The ONLY place the wire format is decided is the projection step that computes
outcome.wire_output at call time (agent.rs:2262 stores it). store wire_item + faces
already carry the wire string and already honor replay byte-fidelity. So Phase 1 is:
(1) an XML ResultCodec rendering the answer as XML+CDATA; (2) the projection step selects
the codec by config; (3) protocol bump + SPEC note. store/faces barely change.

The P0.1 ResultCodec trait (text + project) is JSON-shaped; Phase 1 generalizes it to a
wire-rendering operation both codecs implement (project-one-pointer is JSON-specific;
XML renders the whole answer with verbatim blocks). The seam location is right.

- P1.1 DONE, commit 268e68fe: XML result codec (wire/xml.rs, Xml impl: envelope of
  elements, string/structured values verbatim in CDATA with the langroid "]]>" split,
  deterministic for cache). ResultCodec generalized: project -> wire_text(answer,
  main_path). Codec enum {Json, Xml} dispatches; selection via static AtomicBool
  (wire::install / wire::codec, no panic, refresh-friendly). Config: [tools] tool_wire
  (FileTools.tool_wire, ToolsConfig.tool_wire, env GONGGA_TOOL_WIRE, default "json"),
  installed at both lib.rs prompts::install sites. tools::answer_text / unescaped_result
  now go through wire::codec(). Default JSON is byte-identical by construction.
  Gates: cargo build -p gongga-server exit 0 (no new warnings, no dead code), fmt --check
  clean, comments-check clean, test-layout 0 violations, git_check PASS,
  server_dry_run_selftest PASS (config plumbing incl tool_wire default verified).

VERIFICATION PENDING (real frame for XML rendering): mirror scripts/prompt_selftest.sh
(full-server pattern: free_port, dial_ready/wait_tcp, pid from server.lock, serving_home
powershell match by home, cleanup taskkill+rm). Recipe:
- disposable home under .dev, copy ship; set tool_wire="xml" in home/ship/config/config.toml
  [tools] section (the default config IS that file, crate::ship::config(&home); --config
  would replace it and break prompts::install templates, so edit the [tools] table in place).
- fake provider roster + scripts/fake_llm.py with FAKE_LLM_TOOL=exec and FAKE_LLM_TOOL_ARGS
  whose command prints quotes/newlines/a literal "]]>" (e.g. bash -lc printf).
- start server, set_session (model fake/...), send_message, wait "turn end ... outcome=Done".
- read sqlite messages kind='tool_result' display.wire_output: assert it opens
  <tool_result>, has <output><![CDATA[...]]></output>, the raw text present, and "]]>" split.
- second home tool_wire="json" (or absent): assert wire_output is the JSON+unescape shape.
- one verdict line PASS/FAIL + sha. This is a bash L3 selftest (allowed; not a Rust test).

Then: protocol bump (ship/ship.toml + crates/server/ship.toml both +1), SPEC LLM API note
(Raw mode acknowledged), ship/config/config.toml general_parameters XML description.
ToolDeclaration + WireMode (Raw) + dialect registry deferred to Phase 2.

NOTE: worktree ship submodule is not a git repo (git clone --shared in dry-run selftest
prints a fatal but the verdict still PASS); .dev must be mkdir'd before selftests run.


## 13. Risks

- Engine streaming-parser bugs (canitoolcall evidence) are a NATIVE-mode dependency: we
  inherit whatever the serving parser does. Mitigate: probe the serving stack; Raw mode
  with batch-parse-at-close sidesteps these bugs entirely (section 7). The harness's own
  incremental work is only end-marker detection, covered by the existing ptc marker scan.
- Forcing XML on a JSON-trained model degrades it (Format Tax). Mitigate: dialect is
  per-model, aligned with training; never force a foreign format.
- CDATA/nonce collision in pathological payloads. Mitigate: langroid split rule or nonce;
  fixture tests with adversarial payloads (a tool output containing the terminator).
- XXE if the parser is misconfigured. Mitigate: the security invariant, enforced and
  comment-documented; a fixture with an entity declaration must be refused.
- Protocol drift between old builds and new content. Mitigate: the one-step protocol bump
  on both ship.toml files; migrate_chain_check.

## 14. Phase 1 done (real frame)

- Commit 3630a77c: XML renders nested objects as elements recursively (all strings
  verbatim in CDATA; a literal "]]>" split). Selftest scripts/xml_wire_selftest.sh (bash
  L3, full server x2: xml home and json home with a fake provider; fake model calls read
  on a file with a quote, newlines and "]]>") PASSED: XML output
  "<tool_result>...<text><![CDATA[line1 \"quoted\"\nline2 ]]]]><![CDATA[> end\n]]></text>..."
  (quote raw, ]]> split, nested elements); JSON output the JSON+unescape envelope.
  Verdict PASS · xml-wire · 268e68fe; record .dev/verify/3630a77c-xml-wire.json.
- Gotchas: the wire text is messages.content (wire item); display strips wire_output;
  the server re-execs, so kill by the --home command line (serving_home), not
  server.lock pid; worktree ship submodule must be aligned to protocol 52 (ba91026d);
  rebuild after fmt (selftest_bin refuses a binary older than sources); selftest ~210s.
- Phase 1 MERGED to main, 9522d9fd (squashed). Feature branch feature/xml-toolcall-wire
  deleted; worktree moved to feature/xml-call-wire for Phase 2. No protocol bump, no
  SPEC edit, no content edit were needed for Phase 1: the XML result wire is opt-in
  (default json), uses the same OpenAI/Anthropic API (only the tool_result content
  string changes), leaves the server<->client protocol untouched, and an old build
  ignores tool_wire (graceful JSON). The general_parameters prose still describes the
  JSON+unescape convention; for an XML home the model infers the self-describing XML.
  Tell the model the XML convention per-codec is a Phase 2 (prompt) concern.

## 15. Phase 2 plan (XML calls + Raw WireMode + dialect registry)

Phase 2 is the call side; it changes the API stance (from native tool calling to raw
completion for an XML-trained model) and so is a fresh, larger phase. Seams mapped:
- Tool declaration: LlmClient::wire_tools (llm.rs:881) renders ToolDefinition per face
  into body["tools"] (Responses llm.rs:1071, Chat chat.rs:56, Anthropic anthropic.rs:62).
  Raw mode: do NOT send body["tools"] (or only provider builtins); render the tool
  schemas into the system prompt as XML instead.
- Response: native mode parses provider function_call deltas; Raw mode receives raw
  assistant text and the harness parses XML calls itself (end-marker detection for
  streaming/UI, batch parse at call close -- no incremental split-invariant parser).
- Dialect registry: qwen3-xml, glm, minimax, hermes-json, native; per-model roster config.
- Security invariant (approved section 9): XML parser disables DTD/entities/network
  (XXE, billion laughs). New dependency quick-xml (or hand-rolled) -- confirm.
- Verification: canitoolcall fixture corpus (expected match, schema coercion,
  parallel order, no marker leakage) + a real-frame fake-provider turn emitting XML.

Steps: P2.0 ToolDeclaration seam + WireMode plumbing (Native default, no behavior
change); P2.1 XML call parser (text -> Cmd, schema coercion, XXE-safe); P2.2 Raw WireMode
request build + response text parse; P2.3 dialect registry + roster config; P2.4 SPEC
LLM API note (Raw mode), content general_parameters XML prose, protocol bump if content
requires. D4 dropped (no qwen4-max probe); default dialect set from canitoolcall.

## 16. P2.0 progress (Raw mode inbound)

Finding: P2.0 is NOT a thin ToolDeclaration seam. Compatibility fallback is forbidden
(AGENTS.md), so XML call arguments cannot be a "parse JSON, else XML" fallback -- XML
arrives only in an explicitly selected Raw mode. The real first slice is the Raw inbound
path: the model emits the XML call in assistant CONTENT (not a native function_call
event), and the agent must parse calls out of that text and run them through the same
path as LlmEvent::ToolCall (agent.rs:1613; ran_tools at 1433/1672/2001 gates
RanTools vs Finished). That ToolCall handler is a large inline arm; wiring Raw mode
means extracting it or feeding parsed calls into it, plus request build across the 3
faces (omit body["tools"], render the XML tool declaration into the system prompt),
plus the fake_llm emitting XML content and a selftest.

Committed P2.0 first artifact, 85f0109a: wire/xml_call.rs (qwen3-xml parser + schema
coercion). It scans the dialect's own tags with raw text values (no DTD/entity/network
expanded -- XXE-safe by construction, so no quick-xml dependency is needed for this
dialect), strips one wrapping newline, coerces scalars to the schema type. WIP:
#![allow(dead_code)] until wired; comments-check must be run WITHOUT a pipe to tail
(the pipe masks its exit code).

## 17. DIRECTION CORRECTION (superior, same day) -- Raw mode dropped

Superior corrected the direction three times, landing here:
- "我们不关心provider怎么渲染，我们只管保证原样存储原样发回，KVCache不掉。xml/json
  只管toolcall的参数内部走什么解析。"

What this settles:
- Our only wire responsibility is BYTE-FIDELITY: store the tool call (its `arguments`
  string) verbatim and replay it verbatim, so the prefix cache holds. How the provider
  renders the model-facing format (chat template, <tool_response>) is NOT our concern
  and must not drive our design.
- `xml/json` (call side) governs ONLY the internal parser that turns the received
  `arguments` string into the tool's parameters for execution -- the analogue of
  agent.rs:2143 `serde_json::from_str(&arguments_given)`. It does NOT change the wire,
  the replay, the transcript, or parse for the provider.
- Raw mode is DROPPED, along with everything I proposed for it: no scanning
  LlmEvent::Output content, no transcript change, no dialect replay format, no
  request-build omission of native tools, no provider-side XML parsing. The earlier
  Phase 2 plan (sections 15-16) is void; the committed parser wire/xml_call.rs stays as
  the XML argument parser.

Corrected, small and safe P2.0:
1. [tools] call_wire = json | xml (default json), symmetric with tool_wire; it selects
   the internal argument parser only.
2. agent.rs internal parse picks the parser by call_wire: json -> serde_json (current);
   xml -> wire::xml_call.
3. The `arguments` string's storage/replay stays byte-identical (KV cache invariant).
4. Selftest: XML arguments parse to the right params AND the stored/replayed arguments
   bytes equal what was received.
The current native path already stores/replays `arguments` verbatim (chat.rs
function.arguments = stored["arguments"]), so only the internal parse swaps.

OPEN resolved by the superior: the shape of the `arguments` string is the SERVING side's
decision (its tool parser). The harness does not dictate or guess it; the parser it uses
must match what the deployed serving stack emits. Standard OpenAI/Anthropic serving
parses to JSON, so the harness parses JSON (today's path). An XML argument parser is
only for a serving stack that passes XML arguments through, in THAT stack's documented
shape -- not something we invent ("accept both shapes" was overreach, withdrawn).
call_wire is an alignment switch to the serving side's parser, not a harness preference.
Options put to the superior: A (default JSON only; add an XML parser when a stack that
passes XML args is actually deployed, shaped to its docs) -- agent's preference -- or B
(ship JSON + qwen3-xml parsers now, presuming such a stack).

RESOLVED (superior): there is NO scenario where the harness receives XML arguments --
standard serving parses the model's XML to a JSON `arguments` (or, with no parser, leaves
it as plain text and no tool_call exists). "Serving stack pass-through of XML args" is
an empty set the agent invented. Therefore:
- Phase 2 (XML call parsing / Raw mode / dialect parser / request build / transcript) is
  DROPPED entirely -- no real requirement.
- The WIP parser wire/xml_call.rs is removed; feature/xml-call-wire deleted; worktree
  detached at main 9522d9fd. Call direction stays as-is: JSON argument parse (agent.rs
  serde_json) + verbatim store/replay (KV cache).
- Phase 1 (XML result codec, opt-in via [tools] tool_wire, default json) STILL STANDS on
  main: it is the result direction (what the harness sends back), renders a new result
  once and replays it verbatim, so it honors byte-fidelity; provider rendering is not
  our concern. Kept unless the superior wants it reverted.

Final state of this effort: the only shipped, verified change is Phase 1 -- an opt-in
XML tool-result wire (9522d9fd). The XML-call / escaping work was investigated in depth
and reduced to this: the model's XML stability is the provider's parser's job; the
harness speaks JSON and only owns byte-fidelity (store/replay verbatim) plus its own
result formatting.

## 18. XML call codec DONE (superior re-clarification, same day)

Superior: "我说了参数内部的解析!!!" -- the internal parsing of the tool call's arguments
is a harness-internal concern and CallCodec must have BOTH json and xml. That was the
whole scope of call_wire; the provider/serving talk was a distraction. Settled:
- [tools] call_wire = json | xml (default json) selects the INTERNAL argument parser only.
- CallCodec now owns repair + parse: repair (for store/back) and parse(raw, schema) ->
  params for execution. NativeJson: repair=repair_arguments, parse=serde_json.
  XmlCall (wire/xml_call.rs): repair=identity (store verbatim), parse = qwen3-xml
  <parameter=K> pairs or <KEY> elements, schema-coerced, XXE-safe tag scan.
- agent.rs run_one_call internal parse -> wire::call_codec().parse(&arguments_given,
  schema). llm::repair_arguments -> wire::call_codec().repair(raw). The stored/replayed
  `arguments` bytes are untouched (KV cache).
Committed: e20f3e89 (codec + config + wiring), a1b93aa3 (selftest), branch
feature/xml-call-codec. Verified real-frame: scripts/xml_call_selftest.sh PASS -- the
harness parsed `<parameter=path>` XML to run read (output "line1 xml-args") and the
stored arguments equalled the XML received verbatim. Gates: build/fmt/comments-check
(real exit)/test-layout/dry-run selftest/git_check all green. Record
.dev/verify/a1b93aa3-xml-call.json. Not yet merged to main; merge pending.

## 21. FINAL DIRECTION (superior, same day)

Superior concluded from the real-model tests: the provider really does deep XML->JSON
conversion, so:
- TOOL CALLS: remove XML entirely. Only JSON (NativeJson repair+parse). Dropped XmlCall,
  xml_call.rs, call_wire, call_xml(), the xml-mode object->string schema, CallCodec trait.
  wire::call_codec() returns the single NativeJson.
- TOOL RESULTS: remove the JSON projection entirely. XML is the ONLY projection.
  Dropped JsonUnescape, Codec enum, tool_wire config, install(), the <unescape>
  JSON+unescape projection. wire_text (xml.rs) is the whole result projection, rendered
  every time; unescaped_result(result, _path) calls wire::wire_text (path ignored).
- The non-projected answer stays JSON: answer_text (the plain fallback) and the stored
  answer/data are JSON; only the model-facing projection is XML. Stated in wire/mod.rs doc.
Committed b768b9bb on feature/xml-call-codec. Gates green; xml_wire_selftest PASS
(XML envelope, CDATA verbatim, ]]> split, and asserts no <unescape> in the wire).

FOLLOW-UP DONE: the inert unescape pointer plumbing is removed (ToolOutcome.unescape,
with_unescape, Tool/Cmd::unescape, exec::unescape, SKILL_UNESCAPE, CommandSpec.unescape
in protocol + content/skill/script/ship declarations, store old <unescape> branch);
unescaped_result(result,_path) -> projected_result(result). Commit 6b2063fc.
The stale <unescape> prose in ship/config general_parameters + exec summary was
rewritten to the XML projection and PUBLISHED (ship.sh -m -> content main 32ee569,
ship.sh --check: in agreement and published).

MERGED to main: the branch feature/xml-call-codec was squashed into 50ccca5a
("wire: XML is the only tool-result projection; tool calls JSON only; drop unescape")
and ff-merged into main (main now 50ccca5a). Branch deleted; worktree detached at main.
Net shipped: XML is the only tool-result projection (wire::wire_text), tool calls JSON
only (NativeJson repair+parse), no unescape pointer plumbing, no json/xml config
switches. Answer value stays JSON; only the projection is XML.

## 19. Real-model xml-mode test (opencode-go/deepseek-v4.1-flash)

Superior: "就用opencode-go/v4.1flash" -- run the real session model in xml mode.
Test: temp home, [tools] call_wire="xml", GONGGA_PROVIDERS_CATALOG=community,
GONGGA_MODEL=opencode-go/deepseek-v4.1-flash, OPENCODE_API_KEY, session "probe" asked
to read a file. Observed:
- The tool_call `arguments` that arrived at the harness was JSON:
  {"path": "C:/..../read.txt"} -- opencode-go (openai-completions) parses the model's
  output to JSON arguments. (Confirmed also by reading this session's own tool_call
  rows: arguments are JSON {"bin":"bash",...}.)
- With call_wire=xml the harness's XmlCall::parse got that JSON, found no <parameter>/
  element, returned {}, so read failed: "`read` did not run: `path` is required."
  The model retried with JSON again, same failure.
Conclusion: for this model through opencode-go, the harness receives JSON arguments,
never XML. call_wire=xml actively breaks tool calls (params parse to {}). The XML call
codec only ever saw synthetic XML (the fake selftest); it has no real input from this
deployment. This matches the earlier "no scenario". Default call_wire=json is correct.

Second test (superior: "直接 sendmessage 要求输出 xml 呗"): the send_message told the model
to write the read tool's arguments as XML in the exact shape, not JSON:
"<parameter=path>PATH</parameter>". The harness still received JSON arguments
{"path": "..."} and read still failed "path is required". So asking the model in the
message does NOT make the arguments arrive as XML -- via opencode-go (openai-completions)
the tool-call `arguments` is a JSON string by API contract; the provider parses the
model's output to JSON and hands it over regardless of the prompt. So the harness cannot
obtain XML arguments from this model/provider at all; call_wire=xml has no real input and
breaks. Keep CallCodec::parse (NativeJson) as the seam; drop/do-not-enable XmlCall +
call_wire=xml.