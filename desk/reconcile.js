'use strict';
// Phase 4 — RECONCILIATION (read-only). Compares recorded state against on-chain truth:
//   state/positions.json (recorded positions)  vs  on-chain SPL balances (RPC)
//   logs/trades.jsonl (swap_sent / swap_confirmed signatures) vs on-chain signature status
//   recorded SOL-side position amounts vs the wallet's actual SOL balance (sanity)
// Nothing is sent, signed, or written on-chain. Report -> state/reconcile_report.json + stdout.
// Usage: node reconcile.js
const fs = require('fs');
const path = require('path');
require('dotenv').config({ path: path.join(__dirname, '.env') }); // Phase 19 (F-2.3): pinned
const { Connection, PublicKey, LAMPORTS_PER_SOL } = require('@solana/web3.js');
const { config } = require('./config');
const { log } = require('./logger');

const SOL_MINT = 'So11111111111111111111111111111111111111112';

function publicKeyString() {
  if (process.env.WALLET_PUBLIC_KEY) return process.env.WALLET_PUBLIC_KEY;
  try { return JSON.parse(fs.readFileSync(path.join(__dirname, 'wallet_public.json'), 'utf8')).publicKey; } catch (_) { return null; }
}
function readJson(file, fallback) { try { return JSON.parse(fs.readFileSync(file, 'utf8')); } catch (_) { return fallback; } }
function readJsonl(file) { try { return fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map(l => { try { return JSON.parse(l); } catch (_) { return null; } }).filter(Boolean); } catch (_) { return []; } }

async function reconcile({ connection, publicKey } = {}) {
  const pkStr = publicKey || publicKeyString();
  const mismatches = [];
  const report = { ts: new Date().toISOString(), network: config.network, wallet: pkStr, clean: true, mismatches, checks: {} };
  if (!pkStr) { report.clean = false; report.mismatches.push({ type: 'no_wallet_configured' }); return report; }
  const conn = connection || new Connection(config.rpcUrl, 'confirmed');
  const pk = new PublicKey(pkStr);
  // On-chain balances
  const solLamports = await conn.getBalance(pk);
  const solBalance = solLamports / LAMPORTS_PER_SOL;
  const tokenAccounts = await conn.getParsedTokenAccountsByOwner(pk, { programId: new PublicKey('TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA') });
  const onchain = {}; // mint -> uiAmount
  for (const { account } of tokenAccounts.value) {
    const info = account.data.parsed.info;
    onchain[info.mint] = (onchain[info.mint] || 0) + (info.tokenAmount.uiAmount || 0);
  }
  report.checks.onchain = { sol: solBalance, tokens: onchain };
  // Recorded positions
  const positions = readJson(path.join(config.stateDir, 'positions.json'), {});
  report.checks.recorded_positions = positions;
  for (const [mint, pos] of Object.entries(positions)) {
    if (mint === SOL_MINT) {
      // SOL-side swing position is held as native SOL: recorded amount must not exceed balance.
      if (pos.amountSol > solBalance + 1e-9) mismatches.push({ type: 'recorded_sol_position_exceeds_balance', mint, recordedSol: pos.amountSol, onchainSol: solBalance });
    } else {
      const chainAmt = onchain[mint] || 0;
      if (!(chainAmt > 0)) mismatches.push({ type: 'recorded_position_missing_onchain', mint, recorded: pos });
    }
  }
  for (const [mint, amt] of Object.entries(onchain)) {
    if (amt > 0 && !positions[mint]) mismatches.push({ type: 'onchain_token_without_recorded_position', mint, uiAmount: amt, note: 'could be dust/rent or an unrecorded fill — investigate, never auto-book' });
  }
  // Trade log signatures vs chain
  const trades = readJsonl(config.logFile);
  const sent = trades.filter(t => (t.event === 'swap_sent' || t.event === 'swap_confirmed') && t.signature);
  report.checks.logged_signatures = sent.length;
  if (sent.length) {
    try {
      const statuses = await conn.getSignatureStatuses(sent.map(t => t.signature));
      sent.forEach((t, i) => { const st = statuses.value[i]; if (!st) mismatches.push({ type: 'logged_signature_not_found_onchain', signature: t.signature }); else if (st.err) mismatches.push({ type: 'logged_signature_failed_onchain', signature: t.signature, err: JSON.stringify(st.err) }); });
    } catch (e) { mismatches.push({ type: 'signature_status_check_failed', error: e.message }); }
  }
  // Intents: a 'submitted' intent with no confirmed/failed resolution is a red flag.
  const intents = readJson(config.intentFile, {});
  const stuck = Object.values(intents).filter(i => i.status === 'submitting' || i.status === 'submitted');
  report.checks.intents_total = Object.keys(intents).length;
  if (stuck.length) mismatches.push({ type: 'unresolved_submitted_intents', count: stuck.length, intentIds: stuck.map(i => i.intentId) });
  report.clean = mismatches.length === 0;
  return report;
}

if (require.main === module) {
  (async () => {
    try {
      const report = await reconcile();
      fs.mkdirSync(config.stateDir, { recursive: true });
      fs.writeFileSync(path.join(config.stateDir, 'reconcile_report.json'), JSON.stringify(report, null, 2));
      log('reconcile', { clean: report.clean, mismatches: report.mismatches.length, wallet: report.wallet });
      console.log(JSON.stringify(report, null, 2));
      if (!report.clean) process.exitCode = 1;
    } catch (e) { console.error(JSON.stringify({ reconcile_error: e.message })); process.exitCode = 1; }
  })();
}
module.exports = { reconcile, publicKeyString };
