# Architecture — Solana Trading God

Paper-trading research for SOL spot, long/flat only. The system is built
around one discipline: **deterministic code decides and computes; language
models only explain and audit.** No strategy has passed the frozen
validation gates, and no live trade has ever been placed.

## Components

```mermaid
flowchart LR
    subgraph Data["Market data (operator-supplied, not shipped)"]
        CANDLES["Public candle archives<br/>(e.g. Binance SOLUSDT 1m)"]
        QUOTES["Jupiter quote sampling<br/>desk/quotelab, rust/quotelab"]
    end

    subgraph Label["Deterministic labelling"]
        SNAP["Past-only snapshots<br/>15m/60m/240m/1440m returns, vol, ATR,<br/>Bollinger width, RSI, EMA spread"]
        RULE["Label rule (code)<br/>LONG iff trend_up AND fwd60 &gt; 0.63%<br/>else FLAT"]
    end

    subgraph Build["Dataset building (rust/data-tools)"]
        SLICES["Training slices<br/>build-v14-slices, build-v15"]
        AUDITSET["Balanced audit set<br/>build-audit-dataset (100/100)"]
    end

    subgraph Model["Model factory (factory/, Python)"]
        TRAIN["QLoRA training kernel<br/>Kaggle/Colab T4, adapter-only"]
        MERGE["Merge + paper test<br/>greedy decoding, deterministic scoring"]
    end

    subgraph Eval["Evaluation (deterministic scoring)"]
        TEACHER["Teacher generation<br/>rust/teacher-gen + validator"]
        AUDIT["Blind audit<br/>rust/audit-score"]
        BASE["Baseline ladder<br/>docs/run_baselines.py"]
        GATES["Frozen validation gates<br/>desk/gates4v2.js"]
    end

    subgraph Desk["Paper desk (desk/ JS + rust/desk-core)"]
        SHADOW["Shadow paper runners<br/>shadow_*.js"]
        LOCKS["Risk + live-lane locks<br/>risk2.js, locks.js (fail-closed)"]
    end

    CANDLES --> SNAP --> RULE
    QUOTES -.->|"0.53% round-trip cost evidence"| RULE
    RULE --> SLICES --> TRAIN --> MERGE
    RULE --> AUDITSET --> AUDIT
    SNAP --> TEACHER -->|"validated explanation rows"| SLICES
    MERGE -->|"paper behaviour only"| SHADOW
    SNAP --> BASE
    SHADOW --> GATES
    BASE -->|"bar to beat"| GATES
    LOCKS -.->|"live lane stays locked<br/>until gates pass (never yet)"| SHADOW
```

Text version of the same flow:

```
public candles ──► past-only snapshots ──► deterministic LONG/FLAT labels
quote sampling ──► 0.53% cost evidence ──► 0.63% labelling hurdle
labels ──► dataset builders (Rust) ──► QLoRA training (Python, T4)
teacher LLMs ──► explain given label ──► deterministic validator ──► rows
blind audit LLMs ──► LONG/FLAT + rationale ──► deterministic scorer
baselines (rule/logistic/GBM) ──► net-after-cost bar on untouched holdout
paper shadow runners ──► frozen gates (DSR/PBO/permutation/WF) ──► verdict
live lane: locked behind config + arm file + gates + risk breaker (never opened)
```

## Data flow, step by step

1. **Snapshot.** From public 1-minute candles, build a past-only snapshot:
   returns over 15m/60m/240m/1440m, realised volatility, ATR14, Bollinger
   width, RSI14, EMA12–26 spread. The close price level is excluded.
   Nothing from the future is in the snapshot.
2. **Label (deterministic).** `LONG` iff the past-only trend condition
   holds **and** the realised forward 60-minute move exceeded **0.63%**
   (0.53% measured round-trip cost + 0.10% slippage buffer); otherwise
   `FLAT`. Forward data exists only in this step, as the label.
   Natural LONG prevalence is ~8%.
3. **Cost evidence.** `quotelab` (JS + Rust) samples paired Jupiter quotes
   read-only to measure real round-trip cost; that measurement grounds the
   0.53% figure instead of assuming it.
4. **Dataset building.** `rust/crates/data-tools` builds training slices
   and the balanced audit set deterministically (seeded, byte-reproducible,
   shadow-output only — it refuses to overwrite "live" dataset paths).
   Chronological splits with purge; the Oct–Nov holdout is never trained on.
5. **Teacher rows (optional).** An external LLM is given a snapshot **and
   its deterministic label** and writes the reasoning. `teacher-gen`
   validates every row: label must match, numbers must be cited exactly,
   no future/outcome language, no duplicates. Rejected rows never train.
6. **Training.** `factory/` QLoRA kernels (4-bit, rank 64, seq 512–1024)
   fine-tune the base model (current: `google/gemma-4-12B-it`) on a single
   T4-class GPU. Adapter-only export. Identity rows teach the model it is
   Solana Trading God, paper-only, never trades.
7. **Merge + paper test.** Merge kernels load base + adapter, run greedy
   inference on probe snapshots (uptrend/downtrend/flat/identity/numeric),
   and score deterministically. Behaviour is reported as-is, pass or fail.
8. **Blind audit.** LLMs see audit snapshots *without* labels and must
   decide LONG/FLAT with cited numbers and hurdle comparison.
   `audit-score` scores balanced accuracy, LONG recall/precision, and
   numeric fidelity. Audit outputs are evaluation-only — never training data.
9. **Baseline ladder.** Always-FLAT, trend rule, logistic regression, and
   gradient boosting are scored once on the untouched holdout, judged on
   prevalence-reweighted net return after the 0.63% hurdle. The model must
   beat the trend rule *economically* to claim any edge.
   See `BASELINE_REPORT.md`.
10. **Paper desk + frozen gates.** Shadow runners trade on paper forward in
    time. Any strategy claiming edge must pass Validation v2
    (`desk/gates4v2.js`): deflated Sharpe, PBO, permutation tests
    (final N ≥ 1,000), walk-forward degradation, best-trade removal,
    2× cost stress. **0 of 19 verdicts have passed.**
11. **Live lane (locked).** `desk/trader.js` / `live_runner.js` sit behind
    independent locks (`desk/locks.js`): dry-run default, arm file absent,
    gate status, risk breaker, position/loss caps. All must open; none has.
    There is no wallet in this repo and `wallet_generator.js` refuses to
    create one.

## Language split

- **Python** — training/prototype layer (PyTorch/TRL kernels, baseline
  ladder). Runs where the ML stack lives (Kaggle/Colab).
- **JavaScript** — original paper desk. Plain Node modules, pure-function
  cores, no build step.
- **Rust** — production/infrastructure ports (`desk-core`, `quotelab`,
  `data-tools`, `teacher-gen`, `audit-score`, `provider-client`), each
  parity-tested against the JS/Python original on golden fixtures before
  being trusted. Byte-identical dataset outputs are enforced via
  CPython-compatible RNG/JSON formatting (`data-tools/src/pycompat.rs`).

## Trust boundaries

- **Secrets:** environment variables only; provider routes are user config
  (`routes.json`, git-ignored) with placeholder example shipped.
- **Data:** datasets/weights are never committed; builders document how to
  recreate them from public sources under those sources' terms.
- **Numbers:** every reported figure traces to deterministic code or a
  dated report in `docs/`. Models never compute performance.
- **Failure mode:** fail closed — corrupt state, missing gate history, or
  unreachable venue means FLAT / locked / not passing, never a guess.
