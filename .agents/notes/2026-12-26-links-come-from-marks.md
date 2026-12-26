# 2026-12-26 links come from marks, not from scanning

## The verdict

Superior, after the web survey of VS Code, iTerm2, kitty-path-hints, Vim `gf`, and two
agent-CLI link patches: **"干脆放弃所有路径都要识别这个目标，只识别显示的"** — give up
recognising every path; link only what the producer wrote as one.

Asked and answered:

1. bare `https://…` in prose: **no** — `http这类前缀是没有歧义，但他们在何处结束有歧义`.
2. `@skill(...)` / `@session(...)`: **no** — they are not files.
3. a shape word on the wire (`Field.marks`) — **yes** to changing the protocol.
4. `session_config`'s `cwd` row, `gongga_cli`'s routed `args` JSON path keys, `list_paths`
   result rows — **all count** (the result rows are not built yet; see below).
5. the existence verdict: **dropped** — a declared path is a link whether or not it exists.

## What the survey said

The best method anywhere is two-stage: let a lexer over-generate candidates and let a
ground truth decide (`https://github.com/meteorl043/kitty-path-hints`): `a.out`,
`github.com` and `v1.2.3` are the same shape, and whether a space belongs to a path is
not a lexical question. VS Code's terminal does the same (lexical parse, then
`resolveLink` over ordered candidates with `cwd` per line; suffix parsed first, then the
path scanned back). Vim `gf` uses `isfname` and then `findfile()`.

That method is for a terminal, where no structure exists. A trajectory has structure:
the server knows every argument's type and every reference's value. So the trajectory
does not need the guess — and the guess was where the mis-recognition came from.

## What was built

- `protocol::reference::written` / `written_all` / `split_machine`: one reader for both
  ends (the server's `meta::mentions` delegates; `document.rs` draws `@file`/`@multimodal`).
- `protocol::PathMark { start, end, path }` on `Field.marks`, `protocol::marks`
  (`json_path_marks`, `typed_paths`), `protocol::argtype::is_path` / `is_path_list`.
- server: `call_head`/`call_fields` take the tool's `ToolSpec` and mark a `path` /
  `list[path]` argument; replay passes the registry through `row_event`. `gongga_cli`'s
  routed `args` is marked here too, from `commands::command_row` (the generated package
  schema, read synchronously) -- not from the client's catalog, as the first cut did.
- client: `client::link::marks` (`field_links`, `summary_links`),
  `Head::summary_marks`; `scan.rs`, `LinkCheck`, `LinkCache`, the existence verdict and
  the place-driven `relink` are deleted.
- TUI: a call's body links come from `call_links` (the walk that composes `call_detail`);
  a folded row's from `fold_links`; a document row's from each span's `target`.
- Desktop: `marked_links(text, links)`; `call_fields_view` uses `field_links`, the
  summary line shifts the same marks by its own composition.

## Open

- `list_paths` result rows: the answer is one JSON text block with no marks. Linking
  inside it needs a carrier on the result side (`ToolAnswerEvent` + the stored row), and
  the offset arithmetic through JSON escaping. Not built in this change. (The command
  itself writes `data.path` at `commands.rs::list_paths`, so the producer knows it; the
  generated `schema.json` declares arguments only.)
- `exec`'s `bin` is `path`-typed in SPEC, so a call row now links `bash`. That is the
  rule (`path` 类参数) applied without a special case; a click reports the miss.
