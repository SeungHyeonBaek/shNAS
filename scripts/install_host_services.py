#!/usr/bin/env python3
"""Install the optional host services: disk health, RAID pools, alerts, the App Center and updates.

Containers cannot see the server's disks or start other containers, so these do. Paths come
from the .env that scripts/setup.py wrote. Run it again after an update or a changed .env.
"""
import argparse, json, os, re, shutil, subprocess, sys
from pathlib import Path
from urllib.parse import urlsplit

REPO = Path(__file__).resolve().parents[1]
SERVICES = {
    'storage-health': ('storage_health_collector.py', 'disk health (SMART) and free space'),
    'storage-pool': ('storage_pool_agent.py', 'RAID pools: runs mdadm for an administrator'),
    'observability': ('observability_collector.py', 'service, backup and certificate alerts'),
    'app-center': ('app_center.py', 'App Center: installs Docker apps for an administrator'),
    'updater': ('update.py', 'updates from the web page, with a way back'),
}
# Runs once at every start of the server, next to the timer.
AT_START = {'storage-pool': 'shnas-storage-pool-boot.service'}
# Parts a service is made of, next to its own file.
PARTS = {'storage-pool': ('storage_pool_host.py', 'storage_pool_btrfs.py')}
CODE = 'usr/local/libexec/shnas'
UNITS = 'etc/systemd/system'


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
    if re.search(r'''["'\\$`%\x00-\x1f]''', str(root)):
        raise SystemExit('NAS_DATA_ROOT: the path has a character systemd cannot take')
    root = root.resolve()
    # A certificate signed by this server's own authority would always look invalid.
    origin = '' if values.get('NAS_SITE_TLS') == 'tls internal' else values.get('NAS_PUBLIC_ORIGIN', '')
    host = urlsplit(origin).hostname or '' if origin.startswith('https://') else ''
    if host and not re.fullmatch(r'[a-z0-9.-]+', host):
        raise SystemExit('NAS_PUBLIC_ORIGIN: not a host name')
    return f'SHNAS_DATA_ROOT="{root}"\nSHNAS_TLS_HOST="{host}"\n', root


def put(source, target, mode):
    target.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
    # Replace in one step: a timer may start the old copy at any moment.
    fresh = target.with_name(f'.{target.name}.new')
    fresh.unlink(missing_ok=True)
    fresh.write_bytes(source)
    fresh.chmod(mode)
    fresh.replace(target)


def install(names, text, dest):
    put(text.encode(), dest / 'etc/shnas/host.env', 0o644)
    for name in names:
        for script in (*PARTS.get(name, ()), SERVICES[name][0]):
            put((REPO / 'scripts' / script).read_bytes(), dest / CODE / script, 0o755)
        for unit in filter(None, (f'shnas-{name}.service', f'shnas-{name}.timer', AT_START.get(name))):
            put((REPO / 'deploy/systemd' / unit).read_bytes(), dest / UNITS / unit, 0o644)


def install_app_center(values, root, dest):
    code, settings_dir, source = dest / CODE / 'app-center', dest / 'etc/shnas/app-center', REPO / 'deploy/app-center'
    settings_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    for script in ('app_center.py', 'app_center_manifest.py'):
        put((REPO / 'scripts' / script).read_bytes(), code / script, 0o644)
    put((source / 'catalog.json').read_bytes(), settings_dir / 'catalog.json', 0o600)
    # Keep choices made by hand, such as public_base; only the address of this shNAS is ours.
    config = settings_dir / 'config.json'
    port = int(values.get('NAS_WEB_PORT') or 56534)
    local = f'http://127.0.0.1:{port}'
    cfg = json.loads((config if config.exists() else source / 'config.example.json').read_text())
    if not config.exists():
        cfg['listen_port'] = 0  # the socket is enough unless a proxy of your own needs a port
    cfg.update(origin=values.get('NAS_PUBLIC_ORIGIN') or local, backend=local, socket=str(root / '.app-center/control.sock'))
    if values.get('NAS_APP_DOMAIN'):
        cfg['public_base'] = values['NAS_APP_DOMAIN']
    put(json.dumps(cfg, indent=2).encode() + b'\n', config, 0o600)
    for folder, mode in ((dest / 'var/lib/shnas-app-center', 0o700), (dest / 'var/lib/shnas-app-library', 0o755), (root / '.app-center', 0o755)):
        folder.mkdir(mode=mode, parents=True, exist_ok=True)
    put((source / 'shnas-app-center.service').read_bytes(), dest / UNITS / 'shnas-app-center.service', 0o644)
    python = '/' / Path(CODE) / 'app-center-python/bin/python3'
    put(f"""[Service]
ReadWritePaths="{root / '.app-center'}"
ExecStart=
ExecStart={python} -I -B /{CODE}/app-center/app_center.py --config /etc/shnas/app-center/config.json
""".encode(), dest / UNITS / 'shnas-app-center.service.d/local.conf', 0o644)


