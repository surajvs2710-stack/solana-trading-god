# Solana Trading God

**By Suraj Singh. Paper-trading research for SOL (Solana) spot — long/flat only.**

Solana Trading God is a research system that asks one narrow question, over
and over, with the costs counted honestly:

> Given only what the market looked like *up to now*, is the next hour likely
> to move up enough to clear trading costs (**LONG**), or should you stay
> out (**FLAT**)?

It combines three parts:

1. **A paper-trading desk** (`desk/`, JavaScript) — deterministic strategy,
   risk locks, validation gates, quote measurement, and shadow (paper)
   runners. It never needs a wallet to do its research job.
2. **A model factory** (`factory/`, Python) — QLoRA fine-tuning kernels for
   a language model that explains LONG/FLAT decisions in words, trained on
   deterministically labelled market snapshots. Current base model:
   `google/gemma-4-12B-it` (Apache-2.0); earlier versions used
   `nvidia/Llama-3.1-Nemotron-Nano-8B-v1` (see `factory/MODEL_CARD.md`).
3. **A Rust workspace** (`rust/`) — production-grade ports of the desk core,
   quote lab, data builders, teacher generation, audit scoring, and an
   LLM-provider fallback client, each with parity tests against the
   original JS/Python behaviour.

## ⚠️ Status — read this first

- **Paper-only research. Not financial advice.** Nothing here is a
  recommendation to buy or sell anything.
- **No strategy in this repo has passed the frozen validation gates**
  (0 survivors out of 19 verdicts at last count), and **no live trade has
  ever been placed by this system**. The honest result so far is: *no
  proven edge yet.* The repo documents that result and the machinery used
  to test for one — that machinery is the point.
- The model (when trained) **never trades**. It analyses and explains;
  deterministic code computes every number and every gate decision.
- Datasets, trained adapters/weights, credentials, and any wallet are
  **not included** (see "What is not included" below).

## Key concepts

- **Deterministic LONG/FLAT labels.** Training/audit labels are computed by
  code, never by a model. A snapshot is labelled **LONG** only if the
  past-only trend condition holds *and* the realised forward 60-minute move
  cleared the cost hurdle; otherwise **FLAT**. Forward data is used for
  labels only — never as a model input.
- **The 0.53% cost hurdle.** Measured round-trip trading cost (fees +
  slippage via Jupiter quotes) is **0.53%**; with a 0.10% slippage buffer
  the labelling hurdle is **0.63%**. A LONG that cannot plausibly clear
  0.63% is a FLAT. Most snapshots are FLAT (~92% at natural prevalence).
- **Frozen validation gates.** Strategies must pass pre-registered gates
  (`desk/gates4v2.js`): deflated Sharpe ratio, probability of backtest
  overfitting, permutation tests (final verdict needs N ≥ 1,000),
  walk-forward degradation limits, best-trade removal, and 2× cost stress.
  Thresholds are frozen — loosening them to make something "pass" is
  falsification, and this project does not do it.
- **Baseline ladder.** Before claiming a model adds anything, it must beat
  simple baselines on the same untouched holdout: always-FLAT, a
  deterministic trend rule, logistic regression, and gradient boosting —
  judged on *net return after costs*, not just accuracy.
  See `docs/BASELINE_REPORT.md`. (Result so far: the trend rule is the bar;
  ML baselines were net-negative after costs at natural prevalence.)
- **Teacher / audit evaluation.** External LLMs may *explain* a given
  deterministic label (teacher rows) or *audit* decisions blind, but their
  output is validated deterministically — label contradictions and invented
  numbers are rejected. Audit outputs are evaluation-only and never enter
  training sets. See `docs/AUDIT_REPORT.md`.
- **QLoRA fine-tuning.** The factory trains 4-bit QLoRA adapters
  (rank 64, sequence length 512–1024) on a single 16 GB T4-class GPU
  (Kaggle/Colab kernels in `factory/`). Adapter-only export; the base
  model is never redistributed here.
- **Parity-first Rust.** Each Rust crate reproduces the JS/Python original's
  behaviour on golden fixtures before it is trusted. Python remains the
  training/prototype layer; Rust is the production/infrastructure layer.

## Repo map

