import { runtimeRevision } from './runtime-revision.mjs';
import { profileBridge } from './profile-bridge.mjs';
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { root, run, output, targetArgument, targetDirectory } from './common.mjs';

if (process.platform !== 'darwin') throw new Error('The application must be built on macOS.');
const target = targetArgument();
const archTargets = target === 'universal-apple-darwin'
  ? ['aarch64-apple-darwin', 'x86_64-apple-darwin'] : [target];
const version = process.env.V2DPI_VERSION || JSON.parse(readFileSync(join(root, 'package.json'))).version;
if (!/^\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?$/.test(version)) throw new Error('Invalid package version.');
if (!process.argv.includes('--ui-only')) {
  run(process.execPath, [join(root, 'scripts/prepare-release.mjs'), '--target', target]);
}
const network = join(root, 'binaries', 'network-' + target);
const resources = join(root, 'resources/engine');
const helper = join(root, 'binaries', `zapret-helper-${target}`);
if (!existsSync(helper) || !existsSync(join(resources, 'manifest.json'))) {
  throw new Error('Prepared helper/engine missing. Run the full build first.');
}
const helperRevision = runtimeRevision('macos', target);
if (readFileSync(helper + '.revision', 'utf8') !== helperRevision) {
  throw new Error('Prepared helper is out of date. Run the full build first.');
}
const compiled = join(root, '.build/swift', target);
mkdirSync(compiled, { recursive: true });
const sdk = output('xcrun', ['--show-sdk-path']);
const sources = ['App.swift','ManagementDesktop.swift','Appearance.swift','Finder.swift','ConnectionReport.swift','AppUpdates.swift','ManagementViews.swift','Authorization.swift','HelperClient.swift','ProxyModel.swift','ProfileManager.swift','ProfileConfiguration.swift','VLESSProfile.swift','ProxyServer.swift','ServerLibrary.swift','ServerManager.swift','ServerProbes.swift','ProcessShutdown.swift'].map(name => join(root, 'swift', name));
if (!sources.length) throw new Error('SwiftUI application sources are missing.');
run('npm', ['--prefix', 'desktop', 'run', 'build']);
const desktopBinaries = [];
const binaries = [];
const updaters = [];
const agents = [];
for (const arch of archTargets) {
  const outputPath = join(compiled, `zapret-local-${arch}`);
  const swiftTarget = arch === 'aarch64-apple-darwin' ? 'arm64-apple-macos14.0' : 'x86_64-apple-macos14.0';
  run('xcrun', ['swiftc', ...sources, '-parse-as-library', '-O', '-module-name', 'ZapretLocal',
    '-target', swiftTarget, '-sdk', sdk, ...profileBridge(arch, true), '-framework', 'SwiftUI', '-framework', 'AppKit',
    '-framework', 'Security', '-framework', 'ServiceManagement', '-o', outputPath]);
  binaries.push(outputPath);
  run('cargo', ['build', '--locked', '--release', '-p', 'v2dpi-update', '-p', 'v2dpi-agent', '-p', 'v2dpi-desktop', '--features', 'v2dpi-desktop/custom-protocol', '--target', arch], {
    env: { ...process.env, V2DPI_VERSION: version, MACOSX_DEPLOYMENT_TARGET: '14.0' },
  });
  agents.push(join(targetDirectory(), arch, 'release/v2dpi-agent'));
  updaters.push(join(targetDirectory(), arch, 'release/v2dpi-update'));
  desktopBinaries.push(join(targetDirectory(), arch, 'release/v2dpi-desktop'));
}
const app = join(root, 'dist', target, 'V2DPI.app');
if (existsSync(app)) rmSync(app, { recursive: true });
const macos = join(app, 'Contents/MacOS');
const bundledResources = join(app, 'Contents/Resources');
mkdirSync(macos, { recursive: true });
mkdirSync(bundledResources, { recursive: true });
if (binaries.length === 2) run('/usr/bin/lipo', ['-create', ...binaries, '-output', join(macos, 'zapret-local')]);
else cpSync(binaries[0], join(macos, 'zapret-local'));
if (updaters.length === 2) run('/usr/bin/lipo', ['-create', ...updaters, '-output', join(macos, 'v2dpi-update')]);
else cpSync(updaters[0], join(macos, 'v2dpi-update'));
if (desktopBinaries.length === 2) run('/usr/bin/lipo', ['-create', ...desktopBinaries, '-output', join(macos, 'v2dpi-desktop')]);
else cpSync(desktopBinaries[0], join(macos, 'v2dpi-desktop'));
if (agents.length === 2) run('/usr/bin/lipo', ['-create', ...agents, '-output', join(macos, 'v2dpi-agent')]);
else cpSync(agents[0], join(macos, 'v2dpi-agent'));
cpSync(helper, join(macos, 'zapret-helper'));
const engine = join(bundledResources, 'engine');
const notices = join(resources, 'licenses');
if (!existsSync(join(notices, 'index.json'))) {
  run(process.execPath, [join(root, 'scripts/collect-licenses.mjs'), notices]);
}
cpSync(resources, engine, { recursive: true, filter: source => source !== notices });
run('/usr/bin/ditto', ['-c', '-k', '--norsrc', notices, join(engine, 'licenses.zip')]);
cpSync(network, join(bundledResources, 'network'), { recursive: true });
for (const name of ['icon.icns', 'tray.png', 'tray@2x.png']) {
  cpSync(join(root, 'resources/icons', name), join(bundledResources, name));
}
writeFileSync(join(app, 'Contents/PkgInfo'), 'APPL????');
writeFileSync(join(app, 'Contents/Info.plist'), `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.jellybebra.zapret-cudy</string>
  <key>CFBundleName</key><string>V2DPI</string>
  <key>CFBundleDisplayName</key><string>V2DPI</string>
  <key>CFBundleExecutable</key><string>zapret-local</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>V2DPIHelperRevision</key><string>${helperRevision}</string>
  <key>CFBundleVersion</key><string>${version.split('-')[0]}</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
`);
// Signing the main executable seals its enclosing bundle. package-dmg signs
// it after these nested binaries and the engine manifest are final.
for (const path of [join(macos, 'v2dpi-agent'), join(macos, 'v2dpi-desktop'), join(macos, 'v2dpi-update'), join(macos, 'zapret-helper'), join(bundledResources, 'engine/utunws')]) {
  run('/usr/bin/codesign', ['--force', '--sign', '-', path]);
}
run(process.execPath, [join(root, 'scripts/package-dmg.mjs'), '--target', target]);
