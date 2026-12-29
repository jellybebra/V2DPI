import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { sha256, verifyPackages, windowsArtifact } from './local-packages.mjs';
import { join } from 'node:path';
import { root, run, output, revision } from './common.mjs';

const host = process.env.V2DPI_WINDOWS_HOST || 'v2dpi-windows';
const options = ['-oBatchMode=yes', '-oStrictHostKeyChecking=yes', '-oConnectTimeout=12'];
const repo = output('gh', ['repo', 'view', '--json', 'nameWithOwner', '-q', '.nameWithOwner']);
const commit = output('git', ['rev-parse', 'HEAD']);
const previous = JSON.parse(output('gh', ['release', 'view', '--repo', repo, '--json', 'tagName,assets']));
const msi = previous.assets.find(a => a.name === 'V2DPI-windows-x64.msi');
const versionParts = /^v(\d+)\.(\d+)\.(\d+)$/.exec(previous.tagName);
if (!versionParts || !/^sha256:[a-f0-9]{64}$/.test(msi?.digest) ||
    !/^[\w.-]+\/[\w.-]+$/.test(repo) || !/^[\w][\w.-]*$/.test(host)) throw Error('Invalid release inputs');
const version = versionParts[1] + '.' + versionParts[2] + '.' + (Number(versionParts[3]) + 1);
const [mode = 'build', windowsRun] = process.argv.slice(2);
if (!['build', 'windows', 'macos', 'hosted', 'publish'].includes(mode) ||
    process.argv.length > (mode === 'publish' ? 4 : 3) || windowsRun === '')
  throw Error('Expected build, windows, macos, hosted or publish [windows-run-id]');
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
  return execute('ssh', [...options, host, 'powershell.exe -NoProfile -NonInteractive -OutputFormat Text -EncodedCommand ' + cmd]);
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
    const win = join(destination, 'windows');
    rmSync(win, { force: true, recursive: true });
    mkdirSync(win);
    await execute('scp', [...options, host + ':' + folder + '/output/*', win + '/']);
  } finally {
    rmSync(bundle, { force: true });
    await remote("Remove-Item -LiteralPath (Join-Path $env:USERPROFILE '" + folder + "') -Recurse");
  }
}
async function macos() {
  await execute('bash', ['scripts/build-macos-release.sh']);
  const dir = join(root, '.build/dist');
  const mac = join(destination, 'macos');
  rmSync(mac, { recursive: true, force: true });
  mkdirSync(mac);
  for (const name of readdirSync(dir)) {
    if (name === 'V2DPI_' + version + '_aarch64.dmg' || name === 'flowseal-source-' + revision.slice(0, 12) + '.tar.gz' ||
        /^V2DPI-macos-aarch64(-[0-9a-f]{64})?\.zip$/.test(name)) copyFileSync(join(dir, name), join(mac, name));
  }
}
function inventory(platform) {
  const dir = join(destination, platform);
  const files = verifyPackages(dir, version, msi.digest.slice(7), platform);
  return JSON.stringify({ repo, version, commit, previous: previous.tagName,
    files: Object.fromEntries(files.map(name => [name, sha256(join(dir, name))])) });
}

async function build(platform) {
  const receipt = join(destination, platform + '.json');
  rmSync(receipt, { force: true });
  await (platform === 'macos' ? macos() : windows());
  clean();
  writeFileSync(receipt, inventory(platform));
}

function requireMain() {
  const head = output('gh', ['api', 'repos/' + repo + '/commits/main', '--jq', '.sha']);
  if (head !== commit) throw Error('Use the current main commit');
}

function publish() {
  requireMain();
  const platforms = windowsRun ? ['macos'] : ['macos', 'windows'];
  const artifact = windowsRun && windowsArtifact(repo, commit, version, windowsRun,
    path => JSON.parse(output('gh', ['api', path])));
  for (const platform of platforms) {
    if (inventory(platform) !== readFileSync(join(destination, platform + '.json'), 'utf8'))
      throw Error('Rebuild changed ' + platform + ' packages');
  }
  const archive = join(destination, 'packages.tar');
  run('tar', ['-cf', archive, '-C', destination, ...platforms], { env: { ...env, COPYFILE_DISABLE: '1' } });
  const digest = sha256(archive);
  const tag = 'staging-' + version + '-' + randomBytes(6).toString('hex');
  const draft = output('gh', ['api', 'repos/' + repo + '/releases', '-f', 'tag_name=' + tag, '-f',
    'target_commitish=' + commit, '-F', 'draft=true', '--jq', '.id']);
  console.log('Staging draft', draft, tag);
  run('gh', ['release', 'upload', tag, archive, '--repo', repo]);
  run('gh', ['workflow', 'run', 'zapret-local-release.yml', '--repo', repo, '--ref', 'main',
    '-f', 'version=' + version, '-f', 'commit=' + commit, '-f', 'draft=' + draft, '-f', 'digest=' + digest,
    ...(artifact ? ['-f', 'windows_run=' + windowsRun, '-f', 'windows_digest=' + artifact.digest] : [])]);
}

clean();
if (mode === 'publish') {
  publish();
} else {
  mkdirSync(destination, { recursive: true });
  console.log('Building', repo, version, commit, 'in', destination);
  if (mode === 'hosted') {
    requireMain();
    run('gh', ['workflow', 'run', 'windows-packages.yml', '--repo', repo, '--ref', 'main',
      '-f', 'version=' + version, '-f', 'commit=' + commit]);
  }
  const results = await Promise.allSettled((mode === 'build' ? ['macos', 'windows'] : [mode === 'hosted' ? 'macos' : mode]).map(build));
  for (const result of results) if (result.status === 'rejected') throw result.reason;
  console.log('Built locally:', destination);
}
