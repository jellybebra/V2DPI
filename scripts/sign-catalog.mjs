import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { signature } from './release-signature.mjs';

const payload = readFileSync('catalog-payload.json', 'utf8').trim();
const catalog = JSON.parse(payload);
if (existsSync('previous.json')) {
  const previous = JSON.parse(readFileSync('previous.json', 'utf8')).payload;
  if (payload !== previous && catalog.revision <= JSON.parse(previous).revision) {
    throw new Error('Increase profiles/revision before publishing new profile data');
  }
}
writeFileSync('catalog.json', JSON.stringify({payload, signature: signature(Buffer.from(payload))}));
