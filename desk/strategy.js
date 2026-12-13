'use strict';
// Port of the paper harness reference-momentum-v1 + JEV proxy gating
// (~/workspace/your_files/jev_research/paper_trading/{strategy,jev_client,risk}.py).
// Deterministic, no model calls. Missing/failed scores = HOLD, always. Models advise, code decides.
const sigmoid = x => { try { return 1 / (1 + Math.exp(-x)); } catch (_) { return x < 0 ? 0 : 1; } };

function entrySignal(snap, cfg) {
  if (!snap || !(snap.price_usd > 0)) return { ok: false, reason: 'no_price' };
  if (snap.chg_1h < cfg.entryH1Pct) return { ok: false, reason: 'weak_momentum' };
  return { ok: true, reason: 'momentum_breakout' };
}
function exitCheck(position, snap, cycleIndex, cfg) {
  if (!snap || !(snap.price_usd > 0)) return null; // stale -> hold, never exit blind
  const ret = (snap.price_usd / position.entryPrice - 1) * 100;
  if (ret >= cfg.takeProfitPct) return 'take_profit';
  if (ret <= -cfg.stopLossPct) return 'stop_loss';
  if (cycleIndex - position.entryCycle >= cfg.maxHoldCycles) return 'time_stop';
  return null;
}
// JEV proxy scorers — identical formulas to jev_client.py, confidence fixed 0.5 (honest, untuned)
const _regime = s => sigmoid((Math.abs(s.chg_24h) - 6) / 2) * ((s.chg_1h > 0) === (s.chg_24h > 0) ? 0.85 : 0.35);
const _direction = s => sigmoid(s.chg_1h * 1.2);
const _buying = s => sigmoid(((s.mcap > 0 ? s.volume_24h / s.mcap : 0) - 0.04) / 0.015);
const _riskCalm = s => 1 - sigmoid((s.day_range_pct - 8) / 2);
function scoreAll(snap) {
  const required = ['price_usd', 'chg_1h', 'chg_24h', 'volume_24h', 'mcap'];
  if (!snap || required.some(k => snap[k] === undefined || snap[k] === null)) {
    return { regime: null, direction: null, buying_pressure: null, setup_quality: null, risk_state: null };
  }
  const regime = _regime(snap), direction = _direction(snap), buying_pressure = _buying(snap), risk_state = _riskCalm(snap);
  const setup_quality = Math.max(0, Math.min(1, 0.4 * direction + 0.3 * regime + 0.3 * buying_pressure));
  return { regime, direction, buying_pressure, setup_quality, risk_state };
}
const WEIGHTS = { regime: 0.2, direction: 0.25, buying_pressure: 0.2, setup_quality: 0.25, risk_state: 0.1 };
function jevGate(scores, cutoff = 0.55) {
  let acc = 0, tw = 0;
  for (const [q, w] of Object.entries(WEIGHTS)) {
    const p = scores[q];
    if (p === null || p === undefined || !(p >= 0 && p <= 1) || p < cutoff) return { fire: false, pCombined: null, failed: q };
    acc += w * p; tw += w;
  }
  return { fire: true, pCombined: tw ? acc / tw : null };
}
function decide(snap, { openPositions, hasPosition, cycleIndex = 0, position = null }, cfg) {
  if (position) { const exit = exitCheck(position, snap, cycleIndex, cfg); return exit ? { action: 'sell', reason: exit } : { action: 'hold', reason: 'in_position' }; }
  if (openPositions >= cfg.maxOpenPositions) return { action: 'hold', reason: 'max_positions' };
  if (hasPosition) return { action: 'hold', reason: 'already_long' };
  const e = entrySignal(snap, cfg); if (!e.ok) return { action: 'hold', reason: e.reason };
  const scores = scoreAll(snap); const gate = jevGate(scores, cfg.jevPCutoff);
  if (!gate.fire) return { action: 'hold', reason: `jev_gate:${gate.failed}`, scores };
  return { action: 'buy', reason: e.reason, scores, pCombined: gate.pCombined };
}
module.exports = { entrySignal, exitCheck, scoreAll, jevGate, decide, sigmoid };
