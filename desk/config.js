'use strict';
const fs = require('fs');
const path = require('path');
function num(name, def) { const v = process.env[name]; if (v === undefined || v === '') return def; const n = Number(v); if (!Number.isFinite(n) || n < 0) throw new Error(`Invalid ${name}`); return n; }
function bool(name, def) { // Phase 19 (F-2.2): strict — only 'true'/'false' are booleans; anything else is a config error, never a silent false.
  const v = process.env[name]; if (v === undefined || v === '') return def;
  const s = v.trim().toLowerCase();
  if (s === 'true') return true;
  if (s === 'false') return false;
  throw new Error(`Invalid boolean for ${name}: ${JSON.stringify(v)} (expected exactly "true" or "false")`);
}
const NETWORK = process.env.NETWORK || 'devnet';
if (!['devnet', 'mainnet-beta'].includes(NETWORK)) throw new Error(`Unsupported NETWORK: ${NETWORK}`);
const totalCapitalSol = num('TOTAL_CAPITAL_SOL', 0.076); // ₹500 pilot ≈ 0.076 SOL @ ₹6,555.78/SOL (verified 2026-11-29)
const config = {
  network: NETWORK,
  rpcUrl: process.env.RPC_URL || (NETWORK === 'devnet' ? 'https://api.devnet.solana.com' : 'https://api.mainnet-beta.solana.com'),
  dryRun: bool('DRY_RUN', true), live: bool('LIVE', false),
  jupiterBase: process.env.JUP_API_KEY ? 'https://api.jup.ag' : 'https://lite-api.jup.ag',
  jupApiKey: process.env.JUP_API_KEY || '',
  dexScreenerBase: 'https://api.dexscreener.com',
  coinGeckoBase: 'https://api.coingecko.com/api/v3',
  // --- ₹500 pilot caps (hard, enforced in code) ---
  totalCapitalSol,
  maxTradeSol: num('MAX_TRADE_SOL', 0.05),
  maxOpenPositions: Math.floor(num('MAX_OPEN_POSITIONS', 1)),
  maxDailyLossSol: num('MAX_DAILY_LOSS_SOL', 0.015),       // ~20% of capital / day
  maxTotalLossSol: num('MAX_TOTAL_LOSS_SOL', +(totalCapitalSol * 0.30).toFixed(6)), // stop entirely at -30%
  feeReserveSol: num('FEE_RESERVE_SOL', 0.01),             // always keep >=0.01 SOL for fees/rent
  minLiquidityUsd: num('MIN_LIQUIDITY_USD', 50000),
  slippageBps: Math.floor(num('SLIPPAGE_BPS', 50)),        // 0.5% — sane for SOL/USDC, not memecoins
  maxPriceImpactPct: num('MAX_PRICE_IMPACT_PCT', 2),
  estTxFeeSol: num('EST_TX_FEE_SOL', 0.001),               // conservative per-swap fee estimate for edge check
  // reference-momentum-v1 (paper harness): TP 6% / SL 3% / entry 1h >= 3% / time stop 240 cycles
  entryH1Pct: num('ENTRY_H1_PCT', 3.0), takeProfitPct: num('TAKE_PROFIT_PCT', 6.0),
  stopLossPct: num('STOP_LOSS_PCT', 3.0), maxHoldCycles: Math.floor(num('MAX_HOLD_CYCLES', 240)),
  jevPCutoff: num('JEV_P_CUTOFF', 0.55),
  checkIntervalMs: Math.floor(num('CHECK_INTERVAL_MS', 60000)),
  killFile: path.join(__dirname, process.env.KILL_FILE || 'KILL'),
  // --- Phase 4: execution hardening ---
  useJupiterV2: bool('USE_JUPITER_V2', true),               // V2 /order+/execute primary when an API key exists
  jupiterV1Fallback: bool('JUPITER_V1_FALLBACK', true),     // V1 lite-api fallback behind flag
  jupiterV2Base: process.env.JUPITER_V2_BASE || 'https://api.jup.ag/swap/v2',
  quoteMaxAgeMs: Math.floor(num('QUOTE_MAX_AGE_MS', 5000)), // re-quote if a quote is older than this at submit
  maxQuoteDivergencePct: num('MAX_QUOTE_DIVERGENCE_PCT', 1), // V2 vs V1 outAmount divergence abort
  maxPriorityFeeLamports: Math.floor(num('MAX_PRIORITY_FEE_LAMPORTS', 10000)), // hard cap: 0.00001 SOL
  confirmTimeoutMs: Math.floor(num('CONFIRM_TIMEOUT_MS', 60000)),
  confirmPollMs: Math.floor(num('CONFIRM_POLL_MS', 2000)),
  rpcUrls: (process.env.RPC_URLS || '').split(',').map(x => x.trim()).filter(Boolean),
  intentFile: path.join(__dirname, 'state', 'intents.json'),
  breakerFile: path.join(__dirname, 'state', 'equity_breaker.json'),
  sessionFile: path.join(__dirname, 'state', 'session_guard.json'),
  fundingWatchFile: path.join(__dirname, 'state', 'funding_watch.json'),
  // --- Phase 4: risk v2 ---
  ddWarnPct: num('DD_WARN_PCT', 15),                        // runtime breaker: warning at -15% peak-to-trough
  ddHaltPct: num('DD_HALT_PCT', 30),                        // runtime breaker: full stop + KILL at -30%
  strategyMaxDdPct: num('STRATEGY_MAX_DD_PCT', 30),         // gates4v2 G1 strategy-DD compatibility gate
  volTargetEnabled: bool('VOL_TARGET_ENABLED', false),      // volatility-target sizing (OFF by default)
  volTargetPct: num('VOL_TARGET_PCT', 20),                  // annualised vol target % for the sizing option
  sessionMaxConsecLosses: Math.floor(num('SESSION_MAX_CONSEC_LOSSES', 3)),
  sessionDailyLossPct: num('SESSION_DAILY_LOSS_PCT', 20),   // live lane session guard: halt day at -20%
  snapshotMaxAgeMs: Math.floor(num('SNAPSHOT_MAX_AGE_MS', 120000)), // Phase 19 (F-4.3): market snapshots older than this block the cycle
  minGateTrades: Math.floor(num('MIN_GATE_TRADES', 10)),   // Phase 19 (F-3.1): v1 gate file is trusted only with >= this many trades
  // --- Live lane (Phase 4 expansion): triple lock, all required, none set by default ---
  armFile: path.join(__dirname, process.env.ARM_FILE || 'ARM_LIVE'),
  overrideAckFile: path.join(__dirname, process.env.OVERRIDE_ACK_FILE || 'OVERRIDE_ACK'),
  overrideStrategy: process.env.OVERRIDE_STRATEGY || '',
  stateDir: path.join(__dirname, 'state'), logFile: path.join(__dirname, 'logs', 'trades.jsonl'),
  paperLogFile: path.join(__dirname, 'logs', 'paper_trades.jsonl'), // paper lane log; in config (not a module const) so tests can redirect it to a temp path — Phase 33 D-1
  gateFile: path.join(__dirname, 'state', 'backtest_gate.json'),
};
function killSwitchOn() { return fs.existsSync(config.killFile); }
/* Phase 19 (F-3.1): the v1 gate file is trusted only with provenance — it must carry
   the sha256 of the exact history file it was evaluated from (written by gate.js),
   that hash must still match, the metrics must be finite, and the trade count must
   clear config.minGateTrades. Anything else is RED. Fail closed on every doubt. */
