'use strict';
// ============================================================================
// SHADOW CHAMPION — FORWARD PAPER RUNNER (Phase 21). PAPER ONLY.
// No wallet, no keys, nothing sent anywhere except the judge's model call
// (public market features only, same as quick_lane). DRY_RUN/LIVE untouched.
//
// Why this exists: Phase 17 composed the programme's three standing
// improvement notes into the CHAMPION (research/ideas_v2/
// champion_n3_dvol_r1.js): N3 (BTC 9-lookback Donchian-ensemble state -> SOL)
// + the BTC-DVOL entry gate (the only entry veto that ever added value,
// Phase 13b) + R1 (3x ATR(14) trailing stop, Phase 11b). Formal desk run:
// Sharpe 1.666, PF 8.609, DSR 0.7357, degradation 0.691 — the programme's
// best on every governing metric — REJECTED at G1 solely on the structural
// drawdown wall (46.9% vs the 30% cap; the binding episode is within-trade
// and none of the three notes touches it). Phase 17's written promotion
// path is a forward shadow clock alongside N3+R1's (Phase 13a), accruing
// bars nobody fitted to. This is that clock.
//
// Mechanics (cloned from the proven shadow_n3.js pattern):
//  - Each run refreshes the Binance Vision daily caches (SOL + BTC) with
//    newly completed bars AND extends the BTC DVOL series
//    (research_v10/data_cache/dvol_btc.json) from Deribit's public API.
//    On any fetch failure the runner proceeds on cache: price staleness is
//    labelled STALE with the last bar date; DVOL staleness is labelled
//    STALE-DVOL with the last DVOL date. It NEVER invents bars or IV data.
//  - Composition is STREAMING, step-for-step with the candidate: the N2
//    DVOL gate machine walks the N3 base target (entries only on
//    non-extreme days, exits follow base, a blocked entry re-checks each
//    bar), then the R1 machine walks the gated target (3xATR(14) trailing
//    stop on SOL closes, latched flat until the gated target resets).
//    State (gate + machine) persists in state/shadow_champion.json and
//    advances one bar at a time. At inception the machines are caught up
//    over full history WITHOUT booking (no backfilled trades); if
//    mid-episode long, the ledger takes a flagged inception entry at the
//    last close (paper_runner convention, same as shadow_n3).
//  - FIDELITY: every live run cross-checks the streaming composition
//    against the Phase 17 candidate module's own positions() on the live
//    bars; any divergence books nothing and fails loud.
//  - Idempotent per day: bars processed strictly after last_processed_t;
//    deterministic intent IDs (shadow_champion_<entry|exit>_<bar-date>)
//    in booked_intents. A re-run on the same day books nothing twice.
//  - Costs: desk conservative model (backtest/costs.js, 0.53% RT =
//    0.265%/side) per entry/exit; fills modelled at the daily close
//    (fill_source: modelled_daily_close) — a daily shadow has no
//    executable quote and does not pretend to.
//  - Judge (quick_lane/judge.js, Phase 12): called on ENTRY and EXIT days
//    only, verdict logged alongside the trade and accumulated in
//    judge_stats. The judge does NOT block shadow trades — taken-vs-vetoed
//    accrues forward per the pre-committed trust criteria.
//  - Capital-turnover score (Phase 25 Wing 3 recommendation, enacted
//    2026-12-02): every ENTRY log line and the state carry the Wing-3
//    score (turnover_score + components, turnover_score_role:
//    "log_only"). LOG-ONLY: it never blocks, sizes, or alters any shadow
//    action — no code path reads it back. It exists so the layer's
//    would-be decisions accrue a forward record against realised
//    outcomes, entry by entry (research_v20/turnover/REPORT.md).
//  - Forward discipline note: once a bar is processed it is never
//    revisited, even if Deribit later revises the most recent DVOL close
//    (the batch candidate has the same property against its cache file).
// Usage: node shadow_champion.js   (npm run shadow:champion)
// ============================================================================
const fs = require('fs'); const path = require('path');
const { execFile } = require('child_process');
const { config } = require('./config');
const { costPerSideV2 } = require('./backtest/costs');
const {
  ensemblePositions, wilderAtr, createMachine, stepMachine, refreshCache,
} = require('./shadow_n3');

