# llm-benchmark reading batch (2026-12-04)

Session `research/dispatch/llm-benchmark`, harness `c6fd26fef0d0`.

Verdicts, in work-list order. Verified in `~/.agents/research/llm-benchmark/index.db`:
3 rows `digested`, 3 rows `skipped`, 3 total digests in index.

| arxiv id | verdict | basis |
| --- | --- | --- |
| 2612.04935 PingParty | digest | two-world real-time embodied-team benchmark; built from scratch against contamination |
| 2612.04896 PAT | skip | VLA training method; evaluates on borrowed public suites |
| 2612.04849 EWC-IA3 | skip | continual PEFT method; standard class-incremental splits |
| 2612.04831 LongMemOS | digest | recomputable scoring protocol + aggregation-sensitivity audit |
| 2612.04824 CausalTrustBench | digest | matched counterfactual item construction, measured ground truth |
| 2612.04775 PsyCogSim | skip | `pdf_only`, no extractable text |

## Headline numbers recorded

- PingParty: 12,555 episodes / 31 grids / 3.44M requests / 341 h; 665 Raid encounters;
  best cell C-FL^r 55.6% vs C-RT^r 0.0-3.0%; Raid-10 Jev 35/150 vs chat 26/150;
  split-clue first pull 98/147 (66.7%) vs 30% floor.
- LongMemOS: 10,957 evaluations; MemoryAgentBench 63.6652%-75.9210% across five
  aggregation formulas on the same 2,071 items.
- CausalTrustBench: 800 episodes from 200 base tasks; TCE 0.024 (oracle rule) vs
  0.068 (outcome-only); regret 0.050 -> 0.029.

## Judgement calls worth revisiting

PAT (2612.04896) was the one borderline skip: its task generator de-duplicates scenes
against RoboLab/RoboVoLo and evaluates on seed-held-out RoboLab-Gen-243/729. It was
skipped because the generator exists to make training episodes, and the paper's
contribution is the training recipe, not a measurement instrument.

## Notes

- No arXiv calls were made (`find`/`round`/`daily`/`read`/`expand` untouched).
- Every number above appears literally in the corresponding paper.md.
