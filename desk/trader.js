'use strict';
// Hardened Solana DEX trader.
// - Jupiter Swap API v1 on lite-api.jup.ag (keyless) or api.jup.ag (with JUP_API_KEY):
//   GET /swap/v1/quote, POST /swap/v1/swap  (old quote-api.jup.ag/v6 and price.jup.ag/v4 are dead)
// - Prices / discovery via DexScreener (Raydium v2 pairs endpoint is dead)
// - Jupiter swap txs are v0 VersionedTransactions — never legacy Transaction.from()
// - Dry-run is the DEFAULT. Sending requires DRY_RUN=false AND LIVE=true AND caps set.
require('dotenv').config({ path: require('path').join(__dirname, '.env') }); // Phase 19 (F-2.3): pinned — never the cwd's .env
const fs = require('fs');
const path = require('path');
const axios = require('axios');
const { Connection, PublicKey, Keypair, VersionedTransaction, LAMPORTS_PER_SOL } = require('@solana/web3.js');
const bs58 = require('bs58');
const { config, killSwitchOn, validateBuy, edgeCheck } = require('./config');
const { assertLiveAllowed } = require('./locks'); // Phase 19 (F-2.1): full lock set, asserted in the send path below
const { log } = require('./logger');
const strategy = require('./strategy');
const { solSnapshot } = require('./market');
const jupiter = require('./jupiter');
const { IntentStore, quoteFreshness, quoteDriftPct, quoteDivergencePct, computePriorityFeeLamports, medianFee, confirmWithExpiry, verifyTxPriorityFee } = require('./execution');
const { updateBreaker, volTargetSize } = require('./risk2');
const { atomicWriteJson, readJsonState } = require('./stateio');
const intents = new IntentStore(config.intentFile);

const SOL_MINT = 'So11111111111111111111111111111111111111112';
const USDC_MINT = 'EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v';
const jupHeaders = () => (config.jupApiKey ? { 'x-api-key': config.jupApiKey } : {});

/** Convert a UI token balance + decimals to an integer atomic amount string. Pure — unit-tested. */
function tokenBalanceToAtomic(uiAmount, decimals) {
  if (!(uiAmount > 0)) return '0';
  return BigInt(Math.floor(uiAmount * 10 ** decimals)).toString();
}
function solToLamports(sol) { return BigInt(Math.round(sol * LAMPORTS_PER_SOL)).toString(); }

class SolanaTrader {
  /** privateKey is OPTIONAL: without it the trader is read-only (balance/scan/quote still work). */
  constructor(privateKey, opts = {}) {
    this.connection = opts.connection || new Connection(opts.rpcUrl || config.rpcUrl, 'confirmed');
    this.wallet = null;
    this.publicKey = null;
    if (privateKey) {
      this.wallet = Keypair.fromSecretKey(bs58.decode(privateKey)); // key is never logged
      this.publicKey = this.wallet.publicKey;
    } else if (process.env.WALLET_PUBLIC_KEY) {
      this.publicKey = new PublicKey(process.env.WALLET_PUBLIC_KEY);
    }
    this.positionsFile = path.join(config.stateDir, 'positions.json');
    this.dailyFile = path.join(config.stateDir, 'daily.json');
  }

  async getBalance() {
    if (!this.publicKey) { log('balance_skipped', { reason: 'no_wallet_configured' }); return null; }
    const lamports = await this.connection.getBalance(this.publicKey);
    const sol = lamports / LAMPORTS_PER_SOL;
    log('balance', { wallet: this.publicKey.toString(), sol });
    return sol;
  }

  /** Actual on-chain SPL balance for a mint (this is what a sell must use). */
  async getTokenBalance(mint) {
    if (!this.publicKey) return { uiAmount: 0, decimals: 0, atomic: '0' };
    const accounts = await this.connection.getParsedTokenAccountsByOwner(this.publicKey, { mint: new PublicKey(mint) });
    let uiAmount = 0, decimals = 0;
    for (const { account } of accounts.value) {
      const info = account.data.parsed.info.tokenAmount;
      uiAmount += info.uiAmount || 0;
      decimals = info.decimals;
    }
    return { uiAmount, decimals, atomic: tokenBalanceToAtomic(uiAmount, decimals) };
  }

