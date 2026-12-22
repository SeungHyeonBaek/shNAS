#!/usr/bin/env python3
"""Install the optional host services: disk health, RAID pools and alerts.

Containers cannot see the server's disks, so these small systemd timers do. Paths come
from the .env that scripts/setup.py wrote. Run it again after an update or a changed .env.
"""
import argparse, os, re, shutil, subprocess, sys
from pathlib import Path
from urllib.parse import urlsplit

REPO = Path(__file__).resolve().parents[1]
SERVICES = {
    'storage-health': ('storage_health_collector.py', 'disk health (SMART) and free space'),
    'storage-pool': ('storage_pool_agent.py', 'RAID pools: runs mdadm for an administrator'),
    'observability': ('observability_collector.py', 'service, backup and certificate alerts'),
}


def settings(path):
    values = {}
    for line in path.read_text().splitlines():
        match = re.fullmatch(r'([A-Z][A-Z0-9_]*)=(.*)', line.strip())
        if match:
            values[match[1]] = re.sub(r'''^(['"])(.*)\1$''', r'\2', match[2].strip())
    return values


def host_env(values, repo=REPO):
    """Contents of /etc/shnas/host.env, and the data folder it names."""
    raw = values.get('NAS_DATA_ROOT') or '/srv/shnas-data'
    root = Path(raw) if raw.startswith('/') else repo / raw
    if re.search(r'''["'\\$`\x00-\x1f]''', str(root)):
        raise SystemExit('NAS_DATA_ROOT: the path has a character systemd cannot take')
    root = root.resolve()
    # A certificate signed by this server's own authority would always look invalid.
    origin = '' if values.get('NAS_SITE_TLS') == 'tls internal' else values.get('NAS_PUBLIC_ORIGIN', '')
    host = urlsplit(origin).hostname or '' if origin.startswith('https://') else ''
    if host and not re.fullmatch(r'[a-z0-9.-]+', host):
        raise SystemExit('NAS_PUBLIC_ORIGIN: not a host name')
    return f'SHNAS_DATA_ROOT="{root}"\nSHNAS_TLS_HOST="{host}"\n', root


def install(names, text, dest):
    def put(source, target, mode):
        target.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
        # Replace in one step: a timer may start the old copy at any moment.
        fresh = target.with_name(f'.{target.name}.new')
        fresh.unlink(missing_ok=True)
        fresh.write_bytes(source)
        fresh.chmod(mode)
        fresh.replace(target)

    put(text.encode(), dest / 'etc/shnas/host.env', 0o644)
    for name in names:
        script = SERVICES[name][0]
        put((REPO / 'scripts' / script).read_bytes(), dest / 'usr/local/libexec/shnas' / script, 0o755)
        for kind in ('service', 'timer'):
            unit = f'shnas-{name}.{kind}'
            put((REPO / 'deploy/systemd' / unit).read_bytes(), dest / 'etc/systemd/system' / unit, 0o644)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--only', action='append', choices=SERVICES, help='install just this one; can be repeated')
    p.add_argument('--remove', action='store_true', help='stop and remove them; your data and pools stay')
    p.add_argument('--dest', type=Path, help='write the files below this folder and start nothing')
    a = p.parse_args()
    names, dest = a.only or list(SERVICES), a.dest or Path('/')
    if not a.dest and os.geteuid():
        raise SystemExit('run this with sudo')
    systemctl = (lambda *args: None) if a.dest else (lambda *args: subprocess.run(['systemctl', *args], check=True))
    if a.remove:
        for name in names:
            timer = dest / f'etc/systemd/system/shnas-{name}.timer'
            if timer.exists():
                systemctl('disable', '--now', timer.name)
            for path in (timer, timer.with_suffix('.service'), dest / 'usr/local/libexec/shnas' / SERVICES[name][0]):
                path.unlink(missing_ok=True)
        systemctl('daemon-reload')
        print('Removed: ' + ', '.join(names))
        return
    env = REPO / '.env'
    if not env.exists():
        raise SystemExit('no .env yet; run scripts/setup.py first')
    text, root = host_env(settings(env))
    # The first start refuses a data folder that already holds files, and these services write there.
    if not (root / '.shnas.db').is_file():
        raise SystemExit(f'{root} has no shNAS database yet; start shNAS once (docker compose up -d), then run this again')
    install(names, text, dest)
    systemctl('daemon-reload')
    for name in names:
        systemctl('enable', '--now', f'shnas-{name}.timer')
        print(f'  {name:15} {SERVICES[name][1]}')
    print(f'Installed for {root}.')
    for tool, need in (('smartctl', 'smartmontools: disk health'), ('mdadm', 'mdadm: RAID pools')):
        if not a.dest and not shutil.which(tool):
            print(f'note: {tool} is missing; install {need}')


if __name__ == '__main__':
    sys.exit(main())
