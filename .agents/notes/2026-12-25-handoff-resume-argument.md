# handoff's explicit argument: `continue` -> `resume`

User report: "有session反映handoff cmd的参数continue有问题，经常和'continue_'混淆".
User verdict on the two choices: rename the public argument to `resume` (not keep
`continue` and only fix the messages).

## What the live home showed (`~/.gongga/gongga.db`, read-only)

- `gongga_skill: missing a required argument: 'continue_'`: 12 rows in 11 sessions
  (excluding this session).
- `handoff(note: str, mentor: Optional[str] = None, *, continue_: bool) has no
  'continue_'; it takes continue, mentor, note`: 12 rows in 9 sessions.
- `evolve/mentor` #1206 -> #1218: called handoff without `continue` (copying the
  shipped prompt example), got the `continue_` missing-argument refusal, read the
  source, sent `continue_`, got the contradictory unknown-argument refusal, then
  sent `continue` and succeeded.

## Causes

1. `ship/config/config.toml` prompt examples (`context_notice`, `size_hint`) called
   handoff without the required `continue` argument.
2. `handoff` used a Python keyword as its public argument name; the package spelled
   it `continue_`, and `gongga_skill.bound()` reported Python's internal name in
   both refusals (missing argument and unknown argument, the latter printing a
   signature that itself says `continue_: bool`).
3. `ship/skills/handoff/__init__.py` docstrings spelled `continue_`, so
   `argument_docs` (keyed by the spelled name) left the schema's `continue` property
   without a description.

## Change

- `ship/skills/handoff/__init__.py`: parameter and docs are `resume`; the internal
  flag is `resume_turn` (still sent to `send_message` as `continue`, that command's
  own argument). Error text: `resume must be a boolean`.
- `ship/skills/handoff/schema.json`: regenerated (`resume`, required, with its
  description).
- `ship/skills/handoff/SKILL.md`, `ship/skills/dreamer/SKILL.md`,
  `ship/config/config.toml`: all handoff-argument mentions and call examples use
  `resume`; prompt examples now include `"resume":true` and say `false` only
  archives.
- `ship/skills/handoff/test_handoff.py`: existing calls and schema check updated to
  `resume`; test names updated. No new tests added.
- `docs/notes/server-dream.md`, `docs/notes/server-handover.md`: handoff's argument
  is `resume`; `send_message`'s `continue` and the wire `continue=false` field are
  unchanged.
- `gongga_skill.bound()`'s generic error wording for keyword-freed names is
  untouched (that path still serves `gongga`'s `send_message`/`live_compact`, whose
  public `continue` wraps `continue_`; both have defaults so a missing-argument
  refusal cannot happen there).

## Verification

- `bash scripts/handoff_selftest.sh` -> exit 0, 9 ok, FAILURES: none.
- `gongga_skill.bound`: `{"note","resume":true}` binds; missing -> `missing a
  required argument: 'resume'`; `continue` -> `has no 'continue'; it takes mentor,
  note, resume`.