  /** Price via DexScreener (graceful: null on any failure). */
  async getTokenPrice(mint) {
    try {
      const r = await axios.get(`${config.dexScreenerBase}/tokens/v1/solana/${mint}`, { timeout: 15000 });
      const pairs = Array.isArray(r.data) ? r.data : [];
      const best = pairs.filter(p => p.priceUsd).sort((a, b) => (b.liquidity?.usd || 0) - (a.liquidity?.usd || 0))[0];
      return best ? Number(best.priceUsd) : null;
    } catch (e) { log('price_error', { mint, error: e.message }); return null; }
  }

  /** New Solana pairs via DexScreener search (graceful: [] on any failure). */
  async findNewTokens() {
    try {
      const r = await axios.get(`${config.dexScreenerBase}/latest/dex/search`, { params: { q: 'SOL' }, timeout: 15000 });
      const cutoff = Date.now() - 24 * 60 * 60 * 1000;
      const out = (r.data.pairs || [])
        .filter(p => p.chainId === 'solana' && p.pairCreatedAt && p.pairCreatedAt > cutoff)
        .map(p => ({
          mint: p.baseToken?.address, symbol: p.baseToken?.symbol || '',
          liquidityUsd: p.liquidity?.usd || 0, volume24h: p.volume?.h24 || 0,
          priceUsd: p.priceUsd ? Number(p.priceUsd) : null, pairCreatedAt: p.pairCreatedAt,
        }))
        .filter(t => t.mint);
      log('scan', { found: out.length });
      return out.slice(0, 10);
    } catch (e) { log('scan_error', { error: e.message }); return []; }
  }

  async getQuote(inputMint, outputMint, atomicAmount) {
    const r = await axios.get(`${config.jupiterBase}/swap/v1/quote`, {
      params: { inputMint, outputMint, amount: atomicAmount, slippageBps: config.slippageBps },
      headers: jupHeaders(), timeout: 20000,
    });
    return r.data;
  }

  /** Unified quote bundle. V2 /order is primary when enabled AND an API key exists;
      V1 is fetched alongside for the divergence comparison and is the fallback
      (behind JUPITER_V1_FALLBACK). withTx=true asks V2 for its pre-built transaction. */
  async quoteBundle(inputMint, outputMint, atomicAmount, { withTx = false } = {}) {
    const fetchedAt = Date.now();
    let v2 = null, v1 = null, v2Error = null;
    if (config.useJupiterV2 && config.jupApiKey) {
      try { v2 = await jupiter.getV2Order({ inputMint, outputMint, atomicAmount, taker: withTx ? this.publicKey.toString() : null }); }
      catch (e) { v2Error = e.message; log('jupiter_v2_error', { error: e.message }); }
    } else if (config.useJupiterV2 && !config.jupApiKey) {
      v2Error = 'jupiter_v2_unavailable_no_api_key';
    }
    if (!v2 || config.jupiterV1Fallback) {
      try { v1 = await jupiter.getV1Quote({ inputMint, outputMint, atomicAmount }); } catch (e) { if (!v2) throw e; log('jupiter_v1_error', { error: e.message }); }
    }
    const primary = v2 || v1;
    if (!primary) throw new Error('quote_unavailable_both_engines');
    let divergencePct = null;
    if (v1 && v2) { divergencePct = quoteDivergencePct(v1.outAmount, v2.outAmount); log('quote_engine_compare', { v1Out: v1.outAmount, v2Out: v2.outAmount, divergencePct: +divergencePct.toFixed(4) }); }
    return { ...primary, fetchedAt, divergencePct, v2Error, fallbackUsed: !v2 && !!v1 };
  }

