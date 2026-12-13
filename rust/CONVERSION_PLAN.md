# Rust Conversion Plan — Suraj order 2026-12-14 01:35 IST
Convert everything to Rust including training/data tooling.

## Reality constraints (plain)
- Kaggle/Colab training kernels run Python ML stack (PyTorch/TRL/PEFT/Unsloth). No Rust equivalent. Kernel-side training STAYS Python (1,856 LOC factory kernels). Rust owns everything around it: data prep, dataset build/audit, labels, scoring, orchestration, polling, desk/bot, quotelab, audit, provider clients, kernel templating+push.
- Excel template-edit generation stays Python/openpyxl (rust_xlsxwriter cannot edit templates; fidelity model is template mutation). Rust may take ingest/compute/checks behind JSON contract later.
- Frozen desk items untouched: gates/costs/criteria/ledger. Paper-only. Running v14 lane not disturbed.
- Kaggle client auth uses Muse surrogate-token injection (Python helper); Rust binary needs credential broker/env injection — blocker, not HTTP code.
- Research snapshots (30.8k LOC Python + 5.8k JS) stay frozen for reproducibility; convert only on promotion to live/paper engine.

## Toolchain
- rustc/cargo 1.100.1 stable, user-local ~/workspace/toolchains/{rustup,cargo} (home persists across VM reboot; /usr/local/bin does not).
- Use: export RUSTUP_HOME=~/workspace/toolchains/rustup CARGO_HOME=~/workspace/toolchains/cargo PATH=~/workspace/toolchains/cargo/bin:$PATH
- Restore note: if toolchains dir lost, re-run rustup installer with those env vars, profile minimal, stable.

## Inventory (10 slices, own code)
| Area | Own LOC | Convert now | Later | Stays |
|---|---|---|---|---|
| solana_bot_live top JS | 3,481 | core 716 (execution/config/risk/jupiter/locks/strategy/rpc/gate/stateio/logger) | shadows/trader/gates 2,692 | glue 73 |
| quotelab | 251 JS | yes pilot | | shell wrapper |
| research/mesh | 30,824 Py + 5,836 JS | quotelab only | promoted engines | frozen research |
| factory top+v14+v15 | 6,539 Py | local 4,683 (teacher gen 3,293 consolidate, audit/data 1,054) | orchestration | kernels 1,856 Py |
| audit/benchmarks/probe | 707 Py | score_audit DONE | build_audit_dataset | GPU/SDK kernels |
| dataset_lane | 173 Py vendored | none | greenfield ingester | data 2.18GiB, SQL |
| provider_registry+bin | 812+361 | provider-client 282 | | shims, data |
| report_factory | 6,327 Py | none yet | ingest/compute 2,096 hybrid | Excel write openpyxl, one-offs archive |
| kaggle clients | 242 Py | after credential broker | | until broker |
| other tooling | 2,896 | none | mst-protocol 744 | jev/router/orchestrator/memory glue |

## Workspace ~/workspace/rust/
Cargo workspace; crates: audit-score (DONE), desk-core, quotelab, data-tools, kaggle-client, provider-client (dirs reserved).

## Parity rule (hard)
No module replaced until Rust output matches original on fixtures (golden diff, incl. float rounding, JSON key order, error taxonomy, exit codes). Original stays runnable until parity + dry-run proven. Frozen semantics (gates, RNG mulberry32, bankers rounding) need bit-exact tests.

## Phases
1. DONE: toolchain, inventory, audit-score port + parity test.
2. quotelab port (251 LOC, read-only, analyse golden on 2,744-line JSONL) + build_audit_dataset.
3. provider-client (ask/probe unified on providers.json) + data-tools (build_v14/v15 slices, score_teachers).
4. desk-core 716 LOC parity, dry-run; trader/live_runner only after.
5. teacher-generation consolidation (3,293 LOC -> one binary, 2 keys parallel, checkpoint/resume).
6. kaggle-client once credential broker solved; kernel templating in Rust orchestrator.
7. report_factory ingest/compute hybrid; mst-protocol; gates/shadows only if justified.

## Risks
Float/rounding parity (JS toFixed, Python bankers), JSON ordering, surrogate credential injection, Excel fidelity, frozen-gate semantics, provider quirks/fallback ordering, route-table drift (ask-free vs registry).

