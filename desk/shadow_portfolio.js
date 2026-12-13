'use strict';
// ============================================================================
// SHADOW CHAMPION PORTFOLIO — FORWARD PAPER RUNNER (Phase 33 Wing 4).
// PAPER ONLY. No wallet, no keys, nothing sent anywhere except the judge's
// model call (public market features only, same as the other shadows).
// DRY_RUN/LIVE untouched.
//
// Why this exists: the CHAMPION PORTFOLIO — 50/50 Champion / D1 sleeves,
// Phase 17 (research_v14/SYSTEM_V2.md §B, Phase 14 method) — is the desk's
// CONFIGURATION OF RECORD: Sharpe 1.658, PF 8.067, DSR 0.7236 and max DD
// 33.745% (conservative) on the IS window — the closest any configuration
// has come to the frozen gates (DD cap 30%, DSR > 0.95), REJECTED on
// exactly those two. Both of its sleeves already had forward clocks
// (shadow_n3.js for the N3 family, shadow_champion.js for the Champion);
// the portfolio itself — the thing that would actually be traded if
// anything ever were — had none. This is that clock.
//
// Composition (Phase 14/17 method, forward form): two independent sleeve
// ledgers, each funded with HALF the virtual capital (0.038 SOL worth),
// each trading its own frozen position series with the desk conservative
// cost model on its own trades; portfolio equity = the sum. (The Phase
// 17 backtest composed per-bar net log returns by their mean — the
// 50/50 capital split is the same 50/50 weighting in forward-accounting
// form; the REPORT in research_v26/portfolio_clock/ reproduces the
// Phase 17 record from the composed return stream as fidelity evidence.)
//   Sleeve A = CHAMPION (N3 + BTC-DVOL entry gate + R1 3xATR stop):
//     streaming machines imported VERBATIM from shadow_champion.js.
//   Sleeve B = D1 (SOL 9-lookback Donchian ensemble, S>=0.5, vol-p90
//     no-entry): streaming port below of research/ideas_v2/
//     d1_donchian_ensemble.js — same lookbacks, same threshold, same
//     gate; the batch candidate remains the fidelity reference.
//
// Mechanics (cloned from the proven shadow_champion.js pattern):
//  - Each run refreshes the Binance Vision daily caches (SOL + BTC) and
//    extends the BTC DVOL series from Deribit exactly as
//    shadow_champion.js does. On any fetch failure the runner proceeds
//    on cache, staleness labelled (STALE / STALE-DVOL with dates). It
//    NEVER invents bars or IV data.
//  - FIDELITY: every live run cross-checks BOTH streaming sleeves
//    against their candidate modules' own positions() on the live bars
//    (Champion candidate + D1 candidate); any divergence books nothing
//    and fails loud.
//  - Idempotent per day: bars processed strictly after last_processed_t;
//    deterministic intent IDs (shadow_portfolio_<sleeve>_<entry|exit>_<
//    bar-date>) in booked_intents. A re-run on the same day books
//    nothing twice.
//  - Costs: desk conservative model (backtest/costs.js, 0.53% RT =
//    0.265%/side) per sleeve entry/exit; fills modelled at the daily
//    close (fill_source: modelled_daily_close).
//  - Judge (quick_lane/judge.js, Phase 12): called on ENTRY and EXIT
//    days per sleeve, verdict logged alongside the trade and accumulated
//    in judge_stats. The judge does NOT block shadow trades.
//  - At inception the machines are caught up over full history WITHOUT
//    booking (no backfilled trades); a sleeve mid-episode long takes a
//    flagged inception entry at the last close (paper_runner convention,
//    same as the other shadows).
// Usage: node shadow_portfolio.js   (npm run shadow:portfolio)
// ============================================================================
const fs = require('fs'); const path = require('path');
const { config } = require('./config');
const { costPerSideV2 } = require('./backtest/costs');
const { ensemblePositions, wilderAtr, refreshCache } = require('./shadow_n3');
const {
  createChampionMachine, stepChampion, championPositionsStreaming, dvolSeries,
  refreshDvol,
} = require('./shadow_champion');

