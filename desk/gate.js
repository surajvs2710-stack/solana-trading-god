'use strict';
// Port of paper harness backtest_gate.py. ALL must pass or live stays locked:
// Sharpe > 1.5, max drawdown < 15%, hit rate > 55%, t-stat > 2.0, at least 1 trade.
// Honest default: with no real out-of-sample history the gate is RED — evaluateGate()
// on empty data returns pass:false, and no file is fabricated.
const fs = require('fs'); const { config } = require('./config');
const mean = xs => xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : 0;
function stdev(xs) { if (xs.length < 2) return 0; const m = mean(xs); return Math.sqrt(xs.reduce((a, x) => a + (x - m) ** 2, 0) / (xs.length - 1)); }
function maxDrawdown(curve) { let peak = -Infinity, mdd = 0; for (const e of curve) { peak = Math.max(peak, e); if (peak > 0) mdd = Math.max(mdd, (peak - e) / peak); } return mdd; }
const DEGENERATE_SD = 1e-12; // below this, return variance is floating-point noise, not signal
function sharpe(returns, ppy = 252) { if (returns.length < 2) return 0; const sd = stdev(returns); return sd < DEGENERATE_SD ? 0 : mean(returns) / sd * Math.sqrt(ppy); } // Phase 19 (F-3.1): (near-)zero variance is degenerate, not infinite skill — it used to forge a pass (sd===0 -> Infinity; constant doubles give sd~1e-18 -> merely astronomical)
function tStat(returns) { if (returns.length < 2) return 0; const sd = stdev(returns); return sd < DEGENERATE_SD ? 0 : mean(returns) / (sd / Math.sqrt(returns.length)); }
function evaluateGate(trades = [], equityCurve = [], returns = null) {
  if (!returns) { returns = []; for (let i = 1; i < equityCurve.length; i++) returns.push(equityCurve[i - 1] ? (equityCurve[i] - equityCurve[i - 1]) / equityCurve[i - 1] : 0); }
  const metrics = { sharpe: sharpe(returns), max_drawdown: maxDrawdown(equityCurve), hit_rate: trades.length ? trades.filter(t => (t.pnl_pct || 0) > 0).length / trades.length : 0, t_stat: tStat(returns), n_trades: trades.length };
  const checks = { sharpe: metrics.sharpe > 1.5, max_drawdown: metrics.max_drawdown < 0.15, hit_rate: metrics.hit_rate > 0.55, t_stat: metrics.t_stat > 2.0, has_trades: trades.length > 0 };
  return { ...metrics, checks, pass: Object.values(checks).every(Boolean), evaluated_at: new Date().toISOString(), note: 'No live trade is allowed unless pass===true. Empty/no history = RED by design.' };
}
if (require.main === module) {
  // Reads an optional JSON history {trades, equity_curve} given as argv[2]; otherwise evaluates empty (RED).
  // Phase 19 (F-3.1): the written gate file carries provenance — the sha256 of the exact
  // history file evaluated — and config.backtestGatePass() re-verifies it on every read.
  // An evaluation with no input file has no provenance and can never read as a pass.
  const crypto = require('crypto'); const { atomicWriteJson } = require('./stateio');
  let input = { trades: [], equity_curve: [] };
  let provenance = { inputs_file: null, inputs_sha256: null };
  if (process.argv[2]) {
    const raw = fs.readFileSync(process.argv[2]);
    input = JSON.parse(raw.toString('utf8'));
    provenance = { inputs_file: process.argv[2], inputs_sha256: crypto.createHash('sha256').update(raw).digest('hex') };
  }
  const result = { ...evaluateGate(input.trades || [], input.equity_curve || []), ...provenance };
  atomicWriteJson(config.gateFile, result);
  console.log(JSON.stringify(result, null, 2));
}
module.exports = { evaluateGate, maxDrawdown, sharpe, tStat };