def install_updater(root, dest):
    """Runs from this checkout, which it updates; the others are copies."""
    if re.search(r'''["'\\$`%\x00-\x1f]''', str(REPO)):
        raise SystemExit('the install folder: the path has a character systemd cannot take')
    desk = root / '.updater'
    desk.mkdir(mode=0o755, exist_ok=True)
    (desk / 'inbox').mkdir(mode=0o700, exist_ok=True)
    if os.geteuid() == 0:
        os.chown(desk / 'inbox', 1000, 1000, follow_symlinks=False)
    for kind in ('service', 'timer', 'path'):
        put((REPO / f'deploy/systemd/shnas-updater.{kind}').read_bytes(), dest / UNITS / f'shnas-updater.{kind}', 0o644)
    put(f"""[Service]
ExecStart=
ExecStart=/usr/bin/python3 -B "{REPO}/scripts/update.py" --agent "{root}"
""".encode(), dest / UNITS / 'shnas-updater.service.d/local.conf', 0o644)
    put(f"""[Path]
PathExists={desk}/inbox/request.json
""".encode(), dest / UNITS / 'shnas-updater.path.d/local.conf', 0o644)


def app_center_python(dest):
    """Its own Python environment, so the system's packages stay as they are."""
    folder = dest / CODE / 'app-center-python'
    wanted = (REPO / 'deploy/app-center/requirements.txt').read_text()
    if (folder / 'installed').is_file() and (folder / 'installed').read_text() == wanted:
        return
    try:
        subprocess.run([sys.executable, '-m', 'venv', '--clear', str(folder)], check=True)
        subprocess.run([str(folder / 'bin/python3'), '-m', 'pip', 'install', '--quiet', '--disable-pip-version-check',
                        '-r', str(REPO / 'deploy/app-center/requirements.txt')], check=True)
    except subprocess.CalledProcessError:
        raise SystemExit('App Center: could not prepare Python; install python3-venv and check the internet connection. The other services are installed.')
    (folder / 'installed').write_text(wanted)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--only', action='append', choices=SERVICES, help='install just this one; can be repeated')
    p.add_argument('--remove', action='store_true', help='stop and remove them; your data, pools and apps stay')
    p.add_argument('--dest', type=Path, help='write the files below this folder and start nothing')
    a = p.parse_args()
    names, dest = a.only or list(SERVICES), a.dest or Path('/')
    if not a.dest and os.geteuid():
        raise SystemExit('run this with sudo')
    systemctl = (lambda *args: None) if a.dest else (lambda *args: subprocess.run(['systemctl', *args], check=True))
    if a.remove:
        for name in names:
            units = dest / UNITS
            active = units / (f'shnas-{name}.service' if name == 'app-center' else f'shnas-{name}.timer')
            if active.exists():
                systemctl('disable', '--now', active.name, *(['shnas-updater.path'] if name == 'updater' else []))
            start = units / AT_START.get(name, active.name)
            if start != active and start.exists():
                systemctl('disable', start.name)
            for path in (active, start, active.with_suffix('.service'), dest / CODE / SERVICES[name][0], *(dest / CODE / part for part in PARTS.get(name, ()))):
                path.unlink(missing_ok=True)
            if name == 'updater':
                (units / 'shnas-updater.path').unlink(missing_ok=True)
                for kind in ('service', 'path'):
                    shutil.rmtree(units / f'shnas-updater.{kind}.d', ignore_errors=True)
            if name == 'app-center':  # /var/lib/shnas-app-center holds the apps' data and stays
                for folder in (units / 'shnas-app-center.service.d', dest / CODE / 'app-center', dest / CODE / 'app-center-python'):
                    shutil.rmtree(folder, ignore_errors=True)
        systemctl('daemon-reload')
        print('Removed: ' + ', '.join(names))
        return
    env = REPO / '.env'
    if not env.exists():
        raise SystemExit('no .env yet; run scripts/setup.py first')
    values = settings(env)
    text, root = host_env(values)
    # The first start refuses a data folder that already holds files, and these services write there.
    if not (root / '.shnas.db').is_file():
        raise SystemExit(f'{root} has no shNAS database yet; start shNAS once (docker compose up -d), then run this again')
    if 'updater' in names and 'compose.build.yaml' not in values.get('COMPOSE_FILE', '').split(':'):
        names.remove('updater')
        print('  updater: skipped; this NAS runs prebuilt images')
    timers = [name for name in names if name not in ('app-center', 'updater')]
    install(timers, text, dest)
    systemctl('daemon-reload')
    for name in timers:
        systemctl('enable', '--now', f'shnas-{name}.timer')
        if name in AT_START:
            systemctl('enable', AT_START[name])
        print(f'  {name:15} {SERVICES[name][1]}')
    if 'app-center' in names:
        install_app_center(values, root, dest)
        if not a.dest:
            app_center_python(dest)
        systemctl('daemon-reload')
        systemctl('enable', 'shnas-app-center.service')
        systemctl('restart', 'shnas-app-center.service')
        print(f"  {'app-center':15} {SERVICES['app-center'][1]}")
    if 'updater' in names:
        install_updater(root, dest)
        systemctl('daemon-reload')
        systemctl('enable', '--now', 'shnas-updater.path', 'shnas-updater.timer')
        print(f"  {'updater':15} {SERVICES['updater'][1]}")
    print(f'Installed for {root}.')
    for tool, need in (('smartctl', 'smartmontools: disk health'), ('mdadm', 'mdadm: RAID pools'), ('cryptsetup', 'cryptsetup-bin (Debian, Ubuntu) or cryptsetup: encrypted pools'), ('mkfs.btrfs', 'btrfs-progs: self-healing pools')):
        if not a.dest and not shutil.which(tool):
            print(f'note: {tool} is missing; install {need}')


if __name__ == '__main__':
    sys.exit(main())
