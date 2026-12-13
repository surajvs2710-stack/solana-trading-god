'use strict';
// Validation v2 (PLAN_GOD_LEVEL §C). Deterministic code does all math; no LLM touches a number.
// - p = (#{null >= real} + 1) / (N + 1)  [MCPT +1 correction]
// - N=200 = SCREEN only (labelled SCREEN, never PASS). Final verdict needs N>=1000.
// - Nulls: trend/breakout -> OHLC shared-permutation; mean-reversion -> block-preserving.
// - Extras: Deflated Sharpe (>0.95), PBO (<0.35, CSCV-lite), WF degradation (>=0.5),
//   best-trade removal (must stay positive), cost-stress (must survive 2x, reported at 4x).
// - Every sweep row is appended to the permanent trial ledger (research/trials.jsonl) — never deleted.
const fs = require('fs'); const path = require('path');
const { runBacktest, mulberry32 } = require('./backtest/engine');
const { BARS_PER_YEAR } = require('./backtest/binance');
const { strategyDdGate } = require('./risk2');
const TRIALS = path.join(__dirname, 'research', 'trials.jsonl');
const SCREEN_N = 200, FINAL_N = 1000;

function appendTrials(rows) { fs.mkdirSync(path.dirname(TRIALS), { recursive: true }); for (const r of rows) fs.appendFileSync(TRIALS, JSON.stringify(r) + '\n'); }
function trialCount() { try { return fs.readFileSync(TRIALS, 'utf8').split('\n').filter(Boolean).length; } catch (_) { return 0; } }
const pValue = (beats, n) => (beats + 1) / (n + 1);
// Acklam inverse-normal approximation.
function normInv(p) {
  const a = [-3.969683028665376e+01, 2.209460984245205e+02, -2.759285984469534e+02, 1.383577518672690e+02, -3.066479806614716e+01, 2.506628277459239e+00];
  const b = [-5.447609879822406e+01, 1.615858368580409e+02, -1.556989798598866e+02, 6.680131188771972e+01, -1.328068155288572e+01];
  const c = [-7.784894002430293e-03, -3.223964580411365e-01, -2.400758277161838e+00, -2.549732539343734e+00, 4.374664141464968e+00, 2.938163982698783e+00];
  const d = [7.784695709041462e-03, 3.224671290700398e-01, 2.445134137142996e+00, 3.754408661907416e+00];
  const pl = 0.02425; let q, r;
  if (p < pl) { q = Math.sqrt(-2 * Math.log(p)); return (((((c[0] * q + c[1]) * q + c[2]) * q + c[3]) * q + c[4]) * q + c[5]) / ((((d[0] * q + d[1]) * q + d[2]) * q + d[3]) * q + 1); }
  if (p <= 1 - pl) { q = p - 0.5; r = q * q; return (((((a[0] * r + a[1]) * r + a[2]) * r + a[3]) * r + a[4]) * r + a[5]) * q / (((((b[0] * r + b[1]) * r + b[2]) * r + b[3]) * r + b[4]) * r + 1); }
  q = Math.sqrt(-2 * Math.log(1 - p)); return -(((((c[0] * q + c[1]) * q + c[2]) * q + c[3]) * q + c[4]) * q + c[5]) / ((((d[0] * q + d[1]) * q + d[2]) * q + d[3]) * q + 1);
}
const normCdf = x => 0.5 * (1 + erf(x / Math.SQRT2));
function erf(x) { const s = x < 0 ? -1 : 1; x = Math.abs(x); const t = 1 / (1 + 0.3275911 * x); const y = 1 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * Math.exp(-x * x); return s * y; }
/** Deflated Sharpe: observed per-bar Sharpe deflated by expected max Sharpe across N trials. */
function deflatedSharpe(perBar, nTrials) {
  const n = perBar.length; if (n < 10 || nTrials < 2) return { dsr: 0, sr: 0, sr0: 0 };
  const m = perBar.reduce((a, b) => a + b, 0) / n;
  const sd = Math.sqrt(perBar.reduce((a, x) => a + (x - m) ** 2, 0) / (n - 1)); if (!sd) return { dsr: 0, sr: 0, sr0: 0 };
  const sr = m / sd;
  const skew = perBar.reduce((a, x) => a + ((x - m) / sd) ** 3, 0) / n;
  const kurt = perBar.reduce((a, x) => a + ((x - m) / sd) ** 4, 0) / n;
  const gamma = 0.5772156649;
  const sr0 = Math.sqrt(1 / n) * ((1 - gamma) * normInv(1 - 1 / nTrials) + gamma * normInv(1 - 1 / (nTrials * Math.E)));
  const denom = Math.sqrt(Math.max(1e-12, 1 - skew * sr + ((kurt - 1) / 4) * sr * sr));
  const dsr = normCdf(((sr - sr0) * Math.sqrt(n - 1)) / denom);
  return { dsr: +dsr.toFixed(4), sr: +sr.toFixed(5), sr0: +sr0.toFixed(5), skew: +skew.toFixed(3), kurt: +kurt.toFixed(3) };
}
/** OHLC shared-permutation null (trend): one shared permutation of the 4 log increments per bar. */
function permuteOHLC(bars, rng) {
  const n = bars.length; const gap = [], hi = [], lo = [], cl = [];
  for (let t = 1; t < n; t++) { gap.push(Math.log(bars[t].open / bars[t - 1].close)); hi.push(Math.log(bars[t].high / bars[t].open)); lo.push(Math.log(bars[t].low / bars[t].open)); cl.push(Math.log(bars[t].close / bars[t].open)); }
  const idx = Array.from({ length: n - 1 }, (_, i) => i);
  for (let i = idx.length - 1; i > 0; i--) { const j = Math.floor(rng() * (i + 1)); [idx[i], idx[j]] = [idx[j], idx[i]]; }
  const out = [{ ...bars[0] }]; let prevClose = bars[0].close;
  for (let s = 0; s < idx.length; s++) { const i = idx[s]; const o = prevClose * Math.exp(gap[i]); const c = o * Math.exp(cl[i]); out.push({ t: bars[s + 1].t, open: o, high: o * Math.exp(hi[i]), low: o * Math.exp(lo[i]), close: c, volume: bars[s + 1].volume }); prevClose = c; }
  return out;
}
/** Block-preserving null (mean reversion): shuffle blocks of log returns, serial structure inside blocks kept. */
function permuteBlocks(bars, rng, blockLen = 10) {
  const rets = []; for (let t = 0; t < bars.length - 1; t++) rets.push(Math.log(bars[t + 1].close / bars[t].close));
  const blocks = []; for (let i = 0; i < rets.length; i += blockLen) blocks.push(rets.slice(i, i + blockLen));
  for (let i = blocks.length - 1; i > 0; i--) { const j = Math.floor(rng() * (i + 1)); [blocks[i], blocks[j]] = [blocks[j], blocks[i]]; }
  const flat = blocks.flat(); const out = [{ ...bars[0] }]; let c = bars[0].close;
  for (let t = 0; t < flat.length; t++) { const nc = c * Math.exp(flat[t]); out.push({ t: bars[t + 1].t, open: c, high: Math.max(c, nc), low: Math.min(c, nc), close: nc, volume: bars[t + 1].volume }); c = nc; }
  return out;
}
function permuteFor(family, bars, rng) { return family === 'mean_reversion' ? permuteBlocks(bars, rng) : permuteOHLC(bars, rng); }