function backtestGatePass() {
  try {
    const g = JSON.parse(fs.readFileSync(config.gateFile, 'utf8'));
    if (g.pass !== true) return false;
    if (!Number.isFinite(g.sharpe) || !Number.isFinite(g.t_stat)) return false;
    if (!(g.n_trades >= config.minGateTrades)) return false;
    if (!g.inputs_file || !g.inputs_sha256) return false;
    const crypto = require('crypto');
    const histPath = path.isAbsolute(g.inputs_file) ? g.inputs_file : path.join(__dirname, g.inputs_file);
    const digest = crypto.createHash('sha256').update(fs.readFileSync(histPath)).digest('hex');
    return digest === g.inputs_sha256;
  } catch (_) { return false; }
}
/* Phase 19 (F-2.1): assertLiveAllowed moved to locks.js, where it now asserts the FULL
   lock set (ARM file, v2 strategy gate, session guard, breaker, funded balance) in the
   send path itself. It is intentionally NOT re-exported here: locks.js depends on this
   module, and a re-export would be circular. Import it from './locks'. */
/** Expected round-trip cost (fees + slippage) as % of the trade. Pure. */
function roundTripCostPct(amountSol) {
  if (!(amountSol > 0)) return Infinity;
  const feePct = (2 * config.estTxFeeSol / amountSol) * 100;
  const slipPct = 2 * (config.slippageBps / 100); // bps -> % per side, x2 sides
  return feePct + slipPct;
}
/** Refuse when expected fee+slippage eats the whole expected edge (take-profit). Pure. */
function edgeCheck(amountSol, priceImpactPct = 0) {
  const cost = roundTripCostPct(amountSol) + Math.abs(priceImpactPct);
  return { ok: cost < config.takeProfitPct, costPct: +cost.toFixed(3), edgePct: config.takeProfitPct };
}
function validateBuy({ amountSol, openPositions, dailyLossSol, totalLossSol, liquidityUsd, balanceSol }) {
  if (killSwitchOn()) return { ok: false, reason: 'kill_switch' };
  if (!(amountSol > 0)) return { ok: false, reason: 'amount_not_positive' };
  if (amountSol > config.maxTradeSol) return { ok: false, reason: 'exceeds_MAX_TRADE_SOL' };
  if (amountSol > config.totalCapitalSol - config.feeReserveSol) return { ok: false, reason: 'exceeds_TOTAL_CAPITAL_minus_reserve' };
  if (openPositions >= config.maxOpenPositions) return { ok: false, reason: 'exceeds_MAX_OPEN_POSITIONS' };
  if (dailyLossSol >= config.maxDailyLossSol) return { ok: false, reason: 'exceeds_MAX_DAILY_LOSS_SOL' };
  if (totalLossSol !== undefined && totalLossSol >= config.maxTotalLossSol) return { ok: false, reason: 'MAX_TOTAL_LOSS_hit_stop_entirely' };
  if (liquidityUsd !== undefined && liquidityUsd !== null && liquidityUsd < config.minLiquidityUsd) return { ok: false, reason: 'below_MIN_LIQUIDITY_USD' };
  if (balanceSol !== undefined && balanceSol < amountSol + config.feeReserveSol) return { ok: false, reason: 'insufficient_balance_with_fee_reserve' };
  const edge = edgeCheck(amountSol);
  if (!edge.ok) return { ok: false, reason: 'fee_plus_slippage_exceeds_edge', ...edge };
  return { ok: true };
}
module.exports = { config, killSwitchOn, validateBuy, backtestGatePass, roundTripCostPct, edgeCheck };
