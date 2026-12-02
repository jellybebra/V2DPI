import { existsSync, mkdirSync, readFileSync, readdirSync, copyFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { root, output } from './common.mjs';

const destination = resolve(root, process.argv[2] || 'resources/engine/licenses');
mkdirSync(destination, { recursive: true });
const records = [];
const licenseName = /^(licen[sc]e|copying|notice|unlicense)([._-].*)?$/i;
function collect(kind, name, version, directory, declaredLicense, source) {
  const safeName = `${kind}-${name.replaceAll(/[^A-Za-z0-9._-]/g, '_')}-${version}`;
  const target = join(destination, safeName);
  const files = readdirSync(directory, { withFileTypes: true }).filter(entry => entry.isFile() && licenseName.test(entry.name));
  if (files.length) mkdirSync(target, { recursive: true });
  for (const file of files) copyFileSync(join(directory, file.name), join(target, file.name));
  records.push({ ecosystem: kind, name, version, license: declaredLicense || 'see upstream source',
    source, notices: files.map(file => `${safeName}/${file.name}`) });
}
const windows = process.platform === 'win32';
const platforms = windows ? ['x86_64-pc-windows-msvc'] : ['aarch64-apple-darwin', 'x86_64-apple-darwin'];
const targetFilter = platforms.flatMap(target => ['--filter-platform', target]);
const metadata = JSON.parse(output('cargo', ['metadata', '--locked', '--format-version', '1', '--features', 'v2dpi-desktop/custom-protocol', ...targetFilter],
  { maxBuffer: 32 * 1024 * 1024 }));
const packageName = windows ? 'v2dpi-windows-app' : 'zapret-helper';
const entryPoints = metadata.packages.filter(pkg => [packageName, 'v2dpi-update', 'v2dpi-desktop'].includes(pkg.name));
const dependencies = new Map(metadata.resolve.nodes.map(node => [node.id, node.dependencies]));
const included = new Set(entryPoints.map(pkg => pkg.id));
for (const id of included) {
  for (const dependency of dependencies.get(id)) included.add(dependency);
}
for (const pkg of metadata.packages) {
  if (!pkg.source || !included.has(pkg.id)) continue;
  collect('cargo', pkg.name, pkg.version, dirname(pkg.manifest_path), pkg.license,
    pkg.repository || `https://crates.io/crates/${pkg.name}/${pkg.version}`);
}
// These two build-time stylesheets contribute CSS to the shipped frontend.
const bundledStyles = new Set(['node_modules/tailwindcss', 'node_modules/tw-animate-css']);
for (const project of [root, join(root, 'desktop')]) {
  const lock = JSON.parse(readFileSync(join(project, 'package-lock.json')));
  const modules = join(project, 'node_modules') + sep;
  for (const [folder, entry] of Object.entries(lock.packages)) {
    if (!folder.startsWith('node_modules/') || (entry.dev && !bundledStyles.has(folder))) continue;
    const directory = resolve(project, folder);
    if (!directory.startsWith(modules)) throw new Error(`Invalid dependency directory: ${folder}`);
    const manifest = join(directory, 'package.json');
    if (entry.optional && !existsSync(manifest)) continue;
    const pkg = JSON.parse(readFileSync(manifest));
    collect('npm', pkg.name, pkg.version, directory, pkg.license,
      typeof pkg.repository === 'string' ? pkg.repository : pkg.repository?.url || `https://www.npmjs.com/package/${pkg.name}/v/${pkg.version}`);
  }
}
collect('source', 'shadcn-ui', 'vendored', join(root, 'desktop/src/components/ui'), 'MIT', 'https://github.com/shadcn-ui/ui');
records.sort((a, b) => `${a.ecosystem}/${a.name}`.localeCompare(`${b.ecosystem}/${b.name}`));
writeFileSync(join(destination, 'index.json'), JSON.stringify(records, null, 2) + '\n');
console.log(`Bundled license notices for ${records.length} locked dependencies.`);