function metrics(m) { return { total_return_pct: +(m.totalReturn * 100).toFixed(3), sharpe: +m.sharpe.toFixed(3), max_drawdown_pct: +(m.maxDrawdown * 100).toFixed(3), win_rate: +m.winRate.toFixed(3), profit_factor: m.profitFactor === Infinity ? 'inf' : +m.profitFactor.toFixed(3), n_trades: m.nTrades }; }
function sweepV2(bars, cand, opts) {
  return cand.grid().map(params => ({ params, m: runBacktest(bars, cand.positions(bars, params), opts) }));
}
function bestOf(rows) { return rows.slice().sort((a, b) => b.m.totalReturn - a.m.totalReturn)[0]; }
function neighboursOf(cand, params) {
  const keys = Object.keys(cand.paramValues); const out = [];
  for (const combo of cand.grid()) { let diffs = 0, adj = true; for (const k of keys) { if (combo[k] === params[k]) continue; diffs++; const v = cand.paramValues[k]; if (Math.abs(v.indexOf(combo[k]) - v.indexOf(params[k])) !== 1) adj = false; } if (diffs === 1 && adj) out.push(combo); }
  return out;
}
function walkForwardV2(bars, cand, { train, test, barsPerYear, costScenario, embargo = 0 }) {
  const opts = { barsPerYear, costScenario };
  const stitched = []; const windows = [];
  for (let start = 0; start + train + embargo + 1 < bars.length; start += test) {
    const trainBars = bars.slice(start, start + train);
    const best = bestOf(sweepV2(trainBars, cand, opts));
    const testStart = start + train + embargo; const upto = Math.min(testStart + test, bars.length);
    if (upto - testStart < 5) break;
    const full = runBacktest(bars.slice(0, upto), cand.positions(bars.slice(0, upto), best.params), opts);
    const rs = full.perBar.slice(testStart, upto - 1);
    stitched.push(...rs);
    windows.push({ train_start: start, test_start: testStart, test_end: upto, params: best.params, test_log_return: +rs.reduce((a, b) => a + b, 0).toFixed(5) });
    if (upto >= bars.length) break;
  }
  const totalLog = stitched.reduce((a, b) => a + b, 0);
  const sd = stitched.length > 1 ? Math.sqrt(stitched.reduce((a, x) => a + (x - stitched.reduce((s, y) => s + y, 0) / stitched.length) ** 2, 0) / (stitched.length - 1)) : 0;
  const sharpe = sd ? (stitched.reduce((a, b) => a + b, 0) / stitched.length / sd) * Math.sqrt(barsPerYear) : 0;
  return { totalReturn: Math.exp(totalLog) - 1, sharpe, windows, perBar: stitched };
}
/** PBO via CSCV-lite: 8 time blocks, all balanced 4/4 partitions (70), IS-best config's OOS rank. */
function computePBO(bars, cand, opts, seed = 7) {
  const rows = cand.grid(); if (rows.length < 3) return { pbo: null, reason: 'insufficient_configs (<3)' };
  const S = 8, blockLen = Math.floor(bars.length / S); if (blockLen < 20) return { pbo: null, reason: 'insufficient_bars' };
  // per-config per-block log returns
  const perBlock = rows.map(params => { const m = runBacktest(bars, cand.positions(bars, params), opts); const pb = []; for (let s = 0; s < S; s++) { const seg = m.perBar.slice(s * blockLen, s === S - 1 ? undefined : (s + 1) * blockLen); pb.push(seg.reduce((a, b) => a + b, 0)); } return pb; });
  const combos = []; (function rec(start, picked) { if (picked.length === S / 2) { combos.push(picked.slice()); return; } for (let i = start; i < S; i++) { picked.push(i); rec(i + 1, picked); picked.pop(); } })(0, []);
  let below = 0, total = 0;
  for (const isBlocks of combos) {
    const isSet = new Set(isBlocks); const oosBlocks = Array.from({ length: S }, (_, i) => i).filter(i => !isSet.has(i));
    const isScore = perBlock.map(pb => isBlocks.reduce((a, b) => a + pb[b], 0));
    const oosScore = perBlock.map(pb => oosBlocks.reduce((a, b) => a + pb[b], 0));
    const bestIdx = isScore.indexOf(Math.max(...isScore));
    const rank = oosScore.filter(x => x < oosScore[bestIdx]).length / (oosScore.length - 1 || 1);
    if (rank <= 0.5) below++; total++;
  }
  return { pbo: +(below / total).toFixed(3), partitions: total };
}
/**
 * Run Validation v2 for one candidate on its timeframe bars.
 * opts: { costScenario ('conservative'|'legacy_stress'), deskRunId }
 * legacy_stress = Phase-1 cost stack via opts passthrough (engine default legacy when no scenario).
 */