const DAY_MS = 86400000;
const SOL_FILE = path.join(__dirname, 'data', 'solusdt_1d.json');
const BTC_FILE = path.join(__dirname, 'data', 'btcusdt_1d.json');
const DVOL_FILE = path.join(__dirname, 'research_v10', 'data_cache', 'dvol_btc.json');
const STATE_FILE = path.join(config.stateDir, 'shadow_portfolio.json');
const LOG_FILE = path.join(__dirname, 'logs', 'shadow_portfolio.jsonl');
const ATR_LEN = 14, ATR_MULT = 3;
const LOOKBACKS = [5, 10, 20, 30, 60, 90, 150, 250, 360];
const SLEEVE_WEIGHT = 0.5; // frozen 50/50 — no re-weighting was ever attempted (Phase 17)
const INR_PER_SOL_REF = 6555.78; // 2026-11-29 reference rate (paper_runner convention) — approximate display only
const STRATEGY = 'champion_portfolio_5050';

// ---------------------------------------------------------------------------
// D1 streaming machine — faithful port of the batch candidate
// (research/ideas_v2/d1_donchian_ensemble.js). The candidate computes, per
// bar t: 9 Donchian member states (enter long-state on close > prior-n-day
// high, prior window EXCLUDES the current bar; exit at close <= channel
// midpoint), S = fraction in long-state, vol90 (annualised stdev ddof=1
// of the trailing 90 daily log returns, logret[0] = 0, running-sum form),
// and a position latch: enter when S >= 0.5 unless vol90[t] exceeds the
// p90 of the prior 365 vol90 values (hist = vol90[max(90, t-365)..t-1],
// >=100 required, and only from t >= 365); exit when S < 0.5.
// The machine below carries exactly that state: member latches, a
// 360-close ring (the widest Donchian window), the running logret
// sum/sumsq with a 91-deep logret ring (the batch code's own arithmetic
// order), and the trailing vol90 history (<=365 defined values).
// d1PositionsStreaming() walks it over full history; the live run
// cross-checks it against the candidate's positions() every time.
// ---------------------------------------------------------------------------
function percentileLinear(values, p) {
  const s = values.slice().sort((a, b) => a - b);
  if (!s.length) return NaN;
  const rank = (p / 100) * (s.length - 1);
  const lo = Math.floor(rank), hi = Math.ceil(rank);
  return lo === hi ? s[lo] : s[lo] + (s[hi] - s[lo]) * (rank - lo);
}
function createD1Machine() {
  return {
    barsSeen: 0,               // == t of the NEXT bar to process
    members: LOOKBACKS.map(() => false), // Donchian long-state latches
    inPos: false,              // D1 position latch (after the vol gate)
    entryT: null,
    closesRing: [],            // closes[.. t-1], capped at 360 (widest window)
    logretRing: [],            // last <=91 log returns (batch running-sum form)
    lrSum: 0, lrSumsq: 0,      // running sum/sumsq over the trailing 90 logrets
    vol90Hist: [],             // defined vol90 values, capped at 365
    lastVol90: NaN, lastS: 0,
  };
}
/** Advance one bar (close + timestamp). Returns { pos, S, vol90, event } —
    event null or { type: 'entry'|'exit', reason }. */
function stepD1(m, close, t) {
  const idx = m.barsSeen;
  // --- vol90 (batch arithmetic: add logret[t], drop logret[t-90] at t>=90)
  const prevClose = m.closesRing.length ? m.closesRing[m.closesRing.length - 1] : null;
  const logret = idx === 0 ? 0 : Math.log(close / prevClose);
  m.logretRing.push(logret); if (m.logretRing.length > 91) m.logretRing.shift();
  m.lrSum += logret; m.lrSumsq += logret * logret;
  if (idx >= 90) { const out = m.logretRing[0]; m.lrSum -= out; m.lrSumsq -= out * out; }
  let vol90 = NaN;
  if (idx >= 90) {
    const mean = m.lrSum / 90;
    const varr = Math.max(0, (m.lrSumsq - 90 * mean * mean) / 89);
    vol90 = Math.sqrt(varr) * Math.sqrt(365);
  }
  m.lastVol90 = vol90;
  // --- Donchian members over closes[t-n .. t-1] (ring = closes before t)
  let sCount = 0;
  for (let k = 0; k < LOOKBACKS.length; k++) {
    const n = LOOKBACKS[k];
    if (idx >= n) {
      const ring = m.closesRing;
      let hi = -Infinity, lo = Infinity;
      for (let i = ring.length - n; i < ring.length; i++) { if (ring[i] > hi) hi = ring[i]; if (ring[i] < lo) lo = ring[i]; }
      const mid = 0.5 * (hi + lo);
      if (!m.members[k] && close > hi) m.members[k] = true;
      else if (m.members[k] && close <= mid) m.members[k] = false;
    }
    if (m.members[k]) sCount++;
  }
  const S = sCount / LOOKBACKS.length;
  m.lastS = S;
  // --- position latch with the vol-p90 no-entry gate
  let event = null;
  const target = S >= 0.5;
  if (target && !m.inPos) {
    let blocked = false;
    if (!Number.isNaN(vol90) && idx >= 365) {
      const hist = m.vol90Hist;
      if (hist.length >= 100 && vol90 > percentileLinear(hist, 90)) blocked = true;
    }
    if (!blocked) { m.inPos = true; m.entryT = t; event = { type: 'entry', reason: 'd1_ensemble_entry' }; }
  } else if (!target && m.inPos) {
    m.inPos = false; m.entryT = null; event = { type: 'exit', reason: 'd1_ensemble_exit' };
  }
  // --- bookkeeping: current close joins the ring; vol90 joins its history
  m.closesRing.push(close); if (m.closesRing.length > 360) m.closesRing.shift();
  if (!Number.isNaN(vol90)) { m.vol90Hist.push(vol90); if (m.vol90Hist.length > 365) m.vol90Hist.shift(); }
  m.barsSeen++;
  return { pos: m.inPos ? 1 : 0, S, vol90, event };
}
/** Full-history streaming D1 -> { positions, S } per SOL bar (fidelity). */
function d1PositionsStreaming(closes) {
  const m = createD1Machine();
  const positions = new Array(closes.length);
  const S = new Array(closes.length);
  for (let i = 0; i < closes.length; i++) {
    const r = stepD1(m, closes[i], i);
    positions[i] = r.pos; S[i] = r.S;
  }
  return { positions, S };
}

