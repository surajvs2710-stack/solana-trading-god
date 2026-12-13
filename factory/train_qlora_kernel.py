"""Solana-NVIDIA Trading Factory 8B — Kaggle QLoRA training kernel.
Self-contained: pushed as a private Kaggle script kernel (GPU T4, internet ON).
Datasets arrive via datasetSources -> /kaggle/input/<slug>/...
Paper-only research model. Never trades. Deterministic desk gates judge output.
"""
import glob, json, os, subprocess, sys
os.environ["CUDA_VISIBLE_DEVICES"]="0"  # single T4: device_map=auto split across 2 GPUs crashes TRL loss (cuda:1 vs cuda:0)

BASE = "nvidia/Llama-3.1-Nemotron-Nano-8B-v1"
OUT = "/kaggle/working/solana-nvidia-8b-lora"
SMOKE = os.environ.get("FACTORY_SMOKE", "0") == "1"

def sh(cmd):
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True)

print("KERNEL_START solana-8b-train-extensive v11 pending-jsonl14500+replay", flush=True)
print("GPU check:", flush=True)
import shutil
if not shutil.which("nvidia-smi"):
    # v11 gggodmm v1 (2026-12-11): Kaggle ran CPU despite enableGpu/T4
    # (account GPU gate); bare nvidia-smi crashed with FileNotFoundError.
    print("NO_GPU_ABORT nvidia-smi missing - GPU not allocated, not training on CPU", flush=True)
    sys.exit(2)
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
              open("/kaggle/working/smoke.json", "w"))
    print("SMOKE_DONE install+config+tokenizer verified", flush=True)
    sys.exit(0)

# ---- dataset intake: license-checked HF sets from Suraj manifest (142 sources) ----
from datasets import load_dataset, concatenate_datasets
# v10 (2026-12-11, Suraj: search and wire more training): KEDevO dropped
# (skipped in v9, BuilderConfig 'default' not found). Added 8 licence-clear
# sets found 2026-12-11: realtime-research CC-BY, oak-security CC-BY,
# Setova Apache-2.0, Finance-Instruct-500k Apache-2.0 declared,
# finance-alpaca MIT, financial-reasoning-cot-r1 MIT,
# TimKoornstra tweets MIT, chainalmanac CC-BY.
HF_SETS = ['solanaclawd/solana-clawd-nvidia-trading-factory-instruct', 'solanaclawd/solana-clawd-core-ai-instruct', 'solanaclawd/solana-clawd-instruct', 'Slinky21/Pumpfun_Memecoin_Corpus', 'Slinky21/Pumpfun_v2_dataset', 'Nyamanteikq/solana-memecoin-risk-snapshot', 'StephanAkkerman/financial-tweets-crypto', 'ironflow/hyperliquid-funding', 'solanaclawd/solana-tx-foundation-cpt', 'Ashxr/solana-memecoin-lifecycle-v0', 'solanaclawd/solana-clawd-realtime-research-instruct', 'z0n3x/oak-security-sft', 'Setova/setova-portfolio-tool-calling', 'Josephgflowers/Finance-Instruct-500k', 'gbharti/finance-alpaca', 'gitmoney313/financial-reasoning-cot-r1', 'TimKoornstra/financial-tweets-sentiment', 'MaxOnOffer/chainalmanac']
SOLANA_SETS={'solanaclawd/solana-clawd-nvidia-trading-factory-instruct','solanaclawd/solana-clawd-core-ai-instruct','solanaclawd/solana-clawd-instruct','Slinky21/Pumpfun_Memecoin_Corpus','Slinky21/Pumpfun_v2_dataset','Nyamanteikq/solana-memecoin-risk-snapshot','ironflow/hyperliquid-funding','solanaclawd/solana-tx-foundation-cpt','Ashxr/solana-memecoin-lifecycle-v0','solanaclawd/solana-clawd-realtime-research-instruct'}
def to_text(row):
    if row.get("text"): return {"text": str(row["text"])[:6000]}
    msgs = row.get("messages") or row.get("conversations")
    if msgs:
        return {"text": "\n".join(f"{m.get('role','')}: {m.get('content','')}" for m in msgs if isinstance(m, dict))[:6000]}
    instr = row.get("instruction") or row.get("prompt") or row.get("question") or ""
    out = row.get("output") or row.get("response") or row.get("answer") or ""
    if instr or out: return {"text": f"### Instruction:\n{instr}\n\n### Response:\n{out}"[:6000]}
    return {"text": json.dumps({k: str(v)[:500] for k, v in row.items()})[:6000]}
