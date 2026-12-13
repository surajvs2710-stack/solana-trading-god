'use strict';
// Phase 4 — shared execution primitives: trade-intent idempotency, quote integrity,
// priority-fee estimation (hard-capped), and confirmation with blockhash-expiry handling.
// Pure helpers are unit-tested; the IntentStore is the only stateful piece (JSON file).
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

/* ---------------- Intent store: one intent, one submission, ever ----------------
   Lifecycle: created -> quoted -> simulated -> submitting -> confirmed
              \-> failed | expired | blocked_duplicate (terminal, position state unchanged)
   claimForSubmit() is the idempotency gate: only an intent in `simulated` state can be
   claimed, exactly once. Any retry with the same intentId after a claim is refused. */
class IntentStore {
  constructor(file) { this.file = file; }
  _load() { try { return JSON.parse(fs.readFileSync(this.file, 'utf8')); } catch (_) { return {}; } }
  _save(all) { fs.mkdirSync(path.dirname(this.file), { recursive: true }); const tmp = this.file + '.tmp'; fs.writeFileSync(tmp, JSON.stringify(all, null, 2)); fs.renameSync(tmp, this.file); }
  /* Phase 19 (F-3.3): the load-mutate-save cycle was unsynchronised — two processes (or
     two async ticks in one process) could interleave and lose updates, resurrecting an
     intent out of `submitting`. A lockfile now serialises every mutation. The lock is
     held only for the synchronous cycle; a lock older than 10s is treated as abandoned
     (crashed holder) and broken. Reads stay lock-free: _save is atomic (tmp+rename),
     so a reader always sees a complete file. */
  _acquireLock() {
    const lock = this.file + '.lock';
    fs.mkdirSync(path.dirname(this.file), { recursive: true });
    const start = Date.now();
    for (;;) {
      try { const fd = fs.openSync(lock, 'wx'); fs.writeSync(fd, `${process.pid} ${new Date().toISOString()}\n`); return fd; }
      catch (e) {
        if (e.code !== 'EEXIST') throw e;
        try { const st = fs.statSync(lock); if (Date.now() - st.mtimeMs > 10000) { fs.unlinkSync(lock); continue; } } catch (_) { continue; }
        if (Date.now() - start > 5000) throw new Error('intent_store_lock_timeout');
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5);
      }
    }
  }
  _releaseLock(fd) { try { fs.closeSync(fd); } catch (_) {} try { fs.unlinkSync(this.file + '.lock'); } catch (_) {} }
  _withLock(fn) { const fd = this._acquireLock(); try { return fn(); } finally { this._releaseLock(fd); } }
  create(fields = {}) {
    return this._withLock(() => {
      if (fields.intentId) { // retry path: return the existing intent, never a fresh duplicate
        const all = this._load(); if (all[fields.intentId]) return { intent: all[fields.intentId], duplicate: true };
      }
      const intent = { intentId: fields.intentId || crypto.randomUUID(), status: 'created', ts: Date.now(), side: fields.side || null, inputMint: fields.inputMint || null, outputMint: fields.outputMint || null, atomicAmount: fields.atomicAmount ? String(fields.atomicAmount) : null, strategyId: fields.strategyId || null, mode: fields.mode || 'live', positionKey: fields.positionKey || null };
      const all = this._load(); all[intent.intentId] = intent; this._save(all);
      return { intent, duplicate: false };
    });
  }
  get(intentId) { return this._load()[intentId] || null; }
  mark(intentId, status, extra = {}) {
    return this._withLock(() => {
      const all = this._load(); if (!all[intentId]) return null;
      all[intentId] = { ...all[intentId], status, ...extra, updatedTs: Date.now() };
      this._save(all); return all[intentId];
    });
  }
  /** The position key an intent is working on (output mint for a buy, input mint for a sell). */
  activeFor(positionKey) {
    // Phase 19 (F-3.4): 'submitted' stays active — position exclusivity must cover the
    // confirmation window too, not lapse the moment the tx is sent.
    const active = ['created', 'quoted', 'simulated', 'submitting', 'submitted'];
    return Object.values(this._load()).find(i => i.positionKey === positionKey && active.includes(i.status)) || null;
  }
  claimForSubmit(intentId) {
    return this._withLock(() => {
      const all = this._load(); const it = all[intentId];
      if (!it) return { ok: false, reason: 'intent_not_found' };
      if (it.status !== 'simulated') return { ok: false, reason: `intent_not_submittable:${it.status}` };
      it.status = 'submitting'; it.updatedTs = Date.now(); all[intentId] = it; this._save(all);
      return { ok: true, intent: it };
    });
  }
}

