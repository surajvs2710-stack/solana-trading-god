'use strict';
// Phase 4 — Jupiter client: V2 /order + /execute is the primary surface (V1 deprecated per
// Jupiter's own docs, FULL_RESEARCH §4.1), V1 lite-api stays as fallback behind a config flag.
// V2 base: https://api.jup.ag/swap/v2 — GET /order (quote + pre-built tx in one call;
// omit `taker` for a quote-only response), POST /execute {signedTransaction, requestId}.
// V2 requires an x-api-key header; with no JUP_API_KEY configured, V2 is UNAVAILABLE and the
// caller falls back to keyless V1 — that is logged, never silent.
// HTTP is injectable (httpGet/httpPost) so failure drills run without the network.
const axios = require('axios');
const { config } = require('./config');

const headers = (cfg) => (cfg.jupApiKey ? { 'x-api-key': cfg.jupApiKey } : {});
const defaultGet = (url, opts) => axios.get(url, opts);
const defaultPost = (url, body, opts) => axios.post(url, body, opts);

/** Normalise a V1 quote or a V2 order into one shape. Pure. */
function normalizeQuote(raw, engine) {
  if (!raw) return null;
  return {
    engine,
    inAmount: raw.inAmount != null ? String(raw.inAmount) : null,
    outAmount: raw.outAmount != null ? String(raw.outAmount) : null,
    otherAmountThreshold: raw.otherAmountThreshold != null ? String(raw.otherAmountThreshold) : null,
    priceImpactPct: raw.priceImpactPct != null ? Number(raw.priceImpactPct) : null, // fraction (0.01 = 1%) where provided
    contextSlot: raw.contextSlot || null,
    requestId: raw.requestId || null,
    transaction: raw.transaction || raw.swapTransaction || null, // V2 /order carries `transaction`; V1 /swap carries `swapTransaction`
    lastValidBlockHeight: raw.lastValidBlockHeight != null ? Number(raw.lastValidBlockHeight) : null,
    router: raw.router || null,
    feeBps: raw.feeBps != null ? Number(raw.feeBps) : null,
    raw,
  };
}

async function getV1Quote({ inputMint, outputMint, atomicAmount }, { cfg = config, httpGet = defaultGet } = {}) {
  const r = await httpGet(`${cfg.jupiterBase}/swap/v1/quote`, {
    params: { inputMint, outputMint, amount: atomicAmount, slippageBps: cfg.slippageBps },
    headers: headers(cfg), timeout: 20000,
  });
  return normalizeQuote(r.data, 'v1');
}

async function getV1SwapTx(quoteRaw, userPublicKey, { cfg = config, httpPost = defaultPost, prioritizationFeeLamports = null } = {}) {
  // Phase 19 (F-3.2): the capped priority fee goes ON THE WIRE — before this fix the
  // estimate was only logged and the /swap request carried no fee parameter at all.
  const body = { quoteResponse: quoteRaw, userPublicKey, wrapAndUnwrapSol: true };
  if (prioritizationFeeLamports !== null && prioritizationFeeLamports !== undefined && Number.isFinite(prioritizationFeeLamports)) {
    body.prioritizationFeeLamports = Math.max(0, Math.floor(prioritizationFeeLamports));
  }
  const r = await httpPost(`${cfg.jupiterBase}/swap/v1/swap`, body, { headers: headers(cfg), timeout: 20000 });
  return { transaction: r.data.swapTransaction, lastValidBlockHeight: r.data.lastValidBlockHeight != null ? Number(r.data.lastValidBlockHeight) : null };
}

/** V2 /order. taker omitted -> quote-only (transaction null). Throws if no API key. */
async function getV2Order({ inputMint, outputMint, atomicAmount, taker = null }, { cfg = config, httpGet = defaultGet } = {}) {
  if (!cfg.jupApiKey) throw new Error('jupiter_v2_unavailable_no_api_key');
  const params = { inputMint, outputMint, amount: atomicAmount, slippageBps: cfg.slippageBps };
  if (taker) params.taker = taker;
  const r = await httpGet(`${cfg.jupiterV2Base}/order`, { params, headers: headers(cfg), timeout: 20000 });
  if (r.data && r.data.errorCode && !r.data.transaction && taker) throw new Error(`jupiter_v2_order_error_${r.data.errorCode}`);
  return normalizeQuote(r.data, 'v2');
}

/** V2 /execute: Jupiter lands the signed transaction. Returns its status object verbatim-ish. */
async function executeV2(signedTransactionB64, requestId, { cfg = config, httpPost = defaultPost, lastValidBlockHeight = null } = {}) {
  if (!cfg.jupApiKey) throw new Error('jupiter_v2_unavailable_no_api_key');
  const body = { signedTransaction: signedTransactionB64, requestId };
  if (lastValidBlockHeight !== null && lastValidBlockHeight !== undefined) body.lastValidBlockHeight = String(lastValidBlockHeight);
  const r = await httpPost(`${cfg.jupiterV2Base}/execute`, body, { headers: headers(cfg), timeout: 30000 });
  return r.data; // {status: 'Success'|'Failed', signature, slot, code, error, totalOutputAmount, ...}
}

module.exports = { normalizeQuote, getV1Quote, getV1SwapTx, getV2Order, executeV2 };