function runGatesV2(bars, cand, runOpts = {}) {
  const barsPerYear = BARS_PER_YEAR[cand.timeframe] || 365;
  const scenario = runOpts.costScenario || 'conservative';
  const engineOpts = scenario === 'legacy_stress' ? { barsPerYear } : { barsPerYear, costScenario: scenario };
  const out = { candidate: cand.id, name: cand.name, timeframe: cand.timeframe, family: cand.family, edge: cand.edge, counterparty: cand.counterparty, cost_scenario: scenario, bars: bars.length, gates: [] };
  const inSample = bars.slice(0, Math.floor(bars.length * 0.7));
  const ts = new Date().toISOString();
  // ---- G1 ----
  const rows = sweepV2(inSample, cand, engineOpts);
  appendTrials(rows.map(r => ({ ts, desk: 'v2', run_id: runOpts.deskRunId || null, candidate: cand.id, timeframe: cand.timeframe, cost_scenario: scenario, params: r.params, ...metrics(r.m) })));
  const best = bestOf(rows);
  const nbs = neighboursOf(cand, best.params);
  const nbRows = rows.filter(r => nbs.some(n => JSON.stringify(n) === JSON.stringify(r.params)));
  const goodNb = nbRows.filter(r => r.m.totalReturn > 0 && r.m.profitFactor > 1);
  const singleConfig = cand.grid().length === 1;
  const plateau = singleConfig ? null : goodNb.length >= 2;
  const excellent = best.m.totalReturn > 0 && best.m.sharpe > 1.0 && best.m.profitFactor > 1.2 && best.m.nTrades >= 2;
  const suspicious = best.m.sharpe > 6 || best.m.winRate > 0.95;
  // best-trade removal on the best config
  let withoutBest = null;
  if (best.m.trades.length) { const bt = Math.max(...best.m.trades.map(t => t.pnlLog)); withoutBest = Math.exp(best.m.totalLogReturn - bt) - 1; }
  // cost stress on best config: 2x must stay positive, 4x reported (v2 scenarios only; legacy IS the stress)
  let stress2 = null, stress4 = null;
  if (scenario !== 'legacy_stress') {
    stress2 = runBacktest(inSample, cand.positions(inSample, best.params), { barsPerYear, costScenario: scenario, costMultiplier: 2 }).totalReturn;
    stress4 = runBacktest(inSample, cand.positions(inSample, best.params), { barsPerYear, costScenario: scenario, costMultiplier: 4 }).totalReturn;
  }
  // Phase 4 Risk v2: strategy-DD compatibility gate — the live lane halts at -30% total,
  // so a strategy whose own backtest drawdown exceeds 30% can never be traded by it.
  const ddGate = strategyDdGate(best.m.maxDrawdown * 100);
  const g1fail = [];
  if (!ddGate.pass) g1fail.push(`strategy drawdown ${ddGate.maxDrawdownPct.toFixed(1)}% exceeds pilot-halt compatibility cap ${ddGate.capPct}% (DD gate)`);
  if (!excellent) g1fail.push(`not excellent (return ${(best.m.totalReturn * 100).toFixed(2)}%, Sharpe ${best.m.sharpe.toFixed(2)}, PF ${best.m.profitFactor === Infinity ? 'inf' : best.m.profitFactor.toFixed(2)}, trades ${best.m.nTrades})`);
  if (suspicious) g1fail.push('suspiciously perfect — likely leak/overfit');
  if (plateau === false) g1fail.push(`parameter SPIKE (${goodNb.length} profitable neighbours, need >=2)`);
  if (withoutBest !== null && withoutBest <= 0) g1fail.push(`best-trade removal kills it (without best trade: ${(withoutBest * 100).toFixed(2)}%)`);
  if (stress2 !== null && stress2 <= 0) g1fail.push(`fails 2x cost stress (${(stress2 * 100).toFixed(2)}%)`);
  const dsrInfo = deflatedSharpe(best.m.perBar, Math.max(trialCount(), 2));
  const pboInfo = computePBO(inSample, cand, engineOpts);
  const g1 = { gate: 'G1_in_sample_v2', strategy_dd_gate: ddGate, pass: g1fail.length === 0, reasons: g1fail, best_params: best.params, best_metrics: metrics(best.m), neighbours_profitable: goodNb.length, neighbours_total: nbRows.length, plateau, without_best_trade_pct: withoutBest === null ? null : +(withoutBest * 100).toFixed(3), stress_2x_pct: stress2 === null ? null : +(stress2 * 100).toFixed(3), stress_4x_pct: stress4 === null ? null : +(stress4 * 100).toFixed(3), dsr: dsrInfo, dsr_pass: dsrInfo.dsr > 0.95, pbo: pboInfo, pbo_pass: pboInfo.pbo !== null ? pboInfo.pbo < 0.35 : null, sweep: rows.map(r => ({ params: r.params, ...metrics(r.m) })) };
  out.gates.push(g1);
  if (!g1.pass) { out.verdict = `REJECTED at G1 — ${g1fail.join('; ')}`; out.pass = false; return finish(out, dsrInfo, pboInfo); }
  if (!g1.dsr_pass || g1.pbo_pass === false) { out.verdict = `REJECTED at G1-stats — DSR ${dsrInfo.dsr} (need >0.95), PBO ${pboInfo.pbo} (need <0.35)`; out.pass = false; return finish(out, dsrInfo, pboInfo); }
  // ---- G2 SCREEN (N=200, re-optimise per permutation) ----
  const rng = mulberry32(runOpts.seed || 999);
  let beats = 0; const realBest = best.m.totalReturn;
  for (let i = 0; i < SCREEN_N; i++) { const sh = permuteFor(cand.family, inSample, rng); if (bestOf(sweepV2(sh, cand, engineOpts)).m.totalReturn >= realBest) beats++; }
  const pScreen = pValue(beats, SCREEN_N);
  const g2 = { gate: 'G2_permutation', label: 'SCREEN', permutations: SCREEN_N, beats, p_value: +pScreen.toFixed(4), threshold: 0.01, null: cand.family === 'mean_reversion' ? 'block-preserving' : 'OHLC shared-permutation', pass_screen: pScreen < 0.01 };
  out.gates.push(g2);
  if (!g2.pass_screen) { out.verdict = `REJECTED at G2 SCREEN — p=${pScreen.toFixed(4)} >= 0.01`; out.pass = false; return finish(out, dsrInfo, pboInfo); }
  // Confirmatory to N=1000
  let beatsTotal = beats;
  for (let i = SCREEN_N; i < FINAL_N; i++) { const sh = permuteFor(cand.family, inSample, rng); if (bestOf(sweepV2(sh, cand, engineOpts)).m.totalReturn >= realBest) beatsTotal++; }
  const pFinal = pValue(beatsTotal, FINAL_N);
  g2.label = 'FINAL'; g2.permutations = FINAL_N; g2.beats = beatsTotal; g2.p_value = +pFinal.toFixed(4); g2.pass = pFinal < 0.01;
  if (!g2.pass) { out.verdict = `REJECTED at G2 FINAL — p=${pFinal.toFixed(4)} >= 0.01`; out.pass = false; return finish(out, dsrInfo, pboInfo); }
  // ---- G3 walk-forward ----
  const isSharpe = best.m.sharpe;
  const wfParams = cand.timeframe === '1d' ? { train: 365, test: 90 } : { train: 2190, test: 540 };
  const wf = walkForwardV2(bars, cand, { ...wfParams, barsPerYear, costScenario: scenario === 'legacy_stress' ? undefined : scenario, embargo: cand.embargoBars || 0 });
  const degradation = isSharpe > 0 ? +(wf.sharpe / isSharpe).toFixed(3) : null;
  const g3 = { gate: 'G3_walk_forward', pass: wf.totalReturn > 0 && degradation !== null && degradation >= 0.5, wf_total_return_pct: +(wf.totalReturn * 100).toFixed(3), wf_sharpe: +wf.sharpe.toFixed(3), is_sharpe: +isSharpe.toFixed(3), degradation_ratio: degradation, windows: wf.windows.length, reason: '' };
  g3.reason = g3.pass ? 'profitable OOS with degradation >= 0.5' : `WF return ${(wf.totalReturn * 100).toFixed(2)}%, degradation ${degradation} (need >=0.5 and WF>0)`;
  out.gates.push(g3);
  if (!g3.pass) { out.verdict = `REJECTED at G3 — ${g3.reason}`; out.pass = false; out._wf = wf; return finish(out, dsrInfo, pboInfo); }
  // ---- G4 SCREEN only (final N>=1000 deferred to offload, PLAN §F) ----
  const rng4 = mulberry32((runOpts.seed || 999) + 5);
  let beats4 = 0; const trainBars = wfParams.train;
  for (let i = 0; i < SCREEN_N; i++) {
    const head = bars.slice(0, trainBars); const tail = permuteFor(cand.family, bars.slice(trainBars - 1), rng4); const sh = [...head, ...tail.slice(1)];
    if (walkForwardV2(sh, cand, { ...wfParams, barsPerYear, costScenario: scenario === 'legacy_stress' ? undefined : scenario, embargo: cand.embargoBars || 0 }).totalReturn >= wf.totalReturn) beats4++;
  }
  const p4 = pValue(beats4, SCREEN_N);
  const g4 = { gate: 'G4_wf_permutation', label: 'SCREEN', permutations: SCREEN_N, beats: beats4, p_value: +p4.toFixed(4), threshold: 0.05, pass_screen: p4 < 0.05, final_status: 'PENDING_OFFLOAD_N1000' };
  out.gates.push(g4);
  out.pass = false;
  out.verdict = g4.pass_screen ? `SCREEN PASS at G4 (p=${p4.toFixed(4)}) — FINAL N>=1000 G4 pending offload (PLAN §F); earns nothing yet, NOT a PASS` : `REJECTED at G4 SCREEN — p=${p4.toFixed(4)} >= 0.05`;
  out._wf = wf;
  return finish(out, dsrInfo, pboInfo);
}
function finish(out, dsrInfo, pboInfo) { out.dsr = dsrInfo; out.pbo = pboInfo; return out; }
module.exports = { runGatesV2, deflatedSharpe, computePBO, permuteOHLC, permuteBlocks, pValue, walkForwardV2, SCREEN_N, FINAL_N, TRIALS };
