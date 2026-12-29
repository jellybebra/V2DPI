import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { revision } from '../scripts/common.mjs';
import { verifyPackages, windowsArtifact } from '../scripts/local-packages.mjs';

const hash = 'a'.repeat(64);
function fixture(t, names, platform) {
  const dir = mkdtempSync(join(tmpdir(), 'v2dpi-release-'));
  t.after(() => rmSync(dir, { recursive: true }));
  const file = (name, data = 'file') => writeFileSync(join(dir, name), data);
  for (const name of names) file(name);
  return { file, check: () => verifyPackages(dir, '1.2.3', hash, platform) };
}

test('Windows allows one optional delta for the previous MSI only', t => {
  const { file, check } = fixture(t, ['installed-files.json', 'V2DPI-windows-x64.zip',
    'V2DPI-windows-x64.msi', 'V2DPI-windows-desktop-' + hash + '.exe'], 'windows');
  assert.equal(check().length, 4);
  file('V2DPI-windows-from-' + hash + '.delta');
  assert.equal(check().length, 5);
  file('V2DPI-windows-from-' + 'b'.repeat(64) + '.delta');
  assert.throws(check, /Unexpected/);
});

test('macOS requires the exact DMG, both updates and pinned source', t => {
  const { file, check } = fixture(t, ['V2DPI-macos-aarch64-' + hash + '.zip',
    'V2DPI-macos-aarch64.zip', 'flowseal-source-' + revision.slice(0, 12) + '.tar.gz'], 'macos');
  assert.throws(check, /Unexpected/);
  file('V2DPI_1.2.3_aarch64.dmg', '');
  assert.throws(check, /Invalid asset/);
  file('V2DPI_1.2.3_aarch64.dmg');
  assert.equal(check().length, 4);
  file('V2DPI_1.2.2_aarch64.dmg');
  assert.throws(check, /Unexpected/);
});

test('Hosted Windows builds are bound to the workflow, main commit, version and artifact digest', () => {
  const repo = 'example/app';
  const build = { path: '.github/workflows/windows-packages.yml', event: 'workflow_dispatch',
    head_branch: 'main', head_sha: 'abc', head_repository: { full_name: repo }, status: 'completed', conclusion: 'success' };
  const asset = { name: 'windows-1.2.3', digest: 'sha256:' + hash };
  const check = (overrides = {}, artifacts = [asset]) => windowsArtifact(repo, 'abc', '1.2.3', '42',
    path => path.endsWith('/42') ? { ...build, ...overrides } : { artifacts });
  assert.equal(check(), asset);
  for (const change of [{ path: 'other' }, { event: 'pull_request' }, { head_branch: 'other' },
    { head_sha: 'def' }, { head_repository: null }, { status: 'in_progress' }, { conclusion: 'failure' }])
    assert.throws(() => check(change), /Unverified/);
  for (const invalid of [[asset, asset], [{ ...asset, expired: true }], [{ ...asset, name: 'windows-1.2.2' }],
    [{ ...asset, digest: null }]]) assert.throws(() => check({}, invalid), /Missing/);
});