  /** Priority-fee estimate, HARD-CAPPED at config.maxPriorityFeeLamports. Computed BEFORE
      the transaction is built (Phase 19, F-3.2) so the capped value can be written into
      the V1 /swap request; tx may be null at that point (accounts fall back to the wallet). */
  async estimatePriorityFee(tx = null) {
    try {
      const accounts = tx && tx.message.staticAccountKeys ? tx.message.staticAccountKeys.slice(0, 3).map(k => k.toString()) : (this.publicKey ? [this.publicKey.toString()] : []);
      const fees = await this.connection.getRecentPrioritizationFees(accounts.length ? accounts : undefined);
      const cuPrice = medianFee(fees);
      const simUnits = 300000; // conservative swap CU budget when simulation units are unknown at quote time
      return { cuPriceMicroLamports: cuPrice, feeLamports: computePriorityFeeLamports(cuPrice, simUnits, config.maxPriorityFeeLamports), capLamports: config.maxPriorityFeeLamports };
    } catch (_) { return { cuPriceMicroLamports: 0, feeLamports: 0, capLamports: config.maxPriorityFeeLamports }; }
  }

  /** THE shared execution path — paper and live differ ONLY in the final send step.
      quote -> re-quote (integrity) -> build -> simulate -> intent claim -> send -> confirm.
      Every failure fails closed: intent marked, position state untouched, null returned. */
  async swap(inputMint, outputMint, atomicAmount, context = {}) {
    const mode = context.mode || (config.dryRun || !config.live ? 'paper' : 'live');
    if (killSwitchOn()) { log('trade_blocked', { reason: 'kill_switch', mode }); return null; }
    if (!this.publicKey) { log('trade_blocked', { reason: 'no_wallet_configured', mode }); return null; }
    // One position, one intent, no averaging down: refuse a second active intent on the same leg.
    const positionKey = context.side === 'SELL' ? inputMint : outputMint;
    const { intent, duplicate } = intents.create({ intentId: context.intentId, side: context.side || null, inputMint, outputMint, atomicAmount, strategyId: context.strategyId || null, mode, positionKey });
    if (duplicate && ['submitting', 'submitted', 'confirmed'].includes(intent.status)) { log('trade_blocked', { reason: 'duplicate_intent', intentId: intent.intentId, status: intent.status }); return null; }
    const existing = intents.activeFor(positionKey);
    if (existing && existing.intentId !== intent.intentId) { log('trade_blocked', { reason: 'active_intent_exists_no_parallel_or_averaging', intentId: intent.intentId, activeIntentId: existing.intentId }); intents.mark(intent.intentId, 'failed', { reason: 'active_intent_exists' }); return null; }
    try {
      // 1) First quote (quote-only), then 2) an immediate re-quote that builds the tx.
      const q1 = await this.quoteBundle(inputMint, outputMint, atomicAmount, { withTx: false });
      intents.mark(intent.intentId, 'quoted', { outAmount: q1.outAmount, engine: q1.engine });
      const q2 = await this.quoteBundle(inputMint, outputMint, atomicAmount, { withTx: true });
      const age = quoteFreshness(q2.fetchedAt, Date.now(), config.quoteMaxAgeMs);
      const driftPct = quoteDriftPct(q1.outAmount, q2.outAmount);
      const fillSlippagePct = driftPct; // quote-vs-fill-quote drift, recorded for paper/live parity measurement
      log('quote_integrity', { intentId: intent.intentId, engine: q2.engine, quoteAgeMs: age.ageMs, driftPct: +driftPct.toFixed(4), quoteOut: q1.outAmount, fillQuoteOut: q2.outAmount, quoteVsFillSlippagePct: +fillSlippagePct.toFixed(4), divergencePct: q2.divergencePct, fallbackUsed: q2.fallbackUsed, v2Error: q2.v2Error || null });
      if (!age.fresh) { intents.mark(intent.intentId, 'failed', { reason: 'stale_quote' }); log('trade_blocked', { reason: 'stale_quote', intentId: intent.intentId, ageMs: age.ageMs }); return null; }
      if (driftPct > config.maxPriceImpactPct) { intents.mark(intent.intentId, 'failed', { reason: 'price_moved_between_quotes' }); log('trade_blocked', { reason: 'price_moved_between_quotes', intentId: intent.intentId, driftPct }); return null; }
      if (q2.divergencePct !== null && q2.divergencePct > config.maxQuoteDivergencePct) { intents.mark(intent.intentId, 'failed', { reason: 'v1_v2_quote_divergence' }); log('trade_blocked', { reason: 'v1_v2_quote_divergence', intentId: intent.intentId, divergencePct: q2.divergencePct }); return null; }
      const impact = q2.priceImpactPct !== null && q2.priceImpactPct !== undefined ? Math.abs(Number(q2.priceImpactPct)) * 100 : 0;
      if (impact > config.maxPriceImpactPct) { intents.mark(intent.intentId, 'failed', { reason: 'price_impact' }); log('trade_blocked', { reason: 'price_impact', impactPct: impact, intentId: intent.intentId }); return null; }
      const notionalSol = context.amountSol || (inputMint === SOL_MINT ? Number(atomicAmount) / LAMPORTS_PER_SOL : config.maxTradeSol);
      const edge = edgeCheck(notionalSol, impact);
      if (!edge.ok) { intents.mark(intent.intentId, 'failed', { reason: 'fee_plus_slippage_exceeds_edge' }); log('trade_blocked', { reason: 'fee_plus_slippage_exceeds_edge', intentId: intent.intentId, ...edge }); return null; }
      // 3) Build the transaction (V2 order carries it; V1 needs /swap). The capped
      //    priority-fee estimate is computed first and written into the V1 request
      //    (Phase 19, F-3.2 — previously it was only logged, never applied).
      const prio = await this.estimatePriorityFee(null);
      let txB64 = q2.transaction, lastValidBlockHeight = q2.lastValidBlockHeight;
      if (!txB64 && q2.engine === 'v1') { const built = await jupiter.getV1SwapTx(q2.raw, this.publicKey.toString(), { prioritizationFeeLamports: prio.feeLamports }); txB64 = built.transaction; lastValidBlockHeight = built.lastValidBlockHeight; }
      if (!txB64) { intents.mark(intent.intentId, 'failed', { reason: 'no_transaction_from_engine' }); log('trade_blocked', { reason: 'no_transaction_from_engine', intentId: intent.intentId }); return null; }
      const tx = VersionedTransaction.deserialize(Buffer.from(txB64, 'base64'));
      // 3b) Verify the fee EMBEDDED in the built transaction (either engine) against the
      //     hard cap, before simulation and long before signing. Abort if exceeded.
      const feeCheck = verifyTxPriorityFee(tx, config.maxPriorityFeeLamports);
      if (!feeCheck.ok) { intents.mark(intent.intentId, 'failed', { reason: 'priority_fee_exceeds_cap', embeddedFeeLamports: feeCheck.feeLamports, capLamports: feeCheck.capLamports }); log('trade_blocked', { reason: 'priority_fee_exceeds_cap', intentId: intent.intentId, embeddedFeeLamports: feeCheck.feeLamports, capLamports: feeCheck.capLamports }); return null; }
      // 4) Pre-trade simulation — always, paper or live.
      const sim = await this.connection.simulateTransaction(tx);
      if (sim.value.err) { intents.mark(intent.intentId, 'failed', { reason: 'simulation_failed' }); log('simulation_failed', { intentId: intent.intentId, error: JSON.stringify(sim.value.err) }); return null; }
      intents.mark(intent.intentId, 'simulated', { outAmount: q2.outAmount, priorityFeeLamports: prio.feeLamports, embeddedFeeLamports: feeCheck.feeLamports });
      log('simulation_ok', { intentId: intent.intentId, unitsConsumed: sim.value.unitsConsumed || null, priorityFeeLamports: prio.feeLamports, embeddedFeeLamports: feeCheck.feeLamports, priorityFeeCapLamports: prio.capLamports, ...context });
      // 5) Paper / dry-run stops here — identical path, only the send differs.
      if (config.dryRun || !config.live || mode === 'paper') {
        intents.mark(intent.intentId, 'paper_filled', { outAmount: q2.outAmount });
        log('dry_run_swap_not_sent', { intentId: intent.intentId, mode, inputMint, outputMint, atomicAmount: String(atomicAmount), outAmount: q2.outAmount, quoteVsFillSlippagePct: +fillSlippagePct.toFixed(4), ...context });
        return { dryRun: true, confirmed: false, intentId: intent.intentId, outAmount: q2.outAmount, engine: q2.engine };
      }
      // 6) Live send: the FULL lock set (env flags + ARM file + v1 gate provenance +
      //    v2 strategy gate + session guard + breaker + funded balance) is asserted
      //    HERE, in the send path itself (locks.js, Phase 19 F-2.1) — every caller of
      //    swap() passes through it, so no caller can inherit a weaker lock set.
      await assertLiveAllowed({ connection: this.connection, publicKey: this.publicKey });
      if (!this.wallet) { intents.mark(intent.intentId, 'failed', { reason: 'read_only_no_signer' }); log('trade_blocked', { reason: 'read_only_no_signer', intentId: intent.intentId }); return null; }
      const claim = intents.claimForSubmit(intent.intentId);
      if (!claim.ok) { log('trade_blocked', { reason: 'duplicate_submit_attempt', intentId: intent.intentId, detail: claim.reason }); return null; }
      tx.sign([this.wallet]);
      let sig = null;
      if (q2.engine === 'v2' && q2.requestId) {
        const signedB64 = Buffer.from(tx.serialize()).toString('base64');
        const execRes = await jupiter.executeV2(signedB64, q2.requestId, { lastValidBlockHeight });
        if (!execRes || execRes.status !== 'Success' || !execRes.signature) { intents.mark(intent.intentId, 'failed', { reason: 'jupiter_execute_failed', detail: execRes && (execRes.error || execRes.code) }); log('swap_failed', { intentId: intent.intentId, via: 'jupiter_v2_execute', result: execRes && { status: execRes.status, code: execRes.code, error: execRes.error || null } }); return { dryRun: false, confirmed: false, intentId: intent.intentId }; }
        sig = execRes.signature;
      } else {
        sig = await this.connection.sendTransaction(tx, { maxRetries: 3 });
      }
      intents.mark(intent.intentId, 'submitted', { signature: sig });
      log('swap_sent', { intentId: intent.intentId, signature: sig, engine: q2.engine, inputMint, outputMint, atomicAmount: String(atomicAmount), ...context });
      // 7) Confirmation with blockhash-expiry handling — sent is NOT confirmed.
      const conf = await confirmWithExpiry(this.connection, sig, { lastValidBlockHeight, timeoutMs: config.confirmTimeoutMs, pollMs: config.confirmPollMs });
      if (!conf.confirmed) {
        intents.mark(intent.intentId, conf.reason === 'blockhash_expired' ? 'expired' : 'failed', { reason: conf.reason, signature: sig });
        log('swap_not_confirmed', { intentId: intent.intentId, signature: sig, ...conf });
        return { dryRun: false, confirmed: false, expired: conf.reason === 'blockhash_expired', intentId: intent.intentId, signature: sig };
      }
      intents.mark(intent.intentId, 'confirmed', { signature: sig, slot: conf.slot || null });
      log('swap_confirmed', { intentId: intent.intentId, signature: sig, slot: conf.slot || null });
      return { dryRun: false, confirmed: true, intentId: intent.intentId, signature: sig, outAmount: q2.outAmount, engine: q2.engine };
    } catch (e) {
      // Fail closed: RPC down, quote API down, build failure — no state change, intent failed.
      try { intents.mark(intent.intentId, 'failed', { reason: e.message }); } catch (_) {}
      log('swap_error_fail_closed', { intentId: intent.intentId, mode, error: e.message });
      return null;
    }
  }

