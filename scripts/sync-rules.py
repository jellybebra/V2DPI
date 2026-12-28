"""Refresh both adjacent checkouts from this V2DPI source tree, without network deployment."""
import argparse
import json
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--android', type=Path, default=ROOT.parent / 'V2DPI-Android')
    parser.add_argument('--device-setup', type=Path, default=ROOT.parent / 'device-setup')
    parser.add_argument('--check', action='store_true', help='Compare only, do not update the snapshots')
    args = parser.parse_args()
    android = args.android.resolve()
    cudy = args.device_setup.resolve() / 'configs/cudy-tr3000'
    generators = [android / 'scripts/sync-v2dpi.py', cudy / 'sync-v2dpi.py']
    for path in generators:
        if not path.is_file():
            parser.error(f'Missing local checkout or generator: {path}')
    failed = []
    for script in generators:
        cmd = [sys.executable, '-B', str(script), str(ROOT)]
        if args.check:
            cmd.append('--check')
        if subprocess.run(cmd, cwd=script.parent).returncode:
            failed.append(str(script))
    if failed:
        raise SystemExit('Sync failed: ' + ', '.join(failed))
    mobile = json.loads((android / 'app/src/main/resources/v2dpi-routing.json').read_text(encoding='utf-8'))
    router = json.loads((cudy / 'shared-rules.json').read_text(encoding='utf-8'))
    revision = int((ROOT / 'profiles/revision').read_text())
    if not mobile['revision'] == router['revision'] == revision:
        raise SystemExit('Routing revisions differ')
    shared = mobile['shared']
    names = shared['domains']
    for data, groups in {
        'google': ('youtube', 'youtubeKids', 'youtubeEmbed'),
        'social': ('discord', 'instagram', 'facebook', 'twitter'),
        'vercel': ('vercel',),
    }.items():
        if router[data] != [host for group in groups for host in names[group]]:
            raise SystemExit(f'{data} domains differ')
    if shared['telegramNetworks'] != router['passwall']['telegramNetworks']:
        raise SystemExit('Telegram networks differ')
    for name in ('telegram', 'notion'):
        if shared['domains'][name] != router['passwall'][name]:
            raise SystemExit(f'{name} domains differ')
    for group in ('openai', 'claude', 'grok', 'patreon', 'medium', 'gemini'):
        sites = router['passwall']['google' if group == 'gemini' else 'ai']
        if not set(names[group]).issubset(sites):
            raise SystemExit(f'{group} has missing router destinations')
    print(f"V2DPI, Android and Cudy match revision {revision}.")


if __name__ == '__main__':
    main()
