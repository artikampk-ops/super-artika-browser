// Decrypts an envelope exactly as ARTIKA 1.3.14's decryptFromDevice does
// (desktop/src/main/session-transfer.js), and prints the payload JSON.
// Usage: node node-decrypt.cjs <input.json>
//   input: { privateKeyPem, envelope, context: { userId, profileId, deviceId } }
const crypto = require('crypto');
const fs = require('fs');

function decryptFromDevice(envelope, privateKey, context) {
  if (!envelope || envelope.version !== 1) throw new Error('Unsupported session bundle');
  const key = crypto.privateDecrypt({ key: privateKey, oaepHash: 'sha256', padding: crypto.constants.RSA_PKCS1_OAEP_PADDING }, Buffer.from(envelope.encryptedKey, 'base64'));
  const decipher = crypto.createDecipheriv('aes-256-gcm', key, Buffer.from(envelope.nonce, 'base64'));
  decipher.setAAD(Buffer.from(`artika-session-v1:${context.userId}:${context.profileId}:${context.deviceId}`));
  decipher.setAuthTag(Buffer.from(envelope.tag, 'base64'));
  const plaintext = Buffer.concat([decipher.update(Buffer.from(envelope.ciphertext, 'base64')), decipher.final()]).toString('utf8');
  return JSON.parse(plaintext);
}

const input = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
process.stdout.write(JSON.stringify(decryptFromDevice(input.envelope, input.privateKeyPem, input.context)));
