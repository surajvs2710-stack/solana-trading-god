'use strict';
// Phase 4 — MONITORING / HEALTH. Read-only checks, one-page STATUS.md:
//   RPC health (multi-RPC probe), Jupiter quote API health (V2 if keyed, else V1),
//   wallet balance vs paper ledger, FUNDED-event detection (0 -> funded, logged once),
//   drawdown-breaker state, session guard, backtest/research gate status, paper criteria progress.
// Usage: node health.js   (writes STATUS.md, prints JSON summary)
const fs = require('fs');
const path = require('path');
require('dotenv').config({ path: path.join(__dirname, '.env') }); // Phase 19 (F-2.3): pinned
const { Connection, PublicKey, LAMPORTS_PER_SOL } = require('@solana/web3.js');
const { config, killSwitchOn, backtestGatePass } = require('./config');
const { log } = require('./logger');
const { rpcCandidates, probeRpc } = require('./rpc');
const jupiter = require('./jupiter');
const { loadBreaker, loadSession, sessionGuardCheck } = require('./risk2');
const { loadLedger, consistentPaperProfit } = require('./research/paper_runner');
const { publicKeyString } = require('./reconcile');

const SOL_MINT = 'So11111111111111111111111111111111111111112';
const USDC_MINT = 'EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v';
const STATUS_FILE = path.join(__dirname, 'STATUS.md');
const INR_RATE = 6555.78;

function readJson(file, fallback) { try { return JSON.parse(fs.readFileSync(file, 'utf8')); } catch (_) { return fallback; } }

/** FUNDED detection: balance transitions 0 -> >0 (vs the persisted watch file).
    Pure transition core is fundedTransition(); the wrapper persists + logs. */
function fundedTransition(prevSol, nowSol) {
  return { funded: (prevSol === 0 || prevSol === null || prevSol === undefined) && nowSol > 0, prevSol: prevSol ?? null, nowSol };
}
function checkFunding(nowSol) {
  const watch = readJson(config.fundingWatchFile, { lastBalanceSol: null, fundedEvents: [] });
  const t = fundedTransition(watch.lastBalanceSol, nowSol);
  if (t.funded) {
    const ev = { ts: new Date().toISOString(), event: 'FUNDED', amountSol: nowSol, amountInrApprox: +(nowSol * INR_RATE).toFixed(2) };
    watch.fundedEvents = [...(watch.fundedEvents || []), ev];
    log('FUNDED', { amountSol: nowSol, amountInrApprox: ev.amountInrApprox, note: 'read-only detection; live lane still requires ARM + gates' });
  }
  watch.lastBalanceSol = nowSol; watch.updatedAt = new Date().toISOString();
  fs.mkdirSync(path.dirname(config.fundingWatchFile), { recursive: true });
  fs.writeFileSync(config.fundingWatchFile, JSON.stringify(watch, null, 2));
  return { ...t, events: watch.fundedEvents || [] };
}

async function runHealth({ connection = null, probeFn = probeRpc } = {}) {
  const out = { ts: new Date().toISOString(), network: config.network, dryRun: config.dryRun, live: config.live };
  // RPC health across candidates
  const probes = [];
  for (const url of rpcCandidates()) { const p = await probeFn(url); probes.push({ url, ok: p.ok, latencyMs: p.latencyMs, error: p.error || null }); if (p.ok && !connection) connection = p.connection; }
  out.rpc = { anyHealthy: probes.some(p => p.ok), probes };
  const conn = connection || new Connection(config.rpcUrl, 'confirmed');
  // Wallet + funding
  const pkStr = publicKeyString();
  out.wallet = pkStr;
  let sol = null;
  if (pkStr) {
    try { sol = (await conn.getBalance(new PublicKey(pkStr))) / LAMPORTS_PER_SOL; } catch (e) { out.walletError = e.message; }
  }
  out.balanceSol = sol;
  out.funding = sol !== null ? checkFunding(sol) : { funded: false, events: [] };
  // Jupiter quote health (tiny SOL->USDC quote, quote-only, nothing built or sent)
  out.jupiter = { v2Configured: !!config.jupApiKey && config.useJupiterV2 };
  try { const q = await jupiter.getV1Quote({ inputMint: SOL_MINT, outputMint: USDC_MINT, atomicAmount: '1000000' }); out.jupiter.v1 = { ok: !!q, outAmount: q && q.outAmount }; }
  catch (e) { out.jupiter.v1 = { ok: false, error: e.message }; }
  if (out.jupiter.v2Configured) {
    try { const q = await jupiter.getV2Order({ inputMint: SOL_MINT, outputMint: USDC_MINT, atomicAmount: '1000000' }); out.jupiter.v2 = { ok: !!q, outAmount: q && q.outAmount }; }
    catch (e) { out.jupiter.v2 = { ok: false, error: e.message }; }
  } else out.jupiter.v2 = { ok: false, error: 'not_configured_no_api_key' };
  // Gates / risk / paper
  out.killSwitch = killSwitchOn();
  out.backtestGatePass = backtestGatePass();
  const rg2 = readJson(path.join(config.stateDir, 'research_gate_v2.json'), {});
  out.researchGateV2 = { run_at: rg2.run_at || null, survivors: (rg2.results || []).filter(r => r.pass).length, candidates: (rg2.results || []).length / 2 || (rg2.results || []).length };
  out.breaker = loadBreaker();
  out.sessionGuard = { session: loadSession(), check: sessionGuardCheck(loadSession()) };
  const ledger = loadLedger();
  const paper = consistentPaperProfit(ledger);
  out.paper = { equitySol: ledger.equity_curve_sol && ledger.equity_curve_sol.length ? ledger.equity_curve_sol[ledger.equity_curve_sol.length - 1].equity_sol : null, closedTrades: ledger.trades || 0, realisedPnlSol: ledger.realised_pnl_sol || 0, consistent: paper.consistent, criteria: paper.criteria };
  out.override = { strategy: config.overrideStrategy || null, ackFilePresent: fs.existsSync(config.overrideAckFile), armFilePresent: fs.existsSync(config.armFile) };
  out.healthy = out.rpc.anyHealthy && out.jupiter.v1.ok;
  return out;
}

