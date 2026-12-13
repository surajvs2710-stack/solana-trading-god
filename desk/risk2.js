'use strict';
// Phase 4 — Risk v2: strategy drawdown gate (for Validation v2), runtime equity drawdown
// breaker (peak-to-trough, warning / full-stop + KILL auto-engage), volatility-target sizing
// (option, OFF by default), and the live-lane session P&L guard. Pure cores are unit-tested;
// the file-backed wrappers are thin.
const fs = require('fs');
const path = require('path');
const { config, killSwitchOn } = require('./config');
const { atomicWriteJson, readJsonState } = require('./stateio');

/* ---------- Strategy-level DD gate (gates4v2 G1): a strategy whose own backtest drawdown
   exceeds the pilot's -30% total-loss halt can never be traded by the live lane, however
   good its return looks — the halt would fire mid-position. Pure. */
function strategyDdGate(maxDrawdownPct, capPct = config.strategyMaxDdPct) {
  const dd = Math.abs(Number(maxDrawdownPct));
  return { pass: Number.isFinite(dd) && dd <= capPct, maxDrawdownPct: dd, capPct };
}

/* ---------- Runtime drawdown breaker. Pure transition. */
function breakerTransition(prev, equitySol, { warnPct = config.ddWarnPct, haltPct = config.ddHaltPct } = {}) {
  // Phase 19 (F-4.2): a corrupt prior state is a latched halt — no equity reading clears it.
  if (prev && prev.corrupt) return { peakSol: prev.peakSol || 0, equitySol, ddPct: 100, level: 'halt', halted: true, corrupt: true, haltReason: prev.haltReason || 'breaker_state_corrupt' };
  const peak = Math.max(prev && prev.peakSol ? prev.peakSol : 0, equitySol || 0);
  const ddPct = peak > 0 && equitySol !== null && equitySol !== undefined ? Math.max(0, (peak - equitySol) / peak * 100) : 0;
  const level = ddPct >= haltPct ? 'halt' : ddPct >= warnPct ? 'warn' : 'ok';
  return { peakSol: peak, equitySol, ddPct: +ddPct.toFixed(3), level, halted: level === 'halt' };
}
/* Phase 19 (F-4.2): missing file = legitimately fresh; EXISTING but unparsable file =
   HALTED until a human inspects it. The old catch-all returned fresh state for both,
   silently erasing the breaker's memory after exactly the crashes it exists for. */
function loadBreaker(file = config.breakerFile) {
  const r = readJsonState(file);
  if (r.status === 'ok') return r.value;
  if (r.status === 'missing') return { peakSol: 0, equitySol: null, ddPct: 0, level: 'ok' };
  return { peakSol: 0, equitySol: null, ddPct: 100, level: 'halt', halted: true, corrupt: true, haltReason: `breaker_state_corrupt:${r.error}` };
}
function saveBreaker(state, file = config.breakerFile) { atomicWriteJson(file, state); }
/** Update the breaker from a fresh equity reading. On HALT: engages the KILL file (idempotent)
    and returns engagedKill=true. This is the runtime full-stop. */
function updateBreaker(equitySol, { file = config.breakerFile, killFile = config.killFile, logFn = null } = {}) {
  const prev = loadBreaker(file);
  if (prev.corrupt) { // stay halted; do NOT overwrite the corrupt file — it is evidence for inspection
    if (logFn) logFn('drawdown_breaker', { level: 'halt', ddPct: 100, corrupt: true, haltReason: prev.haltReason, engagedKill: false });
    return { ...prev, engagedKill: false };
  }
  const next = { ...breakerTransition(prev, equitySol), updatedAt: new Date().toISOString() };
  saveBreaker(next, file);
  let engagedKill = false;
  if (next.level === 'halt' && !fs.existsSync(killFile)) { fs.writeFileSync(killFile, `auto-engaged by drawdown breaker ${next.updatedAt}: dd ${next.ddPct}% >= halt ${config.ddHaltPct}%\n`); engagedKill = true; }
  if (logFn && next.level !== 'ok') logFn('drawdown_breaker', { level: next.level, ddPct: next.ddPct, peakSol: next.peakSol, equitySol: next.equitySol, engagedKill });
  return { ...next, engagedKill };
}

