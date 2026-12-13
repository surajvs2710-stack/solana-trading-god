'use strict';
// ============================================================================
// SHADOW N3+R1 — FORWARD PAPER RUNNER (Phase 13a). PAPER ONLY.
// No wallet, no keys, nothing sent anywhere except the judge's model call
// (public market features only, same as quick_lane). DRY_RUN/LIVE untouched.
//
// Why this exists: every backtest avenue for the desk's best-known
// configuration — N3 (BTC 9-lookback Donchian-ensemble state -> SOL position,
// research/ideas_v2/n3_btc_lead_donchian.js) + R1 (3x ATR(14) trailing stop
// on SOL, research_v8/n3_risk.py) — is exhausted. N3 formal: Sharpe 1.546,
// PF 7.08, DSR 0.6389, REJECTED at G1 solely on the 46.9% DD vs the 30% cap;
// R1 improved every metric (Sharpe 1.657, DSR 0.7286) without moving max DD.
// The one test no backtest can fake is FORWARD time: bars nobody fitted to.
// This runner accrues that record, one completed daily bar at a time.
//
// Mechanics:
//  - Each run refreshes the Binance Vision daily caches (SOL + BTC) with any
//    newly completed bars; on fetch failure it runs on cache and the state is
//    labelled STALE with the last bar date. It NEVER invents bars.
//  - The R1 state machine is STREAMING: its state (in/out, stop latch, entry,
//    peak) persists in state/shadow_n3.json and advances one bar at a time,
//    exactly mirroring research_v8/n3_risk.py _interior_exit_machine. At
//    inception the machine is caught up over full history WITHOUT booking
//    (no backfilled trades — forward means forward); if it is mid-episode
//    long, the ledger takes an inception entry at the last close, flagged
//    mid-episode, following the paper_runner convention.
//  - Idempotent per day: bars are processed strictly after last_processed_t,
//    and every booked trade carries a deterministic intent-style ID
//    (shadow_n3_<entry|exit>_<bar-date>) recorded in booked_intents; a
//    re-run on the same day processes zero new bars and books nothing twice.
//  - Costs: the desk's conservative model (backtest/costs.js, 0.53% round
//    trip = 0.265%/side) booked on every entry and exit. Fills are modelled
//    at the daily close (fill_source: modelled_daily_close) — a daily shadow
//    has no executable quote to book against, and it does not pretend to.
//  - Judge (quick_lane/judge.js, Phase 12): called on ENTRY and EXIT days
//    only, verdict logged alongside the trade in logs/shadow_n3.jsonl and in
//    state.judge_stats. The judge does NOT block shadow trades — the shadow
//    exists to measure taken-vs-vetoed outcomes forward, per the
//    pre-committed trust criteria in research_v9/QUICK_LANE.md.
// Usage: node shadow_n3.js
// ============================================================================
const fs = require('fs'); const path = require('path');
const { execFile } = require('child_process');
const { config } = require('./config');
const { costPerSideV2 } = require('./backtest/costs');

const HOST = 'https://data-api.binance.vision';
const DAY_MS = 86400000;
const SOL_FILE = path.join(__dirname, 'data', 'solusdt_1d.json');
const BTC_FILE = path.join(__dirname, 'data', 'btcusdt_1d.json');
const STATE_FILE = path.join(config.stateDir, 'shadow_n3.json');
const LOG_FILE = path.join(__dirname, 'logs', 'shadow_n3.jsonl');
const ATR_LEN = 14, ATR_MULT = 3;
const LOOKBACKS = [5, 10, 20, 30, 60, 90, 150, 250, 360];
const INR_PER_SOL_REF = 6555.78; // 2026-11-29 reference rate (paper_runner convention) — approximate display only

