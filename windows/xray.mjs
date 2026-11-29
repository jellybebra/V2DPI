import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

export function bundleXray(download, stage, network, licenses) {
  const version = 'v26.11.9';
  const name = 'Xray-windows-64.zip';
  const archive = download(name, `https://github.com/XTLS/Xray-core/releases/download/${version}/${name}`,
    '1262522266337b824f07beb8e1375786b437683b3890105469088f8e17e0a69d');
  const extracted = join(stage, 'xray');
  mkdirSync(extracted);
  execFileSync('tar.exe', ['-xf', archive, '-C', extracted, 'xray.exe', 'LICENSE'], { stdio: 'inherit' });
  copyFileSync(join(extracted, 'xray.exe'), join(network, 'xray.exe'));
  copyFileSync(join(extracted, 'LICENSE'), join(licenses, 'Xray.txt'));
}
