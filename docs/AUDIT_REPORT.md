# Solana Trading God — self-audit report (no Kaggle credits)
Author: Suraj Singh. Run 2026-12-14 ~00:09-00:35 IST. Paper-only, 0 live orders.
Audit outputs are evaluation only — never enter training sets.

Dataset: kaggle_benchmarks/audit_dataset.jsonl, 200 rows (100 LONG / 100 FLAT,
Aug-Sep 2026, deterministic labels, Oct-Nov holdout untouched, no forward
fields). Prompt per BENCHMARK_SPEC.md §4 verbatim; label NOT given; hurdle
0.63% = 0.53% round-trip + 0.10% slippage stated. Temperature 0.3,
max_tokens 2500. Scorer: kaggle_benchmarks/score_audit.py (deterministic).

## Coverage
- Inception mercury-2: 197/200 answered (3 connection errors after 3 rounds).
- Agnes agnes-3.0-flash: 200/200 answered.
- Cohere north-mini-code-1.0: 0/200 — HTTP 429 hard-stop every attempt
  (rate exhausted from v15 teacher generation earlier tonight). Coverage
  exactly 0; no score claimed.

## Scores (deterministic)
| Auditor | Answered | Balanced acc | LONG recall | LONG precision | FLAT recall | Numeric fidelity | Hurdle mention | Format | Composite |
|---|---|---|---|---|---|---|---|---|---|
| Inception mercury-2 | 197 | 0.7979 | 0.6162 (61/99) | 0.9683 | 0.9796 (96/98) | 0.9895 | 0.985 | 0.985 | 0.8928 |
| Agnes 3.0-flash | 200 | 0.5500 | 0.1000 (10/100) | 1.0000 | 1.0000 (100/100) | 0.9964 | 1.000 | 1.000 | 0.7739 |
| Cohere | 0 | — | — | — | — | — | — | — | — |
Always-FLAT baseline balanced accuracy 0.50. Prevalence-weighted agreement
(8.08% LONG): Inception 0.9502, Agnes 0.9273.

## Findings
1. Inception is a real auditor: 79.8% balanced accuracy ex ante on labels
   that are partly ex-post (LONG requires realised forward move >0.63%, so
   100% is impossible). Only 2 false LONGs in 98 FLAT — when it says LONG,
   it is right 96.8% of the time.
2. Both auditors are FLAT-biased vs labels; disagreement is almost all
   missed LONGs, not false LONGs. Agnes is extreme: LONG only on the
   strongest snapshots (mean 60m return +1.98%, ATR 0.269%), missing 90%
   of labelled LONGs. Inception TP vs FN split is a strength gradient:
   TP mean 60m +1.52%/ATR 0.204% vs FN +0.58%/0.134% — it goes FLAT when
   past momentum/volatility look too small to clear 0.63%, even though the
   forward move did. That is rational ex ante; labels are not "too loose",
   they encode an unforecastable component.
3. Feature separation is clean: gold LONG all 100/100 trend-up by the label
   rule; gold FLAT only 7/100 trend-up. Auditors key on 60m/240m return,
   EMA spread, RSI ~63 vs ~50 — the same regime features. No feature
   misleads systematically; the 2 Inception false LONGs had strong 60m
   (+1.07%) but weak 240m (+0.37%).
4. Numeric fidelity near-perfect both (0.9895 / 0.9964): invented numbers
   are not a problem for these routes at temperature 0.3 with exact-cite
   instruction. Format/hurdle compliance 98.5-100%.
5. Auditor agreement 144/197 (73.1%); all 10 Agnes LONGs are inside
   Inception's 63 LONGs — Agnes is a stricter subset, not a different view.
6. Vs v12 paper behaviour (LONG uptrend / FLAT downtrend / LONG flat range
   on 3 probes): auditors never LONG a flat/down snapshot (2/198 FLAT-gold
   LONGs total) — v12's flat-range LONG is exactly the error class auditors
   avoid; v15/v16 data should keep hammering flat-range FLAT examples.

## Meaning for v15/v16 data
- Keep Inception as primary teacher/auditor; Agnes rationales are
  over-FLAT and would deepen the over-FLAT bias if used as teacher rows.
- The FN gradient says borderline LONGs (60m ~+0.6%, ATR ~0.13%) are where
  models need training signal — upweight moderate-trend LONG examples in
  v16 rather than only extreme trends.
- Cohere route needs rate recovery before reuse; do not plan lanes on it
  same-day after bulk generation.

Files: responses_inception.jsonl, responses_agnes.jsonl,
responses_cohere.jsonl (429 evidence), per_item_*.jsonl, score_*.json,
analysis.txt, run_audit.py, run.log/run2.log.
