'use strict';
// SAFE STUB — deliberately does NOT generate or write any real wallet/key.
// The original wrote a plaintext private key to .env/wallet.json AND printed it to stdout.
// Real wallet creation is an operator-only step done outside this repo.
// This stub exists so old muscle memory (`node wallet_generator.js`) fails safe instead of creating a key.
console.log('REFUSED: this build never generates a wallet or private key.');
console.log('Create any wallet yourself, outside this repo, and never commit keys,');
console.log('store any key only in a local .env (chmod 600) or a secrets manager.');
console.log('Never paste a private key in chat, never send it to any external LLM/API.');
process.exitCode = 1;
