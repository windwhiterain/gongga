# 2026-11-28 — the mask on the wire is the visible set

User's verdict: `原来的mask是delta，现在把mask改成全量的visible区间`. A masked snapshot
listed the spans a session had hidden — one entry per `memorize`, so the list only ever
described a delta of the tape and the rest of the tape was left to the provider to infer.
It is now the opposite statement: the request says what it keeps in view.

## The shape

```json
{"gongga_memory": {"upto_index": 1200, "view_generation": 9, "visible": [[1, 409], [689, 1200]]}}
```

`visible` is ascending, disjoint, and covers every index through `upto_index`; what is not in
it is exactly what the request hides. `llm::complement` is the one subtraction both sides
read it with, and `MemoryView::gaps` is the same function taken from the other end.

## Block identity left the wire

`masked` carried `memory_id` per block. With geometry only, a masked gap *is* a block, and
the session holds them in the same ascending order, so `note_memory_tokens` attributes a
provider's per-gap measurement by position: `gongga_memory_tokens` is now a list of
counts, one per gap, not `[{memory_id, tokens}]`. The identity that `recall` and the FIFO
need stays in `memory_blocks`, where it already was.

This only holds while two blocks cannot touch: a shared gap would give two blocks one
measurement and swap their sizes. In mask mode the summary artifact between two blocks is
a visible row of its own, so the gaps never merge, and `memory_view` refuses a view whose
gap count disagrees with its block count rather than guessing.

## Diff mode is gone

The user's verdict: `没有diff模式了`. It was the one mode whose masked blocks *were*
adjacent rows, and it was never in SPEC. Removed with it: `CompactMode::Diff`,
`diff_memory_view`, the `plan_read_diff` / `register_written_range` /
`attach_call_reasoning` hooks, `file_ranges` / `file_reads` / `call_memories` /
`call_memory_rows` (the tables are dropped on migrate, so a removed feature leaves no rows
nothing reads), and the `mode` parameters that existed only to branch on it.

> Corrected 2026-11-30: `641e875f` restored `call_memories` and with it dropped the
> `DROP TABLE IF EXISTS call_memory_rows` -- so that table stayed, and its foreign key,
> rewritten to `call_memories_legacy` by the rename, then made every `del_session` fail.
> The drop is back at the top of `migrate`; the failure and the rule are in
> `docs/notes/server-live-compact.md`, "A table of a removed design is dropped, not left
> behind".
`crate::diff` stays: prefix-cache planning still diffs a range against its base.

## Observed

- `cargo build` — no errors, no new warnings (`mask-visible`, off `9beb907a`).
- `cargo test -p gongga-server --lib` — 43 passed, 1 failed:
  `memory::tests::a_stated_capacity_refusal_counts`. That assertion is pre-existing:
  `capacity_refusal` has no `too many queued requests` word and neither it nor
  `memory_tests.rs` is touched by this change (`git diff -U0 … | grep -i capacity` → nothing).
  Left as it is; it is a spec question, not this change's.

## Observed on the rig

Both ends changed together: harness `93fb6aff`, provider `b9a3008` on
`gongga/2b-serving`. `masks_prefix_probe.py` (blocks 8 then 12, VISIBLE=4), rig service
restarted on the new provider:

```
blocks=8  input=2502  prefill #new 2048+454  #cached 0     ttft 0.38s
blocks=12 input=3699  prefill #new 1201      #cached 2498  ttft 0.22s
```

The second request cached 2498 of the previous tape's 2502 tokens and re-prefilled only
the block it added. Those two lines are byte-identical to what the **pre-change** parser
produced on the same probe (stashed, restarted, same payload with both fields stated), so
the wire change moves nothing the cache sees: same token counts, same cached prefix, same
ttft.

`_gaps` alone was checked against the rig's own interpreter first:
`[(1,409),(689,1200)] → [(410,688)]`, `[] → []` at upto 0, `[(5,10)] → [(1,4)]` at upto 10.

## Found while verifying: a pool leak that predates this change

At blocks=16 the probe died with `pool memory leak detected! [full] total=23323,
available=20772, evictable=3001, protected=0` — 450 slots counted twice. It reproduced
identically on the pre-change code, so it was not this change's; it is the handoff's open
item 2. **Root-caused and fixed the same day**: a split moved a node's start while keeping
its id, `gongga_keys` fell back to the request's own mask for those positions, and the
insert published the first node's slots a second time. See
`@file(.agents/notes/2026-11-28-a-split-moved-the-node-and-the-key-followed.md)` (rig
`4df988a`).

The probe corpus in `~/kv-mask/exp/2b-rig/` now builds its payload through `rigview.visible`
so every probe states the same geometry; a stale probe that still sends `masked` fails
loudly in `_parse_view` rather than masking the wrong rows.

## Not yet observed

The real bench's TTFT and the 2B's collapse count (handoff items 1 and 3) — both were
never started this round.
