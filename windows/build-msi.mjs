import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

// One file per Windows Installer component keeps key paths and major upgrades
// stable when the release adds or removes an engine, driver or data file.
export function buildMsi(bundle, stage, version) {
  const components = [];
  const id = (path) => 'w' + createHash('sha256').update(path).digest('hex').slice(0, 32);
  const xml = (value) => value.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;');
  function file(relative, name, shortcut = '', service = '') {
    const component = id(relative);
    components.push(component);
    // Keep stable compressed streams reusable across releases. A change to a
    // profile or agent must not recompress the engines, drivers or source archives.
    let disk = 1;
    if (['network/sing-box.exe', 'network/xray.exe'].includes(relative)) disk = 2;
    else if (relative.startsWith('network/') || relative.startsWith('sources/')) disk = 3;
    return `<Component Id="${component}" Guid="*"><File Id="f${component}" Source="${xml(join(bundle, relative))}" Name="${xml(name)}" DiskId="${disk}" KeyPath="yes">${shortcut}</File>${service}</Component>`;
  }
  function folder(relative) {
    const entries = readdirSync(join(bundle, relative), { withFileTypes: true });
    return entries.map((entry) => {
      const path = relative + '/' + entry.name;
      if (entry.isFile()) return file(path, entry.name);
      if (entry.isDirectory()) return `<Directory Id="${id(path)}" Name="${xml(entry.name)}">${folder(path)}</Directory>`;
      throw new Error('Unsupported runtime file: ' + path);
    }).join('\n');
  }
  const client = file('V2DPI.exe', 'V2DPI.exe',
    '<Shortcut Id="StartV2DPI" Directory="ProgramMenuFolder" Name="V2DPI" Advertise="yes" WorkingDirectory="WorkerDir" Icon="V2DPI.exe" />',
    `<ServiceInstall Id="InstallNetworkService" Name="V2DPINetwork" DisplayName="V2DPI Network" Type="ownProcess" Start="demand" ErrorControl="normal" Arguments="--network-service">
      <PermissionEx Sddl="D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;RPLC;;;IU)" />
    </ServiceInstall>
    <ServiceControl Id="RemoveNetworkService" Name="V2DPINetwork" Stop="both" Remove="uninstall" Wait="yes" />`);
  const directories = ['network', 'profiles', 'licenses', 'sources'].map((name) =>
    `<Directory Id="${id(name)}" Name="${name}">${folder(name)}</Directory>`).join('\n');
  const files = ['v2dpi-agent.exe', 'v2dpi-desktop.exe', 'v2dpi-update.exe', 'version.txt', 'LICENSE.txt', 'THIRD_PARTY_NOTICES.txt'].map((name) => file(name, name)).join('\n');
  const source = join(stage, 'network.wxs');
  const output = join(stage, 'V2DPI-windows-x64.msi');
  writeFileSync(source, `<?xml version="1.0" encoding="UTF-8"?>
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">
  <Package Name="V2DPI" Manufacturer="V2DPI" Version="${xml(version)}" Scope="perMachine" InstallerVersion="500" UpgradeCode="BC61E2DC-50E8-4D9C-93C0-E0C5FD24FDA7">
    <MajorUpgrade Schedule="afterInstallExecute" DowngradeErrorMessage="A newer version of V2DPI is installed." />
    <Icon Id="V2DPI.exe" SourceFile="${xml(fileURLToPath(new URL('./app/app.ico', import.meta.url)))}" />
    <StandardDirectory Id="ProgramMenuFolder" />
    <Media Id="1" Cabinet="app.cab" EmbedCab="yes" />
    <Media Id="2" Cabinet="engines.cab" EmbedCab="yes" />
    <Media Id="3" Cabinet="support.cab" EmbedCab="yes" />
    <StandardDirectory Id="ProgramFiles64Folder">
      <Directory Id="WorkerDir" Name="V2DPI Network">
        <Component Id="WorkerDirectoryAcl" Guid="2B673674-0906-4677-9691-0690820B1935">
          <CreateFolder><PermissionEx Sddl="O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)(A;OICI;GRGX;;;BU)" /></CreateFolder>
        </Component>
        ${client}
        ${directories}
        ${files}
      </Directory>
    </StandardDirectory>
    <Feature Id="Runtime" Level="1"><ComponentRef Id="WorkerDirectoryAcl" />${components.map((c) => `<ComponentRef Id="${c}" />`).join('\n')}</Feature>
  </Package>
</Wix>`);
  execFileSync('wix', ['build', '-arch', 'x64', '-intermediateFolder', join(stage, 'wix'), '-o', output, source], { stdio: 'inherit' });
  return output;
}
