'use strict';
// Phase 4 expansion — LIVE LANE ("real trading money earning lane"), READY BUT NOT ARMED.
// Separate entry point; the paper lane is untouched. Shares trader.js's execution path
// (quote -> re-quote -> simulate -> intent ID -> log); only the final send differs.
//
// TRIPLE LOCK — every cycle re-checks all three, any miss = log why and exit, no trade:
//   1. DRY_RUN=false AND LIVE=true in .env
//   2. ARM file present (ARM_LIVE) — only the operator can authorise creating it. NOT created here.
//   3. Funded balance >= MAX_TRADE_SOL + FEE_RESERVE_SOL, verified on-chain at cycle start.
// Plus: KILL absent, backtest gate green, drawdown breaker not halted, session P&L guard
// not halted, and a strategy that passed ALL v2 gates — OR a named override:
// OVERRIDE_STRATEGY=<candidate id> in .env AND an OVERRIDE_ACK file present. Default: neither.
// Usage: node live_runner.js checklist   (report only, sends nothing)
//        node live_runner.js cycle       (one cycle; blocked unless every lock passes)
require('dotenv').config({ path: require('path').join(__dirname, '.env') }); // Phase 19 (F-2.3): pinned
const fs = require('fs');
const path = require('path');
const { Connection, LAMPORTS_PER_SOL } = require('@solana/web3.js');
const { config, killSwitchOn, backtestGatePass, validateBuy } = require('./config');
const { log } = require('./logger');
const { SolanaTrader, solToLamports } = require('./trader');
const strategy = require('./strategy');
const { solSnapshot } = require('./market');
const { rpcCandidates, pickHealthyConnection } = require('./rpc');
const { updateBreaker, loadSession, sessionGuardCheck, recordSessionTrade } = require('./risk2');
const { publicKeyString } = require('./reconcile');
const { assertLiveAllowed, selectLiveStrategy } = require('./locks'); // Phase 19 (F-2.1): locks live in locks.js now; selectLiveStrategy re-exported below for compatibility

const SOL_MINT = 'So11111111111111111111111111111111111111112';
const USDC_MINT = 'EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v';

/** Phase 19 (F-4.1): the live lane's buy path runs the same validateBuy() cap check as
    every other buy path — against the risk state that recordExitPnl() maintains. */
function liveBuyCheck(trader, amountSol, balanceSol) {
  const st = trader._loadState();
  return validateBuy({ amountSol, openPositions: Object.keys(st.positions).length, dailyLossSol: st.daily.lossSol, totalLossSol: st.total.lossSol, balanceSol: balanceSol ?? undefined });
}

async function evaluateLocks({ connection = null, balanceSol = null } = {}) {
  const checks = [];
  const add = (name, pass, detail) => checks.push({ name, pass: !!pass, detail });
  add('env_flags', config.dryRun === false && config.live === true, `DRY_RUN=${config.dryRun}, LIVE=${config.live} (need DRY_RUN=false + LIVE=true)`);
  add('arm_file', fs.existsSync(config.armFile), fs.existsSync(config.armFile) ? 'ARM_LIVE present' : 'ARM_LIVE absent — only the operator can authorise creating it');
  add('kill_switch_absent', !killSwitchOn(), killSwitchOn() ? 'KILL file present' : 'no KILL file');
  add('backtest_gate', backtestGatePass(), backtestGatePass() ? 'state/backtest_gate.json pass=true' : 'backtest gate RED — live locked');
  const sel = selectLiveStrategy();
  add('strategy_gate', !!sel.strategyId, sel.strategyId ? `${sel.strategyId} via ${sel.source}${sel.override ? ' — ⚠️ OVERRIDE IN EFFECT' : ''}` : sel.blockedReason);
  const sess = loadSession(); const guard = sessionGuardCheck(sess);
  add('session_pnl_guard', !guard.halted, guard.halted ? `halted: ${guard.reason}` : `trades today=${sess.trades}, daily P&L=${sess.dailyPnlSol} SOL, consec losses=${sess.consecutiveLosses}`);
  // Funded check — on-chain at evaluation time (read-only).
  let bal = balanceSol;
  if (bal === null || bal === undefined) {
    const pk = publicKeyString();
    if (pk && connection) { try { bal = (await connection.getBalance(new (require('@solana/web3.js').PublicKey)(pk))) / LAMPORTS_PER_SOL; } catch (_) { bal = null; } }
  }
  const required = config.maxTradeSol + config.feeReserveSol;
  add('funded_balance', bal !== null && bal !== undefined && bal >= required, bal === null || bal === undefined ? 'balance unknown (no wallet/RPC)' : `balance ${bal} SOL, need >= ${required.toFixed(4)} SOL (max trade + fee reserve)`);
  return { ready: checks.every(c => c.pass), checks, strategy: sel, balanceSol: bal };
}

async function checklist() {
  let connection = null;
  try { const picked = await pickHealthyConnection(rpcCandidates()); connection = picked.connection; } catch (_) { /* locks report will show balance unknown */ }
  const res = await evaluateLocks({ connection });
  const lines = res.checks.map(c => `${c.pass ? 'PASS' : 'FAIL'}  ${c.name} — ${c.detail}`);
  const out = { ready: res.ready, strategy: res.strategy, balanceSol: res.balanceSol, checks: res.checks };
  console.log(lines.join('\n'));
  console.log(res.ready ? 'LIVE LANE: READY (all locks pass)' : 'LIVE LANE: NOT ARMED — no trade will be attempted');
  log('live_checklist', { ready: res.ready, failed: res.checks.filter(c => !c.pass).map(c => c.name) });
  return out;
}

