import { createHash } from 'node:crypto';
import { lstatSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { revision } from './common.mjs';

export const sha256 = path => createHash('sha256').update(readFileSync(path)).digest('hex');

export function verifyPackages(folder, version, previousHash, platform) {
  const files = readdirSync(folder).sort();
  const required = platform === 'macos'
    ? ['V2DPI_' + version + '_aarch64.dmg', 'V2DPI-macos-aarch64.zip',
       /^V2DPI-macos-aarch64-[0-9a-f]{64}\.zip$/, 'flowseal-source-' + revision.slice(0, 12) + '.tar.gz']
    : ['installed-files.json', 'V2DPI-windows-x64.zip', 'V2DPI-windows-x64.msi', /^V2DPI-windows-desktop-[0-9a-f]{64}\.exe$/];
  const delta = 'V2DPI-windows-from-' + previousHash + '.delta';
  if (platform === 'windows' && files.includes(delta)) required.push(delta);
  if (files.length !== required.length || !required.every(pattern =>
      files.filter(name => typeof pattern === 'string' ? name === pattern : pattern.test(name)).length === 1))
    throw Error('Unexpected ' + platform + ' packages for ' + version + ': ' + files.join(', '));
  for (const name of files) {
    const stat = lstatSync(join(folder, name));
    if (!stat.isFile() || !stat.size) throw Error('Invalid asset ' + name);
  }
  return files;
}

// A successful build on another ref (including a pull request) cannot supply a release.
export function windowsArtifact(repo, commit, version, runId, api) {
  if (!/^\d+$/.test(runId)) throw Error('Invalid Windows run ID');
  const endpoint = 'repos/' + repo + '/actions/runs/' + runId;
  const build = api(endpoint);
  if (build.path !== '.github/workflows/windows-packages.yml' || build.event !== 'workflow_dispatch' ||
      build.head_branch !== 'main' || build.head_sha !== commit || build.head_repository?.full_name !== repo ||
      build.status !== 'completed' || build.conclusion !== 'success') throw Error('Unverified Windows build');
  const name = 'windows-' + version;
  const matches = api(endpoint + '/artifacts?name=' + name).artifacts.filter(a => a.name === name && !a.expired);
  if (matches.length !== 1 || !/^sha256:[a-f0-9]{64}$/.test(matches[0].digest))
    throw Error('Missing or ambiguous Windows package');
  return matches[0];
}
