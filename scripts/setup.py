#!/usr/bin/env python3
"""First-time setup: write .env with fresh secrets and prepare the data folder.

Never touches an existing .env. The first administrator's password is printed once.
"""
import argparse, base64, ipaddress, json, os, re, secrets, shlex, socket, sys
from pathlib import Path
from urllib.parse import urlsplit

import components

REPO = Path(__file__).resolve().parents[1]
APP_ID = 1000  # uid/gid of the services inside the containers


def key():
    return base64.b64encode(secrets.token_bytes(32)).decode()


def render(template, values):
    seen, out = set(), []
    for line in template.splitlines():
        name = line.split('=', 1)[0]
        if re.fullmatch(r'[A-Z][A-Z0-9_]*=.*', line) and name in values:
            seen.add(name)
            line = f'{name}={values[name]}'
        out.append(line)
    out += [f'{name}={value}' for name, value in values.items() if name not in seen]
    text = '\n'.join(out) + '\n'
    left = re.findall(r'^([A-Z0-9_]+)=.*replace-with', text, re.M)
    if left:
        raise SystemExit('no value for: ' + ', '.join(left))
    return text


def prepare(root, rclone='', connected=None, pool_keys=None):
    """Create the data root owned by the service account; return False if that needs root."""
    paths = [root, root / '.shnas-rclone']
    for path in paths:
        path.mkdir(mode=0o700, parents=True, exist_ok=True)
    files = {paths[-1] / 'rclone.conf': rclone} if rclone else {}
    if connected:
        paths.append(paths[-1] / 'connections')
        paths[-1].mkdir(mode=0o700, exist_ok=True)
        files.update({paths[-1] / name: text for name, text in connected.items()})
    if pool_keys:  # scripts/storage_pool_agent.py takes them from here
        paths.append(root / '.shnas-pool-keys')
        paths[-1].mkdir(mode=0o700)
        files.update({paths[-1] / f'{pool}.key': text for pool, text in pool_keys.items()})
    for path, text in files.items():
        paths.append(path)
        with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as file:
            file.write(text)
    for path in paths:
        if path.stat().st_uid != APP_ID:
            try:
                os.chown(path, APP_ID, APP_ID)
            except PermissionError:
                return False
    return True


def disks_supported(path='/mnt', mountinfo='/proc/self/mountinfo'):
    """Docker refuses the disk mount in compose.disks.yaml unless the host mount is shared."""
    try:
        rows = [line.split(' - ')[0].split() for line in Path(mountinfo).read_text().splitlines()]
    except OSError:
        return False
    inside = [row for row in rows if row[4] == '/' or path == row[4] or path.startswith(row[4] + '/')]
    return Path(path).is_dir() and bool(inside) and any(tag.startswith('shared:') for tag in max(inside, key=lambda row: len(row[4]))[6:])


def public_host(url):
    """Host of a plain https address; anything a certificate or passkey cannot use is refused."""
    try:
        parts = urlsplit(url)
        port = parts.port
    except ValueError:
        parts = port = None
    host = (parts.hostname or '') if parts else ''
    if (not parts or parts.scheme != 'https' or port or parts.path not in ('', '/') or parts.query or parts.fragment
            or '@' in parts.netloc or not re.fullmatch(r'(?=.{4,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]*[a-z0-9]', host)):
        raise SystemExit('--url: use an address such as https://nas.example.com, without a port or path')
    return host


def home_address(wanted=''):
    """Address of this machine in the home network. Nothing is sent to find it."""
    found = wanted
    if not found:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            try:
                probe.connect(('192.0.2.1', 9))  # reserved for documentation; only picks the route
                found = probe.getsockname()[0]
            except OSError:
                raise SystemExit('--home: this machine has no network address yet; connect it first')
    try:
        address = ipaddress.IPv4Address(found)
    except ValueError:
        raise SystemExit('--home: use an address such as 192.168.0.10')
    if not any(address in ipaddress.ip_network(net) for net in ('10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', '100.64.0.0/10')):
        raise SystemExit(f'--home: {address} is not an address of a home network. For a machine on the internet use --url with a name of your own.')
    return str(address)


def time_zone(link='/etc/localtime', zones='/usr/share/zoneinfo'):
    """The zone this machine keeps its clock in, such as Asia/Seoul. Photos are dated with it."""
    zone = os.path.relpath(os.path.realpath(link), os.path.realpath(zones))
    return zone if re.fullmatch(r'[A-Za-z][A-Za-z0-9_+-]*(/[A-Za-z0-9_+-]+)*', zone) else 'UTC'


