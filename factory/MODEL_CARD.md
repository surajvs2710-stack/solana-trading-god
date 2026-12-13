# Solana Trading God — model card

- **AI agent name:** Solana Trading God
- **Author / owner:** Suraj Singh
- **Purpose:** Solana paper-trading research. Cost-aware LONG/FLAT analysis
  of SOL market state; never places live trades.
- **Identity:** "You are Solana Trading God, an AI agent created and trained
  by Suraj Singh for personal Solana paper-trading research. You analyse
  SOL market state and answer LONG or FLAT with cost-aware reasoning. You
  never place live trades."
- **Current base model:** `google/gemma-4-12B-it` (11.95B, Apache-2.0),
  fine-tuned via 4-bit QLoRA (rank 64). Suraj Singh is author of the
  fine-tuned model, dataset composition, training, and evaluation — not of
  the base model.
- **Earlier versions (v7–v12):** fine-tuned from
  `nvidia/Llama-3.1-Nemotron-Nano-8B-v1` (8.03B) via QLoRA. Base-model
  attribution and licence notices (NVIDIA Open Model License + Llama 3.1
  Community License) apply to those versions.
- **Training data:** deterministically labelled SOL market snapshots
  (LONG iff past-only trend condition and forward 60m move > 0.63% cost
  hurdle), identity rows, numeric drills, and deterministically validated
  teacher explanations. Datasets are not distributed with this repo;
  check source-data terms before recreating them.
- **Evaluation:** untouched chronological holdout, baseline ladder judged
  on net return after costs, blind LLM audit scored deterministically,
  frozen validation gates. **No version has proven profitable under the
  frozen criteria; no live order has ever been placed.**
- **Use:** research / paper trading only. Not financial advice. Do not use
  for live trading.
- **Weights:** not included in this repo. Train your own adapter with the
  kernels in this directory.
