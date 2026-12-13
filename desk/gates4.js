'use strict';
// The article's 4-gate filter (INSIDER, "24/7 Strategy Research Desk"), adapted:
//  - Spot long/flat only (no leverage/perps/shorts), daily bars (the real history we can get), ₹500 cost model.
//  - Article counts: G2 1,000 permutations -> we run 200 (stated; this VM + daily-bar sweep cost), G4 200+ -> 200.
//  - Gates run IN ORDER; a failure stops the pipeline for that idea and the reason is logged.
// All numbers come from backtest/engine.js. No LLM touches any of this math.
const { runBacktest, permuteBars, permuteBarsAfter, mulberry32 } = require('./backtest/engine');

const PERM_G2 = 200, PERM_G4 = 200;
function sweep(bars, idea) {
  return idea.grid().map(params => ({ params, m: runBacktest(bars, idea.positions(bars, params)) }));
}
function bestOf(rows) { return rows.slice().sort((a, b) => b.m.totalReturn - a.m.totalReturn)[0]; }
function neighboursOf(idea, params) {
  // Combos differing in exactly one parameter, by one step in that parameter's value list.
  const keys = Object.keys(idea.paramValues); const out = [];
  for (const combo of idea.grid()) {
    let diffs = 0, adjacent = true;
    for (const k of keys) {
      if (combo[k] === params[k]) continue;
      diffs++;
      const vals = idea.paramValues[k];
      if (Math.abs(vals.indexOf(combo[k]) - vals.indexOf(params[k])) !== 1) adjacent = false;
    }
    if (diffs === 1 && adjacent) out.push(combo);
  }
  return out;
}
function gate1(bars, idea) {
  const rows = sweep(bars, idea); const best = bestOf(rows);
  const excellent = best.m.totalReturn > 0 && best.m.sharpe > 1.0 && best.m.profitFactor > 1.2 && best.m.nTrades >= 2;
  const suspicious = best.m.sharpe > 6 || best.m.winRate > 0.95;
  const nbs = neighboursOf(idea, best.params);
  const nbRows = rows.filter(r => nbs.some(n => JSON.stringify(n) === JSON.stringify(r.params)));
  const goodNeighbours = nbRows.filter(r => r.m.totalReturn > 0 && r.m.profitFactor > 1);
  const plateau = goodNeighbours.length >= 2;
  // Mid-plateau pick: qualifying combos (profitable, PF>1), sorted by parameter values, take the middle one.
  const qualifying = rows.filter(r => r.m.totalReturn > 0 && r.m.profitFactor > 1)
    .sort((a, b) => JSON.stringify(a.params).localeCompare(JSON.stringify(b.params)));
  const chosen = plateau && qualifying.length ? qualifying[Math.floor(qualifying.length / 2)] : null;
  let pass = false, reason = '';
  if (!excellent) reason = `not excellent in-sample (return ${(best.m.totalReturn * 100).toFixed(2)}%, Sharpe ${best.m.sharpe.toFixed(2)}, PF ${best.m.profitFactor === Infinity ? 'inf' : best.m.profitFactor.toFixed(2)}, trades ${best.m.nTrades})`;
  else if (suspicious) reason = 'suspiciously perfect in-sample — likely leak/overfit';
  else if (!plateau) reason = `parameter SPIKE: best setting has only ${goodNeighbours.length} profitable neighbour(s), need >=2 for a plateau`;
  else pass = true;
  return { gate: 'G1_in_sample', pass, reason: reason || 'excellent, plateau (not spike)', best_params: best.params, best_metrics: pick(best.m), neighbours_total: nbRows.length, neighbours_profitable: goodNeighbours.length, chosen_params: chosen ? chosen.params : null, chosen_metrics: chosen ? pick(chosen.m) : null, sweep: rows.map(r => ({ params: r.params, ...pick(r.m) })) };
}
function pick(m) { return { total_return_pct: +(m.totalReturn * 100).toFixed(3), sharpe: +m.sharpe.toFixed(3), max_drawdown_pct: +(m.maxDrawdown * 100).toFixed(3), win_rate: +m.winRate.toFixed(3), profit_factor: m.profitFactor === Infinity ? 'inf' : +m.profitFactor.toFixed(3), n_trades: m.nTrades, fees_sol: m.feesSol }; }
function gate2(bars, idea, realBestReturn, seed) {
  const rng = mulberry32(seed); let beats = 0;
  for (let i = 0; i < PERM_G2; i++) {
    const shuffled = permuteBars(bars, rng);
    if (bestOf(sweep(shuffled, idea)).m.totalReturn >= realBestReturn) beats++;
  }
  const p = (beats + 1) / (PERM_G2 + 1);
  return { gate: 'G2_permutation', pass: p < 0.01, p_value: +p.toFixed(4), permutations: PERM_G2, beats, threshold: 0.01, reason: p < 0.01 ? 'real result beats shuffled noise' : `shuffled paths beat the real result too often (p=${p.toFixed(4)} >= 0.01) — no distinguishable edge` };
}
function walkForward(bars, idea, { train = 180, test = 30 } = {}) {
  const stitched = []; const windows = [];
  for (let start = 0; start + train + 1 < bars.length; start += test) {
    const trainBars = bars.slice(start, start + train);
    const best = bestOf(sweep(trainBars, idea));
    const upto = Math.min(start + train + test, bars.length);
    const full = runBacktest(bars.slice(0, upto), idea.positions(bars.slice(0, upto), best.params));
    // perBar index t covers return t -> t+1; test period bars are [start+train, upto), their returns are indices [start+train, upto-1)
    const rs = full.perBar.slice(start + train, upto - 1);
    stitched.push(...rs);
    windows.push({ train_start: start, test_start: start + train, test_end: upto, params: best.params, test_log_return: +rs.reduce((a, b) => a + b, 0).toFixed(5) });
    if (upto >= bars.length) break;
  }
  const totalLog = stitched.reduce((a, b) => a + b, 0);
  const pos = stitched.filter(r => r > 0).reduce((a, b) => a + b, 0), neg = Math.abs(stitched.filter(r => r < 0).reduce((a, b) => a + b, 0));
  return { totalReturn: Math.exp(totalLog) - 1, totalLog, profitFactor: neg === 0 ? (pos > 0 ? Infinity : 0) : pos / neg, windows, perBar: stitched };
}
function gate3(bars, idea) {
  const wf = walkForward(bars, idea);
  const pass = wf.totalReturn > 0 && wf.profitFactor > 1;
  return { gate: 'G3_walk_forward', pass, wf_total_return_pct: +(wf.totalReturn * 100).toFixed(3), wf_profit_factor: wf.profitFactor === Infinity ? 'inf' : +wf.profitFactor.toFixed(3), windows: wf.windows, reason: pass ? 'still profitable out-of-sample after fees' : 'walk-forward is not profitable after fees — in-sample result does not survive contact with unseen data', _wf: wf };
}
function gate4(bars, idea, realWfReturn, seed) {
  const rng = mulberry32(seed); let beats = 0; const train = 180;
  for (let i = 0; i < PERM_G4; i++) {
    const shuffled = permuteBarsAfter(bars, train, rng);
    if (walkForward(shuffled, idea).totalReturn >= realWfReturn) beats++;
  }
  const p = (beats + 1) / (PERM_G4 + 1);
  return { gate: 'G4_wf_permutation', pass: p < 0.05, p_value: +p.toFixed(4), permutations: PERM_G4, beats, threshold: 0.05, reason: p < 0.05 ? 'walk-forward result beats shuffled walk-forwards' : `shuffled walk-forwards beat the real one too often (p=${p.toFixed(4)} >= 0.05)` };
}
/** Run all gates in order for one idea on the in-sample window (first 70% of bars). WF gates use the full series. */
function runGates(bars, idea, seedBase = 12345) {
  const inSample = bars.slice(0, Math.floor(bars.length * 0.7));
  const out = { idea: idea.id, name: idea.name, edge: idea.edge, counterparty: idea.counterparty, in_sample_bars: inSample.length, gates: [] };
  const g1 = gate1(inSample, idea); out.gates.push(g1);
  if (!g1.pass) { out.verdict = `REJECTED at G1 — ${g1.reason}`; return out; }
  const g2 = gate2(inSample, idea, bestOf(sweep(inSample, idea)).m.totalReturn, seedBase + 1); out.gates.push(g2);
  if (!g2.pass) { out.verdict = `REJECTED at G2 — ${g2.reason}`; return out; }
  const g3 = gate3(bars, idea); const wfReturn = g3._wf.totalReturn; delete g3._wf; out.gates.push(g3);
  if (!g3.pass) { out.verdict = `REJECTED at G3 — ${g3.reason}`; return out; }
  const g4 = gate4(bars, idea, wfReturn, seedBase + 2); out.gates.push(g4);
  out.verdict = g4.pass ? 'PASSED all 4 gates — earns PAPER trading only, never live directly' : `REJECTED at G4 — ${g4.reason}`;
  out.pass = !!g4.pass;
  return out;
}
module.exports = { runGates, gate1, gate2, gate3, gate4, walkForward, sweep, bestOf, PERM_G2, PERM_G4 };
