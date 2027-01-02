# The live home now runs the read-page build

2026-12-26, session `cap`. Main was `93c84514` (includes `40749824`, the read page
cut to lines, and `a952f014` from `fix/exec-args-existing-channel`).

## What was done

- Worktree `.worktrees/live-read-page` (detached at `93c84514`) was the checkout
  `evolve` built and staged from; it is kept because the successor runs from its
  `.dev/evolve-20261226-112610/`.
- `evolve stage` (`parts: ["server"]`, stamp `20261226-112610`): `cargo build`
  finished, build `93c845145284`.
- `evolve swap 20261226-112610`: old server pid 75040 stopped at 11:29:54 UTC;
  successor pid 78380 runs
  `C:/resource/gongga/.worktrees/live-read-page/.dev/evolve-20261226-112610/gongga-server.exe`
  on `127.0.0.1:49393` (the `--bind 127.0.0.1:9700` argv is kept).
  `resuming turns left pending by the last run resumed=3` (sessions
  `agent-animation/benchmark`, `cap`, `web fetch`).

## Note for the next person

The successor logs to
`.worktrees/live-read-page/.dev/evolve-20261226-112610-launch.log`; the home's
`server.log` ends at the old server's stop line. That was this handover's
behavior; `e7bc15ac` makes the next handover append to `<home>/server.log`
(`2026-12-26-evolve-friction-fixes.md`).
