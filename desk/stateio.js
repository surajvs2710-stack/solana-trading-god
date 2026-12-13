'use strict';
// Phase 19 (F-4.2) — shared state-file IO. Writes are atomic (tmp file + rename, the
// pattern the IntentStore already used) so a crash mid-write can never truncate a
// risk file. Reads distinguish three cases — ok / missing (legitimately fresh) /
// corrupt (exists but unparsable: callers must fail CLOSED, never treat as fresh).
const fs = require('fs');
const path = require('path');

function atomicWriteJson(file, obj) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const tmp = file + '.tmp';
  fs.writeFileSync(tmp, JSON.stringify(obj, null, 2));
  fs.renameSync(tmp, file);
}

function readJsonState(file) {
  let raw;
  try { raw = fs.readFileSync(file, 'utf8'); }
  catch (e) { return e && e.code === 'ENOENT' ? { status: 'missing' } : { status: 'corrupt', error: e.message }; }
  try {
    const value = JSON.parse(raw);
    if (!value || typeof value !== 'object' || Array.isArray(value)) return { status: 'corrupt', error: 'state is not a JSON object' };
    return { status: 'ok', value };
  } catch (e) { return { status: 'corrupt', error: e.message }; }
}

module.exports = { atomicWriteJson, readJsonState };
