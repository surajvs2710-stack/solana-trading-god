'use strict';
// Phase 4 expansion — multi-RPC failover with health-based switching.
// Candidates: RPC_URLS env (comma list) > config.rpcUrl > public mainnet defaults.
// A probe is a getVersion call with a timeout; the first healthy endpoint wins and is cached
// for the process. If ALL endpoints fail, this throws — callers must fail closed.
const { Connection } = require('@solana/web3.js');
const { config } = require('./config');

const PUBLIC_MAINNET = ['https://api.mainnet-beta.solana.com', 'https://solana-rpc.publicnode.com'];
const PUBLIC_DEVNET = ['https://api.devnet.solana.com'];

function rpcCandidates(cfg = config) {
  const list = [...(cfg.rpcUrls || [])];
  if (cfg.rpcUrl && !list.includes(cfg.rpcUrl)) list.unshift(cfg.rpcUrl);
  for (const u of (cfg.network === 'devnet' ? PUBLIC_DEVNET : PUBLIC_MAINNET)) if (!list.includes(u)) list.push(u);
  return list;
}

async function probeRpc(url, { timeoutMs = 5000, connectionFactory = u => new Connection(u, 'confirmed') } = {}) {
  const started = Date.now();
  try {
    const conn = connectionFactory(url);
    const version = await Promise.race([
      conn.getVersion(),
      new Promise((_, rej) => setTimeout(() => rej(new Error('probe_timeout')), timeoutMs)),
    ]);
    return { url, ok: true, latencyMs: Date.now() - started, solanaCore: version && version['solana-core'] || null, connection: conn };
  } catch (e) {
    return { url, ok: false, latencyMs: Date.now() - started, error: e.message };
  }
}

/** Pick the first healthy connection. probeFn injectable for drills/tests. */
async function pickHealthyConnection(urls, { probeFn = probeRpc, timeoutMs = 5000 } = {}) {
  const attempts = [];
  for (const url of urls) {
    const r = await probeFn(url, { timeoutMs });
    attempts.push({ url, ok: !!r.ok, latencyMs: r.latencyMs, error: r.error || null });
    if (r.ok) return { connection: r.connection || new Connection(url, 'confirmed'), url, attempts };
  }
  const err = new Error('all_rpc_endpoints_down');
  err.attempts = attempts;
  throw err;
}

module.exports = { rpcCandidates, probeRpc, pickHealthyConnection, PUBLIC_MAINNET, PUBLIC_DEVNET };