// ---------------------------------------------------------------------------
// Forward criteria — the desk's consistent-paper-profit definition,
// evaluated on the COMBINED portfolio ledger (same honest treatment as
// the other shadows: degradation NOT ASSESSABLE forward, so `consistent`
// can never read true until every term is assessable AND met).
// ---------------------------------------------------------------------------
function computeCriteria(state, nowMs) {
  const days = Math.max(0, (nowMs - new Date(state.inception.at).getTime()) / DAY_MS);
  const eq = state.equity_curve;
  const lastEq = eq.length ? eq[eq.length - 1].equity_sol : state.start_sol_equiv;
  let peak = -Infinity, maxDd = 0;
  for (const p of eq) { peak = Math.max(peak, p.equity_sol); if (peak > 0) maxDd = Math.max(maxDd, (peak - p.equity_sol) / peak); }
  const netMarkedSol = lastEq - state.start_sol_equiv;
  let closed = 0, wins = 0, realisedSol = 0, bestTrade = 0;
  for (const key of Object.keys(state.sleeves)) {
    const L = state.sleeves[key].ledger;
    closed += L.trades || 0; wins += L.wins || 0;
    realisedSol += L.realised_pnl_sol || 0;
    bestTrade = Math.max(bestTrade, L.best_trade_pnl_sol || 0);
  }
  const js = state.judge_stats;
  const judged = js.entries.judged + js.exits.judged;
  const vetoed = js.entries.vetoed + js.exits.vetoed;
  const criteria = {
    weeks_ge_2: days >= 14,
    closed_trades_ge_30: closed >= 30,
    net_positive_after_conservative_costs: netMarkedSol > 0,
    degradation_ge_0_5: null, // NOT ASSESSABLE forward — no walk-forward twin for a single live-state run
    no_single_trade_over_25pct_of_net: (closed > 0 && netMarkedSol > 0) ? Math.abs(bestTrade) <= 0.25 * netMarkedSol : false,
    max_dd_lt_15pct: maxDd < 0.15,
  };
  return {
    days_running: +days.toFixed(2),
    closed_trades: closed,
    wins,
    win_rate: closed ? +(wins / closed).toFixed(3) : null,
    realised_pnl_sol: +realisedSol.toFixed(6),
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
    horizon_note: 'The Phase 17 portfolio produced 31 closed sleeve trades over the 1,597-bar (4.4y) IS window (~7/yr across both sleeves). At that episode rate, >=30 forward closed trades takes roughly 4+ years; the binding criterion is trade count, not the 2-week minimum. This clock runs for years, and most nightly reports should be one line.',
  };
}
// ---------------------------------------------------------------------------
// Sleeve ledger booking — identical economics to shadow_champion
// (conservative cost per side, fills modelled at the daily close),
// portfolio intent IDs namespaced per sleeve.
// ---------------------------------------------------------------------------
function intentId(sleeve, kind, barT) { return `shadow_portfolio_${sleeve}_${kind}_${new Date(barT).toISOString().slice(0, 10)}`; }
function newSleeveLedger(usdcHeld) {
  return { usdc_held: usdcHeld, sol_held: 0, realised_pnl_sol: 0, realised_pnl_usd: 0, trades: 0, wins: 0, best_trade_pnl_sol: 0 };
}
function bookEntry(state, sleeveKey, bar, meta) {
  const L = state.sleeves[sleeveKey].ledger;
  const perSide = costPerSideV2('conservative').perSide;
  const notional = L.usdc_held;
  const sol = (notional / bar.close) * (1 - perSide);
  const id = intentId(sleeveKey, 'entry', bar.t);
  L.sol_held = sol; L.usdc_held = 0;
  L.entry_price = bar.close; L.entry_date = new Date(bar.t).toISOString().slice(0, 10); L.entry_notional_usd = notional;
  state.booked_intents.push(id);
  return { intent_id: id, sleeve: sleeveKey, side: 'BUY', quote_price: bar.close, simulated_fill_price: +(bar.close / (1 - perSide)).toFixed(6), fill_source: 'modelled_daily_close', cost_model: 'conservative', cost_per_side_pct: +(perSide * 100).toFixed(3), cost_usd_equiv: +(notional * perSide).toFixed(4), notional_usd: +notional.toFixed(4), sol_held: +sol.toFixed(6), ...meta };
}
function bookExit(state, sleeveKey, bar, meta) {
  const L = state.sleeves[sleeveKey].ledger;
  const perSide = costPerSideV2('conservative').perSide;
  const gross = L.sol_held * bar.close;
  const proceeds = gross * (1 - perSide);
  const pnlUsd = proceeds - (L.entry_notional_usd || 0);
  const pnlSol = pnlUsd / bar.close;
  const id = intentId(sleeveKey, 'exit', bar.t);
  L.usdc_held = proceeds; L.sol_held = 0;
  L.realised_pnl_sol += pnlSol; L.realised_pnl_usd += pnlUsd;
  L.trades += 1; if (pnlUsd > 0) L.wins += 1;
  L.best_trade_pnl_sol = Math.max(L.best_trade_pnl_sol || 0, pnlSol);
  const entryPrice = L.entry_price, entryDate = L.entry_date;
  delete L.entry_price; delete L.entry_date; delete L.entry_notional_usd;
  state.booked_intents.push(id);
  return { intent_id: id, sleeve: sleeveKey, side: 'SELL', quote_price: bar.close, simulated_fill_price: +(bar.close * (1 - perSide)).toFixed(6), fill_source: 'modelled_daily_close', cost_model: 'conservative', cost_per_side_pct: +(perSide * 100).toFixed(3), cost_usd_equiv: +(gross * perSide).toFixed(4), proceeds_usd: +proceeds.toFixed(4), entry_price: entryPrice, entry_date: entryDate, pnl_usd: +pnlUsd.toFixed(4), pnl_sol: +pnlSol.toFixed(6), ...meta };
}
function sleeveEquitySol(state, sleeveKey, price) {
  const L = state.sleeves[sleeveKey].ledger;
  return L.sol_held + L.usdc_held / price;
}
function portfolioEquitySol(state, price) {
  return sleeveEquitySol(state, 'champion', price) + sleeveEquitySol(state, 'd1', price);
}

