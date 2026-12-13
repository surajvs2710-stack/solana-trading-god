'use strict';
/**
 * Phase 15 — LIVE QUOTE EXECUTION LAB (READ-ONLY, forever).
 *
 * Fetches Jupiter quotes for the pilot's exact size (0.05 SOL <-> USDC) and logs them
 * against the Binance Vision spot mid at the same minute, so the desk's cost model can
 * be re-based on MEASURED forward data instead of estimates.
 *
 * ABSOLUTE RULES:
 *  - Only GET /swap/v1/quote (V1 lite-api) and GET /swap/v2/order WITHOUT a taker
 *    (quote-only mode) are ever called. No /swap, no /execute, no signing, no POST.
 *  - No wallet, no .env, no keys are read by this file. Ever.
 *
 * Usage:
 *   node quotelog.js probe                     one round of both engines + mid
 *   node quotelog.js sample [--minutes 10] [--interval 20]
 *   node quotelog.js analyse                   stats over logs/quote_samples.jsonl
 */
const { execFile } = require('child_process');
const fs = require('fs');
const path = require('path');

const SOL_MINT = 'So11111111111111111111111111111111111111112';
const USDC_MINT = 'EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v';
const TRADE_SOL = 0.05;
const TRADE_LAMPORTS = '50000000';
const SLIPPAGE_BPS = 50;
const V1_BASE = 'https://lite-api.jup.ag/swap/v1';
const V2_BASE = 'https://api.jup.ag/swap/v2';
const BINANCE = 'https://data-api.binance.vision';
const LOG_FILE = path.join(__dirname, 'logs', 'quote_samples.jsonl');
const ANALYSIS_FILE = path.join(__dirname, 'logs', 'quote_analysis.json');

function curlJson(url, timeoutSec = 20) {
  return new Promise((resolve) => {
    execFile('curl', ['-s', '-m', String(timeoutSec), '-w', '\n%{http_code}', url],
      { maxBuffer: 4 * 1024 * 1024 }, (err, stdout) => {
        if (err) return resolve({ ok: false, error: `curl: ${err.message}` });
        const nl = stdout.lastIndexOf('\n');
        const body = stdout.slice(0, nl); const code = Number(stdout.slice(nl + 1));
        try { resolve({ ok: code >= 200 && code < 300, http: code, data: JSON.parse(body) }); }
        catch (e) { resolve({ ok: false, http: code, error: `non_json: ${body.slice(0, 200)}` }); }
      });
  });
}

const sleep = (ms) => new Promise(r => setTimeout(r, ms));

function routeSummary(routePlan) {
  if (!Array.isArray(routePlan)) return [];
  return routePlan.map(hop => ({
    label: (hop.swapInfo && hop.swapInfo.label) || hop.label || 'unknown',
    percent: hop.percent != null ? hop.percent : null,
    inAmount: hop.swapInfo ? hop.swapInfo.inAmount : null,
    outAmount: hop.swapInfo ? hop.swapInfo.outAmount : null,
  }));
}

function parseQuote(data, engine, direction, midUsd) {
  const inAmt = Number(data.inAmount); const outAmt = Number(data.outAmount);
  // Implied USD price of 1 SOL from this quote.
  const implied = direction === 'sell' ? (outAmt / 1e6) / (inAmt / 1e9) : (inAmt / 1e6) / (outAmt / 1e9);
  let slippageBpsVsMid = null;
  if (midUsd) {
    slippageBpsVsMid = direction === 'sell'
      ? (midUsd - implied) / midUsd * 10000   // positive = you receive less than mid
      : (implied - midUsd) / midUsd * 10000;  // positive = you pay more than mid
  }
  return {
    engine, direction,
    inAmount: data.inAmount, outAmount: data.outAmount,
    otherAmountThreshold: data.otherAmountThreshold || null,
    priceImpactPct: data.priceImpactPct != null ? Number(data.priceImpactPct) : null,
    swapMode: data.swapMode || null,
    platformFee: data.platformFee || null,
    feeBps: data.feeBps != null ? Number(data.feeBps) : null,
    routePlan: routeSummary(data.routePlan),
    routeLabels: routeSummary(data.routePlan).map(h => h.label),
    impliedSolUsd: +implied.toFixed(6),
    binanceMidUsd: midUsd,
    slippageBpsVsMid: slippageBpsVsMid != null ? +slippageBpsVsMid.toFixed(2) : null,
  };
}

async function binanceMid() {
  const r = await curlJson(`${BINANCE}/api/v3/klines?symbol=SOLUSDT&interval=1m&limit=2`);
  if (!r.ok || !Array.isArray(r.data) || !r.data.length) return { mid: null, error: r.error || `http_${r.http}` };
  const k = r.data[r.data.length - 1];
  // In-progress 1m candle: use its last traded close as the spot reference.
  return { mid: Number(k[4]), candleOpenTime: k[0], trades: k[8] };
}

