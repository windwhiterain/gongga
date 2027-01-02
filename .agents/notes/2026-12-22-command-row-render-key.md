# Command rows keep one render object per transcript index

Date: 2026-12-22
Branch: `fix/cmd-row-render-key`

## Problem

`01b29d15` persisted a local connection command id as `call_id=cmd:{id}` on both
stored command rows. The client used that reusable id for TUI render keys, while
`4b25c5f0` made the TUI retire completed keys. Three command pairs with `cmd:1`
therefore collapsed after the first, but `Window::held` still advanced over their
transcript indexes.

## Invariant

One transcript index renders exactly one object, in `Window::held` order. A stored
command call opens no result placeholder. Provider tool calls keep call-id pairing.

## Fix

- Stored command keys are `c:cmd-row:{index}` and `t:cmd-row:{index}`.
- Command calls bypass provider call tracking, running state, and placeholders.
- Command results use their own transcript index and do not touch provider running
  state.
- The TUI recognizes index-keyed command results when sealing and starts no result
  clock for a stored command call.

## Evidence

- Real temporary-home server plus real client: three independent CLI connections
  produced `cmd:1` pairs at sqlite indexes 6/7, 8/9, and 10/11.
- Client render keys were `c:cmd-row:{6,8,10}` and `t:cmd-row:{7,9,11}`; no
  `t:cmd:1` running placeholder was emitted.
- Real TUI replay showed all three command/result pairs in its final frame.
- Probe: `.dev/verify/cmd_row_render_key_probe.py` (temporary verification only).
- Existing client/TUI tests: 5 + 10 passed.
- Existing real-TUI tool cases: 3 passed, 0 failures.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `UV_OFFLINE=1 bash scripts/ship.sh --check`: exit 0, protocol 37 on both sides.
  The online form first failed twice because PyPI was unreachable; offline uv cache
  resolved the same check without network access.
