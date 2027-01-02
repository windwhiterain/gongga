# Non-persistent channel exit

Date: 2026-12-23  
Branch: `fix/nonpersistent-end`

## Decision

`persistent = false` now means the channel is one-shot. A non-persistent channel
is stopped and removed when its command reports an exit status or its `until`
marker matches. Timeout, cancellation and an arriving message still leave it
running for a later poll. `persistent = true` remains the explicit opt-in for a
channel that survives command exit.

The server calls `stop_after_end` from both `exec` and `input_channel`. On
Windows the relay now terminates its closed job object on `kill`, so a descendant
that inherited stdout/stderr cannot keep the pump alive after the direct child
has ended.

Content protocol moves from 41 to 42 because content 41 teaches the older
match-only lifetime.

## Verification

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/ship.sh --check`: exit 0, protocol 42 on both sides.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- Targeted real-process probe: exit 0. A non-persistent interactive shell ran a
  command that spawned a background Python child, returned `exit=0`, and the
  probe observed child pid 70264 gone and the channel row removed. A persistent
  control channel remained after the same kind of command exit.
- Published ship commit: `18fcdb302e15b1de14d0d1710f07293691499378`.

The full `channel_selftest.sh` was not rerun after the user asked to stop broad
selftest runs. Its CLI startup was repaired to read `server.http` and dial the
HTTP door before continuing; the previous run passed the UDP port as HTTP and
produced only cascading connection failures.
