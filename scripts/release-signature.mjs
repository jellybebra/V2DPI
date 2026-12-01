import { createPrivateKey, createPublicKey, sign } from 'node:crypto';
import { readFileSync } from 'node:fs';

export function signature(bytes) {
  const privateKey = createPrivateKey({key: Buffer.from(process.env.V2DPI_UPDATE_SIGNING_KEY ?? '', 'base64'), format: 'der', type: 'pkcs8'});
  const rawPublic = Buffer.from(createPublicKey(privateKey).export({format:'jwk'}).x, 'base64url');
  const expected = readFileSync(new URL('../crates/v2dpi-update/public-key.txt', import.meta.url), 'utf8').trim();
  if (rawPublic.toString('base64') !== expected || privateKey.asymmetricKeyType !== 'ed25519') throw new Error('Signing key differs from the client trust key');
  return sign(null, bytes, privateKey).toString('base64');
}
