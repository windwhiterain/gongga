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
  - `READ_PAGE_LINES = 2000`;
  - `read(..., limit: int | None = None, ...)`: omitted `limit` is 2000 lines
    (`page_limit = READ_PAGE_LINES if limit is None else int(limit)`); explicit
    `limit=0` still means to the end of the file;
  - structured views (`view="auto"` on Rust/Python/TOML/Markdown with offset 0)
    keep asking for declarations when `limit` is `None` or `0` -- an omitted
    limit is not a paging request;
  - directory listings use the same default page.
  - docstring (`read` description) and `schema.json` state: "omitted is 2000
    lines; 0 is to the end of the file."
- `ship/skills/file/SKILL.md`: same sentence.
- Content published `0281561` (`scripts/ship.sh -m "file read: limit omitted
  returns 2000 lines"`, protocol 55 = build 55); main checkout's `ship`
  fast-forwarded to it.

## Verified

- Direct calls with the skill's own Python environment on a 5000-line file:
  omitted limit -> `returned:2000, whole:false`; `limit=0` -> `returned:5000,
  whole:true`; `offset:10, limit:5` -> `first:10, returned:5, whole:false`;
  `read` of a `.rs` file with no args still answers `view="symbols"`.
- Gates exit 0: `mbx build`, `mbx fmt --check`, `comments-check`,
  `test-layout-check`, `submodule_clean_check`, `git_check`, `skill_contract`,
  `migrate_chain_check`, `python_check` (`PASS · 4 project(s) · 14f9cf9f`),
  `ship.sh --check` (`in agreement, and published`),
  `server_dry_run_selftest` (`PASS · server-dry-run · 14f9cf9f`).

## Pending

- Commit, merge to main, delete branch/worktree.
- The live home runs a protocol-54 build (and content 54), so it will not get
  this content until a protocol-55 build starts.