const DAY_MS = 86400000;
const SOL_FILE = path.join(__dirname, 'data', 'solusdt_1d.json');
const BTC_FILE = path.join(__dirname, 'data', 'btcusdt_1d.json');
const DVOL_FILE = path.join(__dirname, 'research_v10', 'data_cache', 'dvol_btc.json');
const STATE_FILE = path.join(config.stateDir, 'shadow_champion.json');
const LOG_FILE = path.join(__dirname, 'logs', 'shadow_champion.jsonl');
const DERIBIT_DVOL = 'https://www.deribit.com/api/v2/public/get_volatility_index_data';
const ATR_LEN = 14, ATR_MULT = 3;
const LOOKBACKS = [5, 10, 20, 30, 60, 90, 150, 250, 360];
const INR_PER_SOL_REF = 6555.78; // 2026-11-29 reference rate (paper_runner convention) — approximate display only
const STRATEGY = 'champion_n3_dvol_r1';

// ---------------------------------------------------------------------------
// DVOL gate primitives — verbatim ports from the Phase 17 candidate
// (research/ideas_v2/champion_n3_dvol_r1.js, itself ported from
// research_v10/run_apex.py). Kept local so the streaming runner can compute
// the gate from the series it is handed (tests pass synthetic rows); the
// live run cross-checks the whole composition against the candidate.
// ---------------------------------------------------------------------------
function percentileLinear(values, p) {
  const s = values.slice().sort((a, b) => a - b);
  if (!s.length) return NaN;
  const rank = (p / 100) * (s.length - 1);
  const lo = Math.floor(rank), hi = Math.ceil(rank);
  return lo === hi ? s[lo] : s[lo] + (s[hi] - s[lo]) * (rank - lo);
}
/** SOL RV30 (annualised %): trailing-30d stdev (ddof=1) of daily log returns
    x sqrt(365) x 100, as-of bar t (logret[0] = 0, window logret[t-29..t]). */
function rv30(closes) {
  const n = closes.length;
  const logret = new Array(n).fill(0);
  for (let t = 1; t < n; t++) logret[t] = Math.log(closes[t] / closes[t - 1]);
  const out = new Array(n).fill(NaN);
  for (let t = 30; t < n; t++) {
    let m = 0; for (let i = t - 29; i <= t; i++) m += logret[i]; m /= 30;
    let ss = 0; for (let i = t - 29; i <= t; i++) ss += (logret[i] - m) ** 2;
    out[t] = Math.sqrt(ss / 29) * Math.sqrt(365) * 100;
  }
  return out;
}
/** Extreme-day mask: spread_t > p80 of prior 180 spreads (excl. t), >=150 valid. */
function extremeMask(spread, window = 180, q = 80, minValid = 150) {
  const n = spread.length;
  const ex = new Array(n).fill(false);
  for (let t = 0; t < n; t++) {
    if (Number.isNaN(spread[t]) || t < window) continue;
    const hist = [];
    for (let i = t - window; i < t; i++) if (!Number.isNaN(spread[i])) hist.push(spread[i]);
    if (hist.length >= minValid && spread[t] > percentileLinear(hist, q)) ex[t] = true;
  }
  return ex;
}
/** Spread + extreme series over the SOL bars, from DVOL rows
    ([ts, open, high, low, close]) keyed by exact bar timestamp — the
    candidate's calendar-overlay treatment. */
function dvolSeries(solBars, dvolRows) {
  const dvolByTs = new Map((dvolRows || []).map(r => [Number(r[0]), Number(r[4])]));
  const closes = solBars.map(b => b.close);
  const rv = rv30(closes);
  const spread = solBars.map((b, t) => {
    const d = dvolByTs.get(b.t);
    return d === undefined || Number.isNaN(rv[t]) ? NaN : d - rv[t];
  });
  const extreme = extremeMask(spread);
  return {
    spread, extreme,
    spreadByT: new Map(solBars.map((b, i) => [b.t, spread[i]])),
    extremeByT: new Map(solBars.map((b, i) => [b.t, extreme[i]])),
    dvolByT: dvolByTs,
  };
}
// ---------------------------------------------------------------------------
// Streaming composition: N2 gate machine -> R1 machine (shadow_n3's
// stepMachine, verbatim semantics). One combined stepper so inception,
// forward advance, the fidelity check and the unit tests all walk the
// identical code path.
// ---------------------------------------------------------------------------
function createChampionMachine() {
  return { gateIn: false, r1: createMachine() };
}
/** Advance one bar. baseTarget: N3 ensemble target (0/1) for this SOL bar;
    extreme: DVOL-gate extreme flag for this bar. Returns
    { pos, gatedTarget, event } — event null or
    { type: 'entry'|'exit', reason: 'gated_entry'|'gated_exit'|'atr_stop' }. */
