#!/bin/bash
# Hourly quotelab sampling run — read-only measurement accrual.
# ~10 paired quote cycles (5 min, 30s interval), then refresh analysis.
# Never places orders; never touches .env or any frozen gate/cost item.
# Paths are repo-relative; override with QUOTELAB_LOG_DIR / QUOTELAB_BIN.
set -u
cd "$(dirname "$0")"
TS=$(date -u +%Y%m%d_%H%M)
LOG_DIR="${QUOTELAB_LOG_DIR:-logs}"
mkdir -p "$LOG_DIR"
LOG="$LOG_DIR/sample_run_${TS}.log"
RUST_BIN="${QUOTELAB_BIN:-../../rust/target/release/quotelab}"
{
echo "== hourly sampling run ${TS} UTC =="
# Rust quotelab crate preferred; QUOTELAB_ENGINE=js forces the JS original.
if [ "${QUOTELAB_ENGINE:-rust}" = "js" ] || [ ! -x "$RUST_BIN" ]; then
  node quotelog.js sample --minutes 5 --interval 30
  node quotelog.js analyse
else
  "$RUST_BIN" sample --minutes 5 --interval 30
  "$RUST_BIN" analyse
fi
echo "quotelab exit=$?"
echo "--- SOL context (Binance Vision 24h, public read-only) ---"
curl -s -m 20 "https://data-api.binance.vision/api/v3/ticker/24hr?symbol=SOLUSDT"
echo
} 2>&1 | tee "$LOG"
echo "run log: $LOG"
