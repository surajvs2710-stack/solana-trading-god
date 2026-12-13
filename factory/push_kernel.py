#!/usr/bin/env python3
"""Push Solana-NVIDIA 8B factory kernel to Kaggle (private, GPU T4).
Usage: push_kernel.py smoke|train
Train reads dataset_manifest.json; refuses placeholder/unchecked licenses.
"""
import json, sys, os
sys.path.insert(0, "/home/hatch/workspace/solana_bot_live/research_v31_kronos_kaggle")
from kaggle_client import req

HERE = os.path.dirname(os.path.abspath(__file__))
mode = sys.argv[1] if len(sys.argv) > 1 else "smoke"
code = open(os.path.join(HERE, "train_qlora_kernel.py")).read()
if mode == "smoke":
    code = "import os; os.environ['FACTORY_SMOKE']='1'\n" + code
    slug, title, datasets = "surajgod/solana-nvidia-8b-factory-smoke", "Solana NVIDIA 8B Factory Smoke", []
else:
    man = json.load(open(os.path.join(HERE, "dataset_manifest.json")))
    datasets = []
    for d in man["selected_for_training"]:
        if not d.get("license_checked"):
            sys.exit(f"BLOCKED: license not checked for {d['hf_ref']}")
    slug, title = "surajgod/solana-nvidia-8b-factory-train", "Solana NVIDIA 8B Factory Train"

payload = {"slug": slug, "newTitle": title, "text": code, "language": "python",
           "kernelType": "script", "isPrivate": True, "enableGpu": True,
           "enableInternet": True, "machineShape": "NvidiaTeslaT4",
           "sessionTimeoutSeconds": 43200, "datasetSources": datasets}
s, d, h = req("POST", "/api/v1/kernels/push", payload, timeout=180)
print("PUSH", mode, s, json.dumps(d)[:600])
json.dump({"mode": mode, "status": s, "response": d, "datasets": datasets},
          open(os.path.join(HERE, "outputs", f"push_{mode}.json"), "w"), indent=1)
