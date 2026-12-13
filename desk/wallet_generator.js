'use strict';
// SAFE STUB — deliberately does NOT generate or write any real wallet/key.
// The original wrote a plaintext private key to .env/wallet.json AND printed it to stdout.
// Real wallet creation happens ONLY by Suraj through the Secure Vault flow (see README_LIVE.md).
// This stub exists so old muscle memory (`node wallet_generator.js`) fails safe instead of creating a key.
console.log('REFUSED: this build never generates a wallet or private key.');
console.log('Create the pilot wallet yourself via the Secure Vault flow in README_LIVE.md,');
console.log('fund it with at most the ₹500 pilot amount, and store the key only in the vault / local .env (chmod 600).');
console.log('Never paste a private key in chat, never send it to any external LLM/API.');
process.exitCode = 1;
