# AGENTS.md — instructions for AI coding agents

You are working in **Solana Trading God** by Suraj Singh: paper-trading
research for SOL spot (long/flat only). Read `README.md` for the human
overview and `llms.txt` for the annotated file index. This file is the
contract for how you may change things.

## Non-negotiable invariants

1. **Paper-only. Never place, arm, or wire up a live trade.** Do not create
   arm files, do not flip `DRY_RUN`/`LIVE` defaults, do not add signing or
   sending paths, do not generate or handle wallet keys. The live lane in
   `desk/trader.js` / `desk/live_runner.js` / `desk/locks.js` stays locked.
2. **Deterministic code computes every number.** Returns, Sharpe, AUC,
   coverage, labels, gate verdicts — code only. Never present a
   model-computed performance figure, and never invent a number, date,
   outlet, or result. If you cannot point to the source, say `UNVERIFIED`.
3. **Frozen gates stay frozen.** Thresholds in `desk/gates4v2.js`,
   `desk/gate.js`, `desk/risk2.js`, and their Rust mirrors in
   `rust/crates/desk-core` are pre-registered. Changing a threshold to make
   a strategy pass is falsification. Gate changes require the author's
   explicit instruction, a stated reason, and re-running the full verdict —
   never a quiet edit.
4. **Labels are deterministic; forward data is label-only.** LONG requires
   the past-only trend condition **and** forward 60m move > 0.63%
   (0.53% round-trip cost + 0.10% slippage buffer). Forward fields must
   never appear in model inputs, prompts, or features. Holdout data is
   scored once, never trained on, never peeked at adaptively.
5. **Secrets via environment only.** API keys are read from env vars named
   in config (e.g. each route's `key_env`). Never hardcode, print, log, or
   commit a key, token, password, private key, or `.env` file.
   `rust/crates/provider-client/routes.json` is git-ignored personal
   config; only `routes.example.json` (placeholders) is committed.
6. **No datasets or weights in git.** `*.jsonl`, `*.parquet`,
   `*.safetensors`, `*.gguf` are git-ignored on purpose. Audit outputs are
   evaluation-only and must never enter a training set.
7. **Honest status.** No strategy has passed the frozen gates and no live
   trade has been placed. Do not write docs, comments, or commit messages
   claiming profitability, readiness, or edge that the evidence does not
   support. Accuracy ≠ profitability; judge on net return after costs.

## Repo map and entry points

| Area | Entry points | Notes |
|---|---|---|
| `desk/` (JS) | `config.js` (env config + caps), `strategy.js` (deterministic signal), `gate.js` + `gates4.js` + `gates4v2.js` (validation), `risk2.js`, `locks.js`, `trader.js`, `live_runner.js` (locked), `shadow_champion.js` / `shadow_n3.js` / `shadow_portfolio.js` (paper runners), `quotelab/quotelog.js` (quote sampling), `health.js`, `reconcile.js`, `monitor.js` (read-only), `wallet_generator.js` (refusal stub) | Plain Node modules, no build step, no `package.json` shipped. Most modules export pure functions for testing. |
| `factory/` (Python) | `train_qlora_kernel.py`, `colab_train.py` (QLoRA training), `merge_inference_kernel_v11.py`, `merge_inference_kernel_v12.py` (merge + paper test), `MODEL_CARD.md`, `README.md` | Self-contained kernels for Kaggle/Colab T4. Dataset is mounted by the operator; none shipped. |
| `rust/` | Workspace of 6 crates (below) | `cargo test` from `rust/`. Parity with JS/Python originals is the design rule. |
| `rust/crates/desk-core` | `src/lib.rs`, `src/main.rs` (dry-run CLI), `tests/parity.rs` + `tests/fixtures/golden.json` | Golden fixture paths use `/example/solana-desk`; override base with `DESK_BASE_DIR` (fixture must match). |
| `rust/crates/quotelab` | `src/lib.rs`, `src/main.rs` | Read-only quote sampling. Log paths via `QUOTELAB_LOG_FILE` / `QUOTELAB_ANALYSIS_FILE`. |
| `rust/crates/data-tools` | `src/main.rs` subcommands: `build-audit-dataset`, `build-v14-slices`, `build-v15`, `score-teachers` | Shadow-output only; refuses to overwrite "live" dataset paths. Data root via `--root` / `STG_WORKSPACE_ROOT`. |
| `rust/crates/teacher-gen` | `src/main.rs`, `src/lib.rs` | Dry-run default. Lanes via `--lane name:even\|odd\|all\|range:a-b\|list:path:ENV_PREFIX`; per-lane env `PREFIX_BASE_URL/API_KEY/MODEL`. Max 2 lanes. |
| `rust/crates/audit-score` | `src/main.rs` | Deterministic audit scoring. |
| `rust/crates/provider-client` | `src/lib.rs`, `src/main.rs`, `routes.example.json` | Routes from `PROVIDER_ROUTES_FILE`, else local `routes.json`, else example placeholders. Env files via `PROVIDER_ENV_FILES`. Optional gateway via `MODEL_ROUTE_BASE_URL/API_KEY/MODELS`. |
| `docs/` | `ARCHITECTURE.md`, `AUDIT_REPORT.md`, `BASELINE_REPORT.md`, `run_baselines.py` | Reports are dated evidence; do not rewrite history — add a new dated report instead. |

## Build and test

```bash
cd rust && cargo test                 # all crates
cd rust && cargo test -p desk-core    # one crate
node --check desk/<file>.js           # JS syntax check
python3 -m py_compile factory/*.py docs/run_baselines.py
```

- Parity tests that need the author's private data **skip cleanly** when
  the env var is unset: `STG_FACTORY_DIR` (data-tools byte-parity),
  `AUDIT_FIXTURE_DIR` (audit-score fixture parity). A skip is not a pass —
  say so when reporting.
- Never run trading, sampling-against-live-venues, teacher generation
  `--live`, or training kernels as a "test". Dry-run/self-test modes only:
  `cargo run -p desk-core -- ../desk`, `teacher-gen --self-test`,
  `data-tools score-teachers --self-test`.

## How to make changes

1. **Parity first.** If you change behaviour in a JS/Python original, mirror
   it in the Rust port (or vice versa) and update/extend the golden
   fixtures. A change that breaks parity without updating fixtures is
   incomplete.
2. **Small, verifiable steps.** State what you changed, run the relevant
   tests, and report exact results (including skips). Do not claim a test
   passed if you did not run it.
3. **Do not modify lightly:** gate thresholds (`desk/gates4v2.js`,
   `desk/gate.js`, `desk/risk2.js`, desk-core mirrors), cost model
   (0.53% round trip / 0.63% hurdle), label definition, lock logic
   (`desk/locks.js`), historical reports in `docs/`. These need explicit
   author instruction.
4. **Paths:** no absolute home-directory paths, personal usernames, account
   slugs, or provider lists in committed files. Use relative paths, env
   vars with documented defaults, and `*.example.*` placeholders.
5. **Docs follow code.** If you change an entry point, env var, or
   invariant, update `README.md`, this file, and `llms.txt` in the same
   change.

## Verifying your change (checklist)

- [ ] `cargo test` in `rust/` passes (note any env-gated skips).
- [ ] `node --check` passes for every JS file you touched.
- [ ] `python3 -m py_compile` passes for every Python file you touched.
- [ ] No secret values, personal paths, or dataset/weight files added
      (`git status` + grep before finishing).
- [ ] No gate threshold, cost figure, or label rule changed without
      explicit author instruction.
- [ ] Docs updated if behaviour/entry points changed.