def free_network(routes='/proc/net/route'):
    """First unused 10.231.x prefix, so container addresses are known before they start."""
    used = []
    try:
        for line in Path(routes).read_text().splitlines()[1:]:
            row = line.split()
            number = lambda value: int.from_bytes(bytes.fromhex(value), 'little')
            if number(row[7]):  # the default route overlaps everything
                used.append(ipaddress.ip_network((number(row[1]), number(row[7]).bit_count()), strict=False))
    except (OSError, ValueError, IndexError):
        pass
    for part in range(76, 256):
        if not any(ipaddress.ip_network(f'10.231.{part}.0/24').overlaps(network) for network in used):
            return f'10.231.{part}'
    raise SystemExit('no free 10.231.x.0/24 network')


def features(text):
    names = {'light': [], 'all': list(components.ALL)}.get(text)
    if names is None:
        names = components.words(text, ',')
        unknown = [name for name in names if name not in components.ALL]
        if unknown:
            raise argparse.ArgumentTypeError(f"no such feature: {', '.join(unknown)}")
    return components.with_needs(names)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--user', default='owner', help='first administrator (default: owner)')
    p.add_argument('--data-root', type=Path, default=REPO / 'data')
    p.add_argument('--port', type=int, default=8080)
    p.add_argument('--home', nargs='?', const='', metavar='ADDRESS', help='open it from every device in the home network at this machine\'s address (found by itself when left out)')
    p.add_argument('--url', help='address people will use, e.g. https://nas.example.com; turns on automatic HTTPS')
    p.add_argument('--own-proxy', action='store_true', help='with --url: you already run a reverse proxy or tunnel')
    p.add_argument('--self-signed', action='store_true', help='with --url: home-network name, no public certificate')
    p.add_argument('--app-domain', help='with --url: App Center apps open at <app>.APP_DOMAIN (default: apps.<your address>)')
    p.add_argument('--office-url', help='address browsers use to reach the Office editor (default: under --url)')
    p.add_argument('--features', type=features, metavar='LIST', help='light (default), all, or names from: ' + ', '.join(components.ALL) + '. They can be added and removed later. '
                   'Without antivirus, share links stay off, because unscanned files are never handed out')
    p.add_argument('--recover', type=Path, metavar='KIT', help='bring a lost NAS back: the file made by scripts/recovery_kit.py')
    p.add_argument('--password-file', help='with --recover: read the password of the kit from this file')
    a = p.parse_args()
    # A NAS that comes back should do everything it did before.
    parts = a.features if a.features is not None else features('all' if a.recover else 'light')
    env = REPO / '.env'
    if env.exists() or env.is_symlink():
        raise SystemExit('.env already exists; it holds the keys to your data, so setup will not replace it.')
    if not re.fullmatch(r'[a-z][a-z0-9_-]{2,31}', a.user) or a.user == 'admin':
        raise SystemExit('--user: 3-32 characters, a-z 0-9 _ -, starting with a letter, and not "admin"')
    if a.home is not None and a.url:
        raise SystemExit('--home and --url do not go together')
    if (a.own_proxy or a.self_signed) and not a.url or a.own_proxy and a.self_signed:
        raise SystemExit('--own-proxy or --self-signed goes with --url, one at a time')
    if a.app_domain and not a.url:
        raise SystemExit('--app-domain goes with --url')
    host = public_host(a.url) if a.url else ''
    home = home_address(a.home) if a.home is not None else ''
    origin, https, net = f'https://{host}' if host else '', bool(home or host and not a.own_proxy), free_network()
    # Our front end answers for the apps too; someone's own proxy only if they say so.
    apps = public_host('https://' + a.app_domain) if a.app_domain else f'apps.{host}' if https and host else ''
    if apps and (apps == host or host.endswith('.' + apps)):
        raise SystemExit('--app-domain: choose a name that does not contain the NAS address, such as apps.' + host)
    files = ['compose.yaml', 'compose.build.yaml', components.FILE] + ['compose.disks.yaml'] * disks_supported() + ['compose.https.yaml'] * https + ['compose.apps.yaml'] * bool(https and host)
    root, password, kek = a.data_root.resolve(), secrets.token_urlsafe(18), key()
    if root.exists() and any(entry.name != '.shnas-rclone' for entry in root.iterdir()):
        raise SystemExit(f'{root} is not empty; choose another --data-root')
    connections = root / '.shnas-rclone' / 'rclone.conf'
    kit = {'settings': {}, 'rclone': '', 'locations': []}
    if a.recover:
        import recovery_kit
        if connections.exists() or recovery_kit.read_connections(connections.parent / 'connections'):
            raise SystemExit(f'{connections.parent} already holds backup locations; choose an empty --data-root')
        kit = recovery_kit.unlock(a.recover.read_text(), recovery_kit.ask(a.password_file))
        if not all(recovery_kit.CONNECTION.fullmatch(name) for name in kit.get('connections', {})):
            raise SystemExit('this recovery kit names a file shNAS does not know')
        if not all(recovery_kit.POOL_KEY[0].fullmatch(pool) and recovery_kit.POOL_KEY[1].fullmatch(text) for pool, text in kit.get('pool_keys', {}).items()):
            raise SystemExit('this recovery kit holds a pool key shNAS does not know')
        for location in kit['locations']:
            name = recovery_kit.managed(location)
            if name and name + '.conf' not in kit.get('connections', {}):
                print(f'This kit was made by an older shNAS and has no sign-in for {location}.\n'
                      f'Before "recover restore", add it to {connections} under the name [{name}].')
    text = render((REPO / '.env.example').read_text(), {
        'COMPOSE_FILE': ':'.join(files), 'NAS_TIMEZONE': time_zone(), 'NAS_PUBLIC_ORIGIN': origin, 'NAS_NETWORK_PREFIX': net,
        'NAS_TRUSTED_PROXIES': f'127.0.0.1,::1,{net}.1,{net}.129' + f',{net}.2' * https,
        'NAS_DAV_TRUSTED_PROXIES': f'127.0.0.1/32,::1/128,{net}.0/25',
        **({'NAS_SITE_KIND': 'home', 'NAS_SITE_HOST': home,
            # IPv4 only: Docker hides the real address of IPv6 visitors, so they could not be told apart.
            'NAS_HTTP_PORT': '0.0.0.0:80', 'NAS_HTTPS_PORT': '0.0.0.0:443'} if home else {}),
        **({'NAS_SITE_HOST': host, 'NAS_SITE_TLS': 'tls internal' if a.self_signed else '',
            # A browser that remembers HSTS cannot open a site whose certificate it does not know.
            'NAS_SITE_HSTS': 0 if a.self_signed else 31536000} if https and host else {}),
        'COMPOSE_PROFILES': ','.join(parts),
        'NAS_APP_DOMAIN': apps, 'NAS_APP_ISSUER': 'internal' if a.self_signed else '',
        'NAS_WEB_PORT': a.port, 'NAS_DATA_ROOT': root, 'NAS_USER': a.user, 'NAS_PASSWORD': password,
        'NAS_SECRET': key(), 'NAS_BOOTSTRAP_TOKEN': key(), 'NAS_DOCRENDER_SECRET': key(),
        'NAS_OFFICE_JWT_SECRET': key(), 'NAS_OFFICE_PUBLIC_URL': a.office_url or (f'{origin}/office-server' if host or home else 'http://127.0.0.1:56533'),
        'NAS_TOTP_KEYRING': "'" + json.dumps({'1': key()}) + "'", 'NAS_BACKUP_KEK': kek,
        'NAS_BACKUP_KEYRING': base64.b64encode(json.dumps({'1': key()}, separators=(',', ':')).encode()).decode(),
        **kit['settings'],
    })
    owned = prepare(root, kit['rclone'], kit.get('connections'), kit.get('pool_keys'))
    with os.fdopen(os.open(env, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as file:
        file.write(text)
    print(f'Wrote {env}.')
    if not a.recover:
        print('Once backups are on, make a recovery kit (Admin > Backup schedules) and keep the file elsewhere:\nwithout it, nobody can open the backups if this server is lost.')
    if a.recover:
        print('\nThe accounts and passwords of the old NAS come back with it.\n')
    else:
        print(f'\n  user:     {a.user}\n  password: {password}\n')
    print('Next:')
    if not owned:
        print(f'  sudo chown -R {APP_ID}:{APP_ID} {root}')
    print('  docker compose build web')
    if a.recover:
        location = shlex.quote(kit['locations'][0]) if kit['locations'] else 'BACKUP_LOCATION'
        print(f'  docker compose run --rm --no-deps maintenance-controller shnas recover restore {location}')
        for other in kit['locations'][1:]:
            print(f'    (there is also a backup at {other})')
    print(f'  docker compose up -d\n  open {origin or (f"https://{home}" if home else f"http://127.0.0.1:{a.port}")}')
    print('\nOptional, after the first start: disk health, RAID pools, alerts, updates and the App Center\n  sudo python3 scripts/install_host_services.py')
    if home:
        print(f'\nIt answers in the home network and VPNs only. The browser warns once that it does not know the\ncertificate, because this machine made it. To stop the warning, install http://{home}/shnas-home.crt\non your devices. Give this machine a fixed address in the router.')
    if https and host and not a.self_signed:
        print(f'\n{host} must point to this machine, with ports 80 and 443 open, before the last step.')
        print(f'Apps from the App Center open at names like photos.{apps}: add one more DNS record, *.{apps}, to the same machine.')
    if a.own_proxy:
        print(f'\nPoint your proxy at http://127.0.0.1:{a.port}, /dav/ at 127.0.0.1:56535 and /office-server/ at 127.0.0.1:56533.')


if __name__ == '__main__':
    sys.exit(main())
