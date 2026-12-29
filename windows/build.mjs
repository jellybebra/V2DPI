import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createHash, randomUUID } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { rename } from 'node:fs/promises';
import { setTimeout } from 'node:timers/promises';
import { bundleXray } from './xray.mjs';
import { runtimeRevision } from '../scripts/runtime-revision.mjs';
import { buildMsi } from './build-msi.mjs';
import { payloads } from '../scripts/common.mjs';

if (process.platform !== 'win32') throw new Error('Build the Windows package on Windows.');
const root = dirname(dirname(fileURLToPath(import.meta.url)));
const build = join(root, '.build', 'windows');
const downloads = join(build, 'downloads');
const dist = join(root, 'dist', 'windows');
mkdirSync(downloads, { recursive: true });
mkdirSync(dist, { recursive: true });

const sing = 'sing-box-1.14.3-windows-amd64';
const flowseal = '2401b7a13837139b0265632464ba563dddbf80d8';
const flowsealFolder = 'zapret-discord-youtube-' + flowseal;
const target = 'x86_64-pc-windows-msvc';
const digest = (path, algorithm) => createHash(algorithm).update(readFileSync(path)).digest('hex');

function download(filename, url, expected, algorithm = 'sha256') {
  const file = join(downloads, filename);
  if (existsSync(file) && digest(file, algorithm) === expected) return file;
  const partial = file + '.' + randomUUID();
  try {
    execFileSync('curl.exe', ['-fLsS', '--connect-timeout', '15', '--max-time', '180', '--retry', '2',
      '--output', partial, url], { stdio: 'inherit' });
    if (digest(partial, algorithm) !== expected) throw new Error('Download checksum mismatch: ' + filename);
    renameSync(partial, file);
  } finally {
    rmSync(partial, { force: true });
  }
  return file;
}

const singArchive = download('sing-box.zip', 'https://github.com/SagerNet/sing-box/releases/download/v1.14.3/' + sing + '.zip',
  'd8b86ef58936dba9230ec6a57ffa4243933f3c14ef4809828b6c553440ed1518');
const flowsealArchive = download('flowseal.zip', 'https://codeload.github.com/Flowseal/zapret-discord-youtube/zip/' + flowseal,
  '27ad951b90267433e06a7c4aec94124f514962ae1ed23cfa6a9f6875c1f2f48f');
const runtimeSource = 'cygwin-3.6.12-1-src.tar.xz';
const runtimeArchive = download(runtimeSource, 'https://mirrors.dotsrc.org/cygwin/src/release/cygwin/' + runtimeSource,
  '9d70312a931f06d1158e7e913a23fb4aec4bb5fce6c5b55caf274a6d63905248625beaf1391f2d4518fbf5099523fdab2aa26834651856f4693fbf8862027889', 'sha512');
