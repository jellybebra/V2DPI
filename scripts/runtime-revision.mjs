import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { root } from './common.mjs';

// Include the inputs of the installed runtime, including embedded profiles and
// pinned third-party downloads. Desktop-only edits keep the previous runtime.
export function runtimeRevision(platform, target) {
  const common = ['Cargo.toml', 'Cargo.lock', 'crates/v2dpi-finder', 'crates/v2dpi-profile',
    'crates/zapret-core', 'profiles/*.json', 'profiles/*.txt', 'profiles/lists', 'profiles/revision',
    'dns', 'native', 'scripts/common.mjs', 'scripts/runtime-revision.mjs'];
  const inputs = platform === 'macos'
    ? ['crates/zapret-helper', 'resources/*.txt',
       'resources/strategies.json', 'scripts/prepare-engine.mjs', 'scripts/prepare-helper.mjs', 'scripts/prepare-network.mjs', 'scripts/system-dns.swift']
    : ['windows', 'crates/v2dpi-agent', 'crates/v2dpi-update',
       'resources', 'scripts/collect-licenses.mjs', '.github/workflows/windows.yml'];
  const names = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard', '--',
    ...common, ...inputs], { cwd: root, encoding: 'utf8' }).split('\0').filter(Boolean).sort();
  const hash = createHash('sha256');
  const tool = (program, args) => execFileSync(program, args, {cwd: join(root, 'dns'), encoding: 'utf8'}).trim();
  const toolchain = [tool('rustc', ['-V']), tool('go', ['env', 'GOVERSION'])];
  if (platform === 'macos') toolchain.push(tool('xcrun', ['--show-sdk-build-version']), tool('xcrun', ['swiftc', '-version']));
  for (const value of [platform, target, ...toolchain]) {
    hash.update(value).update('\0');
  }
  for (const name of names) {
    // The index still lists files deleted in the worktree until their deletion is staged.
    const path = join(root, name);
    if (!statSync(path, { throwIfNoEntry: false })) continue;
    hash.update(name).update('\0').update(createHash('sha256').update(readFileSync(path)).digest());
  }
  return hash.digest('hex');
}