function stepChampion(cm, baseTarget, extreme, close, atr) {
  // N2 gate machine (candidate gatePositions, streaming form).
  if (baseTarget && !cm.gateIn) { if (!extreme) cm.gateIn = true; }
  else if (!baseTarget) cm.gateIn = false;
  const gatedTarget = cm.gateIn ? 1 : 0;
  const { pos, event } = stepMachine(cm.r1, gatedTarget === 1, close, atr);
  let ev = null;
  if (event) {
    ev = event.type === 'entry'
      ? { type: 'entry', reason: 'gated_entry' }
      : { type: 'exit', reason: event.reason === 'atr_stop' ? 'atr_stop' : 'gated_exit' };
  }
  return { pos, gatedTarget, event: ev };
}
/** Full-history streaming composition -> positions per SOL bar (fidelity). */
function championPositionsStreaming(solBars, btcBars, dvolRows) {
  const btcCloses = btcBars.map(b => b.close);
  const { positions: btcPos } = ensemblePositions(btcCloses);
  const btcPosByT = new Map(btcBars.map((b, i) => [b.t, btcPos[i]]));
  const { extremeByT } = dvolSeries(solBars, dvolRows);
  const atr = wilderAtr(solBars);
  const cm = createChampionMachine();
  return solBars.map((bar, i) =>
    stepChampion(cm, (btcPosByT.get(bar.t) || 0) === 1, !!extremeByT.get(bar.t), bar.close, atr[i]).pos);
}
// ---------------------------------------------------------------------------
// Capital-turnover score — LOG-ONLY overlay (Phase 25 Wing 3).
// *** This score NEVER blocks, sizes, or alters any shadow action. ***
// It is computed at entry events and written to the entry log line and
// state.turnover_scores purely as a forward decision record (the wing's
// recorded recommendation: the layer is unprovable in-sample at ~7
// episodes/yr, so its evidence path is forward logging on this clock).
// No code path reads the score back; deleting it changes no behaviour.
//
// Faithful JS port of research_v20/turnover/t20lib.py (estimate /
// score_entries / extract_episodes): expanding window — the estimation
// set for an entry at bar i contains only episodes CLOSED with exit
// bar < i; similarity cell = past episodes whose entry ATR/price (phi)
// lies within [2/3, 3/2] of this entry's phi, falling back to all past
// episodes when the cell holds < 5; layer inactive (score null) below
// 5 past episodes. Score = (p*TP - (1-p)*SL - feeRT) / tau with p = the
// cell's net win rate, TP = median gross gain of the cell's winners
// (median |gross gain| of the cell when it has no winners), SL =
// 3*ATR(14)/price at this entry (the R1 stop geometry), tau = median
// holding bars of the cell, feeRT = conservative round trip (0.53%).
// ATR here is the shadow's own wilderAtr series — algorithm-identical
// to v3lib.atr_ohlc, which the Python wing used.
// ---------------------------------------------------------------------------
const TURNOVER_MIN_PAST = 5;   // t20lib MIN_PAST
const TURNOVER_MIN_CELL = 5;   // t20lib MIN_CELL
const TURNOVER_BAND_LO = 2.0 / 3.0, TURNOVER_BAND_HI = 3.0 / 2.0; // t20lib BAND_LO/BAND_HI
function medianOf(values) { return percentileLinear(values, 50); } // == numpy median
/** Episodes of a 0/1 position series (t20lib.extract_episodes): maximal
    long runs; entry = first long bar, exit = first flat bar after it;
    an episode reaching the final bar is unclosed (pnl fields null). */