/* ---------------- Quote integrity ---------------- */
/** Age check: a quote older than maxAgeMs at submit time must be re-fetched. Pure. */
function quoteFreshness(fetchedAtMs, nowMs, maxAgeMs) {
  const ageMs = nowMs - fetchedAtMs;
  return { fresh: ageMs <= maxAgeMs, ageMs };
}
/** % drift between the first quote's outAmount and the re-quote's outAmount. Pure. */
function quoteDriftPct(firstOut, requoteOut) {
  const a = Number(firstOut), b = Number(requoteOut);
  if (!(a > 0) || !(b >= 0)) return Infinity;
  return Math.abs(b - a) / a * 100;
}
/** % divergence between two engines quoting the same input (V2 vs V1). Pure. */
function quoteDivergencePct(outA, outB) { return quoteDriftPct(outA, outB); }

/* ---------------- Priority fee: estimate with a HARD cap ----------------
   fee = ceil(cuPriceMicroLamports * cuLimit / 1e6) lamports, capped. Pure. */
function computePriorityFeeLamports(cuPriceMicroLamports, cuLimit, capLamports) {
  if (!(cuPriceMicroLamports > 0) || !(cuLimit > 0)) return 0;
  const raw = Math.ceil(cuPriceMicroLamports * cuLimit / 1e6);
  return Math.min(raw, Math.max(0, Math.floor(capLamports)));
}
/** Median of recent prioritization fees (robust to spikes). Pure. */
function medianFee(fees) {
  const xs = (fees || []).map(f => f && f.prioritizationFee).filter(x => Number.isFinite(x)).sort((a, b) => a - b);
  if (!xs.length) return 0;
  const m = Math.floor(xs.length / 2);
  return xs.length % 2 ? xs[m] : Math.round((xs[m - 1] + xs[m]) / 2);
}

/* ---------------- Priority fee actually embedded in a built transaction (F-3.2) ----------------
   The estimate above is advisory; the CAP is enforced here, on the wire format: decode
   the transaction's ComputeBudget instructions (SetComputeUnitLimit = tag 2,
   SetComputeUnitPrice = tag 3) and compute the fee the transaction will really pay:
   ceil(cuPriceMicroLamports * cuLimit / 1e6). No price instruction = no priority fee. */
const COMPUTE_BUDGET_PROGRAM_ID = 'ComputeBudget111111111111111111111111111111';
function txPriorityFee(tx) {
  const msg = (tx && tx.message) || tx;
  if (!msg || !msg.staticAccountKeys || !msg.compiledInstructions) return { cuLimit: 0, cuPriceMicroLamports: 0, feeLamports: 0 };
  let cuLimit = 0, cuPrice = 0;
  for (const ix of msg.compiledInstructions) {
    const pid = msg.staticAccountKeys[ix.programIdIndex];
    if (!pid || pid.toString() !== COMPUTE_BUDGET_PROGRAM_ID) continue;
    const d = Buffer.from(ix.data);
    if (d.length >= 5 && d[0] === 2) cuLimit = d.readUInt32LE(1);
    else if (d.length >= 9 && d[0] === 3) cuPrice = Number(d.readBigUInt64LE(1));
  }
  const feeLamports = cuPrice > 0 && cuLimit > 0 ? Math.ceil(cuPrice * cuLimit / 1e6) : 0;
  return { cuLimit, cuPriceMicroLamports: cuPrice, feeLamports };
}
function verifyTxPriorityFee(tx, capLamports) {
  const f = txPriorityFee(tx);
  const cap = Math.max(0, Math.floor(capLamports));
  return { ...f, capLamports: cap, ok: f.feeLamports <= cap };
}

/* ---------------- Confirmation: never assume sent = confirmed ----------------
   Polls signature status until confirmed/finalized, the blockhash expires
   (current block height > lastValidBlockHeight -> the tx can NEVER land), or timeout.
   Injectable clock/sleep so drills can run instantly. */
async function confirmWithExpiry(connection, signature, { lastValidBlockHeight = null, timeoutMs = 60000, pollMs = 2000, sleep = ms => new Promise(r => setTimeout(r, ms)), now = () => Date.now() } = {}) {
  const start = now();
  for (;;) {
    let status = null;
    try {
      const res = await connection.getSignatureStatuses([signature]);
      status = res && res.value && res.value[0];
    } catch (_) { /* transient RPC error: keep polling until timeout/expiry */ }
    if (status && status.err) return { confirmed: false, reason: 'tx_failed_onchain', err: JSON.stringify(status.err) };
    if (status && (status.confirmationStatus === 'confirmed' || status.confirmationStatus === 'finalized')) return { confirmed: true, status: status.confirmationStatus, slot: status.slot || null };
    if (lastValidBlockHeight !== null && lastValidBlockHeight !== undefined) {
      try {
        const bh = await connection.getBlockHeight('confirmed');
        if (bh > lastValidBlockHeight) return { confirmed: false, reason: 'blockhash_expired', blockHeight: bh, lastValidBlockHeight };
      } catch (_) { /* ignore, timeout still applies */ }
    }
    if (now() - start >= timeoutMs) return { confirmed: false, reason: 'confirm_timeout' };
    await sleep(pollMs);
  }
}

module.exports = { IntentStore, quoteFreshness, quoteDriftPct, quoteDivergencePct, computePriorityFeeLamports, medianFee, confirmWithExpiry, txPriorityFee, verifyTxPriorityFee };