  async buy(mint, amountSol, liquidityUsd, opts = {}) {
    if (opts.closes && config.volTargetEnabled) { const v = volTargetSize({ baseAmountSol: amountSol, realizedVolPct: opts.realizedVolPct || null }); log('vol_target_sizing', { baseAmountSol: amountSol, sizedAmountSol: v }); amountSol = v; }
    { const st = this._loadState(); if (st.positions[mint]) { log('buy_blocked', { mint, reason: 'position_exists_no_averaging_down' }); return null; } }
    const state = this._loadState();
    const balance = await this.getBalance();
    const check = validateBuy({ amountSol, openPositions: Object.keys(state.positions).length, dailyLossSol: state.daily.lossSol, totalLossSol: state.total.lossSol, liquidityUsd, balanceSol: balance ?? undefined });
    if (!check.ok) { log('buy_blocked', { mint, reason: check.reason }); return null; }
    const res = await this.swap(SOL_MINT, mint, solToLamports(amountSol), { side: 'BUY', amountSol, intentId: opts.intentId, strategyId: opts.strategyId || null });
    if (res && res.confirmed) {
      state.positions[mint] = { entryPrice: await this.getTokenPrice(mint), amountSol, ts: Date.now() };
      this._saveState(state);
    }
    if (res && res.dryRun) log('dry_run_buy', { mint, amountSol });
    return res;
  }

