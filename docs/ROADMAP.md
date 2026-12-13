# Solana Trading God — Combined Roadmap, 2026-12-14

Author: Suraj Singh. Paper-only. 0 live orders. Autonomous training loop stands:
never ask whether to train the next version — train, merge, paper-test, change
data/objective, train next. This roadmap adds the missing piece the providers
converged on: **automate experimentation, not acceptance.**

## Where we actually are (verified state, 2026-12-14 ~01:31 IST)

- Base `google/gemma-4-12B-it`, QLoRA r64/alpha128, free Kaggle T4, sequential
  accounts one by one never parallel, probe capacity first.
- v14: 19,911 rows, train push on lane3 (probe allocated T4x2 ~01:04 IST).
- v15: 22,306 rows ready — cleaned base + identity + numeric drills + 2,061
  teacher rows. Labels are **deterministic** (LONG only trend + forward 60m
  >0.63% = 0.53% round-trip + 0.10% slippage); teachers wrote reasoning for
  those labels, they did not label. Oct–Nov 2026 holdout untouched.
- Self-audit (200 snapshots, labels hidden): Inception mercury-2 balanced acc
  0.7979, LONG recall 0.616, precision 0.968, numeric fidelity 0.9895; Agnes
  0.55 / recall 0.10 (over-FLAT); Cohere rate-exhausted.
- Desk: 0/19 strategy survivors ever, 446-row trial ledger, frozen gates
  (DSR>0.95, PBO<0.35, permutation, walk-forward, 2x cost stress), pilot
  unfunded, consistent-profit criteria unmet.
- Planning query this night: 8 of 10 provider routes answered (Inception,
  Agnes, Gemini minted, Gemini main, Cline gpt-6.3-astra, OpenRouter free
  recursive/flint-v1.1, BeatAPI hy4-flash-free, bansos claude-fable-5.2);
  Cohere HTTP 429, Packet HTTP 502. Appendix summarises each.

## What all providers agreed on (the signal)

1. **Classification accuracy is not profitability.** Balanced accuracy can rise
   while net paper expectancy stays negative after 0.53% costs. Primary
   objective must become expected net return; LONG/FLAT accuracy is a
   diagnostic. (Cline, BeatAPI, bansos, Agnes, Gemini-main, Inception.)
2. **A dumb baseline ladder is missing and mandatory.** Always-FLAT,
   always-LONG, deterministic trend rule, logistic regression, gradient-boosted
   trees (LightGBM/CatBoost) on the same snapshot features, Inception-as-auditor
   0.7979. If Gemma cannot beat logistic/GBM economically, the LLM adds
   reasoning, not edge. (Inception, Agnes, both Geminis, Cline, BeatAPI.)
3. **Holdout discipline.** Oct–Nov holdout is one-shot, never a debugging set;
   purge overlapping 60m label windows across splits; adaptive iteration
   against the same validation quietly converts it into training information
   (446 ledger rows = selection bias is real). (Cline, BeatAPI, Inception.)
4. **Teacher rows are auxiliary, provenance-tagged, ablated** — never truth.
   Inception primary; Agnes only as conservative disagreement detector;
   Cohere when recovered; no bulk relabelling from rate-limited APIs.
5. **Regime/cost awareness.** Fixed 0.63% hurdle in low-vol regimes makes LONG
   mechanically hard; evaluate per-regime (ATR/Bollinger), consider
   confidence/abstain output and meta-labelling (rule proposes, model
   accepts/rejects, default FLAT). (Agnes, bansos, BeatAPI, Gemini-main.)
6. **Serving guardrails when inference comes:** schema-constrained output,
   deterministic decoding, cited-number verification against snapshot,
   automatic FLAT on malformed/stale input, full decision logging. (Cline.)

## Disagreements — and our ruling

- **"Stop training / remove teacher rows / don't train v15 yet"** (Agnes,
  Gemini-minted) vs **"finish v14, run v15 identical hyperparams"** (Cline,
  BeatAPI, Gemini-main). Ruling: Suraj's autonomous loop stands — v14/v15
  train. But the ablation they want is adopted as v16 design (below), and
  baselines run on CPU in parallel so no GPU time is wasted either way.
  Several providers also wrongly assumed teachers generated the labels; they
  generated reasoning for deterministic labels, so "label contamination" is
  weaker than claimed — still ablate it, don't assume it.
- **Parallel Kaggle lanes by role** (both Geminis) — REJECTED. Suraj policy:
  sequential one by one, never parallel. CPU baselines/audits fill the gaps.
- **Shorts / binary blindness** (Gemini-main) — REJECTED. Mandate is spot
  long/flat only; no leverage/shorts/perps.
