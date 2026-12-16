import { spawn } from 'node:child_process';
import { randomBytes, createHash } from 'node:crypto';
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { root, run, output, revision } from './common.mjs';

const host = process.env.V2DPI_WINDOWS_HOST || 'v2dpi-windows';
const options = ['-oBatchMode=yes', '-oStrictHostKeyChecking=yes', '-oConnectTimeout=12'];
const repo = output('gh', ['repo', 'view', '--json', 'nameWithOwner', '-q', '.nameWithOwner']);
const commit = output('git', ['rev-parse', 'HEAD']);
const previous = JSON.parse(output('gh', ['release', 'view', '--json', 'tagName,assets']));
const msi = previous.assets.find(a => a.name === 'V2DPI-windows-x64.msi');
const versionParts = /^v(\d+)\.(\d+)\.(\d+)$/.exec(previous.tagName);
if (!versionParts || !/^sha256:[a-f0-9]{64}$/.test(msi?.digest) ||
    !/^[\w.-]+\/[\w.-]+$/.test(repo) || !/^[\w][\w.-]*$/.test(host)) throw Error('Invalid release inputs');
const version = versionParts[1] + '.' + versionParts[2] + '.' + (Number(versionParts[3]) + 1);
const [mode = 'build'] = process.argv.slice(2);
if (!['build', 'windows', 'macos'].includes(mode) || process.argv.length > 3) throw Error('Expected build, windows or macos');
const destination = join(root, '.build', 'local-release', version, commit);
const env = { ...process.env, V2DPI_VERSION: version, V2DPI_RELEASE_REPOSITORY: repo };
delete env.V2DPI_UPDATE_SIGNING_KEY;

function clean() {
  if (output('git', ['status', '--porcelain']) || output('git', ['rev-parse', 'HEAD']) !== commit)
    throw Error('Use a clean worktree and keep HEAD unchanged until the build finishes');
}
function execute(program, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, { cwd: root, env, stdio: 'inherit' });
    child.on('error', reject);
    child.on('exit', code => code === 0 ? resolve() : reject(Error(program + ' exited with ' + code)));
  });
}
function remote(script) {
  const cmd = Buffer.from("$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';" + script, 'utf16le').toString('base64');
  return execute('ssh', [...options, host, 'powershell.exe -NoProfile -NonInteractive -EncodedCommand ' + cmd]);
}

async function windows() {
  const id = randomBytes(8).toString('hex');
  const folder = 'v2dpi-build/' + id;
  const bundle = join(destination, 'source-' + id + '.bundle');
  await remote("New-Item -ItemType Directory -Path (Join-Path $env:USERPROFILE '" + folder + "') | Out-Null");
  try {
    run('git', ['bundle', 'create', bundle, 'HEAD']);
    await execute('scp', [...options, bundle, host + ':' + folder + '/source.bundle']);
    const setup = readFileSync(join(root, 'scripts/windows-worktree.ps1'), 'utf8');
    await remote('& {\n' + setup + '\n} ' + [commit, version, repo, previous.tagName, msi.digest.slice(7), id].map(s => "'" + s + "'").join(' '));
    const win = join(destination, 'windows-' + id);
    mkdirSync(win);
    await execute('scp', [...options, host + ':' + folder + '/output/*', win + '/']);
    for (const name of readdirSync(win)) copyFileSync(join(win, name), join(destination, name));
    rmSync(win, { recursive: true });
  } finally {
    rmSync(bundle, { force: true });
    await remote("Remove-Item -LiteralPath (Join-Path $env:USERPROFILE '" + folder + "') -Recurse");
  }
}
async function macos() {
  await execute('bash', ['scripts/build-macos-release.sh']);
  const dir = join(root, '.build/dist');
  for (const name of readdirSync(dir)) {
    if (name === 'V2DPI_' + version + '_aarch64.dmg' || name === 'flowseal-source-' + revision.slice(0,12) + '.tar.gz' ||
        /^V2DPI-macos-aarch64(-[0-9a-f]{64})?\.zip$/.test(name)) copyFileSync(join(dir, name), join(destination, name));
  }
}
clean();
mkdirSync(destination, { recursive: true });
console.log('Building', repo, version, commit, 'in', destination);
const results = await Promise.allSettled([mode !== 'macos' && windows(), mode !== 'windows' && macos()]);
for (const result of results) if (result.status === 'rejected') throw result.reason;
clean();
console.log('Built locally:', destination);
