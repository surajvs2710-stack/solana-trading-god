# Contributing

Thanks for your interest. This is a paper-trading **research** project by
Suraj Singh. Contributions that make the research more honest, better
tested, or easier to understand are welcome.

## Ground rules (non-negotiable)

1. **Paper-only.** No live-trading wiring, no arming the live lane, no
   wallet/key generation or handling. See `AGENTS.md` invariants.
2. **Deterministic numbers.** Code computes labels, returns, and gate
   verdicts. No model-computed performance claims, no invented figures.
3. **Frozen gates stay frozen.** Do not loosen validation thresholds, the
   0.53% cost model, or the LONG/FLAT label definition to make results look
   better. Propose gate changes in an issue with reasoning; the author
   decides, and verdicts are re-run in full.
4. **No secrets, datasets, or weights.** Keys via environment only.
   `routes.json`, `.env`, `*.jsonl`, `*.safetensors` etc. are git-ignored —
   keep it that way. No personal paths or account names in committed files.
5. **Honest status.** Nothing here has passed the frozen gates or traded
   live. Docs and PR descriptions must not claim otherwise.

## Making a change

1. Read `README.md`, `AGENTS.md`, and `docs/ARCHITECTURE.md` first.
2. Keep changes small and verifiable. If you change JS/Python behaviour,
   mirror it in the Rust port and update golden fixtures (parity-first).
3. Run the checks:
   ```bash
   cd rust && cargo test
   node --check desk/<file>.js        # for JS you touched
   python3 -m py_compile factory/*.py  # for Python you touched
   ```
   Note any env-gated test skips (`STG_FACTORY_DIR`, `AUDIT_FIXTURE_DIR`)
   in your PR — a skip is not a pass.
4. Update `README.md` / `AGENTS.md` / `llms.txt` if you change entry
   points, env vars, or invariants.
5. Historical reports in `docs/` are dated evidence — add a new dated
   report instead of editing old results.

## Good first contributions

- Tests for pure functions in `desk/` (gate, risk, strategy) or Rust crates.
- Documentation fixes and clearer explanations of concepts.
- Reproducing the baseline ladder on your own data and reporting results
  (with data provenance and licence notes).
- Parity fixtures that do not depend on private data.

## Licence

By contributing, you agree your contribution is licensed under Apache-2.0
(see `LICENSE`).
