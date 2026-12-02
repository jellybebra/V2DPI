import { createHash } from 'node:crypto';
import { createReadStream, statSync, writeFileSync } from 'node:fs';
import { signature } from './release-signature.mjs';
import { join } from 'node:path';

const [dir, version] = process.argv.slice(2);
if (!dir || !/^\d+\.\d+\.\d+$/.test(version ?? '')) throw new Error('Usage: node scripts/sign-update.mjs DIR x.y.z');
const assets = {};
for (const name of ['V2DPI-windows-x64.msi', 'V2DPI-windows-x64.zip', 'V2DPI-macos-aarch64.zip', 'V2DPI-macos-x86_64.zip']) {
  const file = join(dir, name);
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  assets[name] = {size: statSync(file).size, sha256: hash.digest('hex')};
}
const manifest = Buffer.from(JSON.stringify({version, assets}, null, 2) + '\n');
writeFileSync(join(dir, 'update.json'), manifest);
writeFileSync(join(dir, 'update.json.sig'), signature(manifest) + '\n');
