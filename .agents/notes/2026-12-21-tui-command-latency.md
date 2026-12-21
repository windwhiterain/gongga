# TUI command latency

Status: repaired and verified.

Observed on the live `fc0d78a-dirty` server on 2026-12-21:

- A first `send_message` was accepted in `40.5778ms`; `new_session` took `109.2018ms`.
- The server ran 1305 `get_trajectory` commands during 08:17, with one command waiting `6.0771171s` behind earlier work.
- Ordinary trajectory reads took 32–70ms. Every dispatch rebuilds the command catalog, repeatedly scanning skill directories and warning about absent schemas.
- The connection receive loop awaits each broadcast event send before reading another command, so event traffic can delay command intake.

Scope:

1. Reproduce the repeated trajectory reads with the current source in an isolated home.
2. Cache the command catalog until an input that can change it changes.
3. Decouple event forwarding from command intake without changing event ordering or acknowledgment semantics.
4. Verify with real processes and record command acceptance latency, request counts, exit codes, and the build SHA.

The merged `fix/trajectory-join` work is already in `main`; do not duplicate it. The live server predates that merge and must be replaced only through the normal bundle/server lifecycle.

## Root cause and repair

The first `set_session` stores its command rows at reserved transcript indexes 6
and 7. Head rows 1–5 do not exist until the first model request. The TUI asked for
1–5 once per frame while they were absent. A real ConPTY baseline produced 25
`get_trajectory` calls in about 0.9 seconds; tracing showed the first answer was
only rows 6–7 and every following answer for 1–5 was empty.

`Window::stalled` now remembers an empty `(range, transcript end)` question. The
same question is not repeated until a range announcement says rows were written or
the transcript end changes. Native dispatch validates against a cached native
catalog; only `set_session` and `new_session` build their remote-aware schema.

Verification before the final gates: the same real TUI scenario dropped from 25
trajectory reads to 3, `send_message` took 4.863ms, and the final frame retained
the head, prompt, acknowledgement and streamed answer. The regression script is
`scripts/command_latency_selftest.sh`.