## Phase 2 status — 2026-12-14 ~01:50 IST
- quotelab DONE (crates/quotelab): probe/sample/analyse port, curl-subprocess GET-only parity with JS, --log-file/--analysis-file shadow overrides. Parity: 4 tests pass; analyse on real 2,744-cycle JSONL byte-equal to JS golden (generatedAt excluded), verdict median RT 0 bps. Shadow probe to /tmp: mid 57.67, v1 sell/buy + v2 sell, 0 errors, RT 0.5 bps, key order matches live JS records. Live hourly sampling NOT replaced (JS still runs); swap only after Suraj word / one full shadow hourly batch.
- provider-client DONE (crates/provider-client): ask-free port, locked 21-route fallback in routes.json (extracted from Python AST, no keys), env-file loader setdefault parity, curl config chmod600 (key never in argv/logs), routes subcommand labels only. Parity 4 tests pass; workspace cargo test all pass (audit-score 1 + quotelab 4 + provider-client 4). Shadow ask OK via direct:freepi-deepseek-v4.1 after experiential insufficient credits + runcrate free-tier paused (same failures Python would hit).
- Next: Phase 3 data-tools (build_v14/v15 slices, score_teachers) + build_audit_dataset; desk-core after.

## Hybrid architecture — confirmed 2026-12-14 (Suraj pasted Rust vs Python AI article)
- Hybrid is the target, not Rust-everywhere-at-any-cost: **Python = training + prototyping** (PyTorch/TRL/PEFT/Unsloth kernels on Kaggle/Colab, research snapshots, Excel template mutation via openpyxl); **Rust = production/infra** (desk/bot core, quotelab, data-tools builders/scorers, provider-client, audit, orchestration/polling, kernel templating+push once credential broker solved). This matches the reality constraints at top; article does not change phase order or parity rule.
- Article benchmark claims are **UNVERIFIED** — treat every performance/startup/memory figure in it as a hypothesis to test on our own workloads/fixtures before citing or adopting. No adoption on article numbers alone; parity rule (hard) still gates every replacement.

### Evaluate: PyO3 + Maturin (Python-facing hotspots)
- Where the Python calling convention must stay but the compute is hot: report_factory ingest/compute (2,096 LOC hybrid candidate, Excel write stays openpyxl), dataset builders/scorers if/when called from Python orchestration rather than as standalone binaries.
- Evaluation criteria before adopting: build/wheel workflow on this VM (maturin availability, abi3 vs version-pinned), import overhead, float/JSON parity across the FFI boundary (same golden-diff rule), error taxonomy mapping to Python exceptions, and whether a standalone Rust binary + JSON contract is simpler (default preference: binary + JSON, PyO3 only where in-process calling is genuinely required).
- Spike only: one small hotspot, benchmark vs current Python on real fixture, report; no blanket PyO3 wrapping.

### Evaluate later: Rust inference serving (Candle vs mistral.rs / llama.cpp GGUF)
- Candidate: standalone inference serving of Solana Trading God adapter-merged model — **Candle** (safetensors-native, Rust) vs **mistral.rs** vs **llama.cpp GGUF** route. Criteria: startup time, memory footprint, safetensors vs GGUF conversion fidelity (quantisation changes outputs — numeric-fidelity risk for exact snapshot-number citing), Gemma-4-12B architecture support, T4/CPU viability.
- **Spike only after a v14 adapter exists** (merged model available to serve). Benchmark tok/s + numeric fidelity (audit set: decision agreement, invented-number rate) vs Python inference baseline. **No adoption without parity** on the audit/holdout probe; paper-only serving regardless, no live wiring.