/* ---------- Volatility-target position sizing (option, OFF by default). Pure.
   Scales the base amount inversely to realised vol: size = base * target/realised,
   clamped to [0, maxTradeSol] and never above the base when vol is unknown. */
function volTargetSize({ baseAmountSol, realizedVolPct, targetVolPct = config.volTargetPct, maxTradeSol = config.maxTradeSol }) {
  if (!(baseAmountSol > 0)) return 0;
  if (!(realizedVolPct > 0) || !(targetVolPct > 0)) return Math.min(baseAmountSol, maxTradeSol);
  const scaled = baseAmountSol * (targetVolPct / realizedVolPct);
  return +Math.min(Math.max(scaled, 0), maxTradeSol).toFixed(6);
}
/** Annualised realised vol % from a close series (per-bar log returns). Pure. */
function realizedVolPct(closes, barsPerYear = 365) {
  if (!closes || closes.length < 3) return null;
  const rets = []; for (let i = 1; i < closes.length; i++) if (closes[i] > 0 && closes[i - 1] > 0) rets.push(Math.log(closes[i] / closes[i - 1]));
  if (rets.length < 2) return null;
  const m = rets.reduce((a, b) => a + b, 0) / rets.length;
  const sd = Math.sqrt(rets.reduce((a, x) => a + (x - m) ** 2, 0) / (rets.length - 1));
  return +(sd * Math.sqrt(barsPerYear) * 100).toFixed(3);
}

/* ---------- Live-lane session P&L guard: halt for the day after 3 consecutive losing
   trades OR a -20% daily loss, whichever comes first. File-backed, day-scoped. */
function loadSession(file = config.sessionFile) {
  const today = new Date().toISOString().slice(0, 10);
  const fresh = { date: today, trades: 0, wins: 0, consecutiveLosses: 0, dailyPnlSol: 0, halted: false, haltReason: null };
  const r = readJsonState(file);
  if (r.status === 'missing') return fresh;
  // Phase 19 (F-4.2): an existing-but-unparsable (or malformed) session file loads HALTED —
  // a same-day halt must never be forgotten because the file got truncated.
  if (r.status === 'corrupt') return { ...fresh, halted: true, haltReason: `session_state_corrupt:${r.error}`, corrupt: true };
  const s = r.value;
  if (s.date !== today) return fresh; // legitimate day rollover
  if (![s.trades, s.wins, s.consecutiveLosses, s.dailyPnlSol].every(Number.isFinite)) return { ...fresh, halted: true, haltReason: 'session_state_malformed', corrupt: true };
  return s;
}
function saveSession(s, file = config.sessionFile) { atomicWriteJson(file, s); }
function sessionGuardCheck(session, { maxConsec = config.sessionMaxConsecLosses, dailyLossPct = config.sessionDailyLossPct, totalCapitalSol = config.totalCapitalSol } = {}) {
  if (session.halted) return { halted: true, reason: session.haltReason || 'session_halted' };
  if (session.consecutiveLosses >= maxConsec) return { halted: true, reason: `consecutive_losses_${session.consecutiveLosses}` };
  const lossPct = session.dailyPnlSol < 0 ? (-session.dailyPnlSol / totalCapitalSol) * 100 : 0;
  if (lossPct >= dailyLossPct) return { halted: true, reason: `daily_loss_${lossPct.toFixed(1)}pct` };
  return { halted: false, reason: null, dailyLossPctUsed: +lossPct.toFixed(3) };
}
function recordSessionTrade(pnlSol, { file = config.sessionFile } = {}) {
  const s = loadSession(file);
  s.trades += 1;
  if (pnlSol > 0) { s.wins += 1; s.consecutiveLosses = 0; } else if (pnlSol < 0) { s.consecutiveLosses += 1; }
  s.dailyPnlSol = +(s.dailyPnlSol + pnlSol).toFixed(6);
  const chk = sessionGuardCheck(s);
  if (chk.halted) { s.halted = true; s.haltReason = chk.reason; }
  saveSession(s, file);
  return { session: s, guard: sessionGuardCheck(s) };
}

module.exports = { strategyDdGate, breakerTransition, loadBreaker, saveBreaker, updateBreaker, volTargetSize, realizedVolPct, loadSession, saveSession, sessionGuardCheck, recordSessionTrade, killSwitchOn };
