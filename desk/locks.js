'use strict';
// Phase 19 (F-2.1) — THE live-lane lock set, binding the SEND PATH itself.
// Before this module, the full lock set lived only in live_runner.evaluateLocks():
// any other caller of trader.swap() inherited the much weaker check that used to sit
// in config.js. Now trader.swap() calls assertLiveAllowed() immediately before it may
// sign or send, and live_runner calls it too — the locks are a property of the code
// that signs, not of one caller. Every check fails CLOSED: a missing file, a corrupt
// state, or an unknown balance is a refusal, never a pass.
const fs = require('fs');
const path = require('path');
const { LAMPORTS_PER_SOL, PublicKey } = require('@solana/web3.js');
const { config, killSwitchOn, backtestGatePass } = require('./config');
const { loadSession, sessionGuardCheck, loadBreaker } = require('./risk2');
const { publicKeyString } = require('./reconcile');

function readJson(file, fallback) { try { return JSON.parse(fs.readFileSync(file, 'utf8')); } catch (_) { return fallback; } }

/** Which strategy may the live lane trade? A v2-gate survivor, or an operator-named override.
    (Moved verbatim from live_runner.js in Phase 19; live_runner re-exports it.) */
function selectLiveStrategy(cfg = config) {
  const rg2 = readJson(path.join(cfg.stateDir, 'research_gate_v2.json'), {});
  const survivor = (rg2.results || []).find(r => r.pass);
  if (survivor) return { strategyId: survivor.candidate, source: 'v2_gate_survivor', override: false };
  if (cfg.overrideStrategy && fs.existsSync(cfg.overrideAckFile)) {
    return { strategyId: cfg.overrideStrategy, source: 'suraj_override', override: true };
  }
  if (cfg.overrideStrategy && !fs.existsSync(cfg.overrideAckFile)) {
    return { strategyId: null, source: 'override_named_but_no_ack_file', override: false, blockedReason: 'OVERRIDE_STRATEGY set but OVERRIDE_ACK file missing — override NOT in effect' };
  }
  return { strategyId: null, source: 'none', override: false, blockedReason: 'no strategy has passed all v2 gates and no valid override is in effect' };
}

/**
 * The full lock set, asserted in the send path. Throws on the first failed lock.
 * Balance: pass balanceSol to inject a known balance (tests, live_runner's already-
 * fetched value), or pass { connection, publicKey } and it is read on-chain here.
 * With neither, the balance is unknown and the assertion refuses (fail closed).
 * Returns { strategy, balanceSol } when every lock passes.
 */
async function assertLiveAllowed({ connection = null, publicKey = null, balanceSol = null } = {}) {
  if (killSwitchOn()) throw new Error('KILL switch present — trading halted');
  if (config.dryRun) throw new Error('DRY_RUN=true — refusing to send');
  if (!config.live) throw new Error('LIVE is not true — refusing to send');
  if (!fs.existsSync(config.armFile)) throw new Error('ARM_LIVE file absent — live locked (only the operator can authorise creating it)');
  if (!backtestGatePass()) throw new Error('Backtest gate has NOT passed (state/backtest_gate.json) — live locked, stay dry-run');
  const sel = selectLiveStrategy();
  if (!sel.strategyId) throw new Error(`v2 strategy gate: ${sel.blockedReason || 'no strategy selected'} — refusing to send`);
  const sess = loadSession();
  const guard = sessionGuardCheck(sess);
  if (guard.halted) throw new Error(`session P&L guard halted: ${guard.reason} — refusing to send`);
  const br = loadBreaker();
  if (br.corrupt) throw new Error('drawdown breaker state is CORRUPT — loaded as halted, refusing to send until inspected');
  if (br.level === 'halt' || br.halted) throw new Error(`drawdown breaker halted (dd ${br.ddPct}%) — refusing to send`);
  if (config.network === 'mainnet-beta') {
    for (const k of ['TOTAL_CAPITAL_SOL', 'MAX_TRADE_SOL', 'MAX_DAILY_LOSS_SOL', 'MAX_TOTAL_LOSS_SOL']) {
      if (!process.env[k]) throw new Error(`${k} must be set explicitly in .env for live mainnet`);
    }
  }
  let bal = balanceSol;
  if (bal === null || bal === undefined) {
    const pk = publicKey ? publicKey.toString() : publicKeyString();
    if (pk && connection) {
      try { bal = (await connection.getBalance(new PublicKey(pk))) / LAMPORTS_PER_SOL; } catch (_) { bal = null; }
    }
  }
  const required = config.maxTradeSol + config.feeReserveSol;
  if (bal === null || bal === undefined || !Number.isFinite(bal)) throw new Error('funded balance unknown — refusing to send (fail closed)');
  if (bal < required) throw new Error(`funded balance ${bal} SOL below required ${required.toFixed(4)} SOL (max trade + fee reserve) — refusing to send`);
  return { strategy: sel, balanceSol: bal };
}

module.exports = { assertLiveAllowed, selectLiveStrategy };
