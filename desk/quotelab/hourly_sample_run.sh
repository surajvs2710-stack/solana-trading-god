#!/bin/bash
# Hourly Solana sampling run — read-only measurement accrual (Suraj order 2026-12-03).
# 1) quotelab: 5-min batch, ~30s interval -> ~10 paired cycles
# 2) exec_lab: one probe cycle (4 probes) + markout backfill
# 3) refresh quote analysis + record cumulative counts and SOL price/vol context
# Never touches .env, research/trials.jsonl, or any frozen item.
set -u
TS=$(TZ=Asia/Kolkata date +%Y%m%d_%H%M)
LOG=~/workspace/solana_bot_live/quotelab/logs/sample_run_${TS}.log
{
echo "== hourly sampling run ${TS} IST / $(date -u +%FT%TZ) =="
cd ~/workspace/solana_bot_live/quotelab
# Rust go-live 2026-12-14 (Suraj order): quotelab crate, parity+shadow verified.
# Rollback: QUOTELAB_ENGINE=js bash hourly_sample_run.sh  (JS quotelog.js kept intact)
if [ "${QUOTELAB_ENGINE:-rust}" = "js" ] || [ ! -x ~/workspace/rust/target/release/quotelab ]; then
  node quotelog.js sample --minutes 5 --interval 30
else
  ~/workspace/rust/target/release/quotelab sample --minutes 5 --interval 30
fi
echo "quotelab exit=$?"
echo "--- exec_lab (research_v25/exec_lab) ---"
cd ~/workspace/solana_bot_live/research_v25/exec_lab
node probe.js cycle --probes 4
echo "cycle exit=$?"
node probe.js markouts
echo "markouts exit=$?"
echo "--- cumulative ---"
cd ~/workspace/solana_bot_live/quotelab
if [ "${QUOTELAB_ENGINE:-rust}" = "js" ] || [ ! -x ~/workspace/rust/target/release/quotelab ]; then
  node quotelog.js analyse
else
  ~/workspace/rust/target/release/quotelab analyse
fi
python3 -c "import json; d=json.load(open('logs/quote_analysis.json')); print('cumulative: quotelab', d['cycles'], 'cycles,', d['totalErrors'], 'errors total; window', d['window']['first'], '->', d['window']['last'])"
echo "exec-lab probes.jsonl lines: $(wc -l < ~/workspace/solana_bot_live/research_v25/exec_lab/logs/probes.jsonl)"
echo "--- SOL context (Binance Vision 24h, public read-only) ---"
curl -s -m 20 "https://data-api.binance.vision/api/v3/ticker/24hr?symbol=SOLUSDT"
echo
} 2>&1 | tee "$LOG"
echo "run log: $LOG"