async function v1Quote(direction, amountAtomic) {
  const [inputMint, outputMint] = direction === 'sell' ? [SOL_MINT, USDC_MINT] : [USDC_MINT, SOL_MINT];
  const url = `${V1_BASE}/quote?inputMint=${inputMint}&outputMint=${outputMint}&amount=${amountAtomic}&slippageBps=${SLIPPAGE_BPS}`;
  const r = await curlJson(url);
  if (!r.ok) return { error: r.error || `http_${r.http}`, http: r.http || null };
  return { data: r.data };
}

async function v2OrderQuoteOnly(direction, amountAtomic) {
  const [inputMint, outputMint] = direction === 'sell' ? [SOL_MINT, USDC_MINT] : [USDC_MINT, SOL_MINT];
  // NO taker param -> quote-only response; this file never sends /execute.
  const url = `${V2_BASE}/order?inputMint=${inputMint}&outputMint=${outputMint}&amount=${amountAtomic}`;
  const r = await curlJson(url);
  if (!r.ok) return { error: r.error || `http_${r.http}`, http: r.http || null };
  return { data: r.data };
}

function appendLog(rec) {
  fs.mkdirSync(path.dirname(LOG_FILE), { recursive: true });
  fs.appendFileSync(LOG_FILE, JSON.stringify(rec) + '\n');
}

/** One paired sampling cycle: sell 0.05 SOL, then buy back with exactly the USDC received. */
async function sampleCycle(cycleIdx, { withV2 = false } = {}) {
  const tsStart = Date.now();
  const midRes = await binanceMid();
  const mid = midRes.mid;
  const rec = {
    type: 'cycle', cycle: cycleIdx, ts: new Date(tsStart).toISOString(), tsMs: tsStart,
    tradeSol: TRADE_SOL, binanceMidUsd: mid, binanceCandleOpenTime: midRes.candleOpenTime || null,
    binanceError: midRes.error || null, quotes: [], errors: [],
  };
  const sell = await v1Quote('sell', TRADE_LAMPORTS);
  if (sell.error) rec.errors.push({ engine: 'v1', direction: 'sell', error: sell.error, http: sell.http });
  else {
    const q = parseQuote(sell.data, 'v1', 'sell', mid); rec.quotes.push(q);
    // Paired buy: spend exactly the USDC the sell quote returns.
    const buyAmt = sell.data.outAmount;
    const buy = await v1Quote('buy', buyAmt);
    if (buy.error) rec.errors.push({ engine: 'v1', direction: 'buy', error: buy.error, http: buy.http });
    else {
      const bq = parseQuote(buy.data, 'v1', 'buy', mid); bq.pairedWithSellOutAmount = buyAmt; rec.quotes.push(bq);
      const outSol = Number(buy.data.outAmount) / 1e9;
      rec.roundTrip = {
        inSol: TRADE_SOL, usdcMid: Number(buyAmt) / 1e6, outSol,
        costPct: +((1 - outSol / TRADE_SOL) * 100).toFixed(4),
        costBps: +((1 - outSol / TRADE_SOL) * 10000).toFixed(1),
      };
    }
  }
  if (withV2) {
    const v2 = await v2OrderQuoteOnly('sell', TRADE_LAMPORTS);
    if (v2.error) rec.errors.push({ engine: 'v2', direction: 'sell', error: v2.error, http: v2.http });
    else rec.quotes.push(parseQuote(v2.data, 'v2', 'sell', mid));
  }
  rec.durationMs = Date.now() - tsStart;
  appendLog(rec);
  return rec;
}

async function probe() {
  const rec = await sampleCycle(0, { withV2: true });
  console.log(JSON.stringify(rec, null, 2));
}

async function sample(minutes, intervalSec) {
  const deadline = Date.now() + minutes * 60 * 1000;
  let cycle = 0, failures = 0;
  console.log(`sampling for ${minutes} min every ~${intervalSec}s -> ${LOG_FILE}`);
  while (Date.now() < deadline) {
    const t0 = Date.now();
    cycle += 1;
    try {
      const rec = await sampleCycle(cycle, { withV2: cycle === 1 });
      const rt = rec.roundTrip ? `${rec.roundTrip.costBps}bps` : 'RT n/a';
      console.log(`cycle ${cycle} mid=${rec.binanceMidUsd} rt=${rt} errors=${rec.errors.length}`);
      if (rec.errors.length) failures += 1;
    } catch (e) {
      failures += 1; console.log(`cycle ${cycle} FAILED ${e.message}`);
    }
    const wait = intervalSec * 1000 - (Date.now() - t0);
    if (Date.now() + wait >= deadline && Date.now() >= deadline) break;
    if (wait > 0 && Date.now() < deadline) await sleep(Math.min(wait, Math.max(0, deadline - Date.now())));
    if (Date.now() >= deadline) break;
  }
  console.log(`done: ${cycle} cycles, ${failures} with errors`);
}

