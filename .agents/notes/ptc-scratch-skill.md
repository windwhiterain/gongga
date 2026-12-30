# PTC scratch skill (session-owned)

User verdict (2026-12-30, session "ptc with custom pyproject"):

- Every session, once it uses `ptc`, gets a session-exclusive temporary skill for
  temporary scripts and temporary dependencies.
- Its existence is told through the **inbox**, not the tool Result (Result shape
  stays SPEC's).
- `del_session` removes the session's set root (scratch included).
- Protocol bumped one step on both sides (57 -> 58).
- L3 selftest script permitted.

## Design

- Location: `<device root>/skill-set/<session-key>/scratch/` -- inside the set root,
  which is already per-session and per-machine. The environment script
  (`gongga_ptc_env.py`) editable-installs every set-root directory with a
  `pyproject.toml` and fingerprints those bytes, so it needed **zero changes**:
  scratch deps -> new generation on next kernel start; scripts are live through
  the set root on `sys.path` (`scratch.<name>`).
- Seeding: `skill_env::prepare` gained a `scratch: bool` parameter (PTC door only,
  under the same PREPARE lock) and returns `(Prepared, seeded)`. Marker is
  `pyproject.toml`; present means session-owned, never rewritten.
- Notice: `ptc_kernel` sends `commands::deliver_injected(session, message, false,
  None)` when seeded; peer paths spelled `remote://<machine>/...`.
- `target_name` reserves `scratch` beside `gongga`/`ptc`; sync never touches it
  (it is not a manifest skill).
- Cleanup: `skill_env::discard` removes the local set root (named by session key)
  plus every cached peer set root, evicts CACHE entries even on failed removal;
  `finish_delete` reports leftovers, never fails the delete. Generations stay
  (shared by fingerprint). A restart leaves peer roots behind (cache is the only
  record) -- stated in the invariant comment.
- Changed deps require `del_channel` + new cell (namespace resets); that is the
  generation-immutable invariant's consequence, documented in SKILL.md.

## Content

- `ship/skills/ptc/SKILL.md`: new "The scratch skill" section.
- `run_code` docstring + regenerated `schema.json`.
- `ship/ship.toml` and `crates/server/ship.toml`: protocol 58 with history lines.

## Verification

- `scripts/ptc_scratch_selftest.sh` (L3): first call seeds + inbox notice, script
  import live, dep change -> new generation after del_channel, del_session removes
  the set root.
- Gates: see `.dev/verify/` rows when run.
