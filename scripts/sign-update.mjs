import { createHash, createPrivateKey, createPublicKey, sign } from 'node:crypto';
import { createReadStream, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [dir, version] = process.argv.slice(2);
if (!dir || !/^\d+\.\d+\.\d+$/.test(version ?? '')) throw new Error('Usage: node scripts/sign-update.mjs DIR x.y.z');
const privateKey = createPrivateKey({key: Buffer.from(process.env.V2DPI_UPDATE_SIGNING_KEY ?? '', 'base64'), format: 'der', type: 'pkcs8'});
const rawPublic = Buffer.from(createPublicKey(privateKey).export({format:'jwk'}).x, 'base64url');
const expected = readFileSync(new URL('../crates/v2dpi-update/public-key.txt', import.meta.url), 'utf8').trim();
if (rawPublic.toString('base64') !== expected || privateKey.asymmetricKeyType !== 'ed25519') throw new Error('Signing key differs from the client trust key');
const assets = {};
for (const name of ['V2DPI-network-x64.msi', 'V2DPI-windows-x64.zip', 'V2DPI-macos-aarch64.zip', 'V2DPI-macos-x86_64.zip']) {
  const file = join(dir, name);
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  assets[name] = {size: statSync(file).size, sha256: hash.digest('hex')};
}
const manifest = Buffer.from(JSON.stringify({version, assets}, null, 2) + '\n');
writeFileSync(join(dir, 'update.json'), manifest);
writeFileSync(join(dir, 'update.json.sig'), sign(null, manifest, privateKey).toString('base64') + '\n');