function pct(sorted, p) {
  if (!sorted.length) return null;
  const i = Math.min(sorted.length - 1, Math.floor(p * sorted.length));
  return sorted[i];
}
function stats(values) {
  const v = values.filter(x => x != null && Number.isFinite(x)).sort((a, b) => a - b);
  if (!v.length) return null;
  const mean = v.reduce((a, b) => a + b, 0) / v.length;
  return { n: v.length, min: +v[0].toFixed(2), median: +pct(v, 0.5).toFixed(2), mean: +mean.toFixed(2), p90: +pct(v, 0.9).toFixed(2), max: +v[v.length - 1].toFixed(2) };
}

function analyse() {
  const lines = fs.readFileSync(LOG_FILE, 'utf8').trim().split('\n').filter(Boolean);
  const cycles = lines.map(l => JSON.parse(l)).filter(r => r.type === 'cycle');
  const v1Sell = [], v1Buy = [], v2Sell = [], rtBps = [], impacts = [];
  const routeCount = {}; let errorCount = 0;
  for (const c of cycles) {
    errorCount += (c.errors || []).length;
    if (c.roundTrip) rtBps.push(c.roundTrip.costBps);
    for (const q of c.quotes || []) {
      if (q.priceImpactPct != null) impacts.push(Math.abs(q.priceImpactPct) * 100); // to pct
      const key = (q.routeLabels || []).join(' -> ') || 'none';
      routeCount[key] = (routeCount[key] || 0) + 1;
      if (q.engine === 'v1' && q.direction === 'sell') v1Sell.push(q);
      if (q.engine === 'v1' && q.direction === 'buy') v1Buy.push(q);
      if (q.engine === 'v2') v2Sell.push(q);
    }
  }
  const out = {
    generatedAt: new Date().toISOString(),
    cycles: cycles.length, totalErrors: errorCount,
    window: cycles.length ? { first: cycles[0].ts, last: cycles[cycles.length - 1].ts } : null,
    roundTripCostBps: stats(rtBps),
    roundTripCostPct: stats(rtBps.map(x => x / 100)),
    priceImpactAbsPct: stats(impacts),
    slippageVsMidBps: {
      v1Sell: stats(v1Sell.map(q => q.slippageBpsVsMid)),
      v1Buy: stats(v1Buy.map(q => q.slippageBpsVsMid)),
      v2Sell: stats(v2Sell.map(q => q.slippageBpsVsMid)),
    },
    impliedSolUsd: {
      v1Sell: stats(v1Sell.map(q => q.impliedSolUsd)),
      v2Sell: stats(v2Sell.map(q => q.impliedSolUsd)),
      binanceMid: stats(cycles.map(c => c.binanceMidUsd)),
    },
    routes: Object.entries(routeCount).sort((a, b) => b[1] - a[1]).map(([route, n]) => ({ route, n })),
    deskAssumption: { conservativeRtPct: 0.53, legacyStressRtPct: 5.2 },
    verdict: null,
  };
  if (out.roundTripCostBps && out.roundTripCostBps.median != null) {
    const medBps = out.roundTripCostBps.median; const medPct = medBps / 100;
    out.verdict = medPct < 0.53
      ? `Desk conservative 0.53% OVER-estimates the quoted round-trip: measured median RT ${medBps} bps (${medPct}%).`
      : `Desk conservative 0.53% UNDER-estimates: measured median RT ${medBps} bps (${medPct}%).`;
  }
  fs.writeFileSync(ANALYSIS_FILE, JSON.stringify(out, null, 2));
  console.log(JSON.stringify(out, null, 2));
}

async function main() {
  const [cmd, ...args] = process.argv.slice(2);
  const opt = (name, def) => { const i = args.indexOf(`--${name}`); return i >= 0 ? Number(args[i + 1]) : def; };
  if (cmd === 'probe') await probe();
  else if (cmd === 'sample') await sample(opt('minutes', 10), opt('interval', 20));
  else if (cmd === 'analyse') analyse();
  else { console.log('usage: node quotelog.js probe | sample [--minutes N] [--interval S] | analyse'); process.exit(1); }
}

if (require.main === module) main().catch(e => { console.error(e); process.exit(1); });
module.exports = { parseQuote, routeSummary, stats };
