# Keepalive decisions and removal of compatibility fallbacks

## User verdicts

- The keepalive notice must make the default explicit: long context hands off with
  `continue=false` before the cache goes cold and the whole context is read again;
  short context or important unfinished work calls `mute_keep_alive()` and continues.
- No compatibility fallback is allowed.
- Database migration is a separate mechanism and remains; runtime fallback to older
  behavior does not.

## Prompt and content protocol

- Added the shipped `keepalive_notice` template with the explicit decision rule.
- Updated `ship/skills/dreamer/SKILL.md` and its package docstring to match.
- Made `keepalive_notice`, `reference_revision`, `general_parameters`, `resume_mark`,
  and `skill_arguments` required. Removed the keepalive binary fallback.
- Published content commit `68eefae591d6a038fc80184dbfecd05e0f3bc9cc` for the prompt.
- Published content commit `cd7b9859b8e8800be28164ddab738ff784c81d98` for protocol 34.

## Runtime compatibility removed

- Content protocol must match exactly; removed history walk-back and legacy bare-cache
  adoption from `ship.rs`.
- Wire protocol is 7. Removed serde defaults, omitted-Option compatibility, and the
  unknown-event fallback from `protocol/message.rs`.
- Removed old-head `parameters` sending from the agent, Responses, Chat Completions,
  and Anthropic paths. The stored legacy field is never read by request assembly.
- Removed legacy `[tools.bash] max_output_chars`, `[server] key`, `[provider]`,
  `[targets]`, `model`, and `index_change_tolerance` fallbacks.
- Removed client `client.toml` adoption, old sticky-key folding, and old show words.
- Removed old subscription action shapes and the retired mode alias.
- Updated the affected design notes and existing selftests.

## Retained

- Database migrators and idempotent schema repair.
- Cleanup of files and rows older builds left behind.
- Ordinary runtime degradation that is not old-version compatibility, such as UI
  glyph fallback, provider catalog fallback, and file-parser fallback.

## Verification

Build head: `f21bccdaf733dad9c1760c31d521122ea4001887`.

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0, no violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 14 skills passed.
- `bash scripts/ship.sh --check`: exit 0, content/build protocol 34, published.
- `bash scripts/ship_selftest.sh`: exit 0, `PASS · 151s · ship-protocol · f21bccda`.
- `bash scripts/dream_selftest.sh -v`: exit 0, `PASS · dream · 53s · f21bccda`.
- `bash scripts/handoff_selftest.sh`: exit 0, `FAILURES: none`.
- `bash scripts/keepalive_turn_selftest.sh -v`: exit 0,
  `PASS · keepalive-turn · 19s · f21bccda`; newest-timer delta `3524ms`.
- `bash scripts/skill_call_selftest.sh`: exit 0, `PASS · skill-call · 9s · f21bccda`.
- `bash scripts/params_selftest.sh`: exit 0, `verdict 6s f21bccda failures: 0`.

`scripts/content_selftest.sh` was also run and failed before reaching the server: it
still copies `ship/python/*.py`, a layout retired before this change. The current
content declares `skills/harness-python`; this is a pre-existing stale selftest, not a
regression from this work.

No Rust tests were added or changed.
