## A low-protocol server resets a high-protocol checkout to its own protocol

The user's verdict (2026-12-28): a low-protocol server that meets a high-protocol git
based config must be able to reset to the newest commit at the same protocol.

SPEC `## Git Managed Config` already says "auto choose the latest commit at the exact
same protocol", and the content's own `ship.toml` comments describe walking back ("it
must keep the last content that speaks N"). The `hold` added on 2026-12-28 stopped at
the tree it had and refused when the tree itself spoke another protocol -- which is
what left the old build unable to start after the 52->53 incident
(`.agents/notes/2026-12-27-ship-bump-delivery-order.md`).

Now:

- `ship::update` inspects the fetched official tip. A tip at this build's protocol is
  adopted as before (fast-forward `main`, rebase `local`, settle, tidy).
- A tip at another protocol walks the tip's first-parent history back to the newest
  commit whose `ship.toml` speaks this build's protocol (`newest_at`), resets the
  official branch to it (`Fork::align_official`), and settles the tree there.
- A personal branch that speaks this build's protocol wins: it is the home's content
  and is read as it stands (the personal-revert case of the incident).
- A history with no commit at this protocol is the exact-mismatch refusal: no start on
  content this build cannot read.
- `HeldContent` and the `held` answer of `update_ship` are gone.

Verified: `scripts/ship_selftest.sh` (reset scenario asserts the official branch is
reset to the newest same-protocol commit and the checkout is on `main` again; personal
branch scenario stays), `scripts/server_dry_run_selftest.sh`, plus the usual gates.
`scripts/evolve_cross_protocol_selftest.sh` scenario 4 was updated to the new answer
(needs `GONGGA_OLD_BIN`, not run here).
