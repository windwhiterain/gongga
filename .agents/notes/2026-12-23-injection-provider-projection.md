# Injection provider projection

Date: 2026-12-23
Branch: `fix/injection-wire-projection`
Session worktree: `.worktrees/projection-ui`

## Problem

Injection rows keep their canonical text unchanged and carry UI render metadata.
The wire item still used the raw canonical text, so the model did not receive the
`<unescape>` projection that the UI drew.

## Root fix

- `wire_item` uses `render.text` for an injected tool result.
- Provider-view construction rebuilds injection wire items from display metadata and
  infers the same render description for older raw channel envelopes, without rewriting
  their stored rows.
- `display.text` stays byte-for-byte unchanged.

## Verification

- `mbx fmt` and `mbx build`: exit 0.
- `mbx fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.

## Status

- [x] Implementation
- [x] Static verification
- [ ] Live provider-content check, commit and merge