## Phase 3 status — 2026-12-14 ~01:52 IST
- data-tools DONE (crates/data-tools, 4,211 LOC src + parity tests): subcommands build-audit-dataset, build-v15, build-v14-slices, score-teachers. Shadow only: --out/--out-dir required, live paths refused (canonicalized), score-teachers refuses live teacher_scores overwrite. Live Python builders NOT replaced.
- pycompat: CPython-compatible MT19937 random.Random (init_by_array/_randbelow/shuffle, vectors exact), hand-rolled SHA-256, Python json.dumps parity (ensure_ascii, indent1, float repr, half-even round).
- Parity byte-identical on real data: audit_dataset sha256 7867fdbd… (200 rows), v15_pending ea5ff0dd… (22,306 rows; partial no-teacher also identical), v14 slices perp 0148e282…/kraken 093e75e0…/okx 59f9167d…/holdout 15540902… (stats JSON identical; ~51s wall I/O-bound L2 tar streaming via tar -xzOf, unzip -p for zip CSVs), score_teachers JSON+MD diff 0 lines ignoring generated_at, self-test stdout byte-identical to Python.
- cargo test --workspace: 13 pass (audit-score 1 + quotelab 4 + provider-client 4 + data-tools 4), 1 ignored (full v14 rebuild, run with --ignored).
- Next: desk-core 716 LOC parity + dry-run (Phase 4); teacher-generation consolidation after. Swap of any live builder only on Suraj word.

## Phase 4 status — 2026-12-14 ~01:55 IST
- desk-core DONE (crates/desk-core, lib 943 LOC + dry-run main + parity tests): port of 716 LOC core JS (config/execution/risk2/jupiter/locks/strategy/rpc/gate/stateio/logger). Dry-run only: no signing/sending; jupiter = normalize + request builders, executeV2 = refusal; locks = evaluation with injected balance; rpc pick over injected probes; confirm = pure step. Frozen gate thresholds/costs/caps verbatim.
- Parity: golden.json generated from JS originals (env-clean node), 3 tests pass — config defaults key-order+values, validateBuy/edge, gate empty/sample/degenerate, strategy scores/decide, breaker/session/vol, quote/priority-fee/tx-fee decode, normalize, rpc candidates, redact, env error taxonomy, stateio missing/corrupt, intent idempotent claim, locks dry-run refusal.
- cargo test --workspace: 16 pass (audit 1 + data-tools 4 + desk-core 3 + provider 4 + quotelab 4), 1 ignored. Dry-run binary verified read-only vs solana_bot_live (devnet/dryRun defaults, locks refuse).
- Live JS desk NOT replaced; trader/live_runner/shadows untouched. Next: Phase 5 teacher-generation consolidation; desk swap only on Suraj word after shadow dry-run.

## Phase 5 status — 2026-12-14 ~01:58 IST
- teacher-gen DONE (crates/teacher-gen, lib+main+parity tests): one binary consolidating per-lane Python copies (~3,293 LOC). Lanes via --lane name:even|odd|all|range:a-b|list:path:ENV_PREFIX, max 2 lanes parallel threads (2 keys design), each own slice/rejects/checkpoint/audit/lock, courtesy per lane, 429 aborts lane (exit 3), 5xx bounded backoff, LONG-first queue, retry-at-tail, attempts rebuilt from rejects, torn-line resume, append+fsync, atomic audit/checkpoint (sorted keys indent2).
- Deterministic label validation identical validator 1.0.0 (label/format/future/forbidden/invented-numbers 0.0051 tolerance/served-model/duplicate). Prompt template sha256 cd216740… matches Python; --self-test stdout byte-identical to Python (16/16).
- Keys file-to-file env NAMES per lane prefix, curl config chmod600 deleted after call, never argv/logs/audit (env_present booleans + base_host only). Dry-run default zero network; shadow only: --out-dir required, live teacher_bakeoff refused (exit 2). Live Python generators NOT replaced.
- Parity: cargo test --workspace 20 pass, 1 ignored (audit1+data-tools4+desk3+provider4+quotelab4+teacher-gen4). Shadow dry-run real snapshots 2 lanes: even 1,034 (79 LONG/955 FLAT), odd 1,033 (88/945), audits written /tmp only. --validate-slice re-validated all 2,061 accepted teacher rows (inception 1030 + inception_odd 316 + cohere 398 + agnes_odd 317): ok=2061 bad={} — validator acceptance identical on real data.
- Note: /tmp tmpfs 512M filled by prior parity shadows caused transient data-tools test failure (ENOSPC); cleared parity dirs, rerun green. Clean /tmp shadows after parity runs.
- Next: Phase 6 kaggle-client (credential broker blocker); teacher-gen live swap only on Suraj word after shadow pilot.
