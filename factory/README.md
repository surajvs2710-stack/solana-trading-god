# Solana-NVIDIA Trading Factory 8B — READY, waiting dataset list
Base: nvidia/Llama-3.1-Nemotron-Nano-8B-v1 (8.03B, not gated, NVIDIA Open + Llama 3.1 attribution, 128K ctx)
Train: QLoRA 4-bit NF4 on Kaggle T4, r16, seq2048, batch1x16, lr2e-4, 2 epochs. Adapter-only export (merged 16GB won't fit 20GB output with checkpoints).
Files: config.json, dataset_manifest.json (fill when list arrives), train_qlora_kernel.py, push_kernel.py smoke|train, router.py teacher|judge|label
Free routes: locked ask-free chain (21 direct + harness), router on VM only, keys never in Kaggle, generic material only.
Gates: chronological split + purge, license check per dataset, paper-only, frozen Validation v2, deterministic judging. Model never trades.
Next: Suraj shares dataset list -> fill manifest -> license check -> push_kernel.py train -> poll -> pull adapter -> eval.
