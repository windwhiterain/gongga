# 2026-11-29 — the 2B passed: sympy__sympy-12419, solved

`rig-lan/minicpm5-2b` wrote a 733-byte patch of its own and the judge passed it:

```
{"instance": "sympy__sympy-12419", "passed": 1, "total": 1, "solved": true,
 "tests": {"test_Identity": {"passed": true, "tail": ["1 passed, 5 warnings in 0.08s"]}}}
```

```diff
@@ -476,6 +476,12 @@ def conjugate(self):
     def _entry(self, i, j):
+        from sympy.core.symbol import Symbol
+        if isinstance(i, Symbol) or isinstance(j, Symbol):
+            return MatrixElement(self, i, j)
         if i == j:
```

The gold patch returns `KroneckerDelta(i, j)`; the model's returns a symbolic
`MatrixElement`. Both pass. 53 tool calls, 787 s, peak tape **39 884** against a
23 323-token pool (+71 %), peak visible 17 987 under the 20 000 ceiling.

## What had to be removed, in the order they blocked

Each was measured before it was changed, and each had a number that named it.

1. **The resume bound counted a turn's hiccups, not silence** (`3cd4b957`). Three
   reasoning-only half-steps ended a turn even when separated by steps that ran
   tools: home-33357 died at step 18 right after reading `Identity._entry`.
2. **A model call could not reach every command** (`28fea163`). `run_now` refused
   any cmd whose row said `offered = false` — `del_channel` among them — so a turn
   whose shell was stuck behind a program it started had no way out. L3:
   `.dev/probe/gate_probe.sh`.
3. **`exec` refused a channel its own words would have started** (`d03e1557`). The
   `bash` tool passes `bin` + `args` every call, so its own channel could be neither
   read nor ended. L3: `.dev/probe/exec_attach_probe.sh`.
4. **`bash` was a shipped row and should not be** (`ship 369dc03`). It exists for a
   measured 2B failure (33 malformed `exec` calls); an agent loses the `id` that
   names a channel by having it. Content now offers `exec`; the bench injects the
   row from `.dev/probe/bash-row.toml`.
5. **The visible limit left no room for the answer** (`45f2c8ed`). Masking aimed at
   the provider's ceiling itself, so the request that reached it was refused:
   `unmasked input 20022 plus requested output 4096 exceeds 20000`.
6. **A round's block ended at the call row** (`1a91a010`). 0 of 54 028 characters of
   tool results and 0 of 95 685 of reasoning were inside any block, so masking freed
   the thought and left the fact, and the floor `max(limit/2, still visible)` ratcheted
   up to the ceiling. Now a round is two blocks sharing its call key — the result row,
   and the reasoning after it — with the `tool_call` row left visible as the separator.
   The unique key had to name the block (`call_index, start_index`), which SQLite cannot
   alter, so an older table is set aside, recreated, refilled with its ids, and the
   unmasked count recomputed.
7. **The rig could not evict a tape past its pool** (`rig 64b6ad4`, on
   `gongga/2b-serving`). The eviction walk offers leaves only (`components/full.py:209`),
   and one chain has one leaf that belongs to the request asking for room. Added:
   offload the requesting session's masked blocks on shortfall — split only at the two
   boundaries of the span being offloaded, host-backed before the free, repeatable per
   request — so `evictable=0` stops being a wall. Measured `freed=77`, `freed=636`, and
   a 30 k prefix served against a 23 k pool.

## Two mistakes of mine worth keeping

- **`upto_index` counts transcript rows, not tokens.** Clamping token positions by it
  collapsed the offload range to 81 and every span fell outside; the view files settle
  it (`drops` reach 20 610, `upto_index` 85).
- **`_split_node` lives on the tree core**, not on the cache wrapper the offload method
  sits on. The first version raised on its first victim and freed nothing, silently.

## What is not explained

The rig still pays a full re-prefill when the freed rows are needed again
(`#cached-token: 0` on some steps, `#cached-token: 31325` on others): freeing rows a
later request reads costs the prefill that put them there. The load half exists
(`host_selection` → `sparse_prefix`) but the offload does not always leave a host row
the load can find. That is a performance defect now, not a blocker.
