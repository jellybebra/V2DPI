import { join } from 'node:path';
import { root, run, targetDirectory } from './common.mjs';

// Link one matching Rust archive into each Swift architecture, including lifecycle tests.
export function profileBridge(target, release) {
  run('cargo', ['build', '--locked', '-p', 'v2dpi-profile', '--target', target, ...(release ? ['--release'] : [])], {
    env: { ...process.env, MACOSX_DEPLOYMENT_TARGET: '14.0' },
  });
  return ['-import-objc-header', join(root, 'crates/v2dpi-profile/include/v2dpi_profile.h'),
    join(targetDirectory(), target, release ? 'release' : 'debug', 'libv2dpi_profile.a')];
}