// ---------------------------------------------------------------------------
// Core run. opts: { solBars, btcBars, dvolRows, stateFile, logFile,
//                   judgeFn|null, now,
//                   dataMeta: { stale, staleDvol, lastBarDate, lastDvolDate,
//                               refreshedBars, refreshedDvolPoints } }
// ---------------------------------------------------------------------------
async function runShadow(opts) {
  const { solBars, btcBars, stateFile, logFile } = opts;
  const now = opts.now || new Date();
  const judgeFn = opts.judgeFn || null;
  const dataMeta = opts.dataMeta || { stale: false, staleDvol: false, lastBarDate: null, lastDvolDate: null, refreshedBars: 0, refreshedDvolPoints: 0 };
  const log = (event, data) => {
    fs.mkdirSync(path.dirname(logFile), { recursive: true });
    const line = { ts: now.toISOString(), mode: 'SHADOW_PAPER', strategy: STRATEGY, event, ...data };
    fs.appendFileSync(logFile, JSON.stringify(line) + '\n');
    return line;
  };
  // Signal series over the full history (causal machines — prefix-stable).
  const btcCloses = btcBars.map(b => b.close);
  const { positions: btcPos, S: btcS } = ensemblePositions(btcCloses);
  const btcPosByT = new Map(btcBars.map((b, i) => [b.t, btcPos[i]]));
  const btcSByT = new Map(btcBars.map((b, i) => [b.t, btcS[i]]));
  const { spreadByT, extremeByT, dvolByT } = dvolSeries(solBars, opts.dvolRows || []);
  const atr = wilderAtr(solBars);
  const solIdxByT = new Map(solBars.map((b, i) => [b.t, i]));
  const solCloses = solBars.map(b => b.close);
  const { S: d1SFull } = d1PositionsStreaming(solCloses);
  const d1SByT = new Map(solBars.map((b, i) => [b.t, d1SFull[i]]));
  const lastBar = solBars[solBars.length - 1];
  const dateOf = (t) => new Date(t).toISOString().slice(0, 10);

  let state = null;
  try { state = JSON.parse(fs.readFileSync(stateFile, 'utf8')); } catch (_) { /* first run */ }

  async function judgeFor(sleeveKey, kind, bar, extra) {
    if (!judgeFn) return null;
    const i = solIdxByT.get(bar.t);
    const closes = solCloses;
    const pct = (a, b) => (b ? +(((a / b) - 1) * 100).toFixed(2) : null);
    const spread = spreadByT.get(bar.t);
    const setup = {
      asset: 'SOLUSDT (Solana, spot)',
      strategy_id: 'champion_portfolio_5050 (forward shadow)',
      timeframe: '1d',
      signal: kind === 'entry' ? 'candidate_long_entry' : 'candidate_exit',
      features: {
        bar_date: dateOf(bar.t),
        sleeve: sleeveKey,
        sol_close: bar.close,
        btc_ensemble_S: +((btcSByT.get(bar.t) ?? 0)).toFixed(3),
        d1_ensemble_S: +((d1SByT.get(bar.t) ?? 0)).toFixed(3),
        btc_dvol: dvolByT.has(bar.t) ? dvolByT.get(bar.t) : null,
        dvol_spread_btc_minus_sol_rv30: Number.isFinite(spread) ? +spread.toFixed(2) : null,
        dvol_gate_extreme_today: !!extremeByT.get(bar.t),
        dvol_stale: !!dataMeta.staleDvol,
        sol_ret_7d_pct: pct(bar.close, i >= 7 ? closes[i - 7] : null),
        sol_ret_30d_pct: pct(bar.close, i >= 30 ? closes[i - 30] : null),
        atr14: Number.isFinite(atr[i]) ? +atr[i].toFixed(4) : null,
        atr_stop_level: extra.stopLevel ?? null,
      },
      regime_labels: { btc_ensemble: (btcSByT.get(bar.t) ?? 0) >= 0.5 ? 'majority_long' : 'majority_flat', d1_ensemble: (d1SByT.get(bar.t) ?? 0) >= 0.5 ? 'majority_long' : 'majority_flat', dvol_gate: extremeByT.get(bar.t) ? 'extreme_blocking' : 'clear', event: kind, sleeve: sleeveKey, exit_reason: extra.reason || null },
      cost_estimate: { round_trip_pct_conservative: 0.53, note: 'desk conservative model, booked per side in the shadow sleeve ledger' },
      risk_state: { shadow_max_dd_pct_so_far: (state && state.forward_criteria) ? state.forward_criteria.max_dd_pct : 0, note: 'forward shadow of a gate-REJECTED configuration (DD cap + DSR); judge verdict is recorded, never enforced' },
      position_state: kind === 'entry' ? 'flat -> long' : 'long -> flat',
    };
    let verdict;
    try { verdict = await judgeFn(setup); }
    catch (e) { verdict = { score: 0, veto: true, reasons: [`judge_threw: ${e.message}`], error: true }; }
    const bucket = kind === 'entry' ? state.judge_stats.entries : state.judge_stats.exits;
    bucket.judged += 1; if (verdict.veto) bucket.vetoed += 1;
    if (verdict.error) state.judge_stats.errors += 1;
    state.judge_stats.last = { at: now.toISOString(), event: kind, sleeve: sleeveKey, score: verdict.score, veto: !!verdict.veto };
    return { score: verdict.score, veto: !!verdict.veto, reasons: verdict.reasons || [], model: verdict.model || null, latency_ms: verdict.latency_ms || null, error: !!verdict.error, enforced: false };
  }

  const champFromState = () => ({
    gateIn: !!(state && state.sleeves.champion.gate.in_pos),
    r1: { inPos: !!(state && state.sleeves.champion.machine.in_pos), stopped: !!(state && state.sleeves.champion.machine.stopped), entryT: state ? state.sleeves.champion.machine.entry_t : null, peak: state ? state.sleeves.champion.machine.peak_close : null },
  });
  const persistChamp = (cm) => {
    state.sleeves.champion.gate = { in_pos: !!cm.gateIn };
    state.sleeves.champion.machine = { in_pos: !!cm.r1.inPos, stopped: !!cm.r1.stopped, entry_t: cm.r1.entryT, peak_close: cm.r1.peak };
  };
  const markEquity = (bar) => {
    const date = dateOf(bar.t);
    if (!state.equity_curve.some(p => p.date === date)) {
      const eqSol = portfolioEquitySol(state, bar.close);
      state.equity_curve.push({ date, t: bar.t, equity_sol: +eqSol.toFixed(6), equity_usd: +(eqSol * bar.close).toFixed(4), price: bar.close });
    }
  };

  const newEvents = [];
  let newBarsProcessed = 0;
  if (!state) {
    // INCEPTION: catch both sleeve machines up over full history WITHOUT
    // booking, then take the ledgers live from the last bar.
    const cm = createChampionMachine();
    const dm = createD1Machine();
    for (let i = 0; i < solBars.length; i++) {
      const beforeC = cm.r1.inPos;
      stepChampion(cm, (btcPosByT.get(solBars[i].t) || 0) === 1, !!extremeByT.get(solBars[i].t), solBars[i].close, atr[i]);
      if (!beforeC && cm.r1.inPos) cm.r1.entryT = solBars[i].t;
      stepD1(dm, solBars[i].close, solBars[i].t);
    }
    const sleeveUsdc = SLEEVE_WEIGHT * config.totalCapitalSol * lastBar.close;
    state = {
      strategy: STRATEGY, mode: 'SHADOW_PAPER',
      capital_inr: 500, start_sol_equiv: config.totalCapitalSol,
      inception: { at: now.toISOString(), bar_t: lastBar.t, bar_date: dateOf(lastBar.t), price: lastBar.close, mid_episode: { champion: !!cm.r1.inPos, d1: !!dm.inPos } },
      last_processed_t: lastBar.t,
      data: { stale: !!dataMeta.stale, stale_dvol: !!dataMeta.staleDvol, last_bar_date: dateOf(lastBar.t), last_dvol_date: dataMeta.lastDvolDate || null, refreshed_bars: dataMeta.refreshedBars || 0, refreshed_dvol_points: dataMeta.refreshedDvolPoints || 0 },
      sleeves: {
        champion: { gate: { in_pos: !!cm.gateIn }, machine: { in_pos: !!cm.r1.inPos, stopped: !!cm.r1.stopped, entry_t: cm.r1.entryT, peak_close: cm.r1.peak }, ledger: newSleeveLedger(sleeveUsdc) },
        d1: { machine: dm, ledger: newSleeveLedger(sleeveUsdc) },
      },
      equity_curve: [],
      booked_intents: [],
      judge_stats: { entries: { judged: 0, vetoed: 0 }, exits: { judged: 0, vetoed: 0 }, errors: 0, last: null },
      forward_criteria: null, updated_at: now.toISOString(),
    };
    let anyInceptionEntry = false;
    if (cm.r1.inPos) {
      anyInceptionEntry = true;
      const stopLevel = cm.r1.peak !== null && Number.isFinite(atr[solBars.length - 1]) ? +(cm.r1.peak - ATR_MULT * atr[solBars.length - 1]).toFixed(4) : null;
      const judge = await judgeFor('champion', 'entry', lastBar, { reason: 'inception_mid_episode', stopLevel });
      const booked = bookEntry(state, 'champion', lastBar, { reason: 'inception_mid_episode', machine_entry_t: cm.r1.entryT });
      newEvents.push(log('shadow_entry', { bar_date: state.inception.bar_date, ...booked, judge }));
    }
    if (dm.inPos) {
      anyInceptionEntry = true;
      const judge = await judgeFor('d1', 'entry', lastBar, { reason: 'inception_mid_episode', stopLevel: null });
      const booked = bookEntry(state, 'd1', lastBar, { reason: 'inception_mid_episode', machine_entry_t: dm.entryT });
      newEvents.push(log('shadow_entry', { bar_date: state.inception.bar_date, ...booked, judge }));
    }
    if (!anyInceptionEntry) {
      log('shadow_inception', { bar_date: state.inception.bar_date, position: 'flat', btc_ensemble_S: +((btcSByT.get(lastBar.t) ?? 0)).toFixed(3), d1_ensemble_S: +((d1SByT.get(lastBar.t) ?? 0)).toFixed(3), dvol_gate_in: !!cm.gateIn, dvol_extreme: !!extremeByT.get(lastBar.t) });
    }
  } else {
    // FORWARD: advance strictly over bars newer than last_processed_t.
    const cm = champFromState();
    const dm = state.sleeves.d1.machine;
    state.data = { stale: !!dataMeta.stale, stale_dvol: !!dataMeta.staleDvol, last_bar_date: dateOf(lastBar.t), last_dvol_date: dataMeta.lastDvolDate || state.data.last_dvol_date || null, refreshed_bars: dataMeta.refreshedBars || 0, refreshed_dvol_points: dataMeta.refreshedDvolPoints || 0 };
    for (const bar of solBars) {
      if (bar.t <= state.last_processed_t) continue;
      newBarsProcessed++;
      const i = solIdxByT.get(bar.t);
      // Champion sleeve
      const cev = stepChampion(cm, (btcPosByT.get(bar.t) || 0) === 1, !!extremeByT.get(bar.t), bar.close, atr[i]).event;
      if (cev && cev.type === 'entry') {
        cm.r1.entryT = bar.t;
        const stopLevel = Number.isFinite(atr[i]) ? +(bar.close - ATR_MULT * atr[i]).toFixed(4) : null;
        const judge = await judgeFor('champion', 'entry', bar, { reason: cev.reason, stopLevel });
        const booked = bookEntry(state, 'champion', bar, { reason: cev.reason, dvol_extreme: !!extremeByT.get(bar.t) });
        newEvents.push(log('shadow_entry', { bar_date: dateOf(bar.t), ...booked, judge }));
      } else if (cev && cev.type === 'exit') {
        const judge = await judgeFor('champion', 'exit', bar, { reason: cev.reason, stopLevel: null });
        const booked = bookExit(state, 'champion', bar, { reason: cev.reason });
        newEvents.push(log('shadow_exit', { bar_date: dateOf(bar.t), ...booked, judge }));
      }
      persistChamp(cm);
      // D1 sleeve
      const dev = stepD1(dm, bar.close, bar.t).event;
      if (dev && dev.type === 'entry') {
        const judge = await judgeFor('d1', 'entry', bar, { reason: dev.reason, stopLevel: null });
        const booked = bookEntry(state, 'd1', bar, { reason: dev.reason, d1_ensemble_S: +((d1SByT.get(bar.t) ?? 0)).toFixed(3) });
        newEvents.push(log('shadow_entry', { bar_date: dateOf(bar.t), ...booked, judge }));
      } else if (dev && dev.type === 'exit') {
        const judge = await judgeFor('d1', 'exit', bar, { reason: dev.reason, stopLevel: null });
        const booked = bookExit(state, 'd1', bar, { reason: dev.reason });
        newEvents.push(log('shadow_exit', { bar_date: dateOf(bar.t), ...booked, judge }));
      }
      state.last_processed_t = bar.t;
      markEquity(bar);
    }
  }
  markEquity(lastBar); // inception-day mark (the forward loop marks only newer bars)
  state.forward_criteria = computeCriteria(state, now.getTime());
  state.updated_at = now.toISOString();
  fs.mkdirSync(path.dirname(stateFile), { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify(state, null, 2));
  const lastIdx = solBars.length - 1;
  const lastSpread = spreadByT.get(lastBar.t);
  const champPos = state.sleeves.champion.ledger.sol_held > 0;
  const d1Pos = state.sleeves.d1.ledger.sol_held > 0;
  const summary = {
    strategy: state.strategy, mode: state.mode,
    data: state.data,
    last_bar_date: dateOf(lastBar.t),
    sol_close: lastBar.close,
    btc_ensemble_S: +((btcSByT.get(lastBar.t) ?? 0)).toFixed(3),
    d1_ensemble_S: +((d1SByT.get(lastBar.t) ?? 0)).toFixed(3),
    dvol_gate: {
      btc_dvol: dvolByT.has(lastBar.t) ? dvolByT.get(lastBar.t) : null,
      spread: Number.isFinite(lastSpread) ? +lastSpread.toFixed(2) : null,
      extreme_today: !!extremeByT.get(lastBar.t),
      gate_in: !!state.sleeves.champion.gate.in_pos,
      stale_dvol: !!dataMeta.staleDvol,
      last_dvol_date: dataMeta.lastDvolDate || null,
    },
    sleeves: {
      champion: { position: champPos ? 'LONG' : 'FLAT', machine: state.sleeves.champion.machine, equity_sol: +sleeveEquitySol(state, 'champion', lastBar.close).toFixed(6), closed_trades: state.sleeves.champion.ledger.trades },
      d1: { position: d1Pos ? 'LONG' : 'FLAT', ensemble_S: +((d1SByT.get(lastBar.t) ?? 0)).toFixed(3), equity_sol: +sleeveEquitySol(state, 'd1', lastBar.close).toFixed(6), closed_trades: state.sleeves.d1.ledger.trades },
    },
    position: (champPos || d1Pos) ? 'LONG (partial or full)' : 'FLAT',
    atr14: Number.isFinite(atr[lastIdx]) ? +atr[lastIdx].toFixed(4) : null,
    atr_stop_level_champion: state.sleeves.champion.machine.in_pos && state.sleeves.champion.machine.peak_close !== null && Number.isFinite(atr[lastIdx]) ? +(state.sleeves.champion.machine.peak_close - ATR_MULT * atr[lastIdx]).toFixed(4) : null,
    equity_sol: state.forward_criteria.equity_sol,
    equity_inr_approx: +(state.forward_criteria.equity_sol * INR_PER_SOL_REF).toFixed(2),
    new_events: newEvents.map(e => e.event),
    forward_criteria: state.forward_criteria,
  };
  log('shadow_cycle', { bar_date: summary.last_bar_date, new_bars_processed: newBarsProcessed, position: summary.position, equity_sol: summary.equity_sol, closed_trades: state.forward_criteria.closed_trades, stale: !!dataMeta.stale, stale_dvol: !!dataMeta.staleDvol });
  return summary;
}
// ---------------------------------------------------------------------------
async function main() {
  const sol = await refreshCache('SOLUSDT', SOL_FILE);
  const btc = await refreshCache('BTCUSDT', BTC_FILE);
  const dvol = await refreshDvol(DVOL_FILE);
  const stale = sol.stale || btc.stale;
  const solBars = sol.bars, btcBars = btc.bars;
  // Fidelity check: BOTH streaming sleeves vs their Phase 17 candidate
  // modules' own positions() on the live bars (the Champion candidate
  // reads the DVOL cache + SOL cache from disk itself, so this runs
  // strictly after both refreshes have been written). Any divergence in
  // either sleeve = book nothing, fail loud.
  const champCand = require('./research/ideas_v2/champion_n3_dvol_r1');
  const deskChamp = champCand.positions(solBars);
  const myChamp = championPositionsStreaming(solBars, btcBars, dvol.rows);
  let mismatches = 0;
  for (let i = 0; i < solBars.length; i++) if (myChamp[i] !== deskChamp[i]) mismatches++;
  const d1Cand = require('./research/ideas_v2/d1_donchian_ensemble');
  const deskD1 = d1Cand.positions(solBars);
  const myD1 = d1PositionsStreaming(solBars.map(b => b.close)).positions;
  let d1Mismatches = 0;
  for (let i = 0; i < solBars.length; i++) if (myD1[i] !== deskD1[i]) d1Mismatches++;
  if (mismatches > 0 || d1Mismatches > 0) { console.error(`FIDELITY CHECK FAILED: champion ${mismatches} / d1 ${d1Mismatches} position mismatches vs Phase 17 candidates — booking nothing`); process.exitCode = 1; return; }
  const { judgeSetup } = require('./quick_lane/judge');
  const summary = await runShadow({
    solBars, btcBars, dvolRows: dvol.rows, stateFile: STATE_FILE, logFile: LOG_FILE, judgeFn: judgeSetup,
    dataMeta: { stale, staleDvol: dvol.stale, lastBarDate: new Date(solBars[solBars.length - 1].t).toISOString().slice(0, 10), lastDvolDate: dvol.lastDate, refreshedBars: sol.added + btc.added, refreshedDvolPoints: dvol.added },
  });
  console.log(JSON.stringify({ fidelity_check: 'pass', refreshed: { sol_added: sol.added, btc_added: btc.added, dvol_added: dvol.added }, ...summary }, null, 2));
}
if (require.main === module) { main().catch(e => { console.error('shadow_portfolio_error', e.message); process.exitCode = 1; }); }
module.exports = { runShadow, createD1Machine, stepD1, d1PositionsStreaming, computeCriteria, intentId, sleeveEquitySol, portfolioEquitySol };
