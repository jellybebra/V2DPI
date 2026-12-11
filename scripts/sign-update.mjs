import { createHash } from 'node:crypto';
import { createReadStream, readdirSync, statSync, writeFileSync } from 'node:fs';
import { signature } from './release-signature.mjs';
import { join } from 'node:path';

const [dir, version] = process.argv.slice(2);
if (!dir || !/^\d+\.\d+\.\d+$/.test(version ?? '')) throw new Error('Usage: node scripts/sign-update.mjs DIR x.y.z');
const assets = {};
const files = readdirSync(dir);
function variant(pattern) {
  const matches = files.filter(name => pattern.test(name));
  if (matches.length !== 1) throw new Error('Expected one release asset matching ' + pattern);
  return matches[0];
}
const deltas = files.filter(name => /^V2DPI-windows-from-[0-9a-f]{64}\.delta$/.test(name));
if (deltas.length > 1) throw new Error('Expected at most one previous MSI for a compact update');
for (const name of [...deltas, 'V2DPI-windows-x64.msi', 'V2DPI-windows-x64.zip', 'V2DPI-macos-aarch64.zip',
                    variant(/^V2DPI-macos-aarch64-[0-9a-f]{64}\.zip$/),
                    variant(/^V2DPI-windows-desktop-[0-9a-f]{64}\.exe$/)]) {
  const file = join(dir, name);
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  assets[name] = {size: statSync(file).size, sha256: hash.digest('hex')};
}
const manifest = Buffer.from(JSON.stringify({version, assets}, null, 2) + '\n');
writeFileSync(join(dir, 'update.json'), manifest);
writeFileSync(join(dir, 'update.json.sig'), signature(manifest) + '\n');
