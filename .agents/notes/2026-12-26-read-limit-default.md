# An omitted `read` `limit` returns 2000 lines

Date: 2026-12-26
Branch: `fix/read-default-limit`
Worktree: `C:/resource/gongga/.worktrees/read-default-limit`

## Symptom

`read` is not capped (`max_output` does not apply, `laws::capped`), and its
`limit` defaulted to `0` = to the end of the file, so a call that states no
`limit` on a large file still returns the whole file.

## Change (content, protocol 55)

- `ship/skills/file/__init__.py`:
  - `READ_PAGE_LINES = _PageLines(2000)`, an int subclass, so the signature is
    `limit: int = 2000` and the API interface states the default;
  - an omitted `limit` is the default object -> 2000 lines; explicit `limit=0`
    is to the end of the file; explicit `limit=2000` is a real page request;
  - structured views (`view="auto"` on Rust/Python/TOML/Markdown with offset 0)
    still apply when `limit` is omitted or `0`;
  - directory listings use the same default page;
  - docstring (`read` description) and `schema.json` say "`limit` defaults to
    2000 lines" and "default 2000; 0 is to the end of the file".
- `ship/skills/file/SKILL.md`: same sentence.
- Content published `0281561`, then `1ed7603` (signature default); main
  checkout's `ship` is at `1ed7603`, protocol 55 = build 55.

## Verified

- Direct calls with the skill's own Python environment: signature prints
  `(path: str, offset: int = 0, limit: int = 2000, view: str = 'auto')`; on a
  5000-line file, omitted limit -> `returned:2000, whole:false`; `limit=0` ->
  `returned:5000, whole:true`; `offset:10, limit:5` -> `first:10, returned:5,
  whole:false`; `read` of a `.rs` file with no args -> `view="symbols"`;
  `read` of the same `.rs` with `limit=2000` -> a text page.
- Gates exit 0: `cargo build`, `cargo fmt --check`, `comments-check`,
  `test-layout-check`, `submodule_clean_check`, `git_check`, `skill_contract`,
  `migrate_chain_check`, `python_check` (`PASS · 4 project(s) · 14f9cf9f`),
  `ship.sh --check` (`in agreement, and published`),
  `server_dry_run_selftest` (`PASS · server-dry-run · 14f9cf9f`).

## Pending

- Commit, merge to main, delete branch/worktree.
- The live home runs a protocol-54 build (and content 54), so it will not get
  this content until a protocol-55 build starts.