  /** Phase 19 (F-4.1) — THE single writer of realised exit P&L into the risk state.
      Every exit path (trader.sell, the live lane, any future caller) records through
      here, so the MAX_DAILY_LOSS_SOL / MAX_TOTAL_LOSS_SOL caps that validateBuy()
      enforces actually accumulate. Losses add to the loss counters; gains are logged
      but do NOT offset them (the caps are loss limits, not net-P&L limits — the same
      semantics sell() always used). Returns the updated counters. */
  recordExitPnl(mint, pnlSol, { source = 'unknown' } = {}) {
    if (!Number.isFinite(pnlSol)) { log('exit_pnl_ignored', { mint, source, reason: 'non_finite_pnl' }); return null; }
    const state = this._loadState();
    let lossAddedSol = 0;
    if (pnlSol < 0) {
      lossAddedSol = -pnlSol;
      state.daily.lossSol = +(state.daily.lossSol + lossAddedSol).toFixed(6);
      state.total.lossSol = +(state.total.lossSol + lossAddedSol).toFixed(6);
    }
    this._saveState(state);
    log('exit_pnl_recorded', { mint, source, pnlSol: +pnlSol.toFixed(6), lossAddedSol: +lossAddedSol.toFixed(6), dailyLossSol: state.daily.lossSol, totalLossSol: state.total.lossSol });
    return { dailyLossSol: state.daily.lossSol, totalLossSol: state.total.lossSol };
  }