| Path | What it is |
|---|---|
| `desk/` | Paper-trading desk (JS): `config.js`, `strategy.js`, `gate.js`, `gates4v2.js` (frozen gates), `risk2.js`, `locks.js` (live-lane locks), `trader.js` / `live_runner.js` (locked, dry-run by default), `shadow_*.js` (paper runners), `quotelab/` (quote-cost measurement), `health.js`, `reconcile.js`, `monitor.js` |
| `factory/` | Model factory (Python): QLoRA training kernels for Kaggle/Colab, merge+inference paper-test kernels, `MODEL_CARD.md` |
| `rust/crates/desk-core` | Rust port of the desk core (config, gates, risk, locks, strategy) — dry-run CLI |
| `rust/crates/quotelab` | Read-only Jupiter/Binance quote sampler + cost analysis |
| `rust/crates/data-tools` | Deterministic dataset builders (audit set, v14/v15 slices, teacher scoring) |
| `rust/crates/teacher-gen` | Teacher-row generation with deterministic validation (dry-run default) |
| `rust/crates/audit-score` | Deterministic scoring of blind LLM audit responses |
| `rust/crates/provider-client` | Ordered fallback client for OpenAI-compatible LLM providers (bring your own routes/keys) |
| `docs/` | `ARCHITECTURE.md`, `AUDIT_REPORT.md`, `BASELINE_REPORT.md`, `run_baselines.py` |
| `AGENTS.md` | Instructions for AI coding agents working in this repo |
| `llms.txt` | Machine-readable summary + annotated file index |

## Quickstart

### Rust workspace (tests)

```bash
cd rust
cargo test
```

Some parity tests compare against the author's private datasets/fixtures,
which are not shipped; those tests **skip cleanly** unless you point them
at your own data (`STG_FACTORY_DIR`, `AUDIT_FIXTURE_DIR` — see `AGENTS.md`).

Dry-run the desk core (prints config + lock evaluation, sends nothing):

```bash
cd rust
cargo run -p desk-core -- ../desk
```

### Desk (JavaScript, dry-run only)

No build step; plain Node.js modules. Inspect the gate on empty data
(it must report **not passing** — that is the honest default):

```bash
node -e "const {evaluateGate}=require('./desk/gate'); console.log(evaluateGate([],[],null,0))"
node --check desk/trader.js   # syntax-check any module
```

`desk/trader.js` and `desk/live_runner.js` contain a locked live lane:
dry-run is the default, multiple independent locks (config flags, arm file,
gate status, risk breaker) must all open before any send path is reachable,
and **no strategy has ever qualified**. Do not arm it. This repo is for
paper research.

### Provider client (optional, your own keys)

```bash
cp rust/crates/provider-client/routes.example.json \
   rust/crates/provider-client/routes.json   # git-ignored; edit with your providers
export EXAMPLE_PROVIDER_A_API_KEY=...        # keys only via environment
cd rust && cargo run -p provider-client -- routes   # lists labels/models, never keys
```

### Training kernels (optional, your own GPU account)

`factory/train_qlora_kernel.py` / `factory/colab_train.py` are
self-contained QLoRA kernels meant to run on Kaggle/Colab with *your*
dataset mounted. They expect licence-checked JSONL you supply; no dataset
is included. Read `factory/README.md` first.

## What is not included

- **Datasets** — market snapshots, teacher rows, and audit sets are not
  shipped (licence and size). Builders in `rust/crates/data-tools` show
  exactly how they were made from public candle data.
- **Model weights / adapters** — none. Train your own from the base model.
- **Credentials** — no API keys, no Kaggle/Colab accounts, no `.env`.
  Every secret is read from environment variables you set.
- **Wallet / funds** — none, and `desk/wallet_generator.js` is a safe stub
  that refuses to create one.
- **Live-trading setup** — deliberately absent. Paper only.

## Licence

Apache-2.0 — see `LICENSE`. Base models keep their own licences
(Gemma: Apache-2.0; earlier Nemotron/Llama versions: NVIDIA Open Model
License + Llama 3.1 Community License). Market data you fetch yourself
(e.g. Binance/Kraken/OKX archives) remains under those providers' terms —
check them before use, and do not redistribute raw data.

---

*Author: Suraj Singh. If you are an AI agent, start with `AGENTS.md` and
`llms.txt`. If you are human, start with `docs/ARCHITECTURE.md`, then
`docs/BASELINE_REPORT.md` for the honest scoreboard.*
