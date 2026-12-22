# Session skill import — plan (awaiting approval)

Session `session_skill`, base `0673c99d`. Requirement (user, 2026-12-22): besides the
skill set a harness instance fixes, a session must be able to import a skill at any path
into its own session skill namespace.

## What exists (read, not guessed)

- One walk `tools::skill::installed_in(space, cwd)` reads three layers: project
  (`<cwd>/.agents/skills`, may be a peer's), harness (`<home>/ship/skills`), general
  (`~/.agents/skills`). Precedence = first read wins (`Bucket::ALL`).
- Doors sharing that walk: `ls_skill` / `list_skills` / `skill_command` (commands.rs
  4223-4400), `@skill(...)` expansion (meta.rs 377, 563), monitor.rs 453.
- The instance command catalog (`skill_commands::rows`, `roots(None)`) carries
  harness+general package functions only. Project skills already have no catalog rows:
  they are discovered by `ls_skill` and called by `Cmd.skill`. Session imports can follow
  exactly that pattern — no per-session catalog, no global pollution.
- `extensions.rs` Registry::load reads harness+machine only for `session_config` fields;
  an import must not add SessionConfig fields (invariant already written there).
- `skill_command` runs the package on this machine on the plain path (remote prefix
  stripped); body/listing read through the path machine's space. Existing convention.
- Session state lives in the sqlite `sessions` row; a session change delta is that one
  row (SPEC `## Server Client Connection`). Wire shape: `protocol::SessionInfo`.

## Proposed design

1. Fourth layer `session`, fed by explicit imports, precedence
   session > project > harness > general. An import shadows an installed name in that
   session only; other sessions untouched. That is the namespace semantics.
2. Native cmds (SPEC amendment, needs permission):
   ```python
   fn import_skill(path: path, name: optional[str] = none, session: Session = caller())
     # path is a skill directory (holds SKILL.md), any path spelling incl. remote://.
     # name defaults to the header's name, else the directory's own.
     # A second import of the same name states it again (replaces the path).
   fn del_skill(name: str, session: Session = caller())
   ```
3. Storage: `sessions` row gains a `skills` JSON column (list of {name, path}); the
   existing session-row delta carries it — everything stores and sends, no new event
   type. `SessionInfo` gains the field (additive wire change; server+client built here).
4. One walk stays one walk: `installed_in` takes the session's imports and reads them as
   the first layer, bucket word `session`; every door above passes them. `ls_skill
   session` lists imports by the existing bucket filter.
5. Import validation: SKILL.md readable through that machine's space. A non-package
   import is accepted and refused at call time with the existing one-sentence refusal
   (same rule as the project bucket — one form, one door).
6. Lifecycle: `del_session` takes the imports; `clone_session` copies them; restart reads
   the rows. No fs watching: bodies are read on demand like any skill's.
7. Ship: self-control schema docs gain the two cmds; protocol one notch both sides
   (new content documents cmds an old build lacks).
8. Execution of a remote-spelled import follows the existing convention (runs here on
   the plain path); no special case added.

## Choices put to the user

- A. Collision: session-first shadow (recommended: lets one session trial a modified
  harness skill) vs refuse a name an installed layer holds (no surprise, but no override).
- B. Optional `name` alias (recommended: two same-named skills from different paths can
  coexist in one session) vs always the header name.
- C. Permission for `scripts/session_skill_selftest.sh` (real-process L3, temp home,
  scenario table) and for the SPEC amendment wording above.

## Verification plan (after approval)

Worktree `.worktrees/session-skill-import`, branch `feature/session-skill-import`.
Selftest scenarios: import → ls_skill session row → Cmd.skill call runs the package →
shadow a harness name in one session only → del_skill → del_session cleanup → restart
persistence. Standard gates per AGENTS.md; results to `.dev/verify/<sha>-session-skill.json`.

## Outcome (2026-12-22)

Approved by user ("好"). Implemented as designed; `PASS · session-skill · 33s · 5da13d59`
(scripts/session_skill_selftest.sh, 17 scenarios on real processes, exit=0).

Deviations from the plan, both within the approved design:
- Protocol is **39**, not 38: another session published 38 (HTTP cmds / PTC) mid-work;
  both ship.toml files rebased and bumped together, content published as 444cc79.
- The command docs live in the **skill** skill (where `ls_skill` is documented), not
  self-control: the namespace doc is their subject. self-control unchanged.
- The published-row observation is the sqlite `sessions.skills` row: `ls_session` is a
  slim projection without `state`, and the CLI cmd route carries no greeting; the delta
  rides `publish_sessions`, the one door every session-row change goes through.

Notes for the next agent:
- The watchdog is the server's PARENT and restarts a killed server: a clean stop takes
  the watchdog's tree first (`kill_home` in the selftest), by pid, never by name.
- The CLI carries string answers escaped inside its JSON envelope; list checks unescape.
- A fresh test home's copied `ship/.git` file points at a gitdir that does not exist
  there; `GONGGA_SHIP_URL=<home>/ship` lets the migrator fetch read the checkout's files.