  /** FIXED sell: sells the ACTUAL SPL token balance, not the position's SOL amount. */
  async sell(mint) {
    const bal = await this.getTokenBalance(mint);
    if (bal.atomic === '0') { log('sell_skipped', { mint, reason: 'zero_token_balance' }); return null; }
    const res = await this.swap(mint, SOL_MINT, bal.atomic, { side: 'SELL', tokenUiAmount: bal.uiAmount });
    if (res && res.confirmed) {
      const pos = this._loadState().positions[mint];
      if (pos) {
        const price = await this.getTokenPrice(mint);
        if (price && pos.entryPrice) this.recordExitPnl(mint, pos.amountSol * (price / pos.entryPrice - 1), { source: 'trader.sell' });
        const state = this._loadState();
        delete state.positions[mint];
        this._saveState(state);
      }
    }
    return res;
  }

  _loadState() {
    const today = new Date().toISOString().slice(0, 10);
    let positions = {}, daily = { date: today, lossSol: 0 }, total = { lossSol: 0 };
    try { positions = JSON.parse(fs.readFileSync(this.positionsFile, 'utf8')); } catch (_) {}
    // Phase 19 (F-4.2): an existing-but-corrupt daily/total loss file saturates its cap
    // (fail closed) instead of silently resetting the loss memory to zero.
    const d = readJsonState(this.dailyFile);
    if (d.status === 'ok' && d.value.date === today && Number.isFinite(d.value.lossSol)) daily = d.value;
    else if (d.status === 'corrupt') { daily = { date: today, lossSol: config.maxDailyLossSol, corrupt: true }; log('risk_state_corrupt_fail_closed', { file: 'daily.json', error: d.error }); }
    const t = readJsonState(path.join(config.stateDir, 'total.json'));
    if (t.status === 'ok' && Number.isFinite(t.value.lossSol)) total = t.value;
    else if (t.status === 'corrupt') { total = { lossSol: config.maxTotalLossSol, corrupt: true }; log('risk_state_corrupt_fail_closed', { file: 'total.json', error: t.error }); }
    return { positions, daily, total };
  }
  _saveState({ positions, daily, total }) {
    atomicWriteJson(this.positionsFile, positions);
    atomicWriteJson(this.dailyFile, daily);
    if (total) atomicWriteJson(path.join(config.stateDir, 'total.json'), total);
  }

