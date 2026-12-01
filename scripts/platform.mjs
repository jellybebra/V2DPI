import { run } from './common.mjs';

const [action, ...args] = process.argv.slice(2);
const windows = process.platform === 'win32';
if (!windows && process.platform !== 'darwin') {
  throw new Error('V2DPI supports Windows and macOS.');
}
if (action === 'build') {
  run(process.execPath, [windows ? 'windows/build.mjs' : 'scripts/build.mjs', ...args]);
} else if (action === 'test') {
  const packages = windows ? ['v2dpi-windows-app', 'v2dpi-windows-network', 'zapret-core'] : ['zapret-core', 'zapret-helper'];
  run('cargo', ['test', '--locked', '--package', 'v2dpi-profile', '--package', 'v2dpi-finder', ...packages.flatMap(pkg => ['--package', pkg]), ...args]);
} else {
  throw new Error('Expected build or test.');
}
