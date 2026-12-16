import { mkdirSync, openSync, closeSync } from 'node:fs';
import { output, run } from './common.mjs';
import { verifyPackages, sha256 } from './local-packages.mjs';

const { GITHUB_REPOSITORY: repo, GITHUB_SHA: commit, STAGING_DRAFT: id,
  V2DPI_VERSION: version, PACKAGE_SHA256: digest } = process.env;
if (!/^\d+$/.test(id) || !/^[a-f0-9]{64}$/.test(digest) || !/^\d+\.\d+\.\d+$/.test(version))
  throw Error('Invalid release request');
const endpoint = 'repos/' + repo + '/releases/';
const draft = JSON.parse(output('gh', ['api', endpoint + id]));
if (!draft.draft || !draft.tag_name.startsWith('staging-' + version + '-') ||
    draft.target_commitish !== commit || draft.assets.length !== 1 ||
    draft.assets[0].name !== 'packages.tar' || draft.assets[0].digest !== 'sha256:' + digest)
  throw Error('Unexpected staging draft or source commit');
const previous = JSON.parse(output('gh', ['api', endpoint + 'latest']));
const parts = /^v(\d+)\.(\d+)\.(\d+)$/.exec(previous.tag_name);
const baseline = previous.assets.find(a => a.name === 'V2DPI-windows-x64.msi');
if (!parts || version !== parts[1] + '.' + parts[2] + '.' + (Number(parts[3]) + 1) ||
    !/^sha256:[0-9a-f]{64}$/.test(baseline?.digest)) throw Error('Unexpected release baseline');

const fd = openSync('packages.tar', 'wx');
try {
  run('gh', ['api', '-H', 'Accept: application/octet-stream', endpoint + 'assets/' + draft.assets[0].id],
      { stdio: ['ignore', fd, 'inherit'] });
} finally { closeSync(fd); }
if (sha256('packages.tar') !== digest) throw Error('Corrupt package archive');
mkdirSync('packages');
run('tar', ['-xf', 'packages.tar', '-C', 'packages']);
for (const platform of ['macos', 'windows'])
  verifyPackages('packages/' + platform, version, baseline.digest.slice(7), platform);
