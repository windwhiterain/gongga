# Ship protocol bump delivery order — incident and verdict (2026-12-27)

## What happened

The history-outline feature raised the content protocol 52→53 (the gongga skill
publishes `ls_outline`; precedent #44 requires the bump). The content commit was
published to the content repo's `main` while the build that reads 53 was still on a
feature worktree, not yet swapped in. The live home's automatic fetch pulled 53 under
the running old build (reads 52); the old server then refused to start on the 53 tree.
The user reverted the content commit on the home's `local` branch to recover — a
correct self-defense.

The first `evolve swap` then failed at the successor dry-run (home tree speaks 52,
build reads 53) — the guard worked. After restoring the home tree to 53 (a
revert-of-the-revert on `local`, keeping the machine's personal config commits), the
second swap passed the dry-run and spawned the successor, but the UI handoff never
produced a receipt: the owner TUI exited before confirmation (the user restarted the
window amid error spam). The guard aborted without cancelling the old server. The
window, already handed to the protocol-11 client, then faced the still-protocol-10
server: the client's documented "report wire protocol mismatch and keep retrying"
loop is what the user saw as error spam. The user rebuilt the main checkout (now
containing the merged feature) and restarted; everything became 11/53 and consistent.

## Verdicts (user)

- The revert was justified: publishing content ahead of the build that reads it broke
  the main checkout's server. "ship 不是自动升版本的吗" — the bump is a deliberate
  paired edit, and its delivery must be coordinated, not content-first.
- The feature itself is wanted; the restart brought it live.

## Rules reaffirmed

- AGENTS: "不用'先发哪个'的人工顺序当机制；合并 ≠ 上线，两边各查一次"; ship.toml #18:
  "The harness that reads the key ships first, and this number is raised in the commit
  before the row that needs it."
- A protocol-bump content commit must not sit on the content `main` while old builds
  still fetch that home. Land the build side, stage, and publish the content bump as
  part of the swap window (restore/settle the home tree to the new protocol immediately
  before `swap`, with no old-build restart in between), or coordinate a quiet window.
- The home's `local` branch carries the reader's personal commits; the server's settle
  rebases them onto the fetched tip. A revert there is the reader's work — never
  discard it; a revert-of-the-revert is the additive restore.

## Proposals (not implemented)

- The client's cross-protocol mismatch retry currently surfaces a notification per
  retry; during an interrupted handoff this becomes a storm. Consider backoff or a
  single persistent status line while the protocol mismatch persists.
- `evolve swap` could refuse early when the owner window is mid-handoff and the
  protocol differs, or sequence the server cancel before the client faces the old
  server, so the mismatch window is bounded by design rather than by the receipt race.
- Check disk headroom before the home snapshot: the disk was at 94–95% during this
  work (yesterday's client.log shows a disk-full write storm from an earlier event;
  today's spam was the mismatch loop, not disk).

## Evidence

- Home ship reflog: rebase onto 03ad427 at 22:22 +0800; user revert 30d4590 at 22:54;
  restore 257db79 at 23:10.
- `.dev/evolve-20261227-150401-dry-run.log`: "dry run ok" at 15:11:33Z; no receipt file
  was ever written; swap notice: "TUI owner pid 51540 exited before the
  server,client,ui handoff was confirmed; not cancelling the server".
- `tui-panic.log` (12-26) and the disk-full `client.log` (12-26) predate this evolve;
  both were ruled out as today's cause.
- Main checkout binaries rebuilt 23:13 +0800 (post-merge b4a52f74); server.log serves
  normally afterwards; the feature is live in the restarted window.