- **Kill thresholds invented by providers** (Sharpe<1.0, precision>0.85,
  bal-acc<0.75) — REJECTED as gates. Frozen gates + consistent-profit criteria
  remain the only acceptance standard; provider numbers are diagnostics.
- **Inception's errors** (holdout = 22,306 rows; DSR/PBO redefined; "diffusion
  LLM") and **bansos always-FLAT DSR=1.0** — disregarded; deterministic code
  owns all metrics.
- **OpenRouter free** returned chain-of-thought planning text, not a finished
  plan — lowest weight; its usable points (provenance, one-shot holdout)
  already covered by stronger providers.

## Roadmap

### NOW — next 7 days
1. v14 train → adapter download/verify/Drive → merge → Oct–Nov holdout probe
   (200 rows) + paper test vs 0.53% hurdle. Done = log GPU+rows+steps,
   TRAIN_DONE, holdout confusion matrix from code.
2. v15 kernel fix (EXPECTED_ROWS=22306, LONG regex) → train immediately after
   v14 terminal, same lane sequence. Done = same verification chain.
3. **Baseline ladder on CPU (new, parallel, no GPU):** always-FLAT/LONG,
   deterministic rule, logistic regression, LightGBM on identical snapshot
   features, purged splits, natural prevalence + balanced diagnostic.
   Done = one table, net expectancy after costs + bal-acc, code-computed.
4. Evaluation harness frozen in code: baselines, cost stress 2x, bootstrap
   (time-block), regime split, numeric-fidelity checker. Every candidate,
   same harness, no edits between candidates.
5. Probe-all-models kernel once lane frees (v7–v12 + Gemma adapters);
   Qwen4 Strata smoke once, between trainings. Done = tok/s, VRAM, snapshot
   answer recorded; stop session immediately.

### NEXT — next month
1. **v16 = controlled ablation, one variable at a time:** (a) deterministic
   only, (b) +teacher rows, (c) teacher down-weighted; upweight
   moderate-trend LONGs (audit miss zone ~+0.6%/ATR ~0.13%); flat-range FLAT
   stays heavy. Identical hyperparams. Done = ablation table vs baseline ladder.
2. **Objective upgrade:** calibrated probability / expected-net-return head
   alongside LONG/FLAT; confidence threshold = abstain (FLAT) below it.
   Compare classification vs regression vs meta-labeler economically.
3. Teacher cadence: Inception weekly blind audit (200), Agnes disagreement
   sample, Cohere only when quota recovered; provenance on every row.
4. Inference serving (paper): schema output, number-cite verification,
   auto-FLAT on malformed/stale, decision log with model/version/snapshot.
5. Dune: only when Suraj supplies key via secure entry; on-chain slice then
   joins as feature ablation, not before.

### LATER — quarter
1. Forward paper test of the single best frozen candidate, pre-registered
   duration/sample, vs frozen gates + consistent-profit criteria
   (≥2 weeks, ≥30 closed trades, net positive after costs, WF degradation
   ≥0.5, no trade >25% of profit, max DD <15%).
2. Walk-forward rolling retrain evaluation; regime-conditional adapters only
   if regime split shows real divergence in harness results.
3. Drift/calibration monitoring; retire hypothesis lines that fail gates —
   change objective/data, not just dataset size.
4. Live anything: only on Suraj's separate word after gates pass. Not planned,
   not implied.

## Resource plan
- Kaggle: sequential lanes, probe-first, ~45% controlled training / 25%
  inference+eval / 20% ablations / 10% probes+recovery (Cline split, adopted).
  CPU kernels for baselines/data prep/audit scoring — free, parallel-safe.
- Colab: opportunistic only (503-prone); never critical path.
- Teachers: Inception primary (audit+reasoning), Agnes disagreement, Gemini
  minted/main secondary, Cline for planning/second opinion (numeric invention
  — never bulk rows), BeatAPI/OpenRouter small samples, bansos when up,
  Cohere after recovery. 2 keys parallel, courtesy rate.
- Audit: automated checks every run; blind 200-audit per frozen candidate;
  economic review monthly. No re-audit after seeing results.

## Risks
- Signal may simply not exist at 60m/0.63% — 0/19 desk record says respect
  that; baseline ladder is the honest test.
- Adaptive overfitting via autonomous loop — mitigated by frozen harness,
  one-shot holdout, ledger discipline.
- Free-tier fragility (Kaggle queue, Colab 503, teacher 429s) — sequential
  fallback + CPU work keeps progress non-zero.
- Teacher bias in reasoning rows — ablation v16 measures it instead of debating it.

## Boldest tests worth running (provider ideas, adopted)
1. **Remove the LLM from the decision** (Cline): tabular model decides,
   Gemma explains/verifies. Head-to-head vs end-to-end Gemma.
