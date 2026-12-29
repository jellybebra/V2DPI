import { mkdirSync, openSync, closeSync, appendFileSync } from 'node:fs';
import { output, run } from './common.mjs';
import { verifyPackages, sha256, windowsArtifact } from './local-packages.mjs';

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

function download(path, file, expected, headers = []) {
  const fd = openSync(file, 'wx');
  try {
    run('gh', ['api', ...headers, path],
      { stdio: ['ignore', fd, 'inherit'] });
  } finally { closeSync(fd); }
  if (sha256(file) !== expected) throw Error('Corrupt package archive: ' + file);
}

download(endpoint + 'assets/' + draft.assets[0].id, 'packages.tar', digest, ['-H', 'Accept: application/octet-stream']);
mkdirSync('packages');
run('tar', ['-xf', 'packages.tar', '-C', 'packages']);
const { WINDOWS_RUN: windowsRun, WINDOWS_DIGEST: windowsDigest } = process.env;
if (windowsRun) {
  const asset = windowsArtifact(repo, commit, version, windowsRun, path => JSON.parse(output('gh', ['api', path])));
  if (asset.digest !== windowsDigest) throw Error('Windows artifact changed after dispatch');
  download('repos/' + repo + '/actions/artifacts/' + asset.id + '/zip', 'windows.zip', asset.digest.slice(7));
  mkdirSync('packages/windows');
  run('unzip', ['-q', 'windows.zip', '-d', 'packages/windows']);
}
for (const platform of ['macos', 'windows'])
  verifyPackages('packages/' + platform, version, baseline.digest.slice(7), platform);
if (windowsRun) run('tar', ['-cf', 'packages.tar', '-C', 'packages', 'macos', 'windows']);
appendFileSync(process.env.GITHUB_OUTPUT, [
  'archive=' + (windowsRun ? sha256('packages.tar') : digest),
  'previous=' + previous.tag_name,
  'baseline=' + baseline.digest.slice(7),
  'installer=' + sha256('packages/windows/V2DPI-windows-x64.msi'),
  '',
].join('\n'));
