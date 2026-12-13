"""Solana-NVIDIA Trading Factory 8B — Kaggle QLoRA training kernel.
Self-contained: pushed as a private Kaggle script kernel (GPU T4, internet ON).
Datasets arrive via datasetSources -> /kaggle/input/<slug>/...
Paper-only research model. Never trades. Deterministic desk gates judge output.
"""
import glob, json, os, subprocess, sys
os.environ["CUDA_VISIBLE_DEVICES"]="0"  # single T4: device_map=auto split across 2 GPUs crashes TRL loss (cuda:1 vs cuda:0)

BASE = "nvidia/Llama-3.1-Nemotron-Nano-8B-v1"
OUT = "/content/solana-nvidia-8b-lora"
SMOKE = os.environ.get("FACTORY_SMOKE", "0") == "1"

def sh(cmd):
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True)

print("GPU check:", flush=True)
subprocess.run(["nvidia-smi", "-L"], check=False)
sh([sys.executable, "-m", "pip", "install", "-q",
    "transformers>=4.44.2", "trl", "peft", "bitsandbytes", "accelerate", "datasets"])

import torch
print("torch", torch.__version__, "cuda", torch.cuda.is_available(),
      torch.cuda.get_device_name(0) if torch.cuda.is_available() else "CPU", flush=True)

from transformers import AutoConfig, AutoTokenizer
cfg = AutoConfig.from_pretrained(BASE)
tok = AutoTokenizer.from_pretrained(BASE)
print("MODEL_OK", BASE, cfg.architectures, "vocab", cfg.vocab_size, flush=True)
if SMOKE:
    json.dump({"smoke": True, "model": BASE, "cuda": torch.cuda.is_available()},
              open("/content/smoke.json", "w"))
    print("SMOKE_DONE install+config+tokenizer verified", flush=True)
    sys.exit(0)

# ---- dataset intake: license-checked HF sets from Suraj manifest (142 sources) ----
from datasets import load_dataset, concatenate_datasets
HF_SETS = ['solanaclawd/solana-clawd-instruct','Slinky21/Pumpfun_Memecoin_Corpus','Nyamanteikq/solana-memecoin-risk-snapshot']
def to_text(row):
    if row.get("text"): return {"text": str(row["text"])[:8000]}
    msgs = row.get("messages") or row.get("conversations")
    if msgs:
        return {"text": "\n".join(f"{m.get('role','')}: {m.get('content','')}" for m in msgs if isinstance(m, dict))[:8000]}
    instr = row.get("instruction") or row.get("prompt") or row.get("question") or ""
    out = row.get("output") or row.get("response") or row.get("answer") or ""
    if instr or out: return {"text": f"### Instruction:\n{instr}\n\n### Response:\n{out}"[:8000]}
    return {"text": json.dumps({k: str(v)[:500] for k, v in row.items()})[:8000]}
parts = []
for ref in HF_SETS:
  try:
    ds = load_dataset(ref, split="train")
    print("HF_SET", ref, len(ds), ds.column_names, flush=True)
    ds = ds.select(range(min(len(ds), 3000)))
    parts.append(ds.map(to_text, remove_columns=ds.column_names))
  except Exception as e:
    print("HF_SET_SKIP", ref, repr(e)[:200], flush=True)
data = concatenate_datasets(parts).filter(lambda r: len(r["text"]) > 20).shuffle(seed=42)
split = data.train_test_split(test_size=0.02, seed=42)
print("ROWS train", len(split["train"]), "eval", len(split["test"]), flush=True)

# ---- QLoRA ----
from transformers import AutoModelForCausalLM, BitsAndBytesConfig
from peft import LoraConfig
from trl import SFTConfig, SFTTrainer

bnb = BitsAndBytesConfig(load_in_4bit=True, bnb_4bit_quant_type="nf4",
                         bnb_4bit_compute_dtype=torch.float16,
                         bnb_4bit_use_double_quant=True)
model = AutoModelForCausalLM.from_pretrained(
    BASE, quantization_config=bnb, device_map={"": 0}, torch_dtype=torch.float16)
model.config.use_cache = False
if tok.pad_token is None:
    tok.pad_token = tok.eos_token

trainer = SFTTrainer(
    model=model, train_dataset=split["train"], eval_dataset=split["test"],
    processing_class=tok,
    peft_config=LoraConfig(r=16, lora_alpha=32, lora_dropout=0.05,
                           target_modules=["q_proj", "k_proj", "v_proj", "o_proj",
                                           "gate_proj", "up_proj", "down_proj"],
                           task_type="CAUSAL_LM"),
    args=SFTConfig(output_dir=OUT, per_device_train_batch_size=1,
                   gradient_accumulation_steps=16, num_train_epochs=2,
                   learning_rate=2e-4, lr_scheduler_type="cosine",
                   warmup_steps=20, logging_steps=10, save_strategy="steps", save_steps=50, save_total_limit=3,
                   eval_strategy="no", bf16=False, fp16=True,
                   gradient_checkpointing=True, max_length=1024,
                   report_to=[], seed=42, dataloader_num_workers=2, dataloader_pin_memory=True))
import glob as _g
_ck=sorted(_g.glob(OUT+'/checkpoint-*'))
trainer.train(resume_from_checkpoint=_ck[-1] if _ck else None)
trainer.save_model(OUT)
tok.save_pretrained(OUT)
json.dump({"model": BASE, "adapter": OUT, "rows": len(data)},
          open("/content/train_summary.json", "w"))
print("TRAIN_DONE", OUT, flush=True)