// ---------------------------------------------------------------------------
// Signal primitives — copied from research/ideas_v2/n3_btc_lead_donchian.js so
// the ensemble fraction S is available for reporting/judge features. The main
// run CROSS-CHECKS these positions against the candidate module's own
// positions() on the live bars and refuses to book on any divergence.
// ---------------------------------------------------------------------------
function donchianState(closes, n) {
  const N = closes.length;
  const state = new Array(N).fill(0);
  const maxQ = [], minQ = [];
  let maxH = 0, minH = 0, inLong = false;
  for (let t = 0; t < N; t++) {
    if (t >= 1) {
      const i = t - 1, v = closes[i];
      while (maxQ.length > maxH && closes[maxQ[maxQ.length - 1]] <= v) maxQ.pop();
      maxQ.push(i);
      while (minQ.length > minH && closes[minQ[minQ.length - 1]] >= v) minQ.pop();
      minQ.push(i);
    }
    while (maxH < maxQ.length && maxQ[maxH] < t - n) maxH++;
    while (minH < minQ.length && minQ[minH] < t - n) minH++;
    if (t >= n) {
      const hi = closes[maxQ[maxH]], lo = closes[minQ[minH]], mid = 0.5 * (hi + lo);
      if (!inLong && closes[t] > hi) inLong = true;
      else if (inLong && closes[t] <= mid) inLong = false;
    }
    state[t] = inLong ? 1 : 0;
  }
  return state;
}
function percentileLinear(values, p) {
  const s = values.slice().sort((a, b) => a - b);
  if (!s.length) return NaN;
  const rank = (p / 100) * (s.length - 1);
  const lo = Math.floor(rank), hi = Math.ceil(rank);
  return lo === hi ? s[lo] : s[lo] + (s[hi] - s[lo]) * (rank - lo);
}
/** Ensemble fraction S per bar (mean of the 9 members' long states). */
function ensembleS(closes) {
  const members = LOOKBACKS.map(n => donchianState(closes, n));
  const S = new Array(closes.length);
  for (let t = 0; t < closes.length; t++) { let s = 0; for (let m = 0; m < members.length; m++) s += members[m][t]; S[t] = s / members.length; }
  return S;
}
/** Gated ensemble positions on an arbitrary closes series (candidate-identical). */
function ensemblePositions(closes) {
  const N = closes.length;
  const S = ensembleS(closes);
  const logret = new Array(N).fill(0);
  for (let t = 1; t < N; t++) logret[t] = Math.log(closes[t] / closes[t - 1]);
  const vol90 = new Array(N).fill(NaN);
  let sum = 0, sumsq = 0;
  for (let t = 0; t < N; t++) {
    sum += logret[t]; sumsq += logret[t] * logret[t];
    if (t >= 90) { const out = logret[t - 90]; sum -= out; sumsq -= out * out; }
    if (t >= 90) {
      const mean = sum / 90;
      const varr = Math.max(0, (sumsq - 90 * mean * mean) / 89);
      vol90[t] = Math.sqrt(varr) * Math.sqrt(365);
    }
  }
  const pos = new Array(N).fill(0);
  let inPos = false;
  for (let t = 0; t < N; t++) {
    const target = S[t] >= 0.5;
    if (target && !inPos) {
      let blocked = false;
      if (!Number.isNaN(vol90[t]) && t >= 365) {
        const hist = [];
        for (let i = Math.max(90, t - 365); i < t; i++) if (!Number.isNaN(vol90[i])) hist.push(vol90[i]);
        if (hist.length >= 100 && vol90[t] > percentileLinear(hist, 90)) blocked = true;
      }
      if (!blocked) inPos = true;
    } else if (!target) inPos = false;
    pos[t] = inPos ? 1 : 0;
  }
  return { positions: pos, S };
}
/** Wilder ATR on OHLC — identical recurrence to research_v3/v3lib.atr_ohlc. */
function wilderAtr(bars, len = ATR_LEN) {
  const n = bars.length; const out = new Array(n).fill(NaN);
  let a = null;
  for (let i = 1; i < n; i++) {
    const b = bars[i], pc = bars[i - 1].close;
    const tr = Math.max(b.high - b.low, Math.abs(b.high - pc), Math.abs(b.low - pc));
    a = a === null ? tr : (a * (len - 1) + tr) / len;
    if (i >= len) out[i] = a;
  }
  return out;
}
// ---------------------------------------------------------------------------
// R1 streaming state machine — mirrors research_v8/n3_risk.py
// _interior_exit_machine step-for-step, including the stop latch: a stop exit
// ends the trade and the position stays flat until the base target itself
// goes flat and then long again (no re-entry into the same episode).
// ---------------------------------------------------------------------------
function createMachine() { return { inPos: false, stopped: false, entryT: null, peak: null }; }
/** Advance one bar. Returns { pos, event } — event is null or
    { type: 'entry'|'exit', reason: 'ensemble_entry'|'ensemble_exit'|'atr_stop' }. */
