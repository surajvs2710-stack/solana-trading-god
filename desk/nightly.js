'use strict';
// Nightly self-review — PROPOSALS ONLY. Mirrors paper harness nightly.py invariant:
// it writes one review file, applies NOTHING, and never rewrites live code/prompts.
// A human operator must approve any change before it is applied by hand.
const fs = require('fs'); const path = require('path'); const { config, backtestGatePass } = require('./config');
function nightly() {
  const date = new Date().toISOString().slice(0, 10);
  let lines = [];
  try { lines = fs.readFileSync(config.logFile, 'utf8').trim().split('\n').filter(Boolean).map(l => { try { return JSON.parse(l); } catch (_) { return null; } }).filter(Boolean); } catch (_) {}
  const today = lines.filter(r => (r.ts || '').startsWith(date));
  const blocked = today.filter(r => /blocked|halted|skipped/.test(r.event || ''));
  const dry = today.filter(r => (r.event || '').includes('dry_run'));
  const out = [`# Nightly self-review — ${date}`, '', 'PROPOSALS ONLY — nothing here is auto-applied. No live code or prompt was changed by this script.', '',
    `- Log events today: ${today.length}`, `- Dry-run swaps (not sent): ${dry.length}`, `- Blocked/halted/skipped: ${blocked.length}`,
    `- Backtest gate passing: ${backtestGatePass()}`, `- Mode: network=${config.network} dryRun=${config.dryRun} live=${config.live}`, '',
    '## Proposals (human approval required)', blocked.length ? '- Review blocked reasons above in logs/trades.jsonl before proposing any cap change.' : '- No blockers today; no change proposed.',
    dry.length && !backtestGatePass() ? '- Backtest gate is still RED: keep collecting dry-run/paper history; do NOT propose go-live.' : '- No go-live proposal.',
    '', '## Ask-free rule reminder', 'External/free LLMs may only be used for non-financial text/code help. Never send wallet, keys, balances, positions or trade data.'].join('\n');
  const file = path.join(__dirname, 'logs', `nightly_review_${date}.md`);
  fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, out + '\n');
  console.log(JSON.stringify({ wrote: file, events_today: today.length }));
  return file;
}
if (require.main === module) nightly();
module.exports = { nightly };