/** One live cycle. Unreachable in practice until every lock passes (by design). */
async function cycle() {
  let connection;
  try { const picked = await pickHealthyConnection(rpcCandidates()); connection = picked.connection; log('live_rpc_selected', { url: picked.url, attempts: picked.attempts }); }
  catch (e) { log('live_lane_blocked', { reason: 'all_rpc_endpoints_down', attempts: e.attempts || [] }); return { traded: false, reason: 'rpc_down' }; }
  const locks = await evaluateLocks({ connection });
  if (!locks.ready) { log('live_lane_blocked', { failed: locks.checks.filter(c => !c.pass).map(c => ({ name: c.name, detail: c.detail })) }); return { traded: false, reason: 'locks', failed: locks.checks.filter(c => !c.pass).map(c => c.name) }; }
  const trader = new SolanaTrader(process.env.SOLANA_PRIVATE_KEY || undefined, { connection });
  // Phase 19 (F-2.1): the lane also passes the send-path assertion itself (trader.swap
  // asserts again at the sign step — defence in depth, same lock set, no divergence).
  try { await assertLiveAllowed({ connection, publicKey: trader.publicKey, balanceSol: locks.balanceSol }); }
  catch (e) { log('live_lane_blocked', { reason: 'send_path_assertion', error: e.message }); return { traded: false, reason: 'send_path_assertion', error: e.message }; }
  const snap = await solSnapshot();
  if (!snap) { log('live_lane_hold', { reason: 'no_market_data' }); return { traded: false, reason: 'no_market_data' }; }
  if (!snap.ts || Date.now() - snap.ts > config.snapshotMaxAgeMs) { log('live_lane_hold', { reason: 'stale_market_data' }); return { traded: false, reason: 'stale_market_data' }; } // Phase 19 (F-4.3)
  const balSol = await trader.getBalance();
  const usdc = await trader.getTokenBalance(USDC_MINT);
  const equitySol = (balSol || 0) + usdc.uiAmount / snap.price_usd;
  const br = updateBreaker(equitySol, { logFn: log });
  if (br.level === 'halt') { log('live_lane_blocked', { reason: 'drawdown_breaker_halt', ddPct: br.ddPct }); return { traded: false, reason: 'breaker_halt' }; }
  const state = trader._loadState();
  const pos = state.positions[SOL_MINT] || null;
  const decision = strategy.decide(snap, { openPositions: Object.keys(state.positions).length, hasPosition: !!pos, cycleIndex: 1, position: pos }, config);
  log('live_decision', { strategyId: locks.strategy.strategyId, override: locks.strategy.override, price_usd: snap.price_usd, ...decision });
  if (decision.action === 'sell' && pos) {
    const res = await trader.swap(SOL_MINT, USDC_MINT, solToLamports(Math.min(pos.amountSol, config.maxTradeSol)), { side: 'SELL', amountSol: pos.amountSol, strategyId: locks.strategy.strategyId, mode: 'live' });
    if (res && res.confirmed) {
      const exitUsdc = Number(res.outAmount) / 1e6;
      const pnlSol = exitUsdc / snap.price_usd - pos.amountSol;
      // Phase 19 (F-4.1): the exit's realised P&L goes through the single writer into
      // the daily/total loss caps — before this fix the live lane recorded ONLY into
      // the session guard and the config caps never accumulated.
      trader.recordExitPnl(SOL_MINT, pnlSol, { source: 'live_runner' });
      const s = trader._loadState(); delete s.positions[SOL_MINT]; trader._saveState(s);
      const rec = recordSessionTrade(pnlSol);
      log('live_sell_recorded', { pnlSol: +pnlSol.toFixed(6), sessionHalted: rec.guard.halted, reason: rec.guard.reason || null });
      return { traded: true, side: 'SELL', pnlSol };
    }
    return { traded: false, reason: 'sell_not_confirmed' };
  }
  if (decision.action === 'buy') {
    if (!(usdc.uiAmount > 0)) { log('live_lane_hold', { reason: 'no_usdc_balance_for_entry' }); return { traded: false, reason: 'no_usdc' }; }
    const usdcAmount = Math.min(usdc.uiAmount, config.maxTradeSol * snap.price_usd);
    // Phase 19 (F-4.1): validateBuy() on the live lane's buy path (was missing entirely).
    const buyCheck = liveBuyCheck(trader, usdcAmount / snap.price_usd, balSol);
    if (!buyCheck.ok) { log('live_lane_hold', { reason: `validate_buy:${buyCheck.reason}` }); return { traded: false, reason: `validate_buy:${buyCheck.reason}` }; }
    const atomic = BigInt(Math.floor(usdcAmount * 1e6)).toString();
    const res = await trader.swap(USDC_MINT, SOL_MINT, atomic, { side: 'BUY', amountSol: usdcAmount / snap.price_usd, strategyId: locks.strategy.strategyId, mode: 'live' });
    if (res && res.confirmed) { const s = trader._loadState(); s.positions[SOL_MINT] = { entryPrice: snap.price_usd, amountSol: usdcAmount / snap.price_usd, entryCycle: 1, ts: Date.now() }; trader._saveState(s); return { traded: true, side: 'BUY' }; }
    return { traded: false, reason: 'buy_not_confirmed' };
  }
  return { traded: false, reason: decision.reason || 'hold' };
}

if (require.main === module) {
  (async () => {
    const cmd = process.argv[2];
    if (cmd === 'checklist') await checklist();
    else if (cmd === 'cycle') console.log(JSON.stringify(await cycle(), null, 2));
    else console.log('Usage: node live_runner.js checklist|cycle   (checklist sends nothing; cycle is triple-locked)');
  })().catch(e => { log('live_runner_error', { error: e.message }); process.exitCode = 1; });
}
module.exports = { evaluateLocks, selectLiveStrategy, checklist, cycle, liveBuyCheck };
