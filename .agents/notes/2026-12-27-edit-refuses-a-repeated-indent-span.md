# edit refuses a repeated span in its indent tier

## What was wrong

`_span_indent` (the second tier of the `file` skill's `edit`, the one that ignores
leading whitespace on each line) returned the **first** window that matched, while
`_span`'s docstring and `ship/skills/file/SKILL.md` both promised that an `old` the
file repeats is refused with how many times it occurs. Observed on the shipped code
before this change:

```
text = 'a\n    if x:\n        y()\n    if x:\n        y()\n'
_span(text, '  if x:\n      y()')   ->   (2, 24, 'indent')
```

Two blocks matched once whitespace was stripped; the call wrote the first one. The
exact tier refused the same shape, so the discrepancy was only in the fallback tier:
a silent wrong-span write, which `edit`'s contract ("applied to a copy, written once,
a refusal changes nothing") exists to make impossible.

## What changed

- `ship/skills/file/__init__.py`: `_span_indent` collects every hit; zero returns
  `None` (falls through to `_hint`), one returns the span, more than one raises
  `Refused` with the count. The message does not offer `all=true`: `all` is
  `text.replace(old, new)` on the exact bytes only, a drifted `old` cannot use it.
- `ship/skills/file/SKILL.md`: the refusal bullet says it holds in either tier and
  that `all=true` is exact text only.

Published as content commit `ba91026` (protocol 52, unchanged; not a shape change).

## Not done: addressing a span by line number

Superior asked whether `edit` should also replace by line number; answer was no, and
superior chose to fix the hole alone. The reasons, recorded so the question is not
reopened from scratch: a line number is not evidence (a stale number silently names
another line, while `old` matching once proves the span); numbers shift after every
edit in a turn; models miscount lines (ruby_llm #182, Roo-Code #1628, and the
search/replace consensus behind `mpatch` / `llm-patch-tool`); a line-plus-content
guard is a text anchor again; and a second addressing mode duplicates matcher,
refusal and measurement for one contract.

## Verified

- Probe over the real `edit()` (`uv run --no-project python`, exit=0): duplicate
  refused with `` `old` matches 2 places ... `` and the file byte-identical; a unique
  drifted span still applies with `tier: indent`; a repeated exact `old` and a
  no-match `old` answer as before.
- Gates in the worktree (build sha `e7294dc2`): `cargo build` 0, `cargo fmt --check` 0,
  `comments-check` 0, `test-layout-check` 0, `scripts/skill_contract.sh` 0,
  `scripts/submodule_clean_check.sh` 0, `scripts/git_check.sh` 0,
  `scripts/migrate_chain_check.sh` 0, `scripts/python_check.sh` 0 (4 projects),
  `scripts/server_dry_run_selftest.sh` 0 (PASS), `scripts/ship.sh --check` 0.
- Not run: `scripts/handoff_selftest.sh` (schema and handoff untouched).
