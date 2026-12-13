'use strict';
// Market snapshots from free public APIs. Graceful: null/[] on any failure, never throws.
// CoinGecko (SOL snapshot for the swing signal) + DexScreener (prices/discovery, monitor-only).
const axios = require('axios'); const { config } = require('./config'); const { log } = require('./logger');
async function solSnapshot() {
  try {
    const r = await axios.get(`${config.coinGeckoBase}/coins/markets`, { params: { vs_currency: 'usd', ids: 'solana', price_change_percentage: '1h,24h' }, timeout: 15000 });
    const c = (r.data || [])[0]; if (!c) return null;
    const day_range_pct = c.high_24h && c.low_24h && c.current_price ? ((c.high_24h - c.low_24h) / c.current_price) * 100 : 0;
    return { price_usd: c.current_price, chg_1h: c.price_change_percentage_1h_in_currency || 0, chg_24h: c.price_change_percentage_24h_in_currency || 0, volume_24h: c.total_volume || 0, mcap: c.market_cap || 0, day_range_pct, ath_chg_pct: c.ath_change_percentage || 0, source: 'coingecko', ts: Date.now() }; // Phase 19 (F-4.3): stamped so consumers can bound snapshot age
  } catch (e) { log('market_error', { source: 'coingecko', error: e.message }); return null; }
}
module.exports = { solSnapshot };