  /** PRIMARY STRATEGY: SOL/USDC momentum swing (reference-momentum-v1 + JEV gate).
      Memecoin/new-token scanning is MONITOR-ONLY (findNewTokens/scan) — never auto-bought:
      at 0.076 SOL total, one rug = the whole budget. */
  async autoTrade() {
    // Phase 19 (F-2.1): HARD-DISABLED. This loop traded the UNPROMOTED baseline
    // reference-momentum strategy and, before the send-path assertion existed, could
    // reach signing with a weaker lock set than the live lane (no ARM file, no v2
    // strategy gate, no session guard). The baseline strategy has never passed the
    // v2 gates, so there is nothing legitimate for this loop to trade. The live lane
    // is live_runner.js; the paper lanes are research/paper_runner.js + shadow_n3.js.
    // The tick body below is retained, inert, for reference — re-enabling this loop
    // requires removing this guard AND a strategy that passes assertLiveAllowed().
    log('auto_disabled', { reason: 'phase19_f21: trader.js auto removed — baseline strategy is unpromoted; use live_runner (fully locked) or the paper lanes' });
    console.log('trader.js auto is DISABLED (Phase 19, F-2.1): the baseline strategy never passed the v2 gates. Use live_runner.js (triple-locked) or the paper lanes.');
    return;
    let cycle = 0;
    const tick = async () => {
      if (killSwitchOn()) { log('auto_halted', { reason: 'kill_switch' }); return; }
      cycle++;
      const snap = await solSnapshot();
      if (!snap) { log('swing_hold', { reason: 'no_market_data' }); return; }
      // Phase 19 (F-4.3): a stale snapshot blocks the cycle — breaker/equity math on
      // old prices can suppress a real drawdown.
      if (!snap.ts || Date.now() - snap.ts > config.snapshotMaxAgeMs) { log('swing_hold', { reason: 'stale_market_data' }); return; }
      // Runtime drawdown breaker on live equity (SOL balance + USDC valued in SOL).
      // Phase 19 (F-4.3): a breaker-check ERROR blocks the cycle (previously it skipped
      // the breaker and traded on — fail-open for the breaker).
      try {
        const balSol = await this.getBalance();
        if (balSol !== null) {
          const usdc = await this.getTokenBalance(USDC_MINT);
          const equitySol = balSol + (snap.price_usd > 0 ? usdc.uiAmount / snap.price_usd : 0);
          const br = updateBreaker(equitySol, { logFn: log });
          if (br.level !== 'ok') log('breaker_status', { cycle, level: br.level, ddPct: br.ddPct, equitySol: +equitySol.toFixed(6) });
          if (br.level === 'halt') { log('auto_halted', { reason: 'drawdown_breaker_halt', ddPct: br.ddPct }); return; }
        }
      } catch (e) { log('breaker_check_error', { error: e.message }); return; }
      const state = this._loadState();
      const pos = state.positions[SOL_MINT] || null;
      const decision = strategy.decide(snap, { openPositions: Object.keys(state.positions).length, hasPosition: !!pos, cycleIndex: cycle, position: pos }, config);
      log('swing_decision', { cycle, price_usd: snap.price_usd, chg_1h: snap.chg_1h, ...decision });
      // Ledger reconciliation check (paper harness invariant): recorded positions must match on-chain token balance when live.
      if (decision.action === 'sell' && pos) {
        const res = await this.swap(SOL_MINT, USDC_MINT, solToLamports(Math.min(pos.amountSol, config.maxTradeSol)), { side: 'SELL', amountSol: pos.amountSol });
        if (res && res.confirmed) {
          // Phase 19 (F-4.1): exits record realised P&L through the single writer.
          const exitUsdc = Number(res.outAmount) / 1e6;
          this.recordExitPnl(SOL_MINT, exitUsdc / snap.price_usd - pos.amountSol, { source: 'trader.autoTrade' });
          const s = this._loadState(); delete s.positions[SOL_MINT]; this._saveState(s);
        }
      } else if (decision.action === 'buy') {
        // Entry is USDC -> SOL, sized in SOL terms, only if a USDC balance actually exists.
        const usdc = await this.getTokenBalance(USDC_MINT);
        if (!(usdc.uiAmount > 0)) { log('swing_entry_skipped', { reason: 'no_usdc_balance_for_entry', note: 'funded-in-SOL pilot: initial SOL holding is the position; entries resume after an exit to USDC' }); return; }
        const usdcAmount = Math.min(usdc.uiAmount, config.maxTradeSol * snap.price_usd);
        const atomic = BigInt(Math.floor(usdcAmount * 1e6)).toString();
        const check = validateBuy({ amountSol: usdcAmount / snap.price_usd, openPositions: Object.keys(state.positions).length, dailyLossSol: state.daily.lossSol, totalLossSol: state.total.lossSol, balanceSol: await this.getBalance() ?? undefined });
        if (!check.ok) { log('buy_blocked', { reason: check.reason }); return; }
        const res = await this.swap(USDC_MINT, SOL_MINT, atomic, { side: 'BUY', amountSol: usdcAmount / snap.price_usd });
        if (res && res.confirmed) { const s = this._loadState(); s.positions[SOL_MINT] = { entryPrice: snap.price_usd, amountSol: usdcAmount / snap.price_usd, entryCycle: cycle, ts: Date.now() }; this._saveState(s); }
      }
    };
    await tick();
    if (process.env.AUTO_ONCE === 'true') return;
    setInterval(tick, config.checkIntervalMs);
  }
}

