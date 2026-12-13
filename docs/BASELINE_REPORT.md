# Baseline ladder — Solana Trading God (CPU, deterministic)
Author: Suraj Singh. Run 2026-12-14. Paper-only, 0 live orders. No Kaggle GPU used.
Code: `run_baselines.py` (sklearn 1.10.0 in /tmp venv; LightGBM/CatBoost not
installed locally, HistGradientBoosting used). Raw numbers: `results.json`.

## Setup
- Train: Aug–Sep 2026 snapshots, 2,067 rows (167 LONG / 1,900 FLAT, natural
  prevalence 8.08% LONG). 60m purge across split dropped 0 rows (train ends
  before 2026-09-30T23:00Z; holdout starts 2026-10-02).
- Features: 9 past-only snapshot features (15m/60m/240m/1440m returns,
  realised vol, ATR14, Bollinger width, RSI14, EMA spread). Close excluded.
- Holdout: Oct–Nov probe, 200 rows balanced 100/100, scored once, never
  trained on. Forward 60m return recomputed from Binance 1m archives for
  net scoring; 0 LONG label inconsistencies vs recomputed fwd.
- Net per LONG = fwd60 − 0.63% (0.53% round trip + 0.10% slippage).
- **Selection caveat (important):** holdout/audit rows are label-conditioned
  samples (LONG = trend_up AND fwd>0.63%; FLAT = fwd MFE ≤0.63%), balanced
  50% vs 8.08% natural. Balanced accuracy is comparable; raw expected net
  per decision is inflated. Prevalence-reweighted net (train prevalence)
  is the honest column, and even it inherits within-label selection.

## Holdout results (Oct–Nov, 200 rows)
| Model | Bal acc | LONG recall | LONG precision | LONGs | Exp net %/decision | Exp net %/LONG | Prev-reweighted net %/decision |
|---|---|---|---|---|---|---|---|
| Always-FLAT | 0.5000 | 0.000 | — | 0 | 0.0000 | — | 0.0000 |
| Always-LONG | 0.5000 | 1.000 | 0.500 | 200 | −0.1811 | −0.1811 | −0.7178 |
| Trend rule (ex-ante label part) | **0.9800** | 1.000 | 0.9615 | 104 | +0.2135 | +0.4105 | **+0.0075** |
| Logistic regression | 0.8950 | 0.890 | 0.8990 | 99 | +0.1709 | +0.3452 | −0.0347 |
| HistGradientBoosting | 0.8450 | 0.740 | 0.9367 | 79 | +0.1520 | +0.3848 | −0.0067 |
| Inception auditor (audit set, Aug–Sep, for reference) | 0.7979 | 0.616 | 0.9683 | 63/197 | n/a | n/a | n/a |

## Per-regime (holdout, ATR terciles from train: ≤0.092% / ≤0.132% / above)
- Exp net %/decision concentrates in high-ATR: trend rule +0.0001 / +0.0902 /
  +0.3122 (low/mid/high, n=27/51/122); logistic −0.0208 / +0.0615 / +0.2590;
  HGB +0.0001 / +0.0615 / +0.2234. Low-ATR LONGs do not clear costs.
- Trend_up rows (n=104): trend rule net +0.4105%/decision; not-trend_up
  (n=96): always-LONG −0.8220% — the rule's value is mostly refusal.

## Audit-set context (Aug–Sep 200, in-sample for ML baselines)
Trend rule bal acc 0.9650, logistic 0.9100, HGB 0.9650 vs Inception 0.7979
(blind). In-sample, so not a fair fight — but the trend rule needs no
training at all and still beats the auditor on its own set.

## Reading
1. **The deterministic trend rule is the bar.** 0.98 holdout bal acc is
   partly label construction (LONG requires trend_up by definition; only
   4/100 FLAT rows were trend_up). It is not evidence of edge by itself.
2. **Economics are thin at natural prevalence.** Prevalence-reweighted net:
   trend rule +0.0075%/decision, logistic −0.0347, HGB −0.0067. Only the
   rule stays positive, barely, on a label-selected sample. This matches
   the desk record (0/19 survivors): no proven expectancy yet.
3. **ML baselines beat Inception on bal acc (0.895/0.845 holdout vs 0.7979
   audit) but lose to the rule and go net-negative reweighted.** Gemma must
   beat the trend rule economically, not just the auditor, to claim edge;
   otherwise its role is reasoning/verification (roadmap bold test 1).
4. Next honest test: natural-prevalence forward paper sample (no
   label-conditioned sampling), same harness, rule vs logistic vs Gemma.
