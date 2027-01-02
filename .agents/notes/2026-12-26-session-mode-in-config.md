# mode is a SessionConfig field; must_create and the mode ladder are gone

2026-12-26. Session `high toolcall error rate`, branch `fix/session-mode-config`
in `.worktrees/tool-single-source` (started from main `d7ece56f`).

## What the user asked

1. "mode 不是在 config 里吗？" — then chose (b): `mode` becomes a `SessionConfig`
   field so it goes through `--config` and the one flatten/validation path.
2. "不是已经有 new_session 和 set_session 了吗，为啥还要 must_create?" — remove
   `must_create` from `set_session`; `new_session` is the create-only verb.
3. "去掉低 mode 不能创建高 mode 的 session 的这类限制，因为 orchestrator 就是需要
   一个低权限 mode 但能管理 harness 的配置" — remove `guard_mode` / `Mode::looser_than`.

## What changed

### SPEC

- `SessionConfig` gains `mode: "all" | "read" | "chat" = default()`.
- `## Exec Permission` says the mode is `SessionConfig.mode`. No ladder text existed in
  SPEC, so removing the ladder keeps SPEC as the source.

### Server

- `session_config.rs`: `SessionConfig.mode: Option<String>` joined to the builtin keys
  (`extensions::BUILTIN` 4 -> 5); `flatten` parses it with `explore::Mode::parse`
  (`--config.mode: ...` on a bad word) and writes the `mode` word; `schema` declares the
  closed-set leaf (`"all" | "read" | "chat"`, default `default()`).
- `commands.rs`: `set_session(.., create_only: bool)` — only `id` and `config` cross the
  command boundary; `new_session` is `set_session(..., true)` and refuses a taken name
  with "`new_session` refuses to join it"; `guard_mode` deleted (and `Mode::looser_than`
  in `explore.rs`); `session_config()` publishes `mode`; a bad `mode` word says
  `config.mode`.
- `crates/server/ship.toml`: protocol 48 -> 49.

### Content (`ship`)

- `commands.py`: `new_session(id, config)`; `set_session(id, config=None)`; the `mode`
  description moved into `config`'s docstring.
- `gongga_types.py`: `SessionConfig` has `mode`; `config_of_session` reads `mode` from
  the row.
- `subagent/__init__.py`: `TAKEN` matches the new refusal sentence; `_published` also
  reads the `mode` column so `self_config()` carries it.
- `SKILL.md`: mode is `config.mode`, no ladder bullet, no `mode`/`must_create` rows; the
  stale "flat arguments land" paragraph and example removed (the handler refuses them).
- `schema.json` regenerated (gongga, reviewer, subagent — the last two via the shared
  `SessionConfig` definition).
- `ship/ship.toml`: protocol 48 -> 49.

### Docs

- `docs/notes/server-commands.md` (mode/new_session section rewritten, must_create gone),
  `server-explore.md` ("Who may set a mode"), `server-session-config.md` (root args are
  `id`/`config`, `mode` leaf described, builtin lists), `client-complete.md`,
  `client-commands.md` (example no longer names `--must_create`).

## Verified

- `cargo build`, `cargo fmt --check`, `cargo test -q -p gongga-server --lib` (52 passed),
  `comments-check`, `test-layout-check`, `skills_contract`, `schemas.py --check`,
  `tool_words_check.py`.
- `.dev/mode_e2e.sh` on a disposable home: `new_session` takes `config.mode` and the row
  stores it; a taken name is refused naming `new_session`; root `mode` and `must_create`
  are refused as arguments; a bad `config.mode` is refused; a `chat` session creates an
  `all` session, changes another session's mode and widens itself.