if (require.main === module) {
  (async () => {
    const trader = new SolanaTrader(process.env.SOLANA_PRIVATE_KEY || undefined);
    const cmd = process.argv[2];
    try {
      if (cmd === 'balance') {
        const b = await trader.getBalance();
        console.log(JSON.stringify({ network: config.network, dryRun: config.dryRun, wallet: trader.publicKey?.toString() || null, balanceSol: b }));
      } else if (cmd === 'scan') {
        console.log(JSON.stringify({ note: 'MONITOR-ONLY: memecoin/new-token scan, never auto-bought', tokens: await trader.findNewTokens() }, null, 2));
      } else if (cmd === 'signal') {
        const snap = await solSnapshot();
        const state = trader._loadState();
        console.log(JSON.stringify({ snapshot: snap, decision: snap ? strategy.decide(snap, { openPositions: Object.keys(state.positions).length, hasPosition: !!state.positions[SOL_MINT] }, config) : { action: 'hold', reason: 'no_market_data' } }, null, 2));
      } else if (cmd === 'tokens') {
        const bal = await trader.getTokenBalance(process.argv[3]);
        console.log(JSON.stringify(bal));
      } else if (cmd === 'auto') {
        await trader.autoTrade(); // hard-disabled in Phase 19 (F-2.1): logs why and returns
      } else {
        console.log('Usage: node trader.js balance|scan|signal|tokens <mint>   (auto removed in Phase 19 — see live_runner.js for the locked live lane)');
      }
    } catch (e) { log('cli_error', { error: e.message }); process.exitCode = 1; }
  })();
}

module.exports = { SolanaTrader, tokenBalanceToAtomic, solToLamports };
