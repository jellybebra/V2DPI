import { profileBridge } from './profile-bridge.mjs';
import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { root, run, targetDirectory } from './common.mjs';

const target = process.arch === 'arm64' ? 'arm64-apple-macos14.0' : 'x86_64-apple-macos14.0';
const output = join(root, '.build/tests');
mkdirSync(output, { recursive: true });
const binary = join(output, 'lifecycle-tests');
run('xcrun', ['swiftc', ...['Appearance', 'ConnectionReport', 'AppUpdates', 'ManagementDesktop', 'Finder', 'ManagementViews', 'HelperClient', 'Authorization', 'VLESSProfile', 'ProxyServer', 'ServerLibrary', 'ProcessShutdown', 'ServerProbes', 'ProxyModel', 'ProfileManager', 'ProfileConfiguration']
  .map(name => join(root, 'swift', `${name}.swift`)), join(root, 'tests/LifecycleTests.swift'),
  '-parse-as-library', '-target', target, ...profileBridge(process.arch === 'arm64' ? 'aarch64-apple-darwin' : 'x86_64-apple-darwin', false), '-o', binary]);
run('cargo', ['build', '--locked', '-p', 'v2dpi-update']);
copyFileSync(join(targetDirectory(), 'debug/v2dpi-update'), join(output, 'v2dpi-update'));
writeFileSync(join(output, 'catalog.json'), run(join(output, 'v2dpi-update'), ['catalog-bundled'], { stdio: 'pipe' }));
run(binary, []);