function turnoverEpisodes(positions, closes, atr, feeRt) {
  const eps = [];
  const n = positions.length;
  let t = 0;
  while (t < n) {
    if (positions[t] > 0 && (t === 0 || positions[t - 1] === 0)) {
      let j = t;
      while (j < n && positions[j] > 0) j++;
      const closed = j < n;
      const ep = { entry: t, exit: j, closed, phi: atr[t] / closes[t], gross_gain: null, win: null, hold: null };
      if (closed) {
        ep.gross_gain = closes[j] / closes[t] - 1;
        ep.win = (Math.log(closes[j] / closes[t]) - feeRt) > 0;
        ep.hold = j - t;
      }
      eps.push(ep);
      t = j;
    } else t++;
  }
  return eps;
}
/** t20lib.estimate over an already-restricted past-episode list. */
function turnoverEstimate(past, phiT, atrT, closeT, feeRt) {
  if (past.length < TURNOVER_MIN_PAST) return null;
  const sim = past.filter(ep => TURNOVER_BAND_LO * phiT <= ep.phi && ep.phi <= TURNOVER_BAND_HI * phiT);
  const useSim = sim.length >= TURNOVER_MIN_CELL;
  const cell = useSim ? sim : past;
  const wins = cell.filter(ep => ep.win);
  const p = wins.length / cell.length;
  const tp = wins.length
    ? medianOf(wins.map(ep => ep.gross_gain))
    : medianOf(cell.map(ep => Math.abs(ep.gross_gain)));
  const sl = 3 * atrT / closeT;
  const tau = medianOf(cell.map(ep => ep.hold));
  const score = (p * tp - (1 - p) * sl - feeRt) / tau;
  return { p, tp, sl, tau, n_cell: cell.length, cell: useSim ? 'similar' : 'all_past_fallback', score };
}
/** Flat log/state fields for an entry at bar entryIdx. Score is null
    (layer inactive) until >=5 episodes have closed strictly before it. */
