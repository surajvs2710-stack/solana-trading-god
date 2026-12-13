'use strict';
// MONITOR-ONLY. This module can never trade: it does not import trader/config caps for execution.
// Memecoin/new-token discovery is observation only at a ₹500 budget — one rug = whole budget.
require('dotenv').config({ path: require('path').join(__dirname, '.env') }); // Phase 19 (F-2.3): pinned
const axios = require('axios'); const { config } = require('./config'); const { log } = require('./logger'); const { solSnapshot } = require('./market');
async function newPairs() {
  try {
    const r = await axios.get(`${config.dexScreenerBase}/latest/dex/search`, { params: { q: 'SOL' }, timeout: 15000 });
    return (r.data.pairs || []).filter(p => p.chainId === 'solana').slice(0, 10)
      .map(p => ({ symbol: p.baseToken?.symbol, mint: p.baseToken?.address, liquidityUsd: p.liquidity?.usd || 0, volume24h: p.volume?.h24 || 0, priceUsd: p.priceUsd }));
  } catch (e) { log('monitor_error', { error: e.message }); return []; }
}
async function tokenPrice(mint) {
  try { const r = await axios.get(`${config.dexScreenerBase}/tokens/v1/solana/${mint}`, { timeout: 15000 }); const pairs = Array.isArray(r.data) ? r.data : []; return pairs[0]?.priceUsd ? Number(pairs[0].priceUsd) : null; }
  catch (_) { return null; }
}
if (require.main === module) {
  (async () => {
    const cmd = process.argv[2];
    if (cmd === 'new') console.log(JSON.stringify({ note: 'MONITOR-ONLY', pairs: await newPairs() }, null, 2));
    else if (cmd === 'sol') console.log(JSON.stringify(await solSnapshot(), null, 2));
    else console.log('Usage: node monitor.js new|sol   (monitor-only, cannot trade)');
  })();
}
module.exports = { newPairs, tokenPrice };