const stage = mkdtempSync(join(build, 'package-'));
let priorityTest;
try {
  for (const archive of [singArchive, flowsealArchive]) {
    execFileSync('tar.exe', ['-xf', archive, '-C', stage], { stdio: 'inherit' });
  }
  const bundle = join(stage, 'V2DPI');
  const network = join(bundle, 'network');
  const lists = join(network, 'lists');
  const licenses = join(bundle, 'licenses');
  const profiles = join(bundle, 'profiles');
  for (const dir of [lists, licenses]) mkdirSync(dir, { recursive: true });
  bundleXray(download, stage, network, licenses);
  // The failover test spends most of its time waiting for health checks. Its
  // Rust fixture must not contend with the release build for Cargo's lock.
  const test = spawn('go', ['test', '-count=1', '-run', '^TestXrayPriorityPool$', '-timeout', '4m', '.'], {
    cwd: join(root, 'dns'), stdio: 'inherit',
    env: { ...process.env, V2DPI_TEST_XRAY: join(network, 'xray.exe'), CARGO_TARGET_DIR: join(build, 'priority-test') },
  });
  priorityTest = once(test, 'close');
  execFileSync('go', ['build', '-trimpath', '-o', join(network, 'cudy-dns.exe'), '.'], {
    cwd: join(root, 'dns'), stdio: 'inherit', env: { ...process.env, GOOS: 'windows', GOARCH: 'amd64', CGO_ENABLED: '0' },
  });
  for (const file of ['sing-box.exe', 'libcronet.dll']) copyFileSync(join(stage, sing, file), join(network, file));
  for (const file of ['WinDivert.dll', 'WinDivert64.sys']) {
    copyFileSync(join(stage, flowsealFolder, 'bin', file), join(network, file));
  }
  execFileSync('python', [join(root, 'windows/build-engine.py'), stage], { cwd: root, stdio: 'inherit' });
  copyFileSync(join(stage, 'winws.exe'), join(network, 'winws.exe'));
  copyFileSync(join(stage, 'cygwin1.dll'), join(network, 'cygwin1.dll'));
  copyFileSync(join(stage, 'zapret-LICENSE.txt'), join(licenses, 'zapret.txt'));
  for (const file of ['cygwin-COPYING.txt', 'cygwin-CYGWIN_LICENSE.txt']) copyFileSync(join(stage, file), join(licenses, file));
  const sources = join(bundle, 'sources');
  mkdirSync(sources);
  copyFileSync(join(stage, 'winws-source.tar.gz'), join(sources, 'winws-source.tar.gz'));
  copyFileSync(runtimeArchive, join(sources, runtimeSource));
  for (const file of payloads) copyFileSync(join(stage, flowsealFolder, 'bin', file), join(lists, file));
  const defaults = JSON.parse(readFileSync(join(root, 'windows/network/src/legacy-default.json'), 'utf8'));
  for (const [name, content] of Object.entries(defaults.lists)) {
    if (!/^[\w.-]+\.txt$/.test(name)) throw new Error('Invalid list filename: ' + name);
    writeFileSync(join(lists, name), content);
  }
  copyFileSync(join(root, 'LICENSE'), join(bundle, 'LICENSE.txt'));
  copyFileSync(join(root, 'THIRD_PARTY_NOTICES.md'), join(bundle, 'THIRD_PARTY_NOTICES.txt'));
  copyFileSync(join(stage, sing, 'LICENSE'), join(licenses, 'sing-box.txt'));
  copyFileSync(join(stage, flowsealFolder, 'LICENSE.txt'), join(licenses, 'Flowseal.txt'));
  const notices = join(stage, 'dependency-notices');
  execFileSync(process.execPath, [join(root, 'scripts/collect-licenses.mjs'), notices],
    { cwd: root, stdio: 'inherit' });
  // Ship the full offline index and texts as one MSI component.
  execFileSync('tar.exe', ['-acf', join(licenses, 'dependencies.zip'), '-C', notices, '.'],
    { stdio: 'inherit' });
  writeFileSync(join(licenses, 'sources.txt'), [
    'sing-box: https://github.com/SagerNet/sing-box/tree/v1.14.3',
    'Xray: https://github.com/XTLS/Xray-core/tree/v26.11.9',
    'Patched winws: see sources/winws-source.tar.gz. Upstream: https://github.com/bol-van/zapret/tree/c849e55ef0f1c244206f5a05ff7b1ab41a3824ee',
    'WinDivert and payloads: https://github.com/Flowseal/zapret-discord-youtube/tree/' + flowseal,
    'Cygwin 3.6.12 runtime: see sources/' + runtimeSource,
    '',
  ].join('\n'));

  const version = process.env.V2DPI_VERSION || JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')).version;
  execFileSync('cmd.exe', ['/d', '/c', 'npm run build'], { cwd: join(root, 'desktop'), stdio: 'inherit' });
  execFileSync('cargo', ['build', '--locked', '--release', '--target', target, '-p', 'v2dpi-desktop', '--features', 'custom-protocol'],
    { cwd: root, stdio: 'inherit', env: { ...process.env, TAURI_CONFIG: JSON.stringify({ version }) } });
  const revision = runtimeRevision('windows', target);
  execFileSync('cargo', ['build', '--locked', '--release', '--target', target, '-p', 'v2dpi-windows-app', '-p', 'v2dpi-update', '-p', 'v2dpi-agent'],
    { cwd: root, stdio: 'inherit', env: { ...process.env, V2DPI_VERSION: version, V2DPI_WINDOWS_RUNTIME: revision } });
  const { target_directory } = JSON.parse(execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1'],
    { cwd: root, encoding: 'utf8' }));
  copyFileSync(join(target_directory, target, 'release', 'v2dpi-desktop.exe'), join(bundle, 'v2dpi-desktop.exe'));
  copyFileSync(join(target_directory, target, 'release', 'v2dpi-agent.exe'), join(bundle, 'v2dpi-agent.exe'));
  copyFileSync(join(target_directory, target, 'release', 'V2DPI.exe'), join(bundle, 'V2DPI.exe'));
  copyFileSync(join(target_directory, target, 'release', 'v2dpi-update.exe'), join(bundle, 'v2dpi-update.exe'));
  execFileSync(join(bundle, 'v2dpi-update.exe'), ['catalog-export', profiles], { stdio: 'inherit' });
  const [code] = await priorityTest;
  if (code !== 0) throw new Error('Xray priority test failed');
  execFileSync('cargo', ['test', '--locked', '--target', target, '-p', 'v2dpi-windows-network', 'packaged_',
    '--', '--ignored'], { cwd: root, env: { ...process.env, V2DPI_PACKAGE_DIR: bundle }, stdio: 'inherit' });
  writeFileSync(join(bundle, 'version.txt'), version);
  const installedFiles = {};
  for (const name of readdirSync(bundle, { recursive: true })) {
    const path = join(bundle, name);
    if (statSync(path).isFile()) installedFiles[name] = digest(path, 'sha256');
  }
  writeFileSync(join(build, 'installed-files.json'), JSON.stringify(installedFiles));
  const installer = buildMsi(bundle, stage, version);

  // The 0.1.10 and 0.1.12 updaters require this directory and schema.
  const legacy = join(stage, 'migration', 'V2DPI');
  mkdirSync(legacy, { recursive: true });
  const msiName = 'V2DPI-windows-x64.msi';
  const msiHash = digest(installer, 'sha256');
  execFileSync('cargo', ['build', '--locked', '--release', '--target', target, '-p', 'v2dpi-windows-app', '--bin', 'v2dpi-migrate'],
    { cwd: root, stdio: 'inherit', env: { ...process.env, V2DPI_MSI_SHA256: msiHash, V2DPI_VERSION: version } });
  copyFileSync(join(target_directory, target, 'release', 'v2dpi-migrate.exe'), join(legacy, 'V2DPI.exe'));
  copyFileSync(join(bundle, 'v2dpi-update.exe'), join(legacy, 'v2dpi-update.exe'));
  copyFileSync(installer, join(legacy, msiName));
  const files = Object.fromEntries(['V2DPI.exe', 'v2dpi-update.exe', msiName].map(name =>
    [name, digest(join(legacy, name), 'sha256')]));
  writeFileSync(join(legacy, 'update-files.json'), JSON.stringify({ schema: 1, files }));
  const filename = 'V2DPI-windows-x64.zip';
  execFileSync('tar.exe', ['-acf', join(stage, filename), '-C', dirname(legacy), 'V2DPI'], { stdio: 'inherit' });
  // Windows may still be scanning the newly closed ZIP. Keep the last good
  // archive until the replacement succeeds.
  for (let attempt = 0; ; attempt++) {
    try {
      await rename(join(stage, filename), join(dist, filename));
      break;
    } catch (error) {
      if (attempt >= 30 || !['EBUSY', 'EPERM', 'EACCES'].includes(error.code)) throw error;
      await setTimeout(500);
    }
  }
  if (process.env.V2DPI_PREVIOUS_MSI) {
    execFileSync('python', [join(root, 'windows/build-msi-delta.py'), process.env.V2DPI_PREVIOUS_MSI,
      installer, stage], { stdio: 'inherit' });
  }
  for (const name of readdirSync(dist).filter(name =>
    /^V2DPI-windows-(?:desktop-[a-f0-9]{64}\.exe|from-[a-f0-9]{64}\.delta)$/.test(name))) {
    rmSync(join(dist, name));
  }
  for (const name of readdirSync(stage).filter(name => name.endsWith('.delta'))) {
    copyFileSync(join(stage, name), join(dist, name));
  }
  copyFileSync(join(bundle, 'v2dpi-desktop.exe'), join(dist, `V2DPI-windows-desktop-${revision}.exe`));
  copyFileSync(installer, join(dist, msiName));
  console.log(join(dist, filename));
} finally {
  await priorityTest?.catch(() => {});
  rmSync(stage, { recursive: true, force: true, maxRetries: 10, retryDelay: 150 });
}