function renderStatus(h) {
  const yn = b => (b ? 'YES' : 'no');
  const lines = [
    '# STATUS — Solana Pilot (₹500, paper/dry-run unless live lane is armed)',
    '',
    `Updated: ${h.ts} · Network: ${h.network} · DRY_RUN=${h.dryRun} · LIVE=${h.live} · KILL switch: ${h.killSwitch ? 'ENGAGED' : 'off'}`,
    '',
    `## Wallet`,
    `- Address: ${h.wallet || 'not configured'}`,
    `- Balance: ${h.balanceSol === null ? 'unknown' : h.balanceSol + ' SOL'}${h.funding && h.funding.funded ? ' — **FUNDED event just detected and logged**' : ''}`,
    `- Funding events recorded: ${(h.funding && h.funding.events || []).length}`,
    '',
    `## Health`,
    `- RPC: ${h.rpc.anyHealthy ? 'healthy' : 'ALL DOWN'} (${h.rpc.probes.filter(p => p.ok).length}/${h.rpc.probes.length} endpoints ok)`,
    `- Jupiter V1 quote: ${h.jupiter.v1.ok ? 'ok' : 'FAIL ' + (h.jupiter.v1.error || '')} · V2: ${h.jupiter.v2Configured ? (h.jupiter.v2.ok ? 'ok' : 'FAIL ' + (h.jupiter.v2.error || '')) : 'not configured (no API key) — V1 fallback in use'}`,
    '',
    `## Gates & risk`,
    `- Backtest gate (live lock): ${h.backtestGatePass ? 'PASS' : 'RED — live locked'}`,
    `- Research gates v2: ${h.researchGateV2.survivors} survivors of ${h.researchGateV2.candidates} candidate-runs (run ${h.researchGateV2.run_at || 'n/a'})`,
    `- Drawdown breaker: level=${h.breaker.level || 'ok'}, DD ${h.breaker.ddPct || 0}%, peak ${h.breaker.peakSol || 0} SOL`,
    `- Session guard (live lane): halted=${yn(h.sessionGuard.check.halted)}${h.sessionGuard.check.reason ? ' (' + h.sessionGuard.check.reason + ')' : ''}, trades today=${h.sessionGuard.session.trades}, daily P&L ${h.sessionGuard.session.dailyPnlSol} SOL`,
    '',
    `## Paper lane`,
    `- Equity: ${h.paper.equitySol} SOL · closed trades: ${h.paper.closedTrades} · realised P&L: ${h.paper.realisedPnlSol} SOL`,
    `- Consistent-paper-profit criteria met: ${yn(h.paper.consistent)} — ${Object.entries(h.paper.criteria).map(([k, v]) => `${k}=${yn(v)}`).join(', ')}`,
    '',
    `## Live lane`,
    `- ARM file present: ${yn(h.override.armFilePresent)} · Override strategy: ${h.override.strategy || 'none'}${h.override.strategy ? ' — **⚠️ OVERRIDE IN EFFECT** (ack file: ' + yn(h.override.ackFilePresent) + ')' : ''}`,
    `- Live trading requires: DRY_RUN=false + LIVE=true + ARM file + funded balance + a v2-gate-passing strategy (or named override + OVERRIDE_ACK). Run: node live_runner.js checklist`,
    '',
  ];
  return lines.join('\n');
}

if (require.main === module) {
  (async () => {
    const h = await runHealth();
    fs.writeFileSync(STATUS_FILE, renderStatus(h));
    console.log(JSON.stringify(h, null, 2));
    console.log(`STATUS.md written: ${STATUS_FILE}`);
  })().catch(e => { console.error(JSON.stringify({ health_error: e.message })); process.exitCode = 1; });
}
module.exports = { runHealth, renderStatus, fundedTransition, checkFunding };