function stepMachine(m, target, close, atr) {
  let event = null;
  if (!target) {
    if (m.inPos) event = { type: 'exit', reason: 'ensemble_exit' };
    m.inPos = false; m.stopped = false; m.entryT = null; m.peak = null;
  } else if (!m.inPos && !m.stopped) {
    m.inPos = true; m.entryT = null; m.peak = close; // entryT stamped by caller (needs bar t)
    event = { type: 'entry', reason: 'ensemble_entry' };
  }
  if (m.inPos) {
    m.peak = Math.max(m.peak, close);
    if (Number.isFinite(atr) && m.peak - close > ATR_MULT * atr) {
      m.inPos = false; m.stopped = true; m.entryT = null; m.peak = null;
      return { pos: 0, event: { type: 'exit', reason: 'atr_stop' } };
    }
    return { pos: 1, event };
  }
  return { pos: 0, event };
}
// ---------------------------------------------------------------------------
// Forward criteria — the desk's consistent-paper-profit definition
// (research/paper_runner.js consistentPaperProfit), evaluated honestly for a
// single forward run: the degradation term has no walk-forward twin here, so
// it is reported as NOT ASSESSABLE and `consistent` can never read true until
// every term is assessable AND met.
// ---------------------------------------------------------------------------
function computeCriteria(state, nowMs) {
  const L = state.ledger;
  const days = Math.max(0, (nowMs - new Date(state.inception.at).getTime()) / DAY_MS);
  const eq = L.equity_curve;
  const lastEq = eq.length ? eq[eq.length - 1].equity_sol : state.start_sol_equiv;
  let peak = -Infinity, maxDd = 0;
  for (const p of eq) { peak = Math.max(peak, p.equity_sol); if (peak > 0) maxDd = Math.max(maxDd, (peak - p.equity_sol) / peak); }
  const netMarkedSol = lastEq - state.start_sol_equiv;
  const closed = L.trades || 0;
  const js = state.judge_stats;
  const judged = js.entries.judged + js.exits.judged;
  const vetoed = js.entries.vetoed + js.exits.vetoed;
  const criteria = {
    weeks_ge_2: days >= 14,
    closed_trades_ge_30: closed >= 30,
    net_positive_after_conservative_costs: netMarkedSol > 0,
    degradation_ge_0_5: null, // NOT ASSESSABLE forward — no walk-forward twin for a single live-state run
    no_single_trade_over_25pct_of_net: (closed > 0 && netMarkedSol > 0) ? Math.abs(L.best_trade_pnl_sol || 0) <= 0.25 * netMarkedSol : false,
    max_dd_lt_15pct: maxDd < 0.15,
  };
  return {
    days_running: +days.toFixed(2),
    closed_trades: closed,
    wins: L.wins || 0,
    win_rate: closed ? +(L.wins / closed).toFixed(3) : null,
    realised_pnl_sol: +(L.realised_pnl_sol || 0).toFixed(6),
    net_pnl_sol_marked: +netMarkedSol.toFixed(6),
    net_pnl_pct_marked: +(lastEq / state.start_sol_equiv - 1).toFixed(4),
    max_dd_pct: +(maxDd * 100).toFixed(2),
    equity_sol: +lastEq.toFixed(6),
    judge: {
      judged_events: judged, vetoed, approved: judged - vetoed,
      veto_rate: judged ? +(vetoed / judged).toFixed(3) : null,
      errors: js.errors,
      outcome_tracking: 'pending — vetoed-vs-taken outcome comparison accrues as judged trades close; the judge never blocks shadow trades, by design',
    },
    desk_consistent_profit: {
      criteria,
      consistent: false,
      why_not: 'degradation is not assessable on a single forward run, and closed trades are far below 30 — both must clear before this can ever read true',
    },
    horizon_note: 'N3 produced 35 closed trades in the 1,597-bar (4.4y) in-sample window (~8/yr, R1 stops included in that family count). At that episode rate, >=30 forward closed trades takes roughly 4 years; the binding criterion is trade count, not the 2-week minimum. This clock runs for years, and most nightly reports should be one line.',
  };
}
// ---------------------------------------------------------------------------
// Ledger booking. Fills modelled at the bar close with the conservative cost
// model charged per side — quote -> simulate -> intent ID, in that order, in
// every log line (fill_source states plainly that the quote is the close).
// ---------------------------------------------------------------------------
function intentId(kind, barT) { return `shadow_n3_${kind}_${new Date(barT).toISOString().slice(0, 10)}`; }
function bookEntry(state, bar, meta) {
  const L = state.ledger;
  const perSide = costPerSideV2('conservative').perSide;
  const notional = L.usdc_held;
  const sol = (notional / bar.close) * (1 - perSide);
  const id = intentId('entry', bar.t);
  L.sol_held = sol; L.usdc_held = 0;
  L.entry_price = bar.close; L.entry_date = new Date(bar.t).toISOString().slice(0, 10); L.entry_notional_usd = notional;
  state.booked_intents.push(id);
  return { intent_id: id, side: 'BUY', quote_price: bar.close, simulated_fill_price: +(bar.close / (1 - perSide)).toFixed(6), fill_source: 'modelled_daily_close', cost_model: 'conservative', cost_per_side_pct: +(perSide * 100).toFixed(3), cost_usd_equiv: +(notional * perSide).toFixed(4), notional_usd: +notional.toFixed(4), sol_held: +sol.toFixed(6), ...meta };
}
function bookExit(state, bar, meta) {
  const L = state.ledger;
  const perSide = costPerSideV2('conservative').perSide;
  const gross = L.sol_held * bar.close;
  const proceeds = gross * (1 - perSide);
  const pnlUsd = proceeds - (L.entry_notional_usd || 0);
  const pnlSol = pnlUsd / bar.close;
  const id = intentId('exit', bar.t);
  L.usdc_held = proceeds; L.sol_held = 0;
  L.realised_pnl_sol += pnlSol; L.realised_pnl_usd += pnlUsd;
  L.trades += 1; if (pnlUsd > 0) L.wins += 1;
  L.best_trade_pnl_sol = Math.max(L.best_trade_pnl_sol || 0, pnlSol);
  const entryPrice = L.entry_price, entryDate = L.entry_date;
  delete L.entry_price; delete L.entry_date; delete L.entry_notional_usd;
  state.booked_intents.push(id);
  return { intent_id: id, side: 'SELL', quote_price: bar.close, simulated_fill_price: +(bar.close * (1 - perSide)).toFixed(6), fill_source: 'modelled_daily_close', cost_model: 'conservative', cost_per_side_pct: +(perSide * 100).toFixed(3), cost_usd_equiv: +(gross * perSide).toFixed(4), proceeds_usd: +proceeds.toFixed(4), entry_price: entryPrice, entry_date: entryDate, pnl_usd: +pnlUsd.toFixed(4), pnl_sol: +pnlSol.toFixed(6), ...meta };
}
// ---------------------------------------------------------------------------
// Core run. opts: { solBars, btcBars, stateFile, logFile, judgeFn|null, now,
//                   dataMeta: { stale, lastBarDate, refreshedBars } }
// judgeFn(setup) must resolve to { score, veto, reasons, ... } and never
// throw (quick_lane/judge.js satisfies this); a throwing judge is caught and
// recorded as a judge error — it still never blocks the shadow trade.
// ---------------------------------------------------------------------------
async function runShadow(opts) {
  const { solBars, btcBars, stateFile, logFile } = opts;
  const now = opts.now || new Date();
  const judgeFn = opts.judgeFn || null;
  const dataMeta = opts.dataMeta || { stale: false, lastBarDate: null, refreshedBars: 0 };
  const log = (event, data) => {
    fs.mkdirSync(path.dirname(logFile), { recursive: true });
    const line = { ts: now.toISOString(), mode: 'SHADOW_PAPER', strategy: 'n3_btc_lead_donchian+r1_atr_trail', event, ...data };
    fs.appendFileSync(logFile, JSON.stringify(line) + '\n');
    return line;
  };
  // Signal series over the full history (causal machines — prefix-stable).
  const btcCloses = btcBars.map(b => b.close);
  const { positions: btcPos, S } = ensemblePositions(btcCloses);
  const btcPosByT = new Map(btcBars.map((b, i) => [b.t, btcPos[i]]));
  const btcSByT = new Map(btcBars.map((b, i) => [b.t, S[i]]));
  const atr = wilderAtr(solBars);
  const solIdxByT = new Map(solBars.map((b, i) => [b.t, i]));
  const lastBar = solBars[solBars.length - 1];

  let state = null;
  try { state = JSON.parse(fs.readFileSync(stateFile, 'utf8')); } catch (_) { /* first run */ }

  async function judgeFor(kind, bar, extra) {
    if (!judgeFn) return null;
    const i = solIdxByT.get(bar.t);
    const closes = solBars.map(b => b.close);
    const pct = (a, b) => (b ? +(((a / b) - 1) * 100).toFixed(2) : null);
    const setup = {
      asset: 'SOLUSDT (Solana, spot)',
      strategy_id: 'n3_btc_lead_donchian+r1_atr_trail (forward shadow)',
      timeframe: '1d',
      signal: kind === 'entry' ? 'candidate_long_entry' : 'candidate_exit',
      features: {
        bar_date: new Date(bar.t).toISOString().slice(0, 10),
        sol_close: bar.close,
        btc_ensemble_S: +((btcSByT.get(bar.t) ?? 0)).toFixed(3),
        sol_ret_7d_pct: pct(bar.close, i >= 7 ? closes[i - 7] : null),
        sol_ret_30d_pct: pct(bar.close, i >= 30 ? closes[i - 30] : null),
        atr14: Number.isFinite(atr[i]) ? +atr[i].toFixed(4) : null,
        atr_stop_level: extra.stopLevel ?? null,
      },
      regime_labels: { btc_ensemble: (btcSByT.get(bar.t) ?? 0) >= 0.5 ? 'majority_long' : 'majority_flat', event: kind, exit_reason: extra.reason || null },
      cost_estimate: { round_trip_pct_conservative: 0.53, note: 'desk conservative model, booked per side in the shadow ledger' },
      risk_state: { shadow_max_dd_pct_so_far: (state && state.forward_criteria) ? state.forward_criteria.max_dd_pct : 0, note: 'forward shadow of a gate-REJECTED configuration (DD cap + DSR); judge verdict is recorded, never enforced' },
      position_state: kind === 'entry' ? 'flat -> long' : 'long -> flat',
    };
    let verdict;
    try { verdict = await judgeFn(setup); }
    catch (e) { verdict = { score: 0, veto: true, reasons: [`judge_threw: ${e.message}`], error: true }; }
    const bucket = kind === 'entry' ? state.judge_stats.entries : state.judge_stats.exits;
    bucket.judged += 1; if (verdict.veto) bucket.vetoed += 1;
    if (verdict.error) state.judge_stats.errors += 1;
    state.judge_stats.last = { at: now.toISOString(), event: kind, score: verdict.score, veto: !!verdict.veto };
    return { score: verdict.score, veto: !!verdict.veto, reasons: verdict.reasons || [], model: verdict.model || null, latency_ms: verdict.latency_ms || null, error: !!verdict.error, enforced: false };
  }

  const newEvents = [];
  let newBarsProcessed = 0;
  if (!state) {
    // INCEPTION: catch the machine up over full history WITHOUT booking, then
    // take the ledger live from the last bar (paper_runner convention).
    const m = createMachine();
    for (let i = 0; i < solBars.length; i++) {
      const target = (btcPosByT.get(solBars[i].t) || 0) === 1;
      const before = m.inPos;
      stepMachine(m, target, solBars[i].close, atr[i]);
      if (!before && m.inPos) m.entryT = solBars[i].t;
    }
    state = {
      strategy: 'n3_btc_lead_donchian+r1_atr_trail', mode: 'SHADOW_PAPER',
      capital_inr: 500, start_sol_equiv: config.totalCapitalSol,
      inception: { at: now.toISOString(), bar_t: lastBar.t, bar_date: new Date(lastBar.t).toISOString().slice(0, 10), price: lastBar.close, mid_episode: !!m.inPos },
      last_processed_t: lastBar.t,
      data: { stale: !!dataMeta.stale, last_bar_date: new Date(lastBar.t).toISOString().slice(0, 10), refreshed_bars: dataMeta.refreshedBars || 0 },
      machine: { in_pos: !!m.inPos, stopped: !!m.stopped, entry_t: m.entryT, peak_close: m.peak },
      ledger: { usdc_held: config.totalCapitalSol * lastBar.close, sol_held: 0, realised_pnl_sol: 0, realised_pnl_usd: 0, trades: 0, wins: 0, best_trade_pnl_sol: 0, equity_curve: [] },
      booked_intents: [],
      judge_stats: { entries: { judged: 0, vetoed: 0 }, exits: { judged: 0, vetoed: 0 }, errors: 0, last: null },
      forward_criteria: null, updated_at: now.toISOString(),
    };
    if (m.inPos) {
      const stopLevel = m.peak !== null && Number.isFinite(atr[solBars.length - 1]) ? +(m.peak - ATR_MULT * atr[solBars.length - 1]).toFixed(4) : null;
      const judge = await judgeFor('entry', lastBar, { reason: 'inception_mid_episode', stopLevel });
      const booked = bookEntry(state, lastBar, { reason: 'inception_mid_episode', machine_entry_t: m.entryT });
      newEvents.push(log('shadow_entry', { bar_date: state.inception.bar_date, ...booked, judge }));
    } else {
      log('shadow_inception', { bar_date: state.inception.bar_date, position: 'flat', btc_ensemble_S: +((btcSByT.get(lastBar.t) ?? 0)).toFixed(3) });
    }
  } else {
    // FORWARD: advance strictly over bars newer than last_processed_t.
    const m = { inPos: !!state.machine.in_pos, stopped: !!state.machine.stopped, entryT: state.machine.entry_t, peak: state.machine.peak_close };
    state.data = { stale: !!dataMeta.stale, last_bar_date: new Date(lastBar.t).toISOString().slice(0, 10), refreshed_bars: dataMeta.refreshedBars || 0 };
    for (const bar of solBars) {
      if (bar.t <= state.last_processed_t) continue;
      newBarsProcessed++;
      const i = solIdxByT.get(bar.t);
      const target = (btcPosByT.get(bar.t) || 0) === 1;
      const { event } = stepMachine(m, target, bar.close, atr[i]);
      if (event && event.type === 'entry') {
        m.entryT = bar.t;
        const stopLevel = Number.isFinite(atr[i]) ? +(bar.close - ATR_MULT * atr[i]).toFixed(4) : null;
        const judge = await judgeFor('entry', bar, { reason: event.reason, stopLevel });
        const booked = bookEntry(state, bar, { reason: event.reason });
        newEvents.push(log('shadow_entry', { bar_date: new Date(bar.t).toISOString().slice(0, 10), ...booked, judge }));
      } else if (event && event.type === 'exit') {
        const judge = await judgeFor('exit', bar, { reason: event.reason, stopLevel: null });
        const booked = bookExit(state, bar, { reason: event.reason });
        newEvents.push(log('shadow_exit', { bar_date: new Date(bar.t).toISOString().slice(0, 10), ...booked, judge }));
      }
      state.machine = { in_pos: !!m.inPos, stopped: !!m.stopped, entry_t: m.entryT, peak_close: m.peak };
      state.last_processed_t = bar.t;
      // Daily mark for this bar.
      const date = new Date(bar.t).toISOString().slice(0, 10);
      if (!state.ledger.equity_curve.some(p => p.date === date)) {
        const eqSol = state.ledger.sol_held + state.ledger.usdc_held / bar.close;
        state.ledger.equity_curve.push({ date, t: bar.t, equity_sol: +eqSol.toFixed(6), equity_usd: +(eqSol * bar.close).toFixed(4), price: bar.close });
      }
    }
  }
  // Inception-day mark (the forward loop above marks only newer bars).
  {
    const date = new Date(lastBar.t).toISOString().slice(0, 10);
    if (!state.ledger.equity_curve.some(p => p.date === date)) {
      const eqSol = state.ledger.sol_held + state.ledger.usdc_held / lastBar.close;
      state.ledger.equity_curve.push({ date, t: lastBar.t, equity_sol: +eqSol.toFixed(6), equity_usd: +(eqSol * lastBar.close).toFixed(4), price: lastBar.close });
    }
  }
  state.forward_criteria = computeCriteria(state, now.getTime());
  state.updated_at = now.toISOString();
  fs.mkdirSync(path.dirname(stateFile), { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify(state, null, 2));
  const lastIdx = solBars.length - 1;
  const summary = {
    strategy: state.strategy, mode: state.mode,
    data: state.data,
    last_bar_date: new Date(lastBar.t).toISOString().slice(0, 10),
    sol_close: lastBar.close,
    btc_ensemble_S: +((btcSByT.get(lastBar.t) ?? 0)).toFixed(3),
    btc_ensemble_members_long: Math.round((btcSByT.get(lastBar.t) ?? 0) * LOOKBACKS.length),
    ensemble_target: (btcPosByT.get(lastBar.t) || 0) === 1 ? 'LONG' : 'FLAT',
    machine: state.machine,
    position: state.ledger.sol_held > 0 ? 'LONG' : 'FLAT',
    atr14: Number.isFinite(atr[lastIdx]) ? +atr[lastIdx].toFixed(4) : null,
    atr_stop_level: state.machine.in_pos && state.machine.peak_close !== null && Number.isFinite(atr[lastIdx]) ? +(state.machine.peak_close - ATR_MULT * atr[lastIdx]).toFixed(4) : null,
    equity_sol: state.forward_criteria.equity_sol,
    equity_inr_approx: +(state.forward_criteria.equity_sol * INR_PER_SOL_REF).toFixed(2),
    new_events: newEvents.map(e => e.event),
    forward_criteria: state.forward_criteria,
  };
  log('shadow_cycle', { bar_date: summary.last_bar_date, new_bars_processed: newBarsProcessed, position: summary.position, equity_sol: summary.equity_sol, closed_trades: state.forward_criteria.closed_trades, stale: !!dataMeta.stale });
  return summary;
}
// ---------------------------------------------------------------------------
// Live data refresh — extend a Binance Vision daily cache with newly
// completed bars (curl transport, same as backtest/binance.js). On any
// failure: return the cache untouched, stale=true. Never invents bars.
// ---------------------------------------------------------------------------
function fetchKlinesSymbol(symbol, startTime) {
  return new Promise((resolve, reject) => {
    execFile('curl', ['-s', '--max-time', '30', `${HOST}/api/v3/klines?symbol=${symbol}&interval=1d&startTime=${startTime}&limit=1000`],
      { maxBuffer: 16 * 1024 * 1024 }, (err, stdout) => {
        if (err) return reject(err);
        try { const rows = JSON.parse(stdout); if (!Array.isArray(rows)) throw new Error('non-array klines response'); resolve(rows); }
        catch (e) { reject(e); }
      });
  });
}
async function refreshCache(symbol, file) {
  const cache = JSON.parse(fs.readFileSync(file, 'utf8'));
  const bars = cache.bars.slice();
  const lastT = bars[bars.length - 1].t;
  try {
    const rows = await fetchKlinesSymbol(symbol, lastT);
    const nowMs = Date.now();
    let added = 0;
    for (const k of rows) {
      const b = { t: k[0], open: +k[1], high: +k[2], low: +k[3], close: +k[4], volume: +k[5] };
      if (b.t <= lastT) continue;              // already cached (the startTime bar itself)
      if (b.t + DAY_MS > nowMs) continue;      // still-open candle — never booked
      bars.push(b); added++;
    }
    if (added > 0) {
      bars.sort((a, b) => a.t - b.t);
      const meta = { ...cache.meta, rows: bars.length, end: new Date(bars[bars.length - 1].t).toISOString(), fetched_at: new Date().toISOString(), from_cache: false };
      fs.writeFileSync(file, JSON.stringify({ meta, bars }));
    }
    return { bars, added, stale: false };
  } catch (e) {
    return { bars, added: 0, stale: true, error: e.message };
  }
}
// ---------------------------------------------------------------------------
async function main() {
  const sol = await refreshCache('SOLUSDT', SOL_FILE);
  const btc = await refreshCache('BTCUSDT', BTC_FILE);
  const stale = sol.stale || btc.stale;
  const solBars = sol.bars, btcBars = btc.bars;
  // Fidelity check: this file's ensemble copy vs the candidate module's own
  // positions() on the live bars. Any divergence = book nothing, fail loud.
  const candidate = require('./research/ideas_v2/n3_btc_lead_donchian');
  const deskPos = candidate.positions(solBars);
  const { positions: myBtcPos } = ensemblePositions(btcBars.map(b => b.close));
  const myByT = new Map(btcBars.map((b, i) => [b.t, myBtcPos[i]]));
  let mismatches = 0;
  for (let i = 0; i < solBars.length; i++) if ((myByT.get(solBars[i].t) || 0) !== deskPos[i]) mismatches++;
  if (mismatches > 0) { console.error(`FIDELITY CHECK FAILED: ${mismatches} position mismatches vs n3_btc_lead_donchian — booking nothing`); process.exitCode = 1; return; }
  const { judgeSetup } = require('./quick_lane/judge');
  const summary = await runShadow({
    solBars, btcBars, stateFile: STATE_FILE, logFile: LOG_FILE, judgeFn: judgeSetup,
    dataMeta: { stale, lastBarDate: new Date(solBars[solBars.length - 1].t).toISOString().slice(0, 10), refreshedBars: sol.added + btc.added },
  });
  console.log(JSON.stringify({ fidelity_check: 'pass', refreshed: { sol_added: sol.added, btc_added: btc.added }, ...summary }, null, 2));
}
if (require.main === module) { main().catch(e => { console.error('shadow_n3_error', e.message); process.exitCode = 1; }); }
module.exports = { runShadow, createMachine, stepMachine, wilderAtr, ensembleS, ensemblePositions, computeCriteria, intentId, refreshCache };
