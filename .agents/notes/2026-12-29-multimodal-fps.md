# `@multimodal` `fps` member (2026-12-29)

## User's request and verdicts

- Feature: `@multimodal(<path>, fps = <float>)` in the harness so video sampling rate
  is explicit per mention (MiniMax M4 perceived default sampling as ~1 fps; provider
  default is 2, documented range 0.2–5).
- Completion must be isomorphic to cmd JSON completion, and like cmd JSON it writes
  the paired parentheses up front (`@multimodal($0)`), never leaving an open `(` or
  auto-appending `)` to a chosen file.
- SPEC.md edit explicitly permitted by the user in session.
- Content side (`ship/skills/multimodal`) updated together with a content protocol
  bump (56 → 57), published through `scripts/ship.sh`.

## Design invariants

- One parser: `protocol::reference::multimodal_args` inside `written`. `Written.value`
  is the bare path alone; `Written.fps` is `Option<f64>`. Malformed `fps`, unknown
  keyword, repeated `fps`, empty interior member or a path with an unquoted comma →
  `None` (prose). One trailing comma before `)` is tolerated.
- Copies dedup by path and bytes only; `fps` lives on `MediaRef.fps` (optional key in
  `attachments` JSON, no DB schema bump). Same video at two rates shares one `copy`.
- `fps` reaches the wire only on MiniMax (`Uploader::video_fps` and
  `anthropic_video`): `source.fps` on Anthropic, `video_url.fps` on MiniMax Chat.
  Never clamped to 0.2–5 locally (provider owns its parameter range); parser only
  requires finite and `> 0`.
- `fps` on non-video refuses the attachment explicitly (user message: warn + literal
  mention, no copy on row; tool result: note `fps applies only to video`).
- Completion (`multimodal_group` / `multimodal_interior` / `multimodal_place` in
  `client/catalog.rs`): member 0 paths via `path_value` (Special fragment first,
  `Item::at` snippet ranges over token only, `,` handling like `object_completion`),
  `fps` key template `fps = $0`, `fps` values `0.2 0.5 1 2 5` via `narrowed`, `fps`
  never offered/valued twice.

## Publication and merge state

- Ship content published first at commit `01d879947bb1dd77bc57f161394cc51f06364abe`
  on `gongga-ship` `origin/main` (`protocol = 57`), and local serving mirror
  `C:/resource/gongga/ship` fast-forwarded to it (`main == origin/main`).
- Harness branch `feature/multimodal-fps` in `.worktrees/multimodal-fps`, protocol
  raised in `crates/server/ship.toml` to 57. Squash, merge to `main` in main checkout,
  then delete feature branch and worktree after gates pass.
