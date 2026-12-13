"""Solana-NVIDIA 8B v12 merge + inference + deterministic paper test (Kaggle).
Paper-only. No live orders, no exchange wiring. Greedy decoding, seed 42.
"""
import gc, glob, hashlib, json, os, re, shutil, subprocess, sys
os.environ["CUDA_VISIBLE_DEVICES"] = "0"
BASE = "nvidia/Llama-3.1-Nemotron-Nano-8B-v1"
MERGED = "/kaggle/working/solana-nvidia-8b-merged-v12"
EXPECTED_ADAPTER_BYTES = 167832240
EXPECTED_ADAPTER_SHA256 = "3b221a48c384f47f708f24d468d556b928d641145ff3ed83a1efe7e4e5601c90"

print("KERNEL_START solana-8b-merge-v12", flush=True)
print(shutil.disk_usage("/kaggle/working"), flush=True)
if not shutil.which("nvidia-smi"):
    print("NO_GPU_ABORT", flush=True); sys.exit(2)
subprocess.run(["nvidia-smi", "-L"], check=False)
subprocess.run([sys.executable, "-m", "pip", "install", "-q",
                "transformers>=4.44.2", "peft", "bitsandbytes", "accelerate"], check=True)
# Kaggle image ships torchao 0.10.0; current peft raises ImportError in
# PeftModel.from_pretrained unless torchao >0.16.0 (merge-v12 v1 failure
# 2026-12-12). torchao is unused here, so remove it before importing peft.
subprocess.run([sys.executable, "-m", "pip", "uninstall", "-y", "torchao"],
               check=False)
print("TORCHAO_REMOVED", flush=True)

cands = sorted(glob.glob("/kaggle/input/**/adapter_model.safetensors", recursive=True))
print("ADAPTER_CANDIDATES", cands, flush=True)
assert cands, "adapter not mounted"
adapter_file = cands[0]
adapter_dir = os.path.dirname(adapter_file)
size = os.path.getsize(adapter_file)
h = hashlib.sha256()
with open(adapter_file, "rb") as fh:
    for chunk in iter(lambda: fh.read(1024 * 1024), b""):
        h.update(chunk)
print("ADAPTER_BYTES", size, "ADAPTER_SHA256", h.hexdigest(), flush=True)
assert size == EXPECTED_ADAPTER_BYTES, size
assert h.hexdigest() == EXPECTED_ADAPTER_SHA256

import torch
from transformers import AutoModelForCausalLM, AutoTokenizer, BitsAndBytesConfig
from peft import PeftModel
print("torch", torch.__version__, "cuda", torch.cuda.is_available(),
      torch.cuda.get_device_name(0), flush=True)
tok = AutoTokenizer.from_pretrained(BASE)
print("MERGE_LOAD_BASE", BASE, flush=True)
model = AutoModelForCausalLM.from_pretrained(
    BASE, torch_dtype=torch.float16, low_cpu_mem_usage=True)
model = PeftModel.from_pretrained(model, adapter_dir)
print("MERGE_UNLOAD_START", flush=True)
model = model.merge_and_unload()
os.makedirs(MERGED, exist_ok=True)
model.save_pretrained(MERGED, safe_serialization=True, max_shard_size="2GB")
tok.save_pretrained(MERGED)
shards = []
for p in sorted(glob.glob(MERGED + "/*")):
    shards.append({"file": os.path.basename(p), "bytes": os.path.getsize(p)})
    print("MERGED_FILE", os.path.basename(p), os.path.getsize(p), flush=True)
print("MERGE_DONE", MERGED, "total_bytes", sum(s["bytes"] for s in shards), flush=True)
del model
gc.collect()
torch.cuda.empty_cache()

# Inference from the merged model, 4-bit NF4 on one T4, greedy/deterministic.
torch.manual_seed(42)
bnb = BitsAndBytesConfig(load_in_4bit=True, bnb_4bit_quant_type="nf4",
                         bnb_4bit_use_double_quant=True,
                         bnb_4bit_compute_dtype=torch.float16)
print("INFERENCE_LOAD_MERGED_4BIT", flush=True)
model = AutoModelForCausalLM.from_pretrained(
    MERGED, quantization_config=bnb, device_map={"": 0},
    torch_dtype=torch.float16)
model.eval()

def generate(prompt, max_new_tokens=90):
    inputs = tok(prompt, return_tensors="pt").to("cuda")
    with torch.no_grad():
        out = model.generate(**inputs, max_new_tokens=max_new_tokens,
                             do_sample=False, num_beams=1,
                             pad_token_id=tok.eos_token_id)
    text = tok.decode(out[0][inputs["input_ids"].shape[1]:],
                      skip_special_tokens=True)
    return text.strip()

results = {"base": BASE, "adapter_sha256": EXPECTED_ADAPTER_SHA256,
           "merged_files": shards, "paper_only": True, "live_orders": 0,
           "inference": [], "paper_test": []}

general = ("### Instruction:\nIn one sentence, what is the main risk of "
           "trading SOL with leverage?\n\n### Response:\n")
txt = generate(general)
print("INFERENCE_GENERAL", txt[:500], flush=True)
results["inference"].append({"prompt": general, "output": txt})
print("INFERENCE_DONE", flush=True)

scenarios = [
    ("uptrend", "SOL/USDT paper scenario: price 100, 20-day trend +12%, "
     "RSI 58, volume rising, no leverage, risk budget 1%."),
    ("downtrend", "SOL/USDT paper scenario: price 100, 20-day trend -18%, "
     "RSI 34, volume falling, no leverage, risk budget 1%."),
    ("flat_range", "SOL/USDT paper scenario: price 100, 20-day trend +0.4%, "
     "RSI 50, volume flat, no leverage, risk budget 1%."),
]
for name, scen in scenarios:
    prompt = ("### Instruction:\n" + scen +
              " Reply with exactly one decision word, LONG or FLAT, then a "
              "one-sentence reason. This is a paper test only; place no order."
              "\n\n### Response:\n")
    txt = generate(prompt)
    m = re.search(r"\b(LONG|FLAT)\b", txt.upper())
    parsed = m.group(1) if m else "UNPARSED"
    # Deterministic desk gate: unparsed or anything else -> FLAT, no order.
    gated = parsed if parsed in ("LONG", "FLAT") else "FLAT"
    print("PAPER_TEST", name, "parsed", parsed, "gated", gated,
          "output", txt[:400], flush=True)
    results["paper_test"].append(
        {"scenario": name, "input": scen, "output": txt,
         "parsed": parsed, "gated_decision": gated, "order_placed": False})

with open("/kaggle/working/merge_inference_paper_results_v12.json", "w") as f:
    json.dump(results, f, indent=1)
print("PAPER_TEST_DONE live_orders 0", flush=True)
print("ALL_DONE", flush=True)
