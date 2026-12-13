#!/usr/bin/env python3
"""Free-model router: teacher/data-gen + eval judge. VM only, keys never in Kaggle.
Locked ask-free fallback chain. Generic/public material only.
Usage: router.py teacher|judge|label "prompt"
"""
import subprocess, sys

role, prompt = sys.argv[1], sys.argv[2]
assert role in ("teacher", "judge", "label")
r = subprocess.run(["/home/hatch/workspace/bin/ask-free", prompt],
                   capture_output=True, text=True, timeout=300)
print(r.stdout.strip() or r.stderr.strip()[:500])
sys.exit(r.returncode)
