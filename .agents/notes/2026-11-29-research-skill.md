# research skill — what was built, and what it cost to learn

2026-11-29. WIP record. Skill lives in `~/.agents/gongga-agents/skills/research`,
linked into the general bucket as `~/.agents/skills/research`.

## Shape decided with the user

- discovery: arXiv API only. OpenAlex was in the first plan and was removed: the user
  asked who cites what, then decided forward citations are not needed, and backward ones
  are parseable from the paper's own bibliography.
- reading: the author's LaTeX source (`arxiv.org/src/<id>`), not the PDF. Measured on six
  recent cs.AI papers: 6/6 served a gzip source archive. One paper's flatten +
  `pandoc -t markdown` gave 64.7K chars of TeX -> 55.4K of markdown with the author's own
  formula bytes and every macro from `math_commands.tex` expanded, zero leftovers.
- references: parse `.bib`, else `.bbl`, else `thebibliography`. Measured on one paper:
  190 `.bib` entries, 1 with a DOI, 96 with an arXiv id, 94 with neither. A second paper:
  29 references, 13 named an arXiv id.
- resolution: arXiv `ti:"..."` phrase lookup plus a title-overlap gate (>= 0.6). Without
  the gate, a word-AND lookup resolved real references to a balloon-pointing paper and a
  basis-set paper — a wrong paper in the index is worse than an unresolved one.
- scheduling: the user asked for a scheduled server cmd. First shape was
  `schedule(time, days, cmds) -> Schedule` with an int id; the user's verdict was that
  **an id is a path, everywhere** (as `Channel`, `Subscription` and `Skill` are), the cmd
  is `set_schedule`, and it takes `id: path` as its first parameter. A second call on the
  same id states the job rather than adding one — the `set_goal` / `set_session` rule.
  The skill only answers `due(topic)`; the period lives on the server.

## 用户裁决：推理 = inference，不是 reasoning

2026-11-29，测试四个方向时我把 "推理-agent/harness" 读成了 reasoning（思维链），
按 CoT 搜了三篇（PRIOR / Agent-as-a-Verifier / Learning to Reason in Real-Time）并写了
survey——答错了题。用户的原意是 **inference**：推理系统（KV cache、前缀缓存、offload、
掩码、调度）× 长程 agent 负载，样例就是本仓库的 kv-mask。

处理：原 topic 目录改名 `llm-reasoning` 保留（三份 digest 是真的，只是方向不对），
另建 `inference-harness` 重搜。重搜的结果一眼就对：Aggron、TripleKV、
Recompute or Restore、LiveLoRA、LoomKV、FrontierReplay。

**教训**：topic 的名字是用户的话，query 必须从"研究的对象"来写，不能从名字的英文同形词来写。
"推理" 在 ML 系统语境里是 inference；写成 `abs:"reasoning agent"` 就整条线跑到 CoT 去了。

## The bug that cost the most time

`parse_bib`'s outer loop lost its advance line during an edit, so `while True` re-parsed
the first entry forever. It looked like a hang in the parser and was found only by arming
`faulthandler.dump_traceback_later(20, repeat=True)` in the probe script — the stack named
`refs.py` twice, and reading the loop's tail showed `position` was never written.
Rule that came out of it: a `while True` with a search cursor gets its advance line in the
same edit as the loop, and the advance is `position = max(end + 1, match.end())`.

## What is measured, and what is not

- measured: find 1.7s, read 4.9s cold (1.5 MB archive + pandoc), expand 0.1s,
  resolve 3.5s per reference, survey 0.0s. Whole probe run 1.8s warm.
- not measured: the PDF tier. `uv run` is declared in `SKILL.md` and nothing implements
  it; PDF-only submissions land as `status=pdf_only` and say so.
- not measured: a real period firing. That waits on the `schedule` cmd.
