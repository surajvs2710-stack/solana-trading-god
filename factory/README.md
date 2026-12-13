# Model factory — Solana Trading God

QLoRA fine-tuning kernels that teach a language model to explain
deterministic LONG/FLAT decisions on SOL market snapshots. The model
analyses and explains; it **never trades**, and deterministic code computes
every label, score, and gate verdict.

## Base models

- **Current:** `google/gemma-4-12B-it` (11.95B, Apache-2.0), QLoRA
  rank 64 / alpha 128, sequence length 512–1024, vision tower frozen,
  single 16 GB T4-class GPU.
- **Earlier versions (v7–v12):** `nvidia/Llama-3.1-Nemotron-Nano-8B-v1`
  (8.03B), QLoRA rank 16. Attribution/licences in `MODEL_CARD.md`.

## Files

| File | What it is |
|---|---|
| `train_qlora_kernel.py` | Self-contained Kaggle QLoRA training kernel (private script kernel, GPU T4, internet on, dataset mounted by operator) |
| `colab_train.py` | Colab variant of the training kernel |
| `merge_inference_kernel_v11.py` | v11 adapter merge + greedy inference + deterministic paper test |
| `merge_inference_kernel_v12.py` | v12 adapter merge + greedy inference + deterministic paper test |
| `MODEL_CARD.md` | Model identity, author, base-model attribution |

Dataset building lives in `../rust/crates/data-tools`; teacher-row
generation/validation in `../rust/crates/teacher-gen`; blind-audit scoring
in `../rust/crates/audit-score`. See `../docs/ARCHITECTURE.md` for the
full pipeline.

## Operator notes

- **Bring your own data and GPU account.** No dataset, adapter, or
  credential is shipped. Kernels expect licence-checked JSONL mounted at
  the paths documented in each kernel's header — check every source's
  licence/terms before training on it, and do not redistribute raw data.
- **Labels are deterministic** (LONG iff trend condition and forward 60m
  move > 0.63% hurdle). Forward fields are label-only, never inputs.
  Chronological split with purge; holdout is scored once, never trained on.
- **Adapter-only export.** Merged models are large; kernels export the
  LoRA adapter and merge only inside an inference kernel.
- **Keys never enter the training kernel.** Teacher/audit LLM calls happen
  outside Kaggle/Colab, with keys from environment variables only
  (see `../rust/crates/provider-client`).
- **Paper-only evaluation.** Merge kernels run a deterministic paper test
  (probe snapshots, greedy decoding). Results are reported as-is; no
  version so far has proven profitable under the frozen criteria, and
  training the next version does not change that claim until evidence does.
