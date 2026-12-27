# History outline — implemented (feature/history-outline)

Session `history_outline`, worktree `.worktrees/history-outline`.

## Requirement (user, 2026-12-27)

The history gets an outline; clicking a node jumps to it. A node is a turn's final
answer. The user can mark key nodes; key nodes are listed separately in an additional
area.

## Verdicts (user, 2026-12-27)

1. Key marks live in the client (`client.toml`), not a server table.
2. Everything else as proposed: per-window right sub-pane, key section on top of the
   outline pane, SPEC amendment, one L3 selftest script.

## Design

`docs/notes/history-outline.md` is the reference. Summary: no new table and no
migration — the `turn_end` record carries `turn` + `answer_index`; `ls_outline` reads
the records by the event log's kind seek; the client fetches once per connection and
appends on turn end; marks are `client.toml` per session and transcript row; a jump is
a `Replace` fill plus a placement. Wire protocol 11, ship protocol 53 (content commit
`03ad427`, published to the content repo's `main`).

## Rejected

- A server `outline` table + `set_outline_mark` server command (the first proposal):
  the user chose client-side marks; the nodes then needed no table at all, because the
  `turn_end` record already stores the answer and only lacked its row.
- Backfilling pre-outline turns: a record that states no answer row is no node; nothing
  invents a row for it (no compatibility fallback).