function turnoverFieldsForEntry(episodes, entryIdx, closes, atr, feeRt) {
  const past = episodes.filter(ep => ep.closed && ep.exit < entryIdx);
  const phiT = atr[entryIdx] / closes[entryIdx];
  const est = Number.isFinite(phiT) ? turnoverEstimate(past, phiT, atr[entryIdx], closes[entryIdx], feeRt) : null;
  return {
    turnover_score_role: 'log_only',
    turnover_score: est ? +est.score.toFixed(6) : null,
    turnover_p: est ? +est.p.toFixed(4) : null,
    turnover_tp: est ? +est.tp.toFixed(6) : null,
    turnover_sl: est ? +est.sl.toFixed(6) : null,
    turnover_tau: est ? est.tau : null,
    turnover_n_past: past.length,
    turnover_n_cell: est ? est.n_cell : null,
    turnover_cell: est ? est.cell : null,
  };
}
// ---------------------------------------------------------------------------
// Forward criteria — the desk's consistent-paper-profit definition,
// evaluated honestly for a single forward run (same treatment as
// shadow_n3: degradation NOT ASSESSABLE forward, so `consistent` can
// never read true until every term is assessable AND met).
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
    horizon_note: 'Champion produced 30 closed trades in the 1,597-bar (4.4y) in-sample window (~7/yr, gate + R1 stops included). At that episode rate, >=30 forward closed trades takes roughly 4+ years; the binding criterion is trade count, not the 2-week minimum. This clock runs for years, and most nightly reports should be one line.',
  };
}
// ---------------------------------------------------------------------------
// Ledger booking — identical economics to shadow_n3 (conservative cost per
// side, fills modelled at the daily close), champion intent IDs.
// ---------------------------------------------------------------------------
function intentId(kind, barT) { return `shadow_champion_${kind}_${new Date(barT).toISOString().slice(0, 10)}`; }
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
// Core run. opts: { solBars, btcBars, dvolRows, stateFile, logFile,
//                   judgeFn|null, now, turnoverScoreFn (test seam only),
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
  const { positions: btcPos, S } = ensemblePositions(btcCloses);
  const btcPosByT = new Map(btcBars.map((b, i) => [b.t, btcPos[i]]));
  const btcSByT = new Map(btcBars.map((b, i) => [b.t, S[i]]));
  const { spreadByT, extremeByT, dvolByT } = dvolSeries(solBars, opts.dvolRows || []);
  const atr = wilderAtr(solBars);
  const solIdxByT = new Map(solBars.map((b, i) => [b.t, i]));
  // Capital-turnover LOG-ONLY overlay (see the scorer section above):
  // episodes of the canonical streaming composition — the same series
  // main() fidelity-checks — scored causally at each entry. The fields
  // are written to entry log lines and state.turnover_scores ONLY;
  // nothing in the booking path reads them. opts.turnoverScoreFn is a
  // test seam (lets tests force extreme scores and prove the actions
  // do not move); production runs never pass it.
  const turnoverFeeRt = 2 * costPerSideV2('conservative').perSide;
  const closesAll = solBars.map(b => b.close);
  const turnoverEps = turnoverEpisodes(championPositionsStreaming(solBars, btcBars, opts.dvolRows || []), closesAll, atr, turnoverFeeRt);
  const turnoverFieldsAt = (entryIdx) => (typeof opts.turnoverScoreFn === 'function')
    ? opts.turnoverScoreFn(entryIdx)
    : turnoverFieldsForEntry(turnoverEps, entryIdx, closesAll, atr, turnoverFeeRt);
  const lastBar = solBars[solBars.length - 1];
  const dateOf = (t) => new Date(t).toISOString().slice(0, 10);

  let state = null;
  try { state = JSON.parse(fs.readFileSync(stateFile, 'utf8')); } catch (_) { /* first run */ }

  async function judgeFor(kind, bar, extra) {
    if (!judgeFn) return null;
    const i = solIdxByT.get(bar.t);
    const closes = solBars.map(b => b.close);
    const pct = (a, b) => (b ? +(((a / b) - 1) * 100).toFixed(2) : null);
    const spread = spreadByT.get(bar.t);
    const setup = {
      asset: 'SOLUSDT (Solana, spot)',
      strategy_id: 'champion_n3_dvol_r1 (forward shadow)',
      timeframe: '1d',
      signal: kind === 'entry' ? 'candidate_long_entry' : 'candidate_exit',
      features: {
        bar_date: dateOf(bar.t),
        sol_close: bar.close,
        btc_ensemble_S: +((btcSByT.get(bar.t) ?? 0)).toFixed(3),
        btc_dvol: dvolByT.has(bar.t) ? dvolByT.get(bar.t) : null,
        dvol_spread_btc_minus_sol_rv30: Number.isFinite(spread) ? +spread.toFixed(2) : null,
        dvol_gate_extreme_today: !!extremeByT.get(bar.t),
        dvol_stale: !!dataMeta.staleDvol,
        sol_ret_7d_pct: pct(bar.close, i >= 7 ? closes[i - 7] : null),
        sol_ret_30d_pct: pct(bar.close, i >= 30 ? closes[i - 30] : null),
        atr14: Number.isFinite(atr[i]) ? +atr[i].toFixed(4) : null,
        atr_stop_level: extra.stopLevel ?? null,
      },
      regime_labels: { btc_ensemble: (btcSByT.get(bar.t) ?? 0) >= 0.5 ? 'majority_long' : 'majority_flat', dvol_gate: extremeByT.get(bar.t) ? 'extreme_blocking' : 'clear', event: kind, exit_reason: extra.reason || null },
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

  const machineFromState = () => ({
    gateIn: !!(state && state.gate && state.gate.in_pos),
    r1: { inPos: !!(state && state.machine.in_pos), stopped: !!(state && state.machine.stopped), entryT: state ? state.machine.entry_t : null, peak: state ? state.machine.peak_close : null },
  });
  const persistMachine = (cm) => {
    state.gate = { in_pos: !!cm.gateIn };
    state.machine = { in_pos: !!cm.r1.inPos, stopped: !!cm.r1.stopped, entry_t: cm.r1.entryT, peak_close: cm.r1.peak };
  };

  const newEvents = [];
  let newBarsProcessed = 0;
  if (!state) {
    // INCEPTION: catch gate + R1 machines up over full history WITHOUT
    // booking, then take the ledger live from the last bar.
    const cm = createChampionMachine();
    for (let i = 0; i < solBars.length; i++) {
      const before = cm.r1.inPos;
      stepChampion(cm, (btcPosByT.get(solBars[i].t) || 0) === 1, !!extremeByT.get(solBars[i].t), solBars[i].close, atr[i]);
      if (!before && cm.r1.inPos) cm.r1.entryT = solBars[i].t;
    }
    state = {
      strategy: STRATEGY, mode: 'SHADOW_PAPER',
      capital_inr: 500, start_sol_equiv: config.totalCapitalSol,
      inception: { at: now.toISOString(), bar_t: lastBar.t, bar_date: dateOf(lastBar.t), price: lastBar.close, mid_episode: !!cm.r1.inPos },
      last_processed_t: lastBar.t,
      data: { stale: !!dataMeta.stale, stale_dvol: !!dataMeta.staleDvol, last_bar_date: dateOf(lastBar.t), last_dvol_date: dataMeta.lastDvolDate || null, refreshed_bars: dataMeta.refreshedBars || 0, refreshed_dvol_points: dataMeta.refreshedDvolPoints || 0 },
      gate: { in_pos: !!cm.gateIn },
      machine: { in_pos: !!cm.r1.inPos, stopped: !!cm.r1.stopped, entry_t: cm.r1.entryT, peak_close: cm.r1.peak },
      ledger: { usdc_held: config.totalCapitalSol * lastBar.close, sol_held: 0, realised_pnl_sol: 0, realised_pnl_usd: 0, trades: 0, wins: 0, best_trade_pnl_sol: 0, equity_curve: [] },
      booked_intents: [],
      turnover_scores: [],
      judge_stats: { entries: { judged: 0, vetoed: 0 }, exits: { judged: 0, vetoed: 0 }, errors: 0, last: null },
      forward_criteria: null, updated_at: now.toISOString(),
    };
    if (cm.r1.inPos) {
      const stopLevel = cm.r1.peak !== null && Number.isFinite(atr[solBars.length - 1]) ? +(cm.r1.peak - ATR_MULT * atr[solBars.length - 1]).toFixed(4) : null;
      const judge = await judgeFor('entry', lastBar, { reason: 'inception_mid_episode', stopLevel });
      // Turnover score at the episode's TRUE entry bar (log-only).
      const entryIdx = solIdxByT.has(cm.r1.entryT) ? solIdxByT.get(cm.r1.entryT) : solBars.length - 1;
      const tFields = turnoverFieldsAt(entryIdx);
      const booked = bookEntry(state, lastBar, { reason: 'inception_mid_episode', machine_entry_t: cm.r1.entryT, ...tFields });
      state.turnover_scores.push({ bar_date: state.inception.bar_date, intent_id: booked.intent_id, ...tFields });
      newEvents.push(log('shadow_entry', { bar_date: state.inception.bar_date, ...booked, judge }));
    } else {
      log('shadow_inception', { bar_date: state.inception.bar_date, position: 'flat', btc_ensemble_S: +((btcSByT.get(lastBar.t) ?? 0)).toFixed(3), dvol_gate_in: !!cm.gateIn, dvol_extreme: !!extremeByT.get(lastBar.t) });
    }
  } else {
    // FORWARD: advance strictly over bars newer than last_processed_t.
    if (!Array.isArray(state.turnover_scores)) state.turnover_scores = []; // states incepted before the log-only overlay
    const cm = machineFromState();
    state.data = { stale: !!dataMeta.stale, stale_dvol: !!dataMeta.staleDvol, last_bar_date: dateOf(lastBar.t), last_dvol_date: dataMeta.lastDvolDate || state.data.last_dvol_date || null, refreshed_bars: dataMeta.refreshedBars || 0, refreshed_dvol_points: dataMeta.refreshedDvolPoints || 0 };
    for (const bar of solBars) {
      if (bar.t <= state.last_processed_t) continue;
      newBarsProcessed++;
      const i = solIdxByT.get(bar.t);
      const { event } = stepChampion(cm, (btcPosByT.get(bar.t) || 0) === 1, !!extremeByT.get(bar.t), bar.close, atr[i]);
      if (event && event.type === 'entry') {
        cm.r1.entryT = bar.t;
        const stopLevel = Number.isFinite(atr[i]) ? +(bar.close - ATR_MULT * atr[i]).toFixed(4) : null;
        const judge = await judgeFor('entry', bar, { reason: event.reason, stopLevel });
        const tFields = turnoverFieldsAt(i); // log-only: recorded, never consulted
        const booked = bookEntry(state, bar, { reason: event.reason, dvol_extreme: !!extremeByT.get(bar.t), ...tFields });
        state.turnover_scores.push({ bar_date: dateOf(bar.t), intent_id: booked.intent_id, ...tFields });
        newEvents.push(log('shadow_entry', { bar_date: dateOf(bar.t), ...booked, judge }));
      } else if (event && event.type === 'exit') {
        const judge = await judgeFor('exit', bar, { reason: event.reason, stopLevel: null });
        const booked = bookExit(state, bar, { reason: event.reason });
        newEvents.push(log('shadow_exit', { bar_date: dateOf(bar.t), ...booked, judge }));
      }
      persistMachine(cm);
      state.last_processed_t = bar.t;
      const date = dateOf(bar.t);
      if (!state.ledger.equity_curve.some(p => p.date === date)) {
        const eqSol = state.ledger.sol_held + state.ledger.usdc_held / bar.close;
        state.ledger.equity_curve.push({ date, t: bar.t, equity_sol: +eqSol.toFixed(6), equity_usd: +(eqSol * bar.close).toFixed(4), price: bar.close });
      }
    }
  }
  // Inception-day mark (the forward loop above marks only newer bars).
  {
    const date = dateOf(lastBar.t);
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
  const lastSpread = spreadByT.get(lastBar.t);
  const summary = {
    strategy: state.strategy, mode: state.mode,
    data: state.data,
    last_bar_date: dateOf(lastBar.t),
    sol_close: lastBar.close,
    btc_ensemble_S: +((btcSByT.get(lastBar.t) ?? 0)).toFixed(3),
    btc_ensemble_members_long: Math.round((btcSByT.get(lastBar.t) ?? 0) * LOOKBACKS.length),
    ensemble_target: (btcPosByT.get(lastBar.t) || 0) === 1 ? 'LONG' : 'FLAT',
    dvol_gate: {
      btc_dvol: dvolByT.has(lastBar.t) ? dvolByT.get(lastBar.t) : null,
      spread: Number.isFinite(lastSpread) ? +lastSpread.toFixed(2) : null,
      extreme_today: !!extremeByT.get(lastBar.t),
      gate_in: !!state.gate.in_pos,
      gated_target: state.gate.in_pos ? 'LONG' : 'FLAT',
      stale_dvol: !!dataMeta.staleDvol,
      last_dvol_date: dataMeta.lastDvolDate || null,
    },
    machine: state.machine,
    position: state.ledger.sol_held > 0 ? 'LONG' : 'FLAT',
    atr14: Number.isFinite(atr[lastIdx]) ? +atr[lastIdx].toFixed(4) : null,
    atr_stop_level: state.machine.in_pos && state.machine.peak_close !== null && Number.isFinite(atr[lastIdx]) ? +(state.machine.peak_close - ATR_MULT * atr[lastIdx]).toFixed(4) : null,
    equity_sol: state.forward_criteria.equity_sol,
    equity_inr_approx: +(state.forward_criteria.equity_sol * INR_PER_SOL_REF).toFixed(2),
    new_events: newEvents.map(e => e.event),
    forward_criteria: state.forward_criteria,
  };
  log('shadow_cycle', { bar_date: summary.last_bar_date, new_bars_processed: newBarsProcessed, position: summary.position, equity_sol: summary.equity_sol, closed_trades: state.forward_criteria.closed_trades, stale: !!dataMeta.stale, stale_dvol: !!dataMeta.staleDvol });
  return summary;
}
// ---------------------------------------------------------------------------
// DVOL refresh — extend the cached BTC DVOL series from Deribit's public
// API (chunked 30d windows at 1D resolution, the research_v10/fetch_dvol.py
// treatment). Merges by timestamp (a returned row replaces the same-day
// cached row — Deribit's current-day close can revise; history is never
// deleted). On any failure: cache untouched, stale=true. Never invents IV.
// ---------------------------------------------------------------------------
function fetchDvolChunk(startMs, endMs) {
  return new Promise((resolve, reject) => {
    const url = `${DERIBIT_DVOL}?currency=BTC&start_timestamp=${startMs}&end_timestamp=${endMs}&resolution=1D`;
    execFile('curl', ['-s', '--max-time', '40', url], { maxBuffer: 16 * 1024 * 1024 }, (err, stdout) => {
      if (err) return reject(err);
      try {
        const d = JSON.parse(stdout);
        if (d.error) throw new Error(`deribit error: ${JSON.stringify(d.error)}`);
        if (!d.result || !Array.isArray(d.result.data)) throw new Error('non-array DVOL response');
        resolve(d.result.data);
      } catch (e) { reject(e); }
    });
  });
}
async function refreshDvol(file, nowMs = Date.now()) {
  const cache = JSON.parse(fs.readFileSync(file, 'utf8'));
  const rows = cache.rows.slice();
  const lastT = rows.length ? Number(rows[rows.length - 1][0]) : 0;
  try {
    const byTs = new Map(rows.map(r => [Number(r[0]), r]));
    let added = 0;
    const CHUNK = 30 * DAY_MS;
    for (let t = lastT; t < nowMs; t += CHUNK) {
      const data = await fetchDvolChunk(t, Math.min(t + CHUNK, nowMs));
      for (const row of data) {
        const ts = Number(row[0]);
        if (!byTs.has(ts)) added++;
        byTs.set(ts, row);
      }
    }
    const merged = [...byTs.values()].sort((a, b) => Number(a[0]) - Number(b[0]));
    if (added > 0 || merged.length !== rows.length) {
      const chunks = Array.isArray(cache.chunks) ? cache.chunks.slice() : [];
      chunks.push({ start_ms: lastT, end_ms: nowMs, n: added, via: 'shadow_champion_refresh', at: new Date(nowMs).toISOString() });
      fs.writeFileSync(file, JSON.stringify({ currency: cache.currency || 'BTC', resolution: cache.resolution || '1D', rows: merged, chunks }));
    }
    return { rows: merged, added, stale: false, lastDate: merged.length ? new Date(Number(merged[merged.length - 1][0])).toISOString().slice(0, 10) : null };
  } catch (e) {
    return { rows, added: 0, stale: true, error: e.message, lastDate: rows.length ? new Date(Number(rows[rows.length - 1][0])).toISOString().slice(0, 10) : null };
  }
}
function loadDvolRows(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8')).rows;
}
// ---------------------------------------------------------------------------
async function main() {
  const sol = await refreshCache('SOLUSDT', SOL_FILE);
  const btc = await refreshCache('BTCUSDT', BTC_FILE);
  const dvol = await refreshDvol(DVOL_FILE);
  const stale = sol.stale || btc.stale;
  const solBars = sol.bars, btcBars = btc.bars;
  // Fidelity check: the streaming composition (gate + R1 in this file) vs
  // the Phase 17 candidate module's own positions() on the live bars and
  // the refreshed DVOL cache. Any divergence = book nothing, fail loud.
  // (The candidate reads the DVOL cache + SOL cache from disk itself, so
  // this runs strictly after both refreshes have been written.)
  const candidate = require('./research/ideas_v2/champion_n3_dvol_r1');
  const deskPos = candidate.positions(solBars);
  const myPos = championPositionsStreaming(solBars, btcBars, dvol.rows);
  let mismatches = 0;
  for (let i = 0; i < solBars.length; i++) if (myPos[i] !== deskPos[i]) mismatches++;
  if (mismatches > 0) { console.error(`FIDELITY CHECK FAILED: ${mismatches} position mismatches vs champion_n3_dvol_r1 — booking nothing`); process.exitCode = 1; return; }
  const { judgeSetup } = require('./quick_lane/judge');
  const summary = await runShadow({
    solBars, btcBars, dvolRows: dvol.rows, stateFile: STATE_FILE, logFile: LOG_FILE, judgeFn: judgeSetup,
    dataMeta: { stale, staleDvol: dvol.stale, lastBarDate: new Date(solBars[solBars.length - 1].t).toISOString().slice(0, 10), lastDvolDate: dvol.lastDate, refreshedBars: sol.added + btc.added, refreshedDvolPoints: dvol.added },
  });
  console.log(JSON.stringify({ fidelity_check: 'pass', refreshed: { sol_added: sol.added, btc_added: btc.added, dvol_added: dvol.added }, ...summary }, null, 2));
}
if (require.main === module) { main().catch(e => { console.error('shadow_champion_error', e.message); process.exitCode = 1; }); }
module.exports = { runShadow, createChampionMachine, stepChampion, championPositionsStreaming, dvolSeries, rv30, extremeMask, computeCriteria, intentId, refreshDvol, loadDvolRows, turnoverEpisodes, turnoverEstimate, turnoverFieldsForEntry };