2. **Meta-labeler** (BeatAPI): rule proposes LONG, model accepts/rejects,
   default FLAT.
3. **Confidence/abstain** (Agnes): trade only top-confidence trend regime.
4. **Adversarial critic** (Gemini-minted): later, only if a candidate shows
   real expectancy worth defending.

---
## Appendix — provider contributions (2026-12-14 ~01:36 IST, same brief, 2 keys parallel)

Failures exact: Cohere north-mini-code-1.0 HTTP 429 (rate exhausted);
Packet minimaxai-minimax-m3-1-flash HTTP 502. First-pass transport errors
(Inception/Cohere RemoteDisconnected, Cline/OpenRouter/Packet IncompleteRead)
retried via curl; Cline wrapper `{"data":{...}}` parsed on third attempt.

### Inception mercury-2 (7.9s)
Critique: label-rule overfit (model reproduces deterministic rule, precision
0.968/recall 0.616 symptom), insufficient OOS validation, resource bottleneck.
Roadmap: freeze v15, second blind holdout, rule baseline now; logistic
regression + bootstrap superiority next; scale only if genuine edge, cost-stress
labels, pre-registered plan. Kill if lower CI bal-acc ≤ rule baseline.
(Errors disregarded: holdout row count, DSR/PBO definitions.)

### Agnes agnes-3.0-flash (8.9s)
Critique: static 0.63% hurdle ignores regime, teacher bias, QLoRA inefficiency
+ blind autonomous retraining. Roadmap: remove teacher rows, logistic baseline
before v15; regime-adaptive hurdle via ATR, walk-forward; Dune/proxy liquidity,
Qwen4 inference test. Kill: DD>15%, 2x-cost unprofitable, Diebold-Mariano p>0.05.
Bold: confidence score, trade only >0.95 in trend regime.

### Gemini minted gemini-3.1-flash-lite (16.2s)
Critique: precision trap/over-conservative, distillation bias, infra fragility.
Roadmap: stop training, SHAP feature importance; teachers generate reasoning
not labels; regime-switching heads, pivot to volatility prediction if no edge.
Kill: holdout Sharpe<1.0 or loses to EMA crossover / Random Forest. Bold:
adversarial critic model. (Parallel-lane suggestion rejected by policy.)

### Gemini main gemini-3-flash-preview (19.2s)
Critique: teacher-student ceiling, binary blindness (no shorts — rejected by
mandate), 60m window narrow vs hurdle. Roadmap: finish v15, numeric-fidelity
extraction check; Qwen4 zero-shot vs Gemma, walk-forward weekly; regime
adapters, dynamic hurdle. Kill gates proposed (bal-acc<0.75, precision) —
diagnostics only, not adopted as gates.

### Cline openai/gpt-6.3-astra (31.7s) — strongest plan
Core: forecasting research project with LLM execution layer; 0/19 record
outweighs teacher accuracy. Objective mismatch, teacher/leakage audit
(incl. recall denominator reconciliation), adaptive overfitting.
Baseline ladder incl. LightGBM/CatBoost, natural prevalence, purged
walk-forward, next-executable-price simulation, time-block bootstrap.
GPU split 45/25/20/10. Stop: bigger datasets without incremental info,
reasoning-as-edge, teacher agreement as evidence. Bold: remove LLM from
decision, tabular decides + Gemma explains/verifies.

### OpenRouter free recursive/flint-v1.1:free (79.8s)
Returned reasoning/planning text rather than finished plan. Usable points:
provenance tags, holdout one-shot, deterministic labels over teacher labels,
sequential Kaggle. Lowest weight.

### BeatAPI hy4-flash-free (34.6s)
Critique: label ≠ trading objective, adaptive overfitting (446 ledger),
teacher imitation mixed into labels. Roadmap: freeze harness before v16,
provenance + leakage checks, Qwen4/probe once; controlled ablations
deterministic vs teacher-weighted; one-shot holdout, kill line if fails.
Teachers for disagreement audits only. Bold: two-stage meta-labeler,
default FLAT.

### bansos claude-fable-5.2 (68.5s)
Critique: accuracy≠profitability (disconnected loss vs gates), autonomous
loop on unproven foundation, fragile cost math in low-vol regimes.
Roadmap: Qwen4 smoke + always-FLAT through gates now; profitability-aware
objective / regression head next; walk-forward + regime-conditional later.
(Always-FLAT DSR claim disregarded; code owns metrics.)

### Cohere / Packet
Cohere HTTP 429 rate-exhausted (teacher generation + audit tonight).
Packet HTTP 502. No plan received; retry in a later planning round.
