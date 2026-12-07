const { createCipheriv, publicEncrypt, randomBytes } = require('node:crypto');
const { readFileSync, writeFileSync } = require('node:fs');

const [inputPath, publicKeyPath, outputPath] = process.argv.slice(2);
const key = randomBytes(32);
const nonce = randomBytes(12);
const cipher = createCipheriv('aes-256-gcm', key, nonce);
const encrypted = Buffer.concat([cipher.update(readFileSync(inputPath)), cipher.final()]);
const wrappedKey = publicEncrypt(
    { key: readFileSync(publicKeyPath), oaepHash: 'sha256' },
    key,
);

// RSA-3072 wrapped key, 96-bit nonce, 128-bit GCM tag, then ciphertext.
writeFileSync(outputPath, Buffer.concat([wrappedKey, nonce, cipher.getAuthTag(), encrypted]));
