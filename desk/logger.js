'use strict';
const fs = require('fs');
const path = require('path');
const { config } = require('./config');

// Never log secrets: strip any key that looks like a private key / secret.
function redact(obj) {
  if (!obj || typeof obj !== 'object') return obj;
  const out = {};
  for (const [k, v] of Object.entries(obj)) {
    if (/private|secret|seed|mnemonic/i.test(k)) out[k] = '[REDACTED]';
    else out[k] = v;
  }
  return out;
}
function log(event, fields = {}) {
  const rec = { ts: new Date().toISOString(), event, network: config.network, dryRun: config.dryRun, ...redact(fields) };
  try {
    fs.mkdirSync(path.dirname(config.logFile), { recursive: true });
    fs.appendFileSync(config.logFile, JSON.stringify(rec) + '\n');
  } catch (_) { /* logging must never crash trading */ }
  console.log(JSON.stringify(rec));
  return rec;
}
module.exports = { log, redact };
