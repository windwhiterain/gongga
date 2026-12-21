# A capped output is the notice alone, and the file is the output

2026-12-21, session `cap`. A cap used to answer with a head and a tail of the text and a
notice between them, and the notice told the model to run `sed -n 'START,ENDp'` on the
spilled file.

## Measured, not inferred

- Every spill file in `~/.gongga/outputs` is **one line**: the file held the tool's
  answer, and a skill's or a channel's answer is a `json.dumps` document whose newlines
  are escaped (`ship/python/gongga_skill.py:360`, `Outcome::to_json`). `wc -l` on the 12
  newest spill files: all `0`. So `sed -n 'START,ENDp'` on a spill returns empty, and
  `sed -n '1p'` returns the whole thing and is capped again — every follow-up call
  spawned another spill file.
- The notice's path was `/c/Users/...` (Git Bash dialect, `skill::shell_path`).
  `os.path.abspath('/c/Users/...')` is `C:\c\Users\...`, so the `file` skill's `read`
  — the one tool with `offset`/`limit` and `total_lines` — could not open a spill at all.
  `C:/Users/...` is accepted by both (measured: `sed -n '1p'` and the skill).
- The notice never said what the cap was, so the model could not size the next call.
- On a session standing on a peer the answer was cut and **not spilled at all**
  (`capped()` passed `dir = None`), so the middle was simply lost.

## What changed (the user's design)

1. **Over the cap the answer is the notice alone** — how many characters the output was,
   what the cap was, and where the whole of it went. No head and no tail: the model
   decides whether to state a `max_output` that covers the length on a later call, or to
   read the file.
2. **The spilled file is the output itself**, not the tool's JSON envelope
   (`spill::cap_answer` reads the SPEC `Result` shape: `output` is capped and spilled,
   `id`/`time`/`waited`/`matched`/`exit` stay in the answer). A program's newlines are
   the file's newlines again.
3. **The cap runs in the harness and the file lands on the server's machine** whatever
   machine the program ran on; the relay and a peer's runner never cap. A reader on a
   peer is given the path as `remote://local/<absolute>`, a reader on this machine
   plainly (both doors accept that spelling).

Templates `output_cap` (`{{total}}`, `{{cap}}`, `{{path}}`) and `output_omitted`
(`{{total}}`, `{{cap}}`): content protocol 27, both `ship/ship.toml` and
`crates/server/ship.toml`, because a protocol-26 build fills neither `{{total}}` nor
`{{cap}}` and would print the braces into every capped answer.

## Second round: the payload is the page's text, and TOML reads as structure

`native-desktop` (session 697, message 113) called it "silly cap behavior always one
extra": it bet `max_output` on an output size, missed by 3-17% three times in a row
(16348/14000, 8677/8000, 6603/6000), and every miss returned the notice alone. Two
causes, both fixed here:

- a `read` answer is a JSON page (`{path, total_lines, first, returned, whole, bytes,
  text}`), so the cap measured the JSON around the text and spilled that document --
  the spilled file was one line of escaped JSON, and reading it back cost more
  characters than the page itself. `spill::page_of` now takes `text` as the payload:
  the cap measures its characters, the spill holds that text, and the facts stay in
  the answer;
- a TOML document had no structured view, so the only way to "look at Cargo.toml" was
  to dump lines. `file` `read` now answers `.toml` as its tables (`view="symbols"`,
  `source._toml_symbols`): each table's `line_span`, its `keys`, no value; and
  `output_cap` says so, so a capped dump of a source or TOML file points at the
  structured read instead of at a bigger page.

## Third round: a command's JSON answer stays an object

`native-desktop` again (message 527): "Nested outputs annoying", after reading a spill
whose cap notice sat in a page whose JSON sat in a Result whose `output` was a string --
the model read `"\\\\\\"` three deep. `run_command` now puts a JSON object or array into
SPEC's `Result.output` as that value instead of as text (`tools/mod.rs`), and
`spill::cap_answer` takes an `output` that is an object as well as a string; a page
  is `{"id": null, "output": {"bytes": …, "text": …}}` -- one escaping level.

## Fourth round: every answer is a value

`ToolOutcome.output` is a `Value` (`tools/mod.rs`): `exec` hands up its `Result` object, a
skill's printed JSON is parsed (`tools::document`), only a plain sentence is a string. The
tool-result row stores that value; `store::wire_item`, `chat::output_text` and
`anthropic::text_of` render it as text at the provider boundary -- the one place a
function call's output is a string. `memory`'s checkpoint and recall rows hold their
document as a document, `anthropic` no longer blanks a non-string output, and
`store::stored_tool_result` reads a document row instead of dropping it.