# v9 fix (2026-12-11): v8 errored with empty log/files. Full load_dataset() on
# huge sets (e.g. 63.7M-row Pumpfun corpus) can OOM/kill the kernel during
# split generation before the 2000-row cap applies. Stream + cap first so RAM
# is bounded by the cap, and flush a marker before each set.
from itertools import islice
from datasets import Dataset
texts = []
for ref in HF_SETS:
  print("HF_SET_START", ref, flush=True)
  try:
    stream = load_dataset(ref, split="train", streaming=True)
    rows = list(islice(stream, 500 if ref in SOLANA_SETS else 150))
    if not rows:
      raise ValueError("empty stream")
    kept = [to_text(r)["text"] for r in rows]
    texts.extend(kept)
    print("HF_SET", ref, "streamed", len(rows), "kept", len(kept), flush=True)
  except Exception as e:
    print("HF_SET_SKIP", ref, repr(e)[:200], flush=True)
# v10 Kaggle tabular sources (datasetSources): licence-clear SOL price /
# pump.fun graduation CSVs under /kaggle/input. Robust try/except, capped.
import csv as _csv
_tab_total=0
for _path in sorted(glob.glob("/kaggle/input/**/*.csv", recursive=True)):
  if _tab_total>=800: break
  try:
    print("TAB_START", _path, flush=True)
    _kept=0
    with open(_path, newline="", errors="replace") as _f:
      for _i,_row in enumerate(_csv.DictReader(_f)):
        if _kept>=300 or _tab_total>=800: break
        if _i%10!=0: continue
        _txt="Kaggle tabular row "+os.path.basename(_path)+": "+json.dumps({k:str(v)[:120] for k,v in list(_row.items())[:20]})
        texts.append(_txt[:6000]); _kept+=1; _tab_total+=1
    print("TAB", _path, "kept", _kept, flush=True)
  except Exception as e:
    print("TAB_SKIP", _path, repr(e)[:200], flush=True)
print("TAB_TOTAL", _tab_total, flush=True)
if not texts:
  raise RuntimeError("no dataset rows loaded")
# v11 pending JSONL intake (private datasetSource, guaranteed inclusion)
pending=[]
_jsonl_total=0
for _path in sorted(glob.glob("/kaggle/input/**/*.jsonl", recursive=True)):
  try:
    print("JSONL_START", _path, flush=True); _kept=0
    with open(_path, errors="replace") as _f:
      for _line in _f:
        if not _line.strip(): continue
        try: _row=json.loads(_line)
        except Exception: continue
        _txt=to_text(_row)["text"] if isinstance(_row,dict) else str(_row)[:6000]
        if len(_txt)>20: pending.append(_txt); _kept+=1; _jsonl_total+=1
    print("JSONL", _path, "kept", _kept, flush=True)
  except Exception as e:
    print("JSONL_SKIP", _path, repr(e)[:200], flush=True)
print("JSONL_TOTAL", _jsonl_total, flush=True)
if _jsonl_total==0:
  raise RuntimeError("v11 pending JSONL not mounted - abort, do not train without it")
import hashlib as _hl
def _dedupe(_lst, _seen):
  _out=[]
  for _t in _lst:
    _h=_hl.sha256(_t.encode(errors="replace")).hexdigest()
    if _h in _seen: continue
    _seen.add(_h); _out.append(_t)
  return _out
_seen=set()
pending=_dedupe(pending,_seen)
replay=_dedupe(texts,_seen)
print("DEDUPE pending", len(pending), "replay", len(replay), flush=True)
texts=pending+replay[:max(0,22000-len(pending))]
print("COMPOSE pending_in", min(len(pending),22000), "total", len(texts), flush=True)
data = Dataset.from_dict({"text": texts}).filter(lambda r: len(r["text"]) > 20).shuffle(seed=42)
print("GLOBAL_CAP rows", len(data), "est_steps", len(data)//16, flush=True)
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
    args=SFTConfig(output_dir=OUT, per_device_train_batch_size=2,
                   gradient_accumulation_steps=8, num_train_epochs=1,
                   learning_rate=2e-4, lr_scheduler_type="cosine",
                   warmup_steps=20, logging_steps=10, save_strategy="steps", save_steps=100, save_total_limit=3,
                   eval_strategy="no", bf16=False, fp16=True,
                   gradient_checkpointing=True, max_length=1024,
                   report_to=[], seed=42))
trainer.train()
trainer.save_model(OUT)
tok.save_pretrained(OUT)
json.dump({"model": BASE, "adapter": OUT, "rows": len(data)},
          open("/kaggle/working/train_summary.json", "w"))
print("TRAIN_DONE", OUT, flush=True)
