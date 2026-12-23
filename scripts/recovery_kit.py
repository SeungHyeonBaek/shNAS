#!/usr/bin/env python3
"""Save what a new server needs to bring this NAS back: one file, locked with a password.

    python3 scripts/recovery_kit.py save my-nas.kit      write it (keep it away from this server)
    python3 scripts/recovery_kit.py check my-nas.kit     see that the password opens it

It holds the backup keys, the two-factor keys, the server secret, the keys of encrypted storage
pools, the sign-ins to the backup locations and where those locations are. It holds no files. On the new server:

    python3 scripts/setup.py --recover my-nas.kit
"""
import argparse, base64, getpass, hashlib, hmac, json, os, re, secrets, sqlite3, subprocess, sys, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
FORMAT = 'shnas-recovery-kit'
MIN_PASSWORD = 12
NEEDED = ('NAS_SECRET', 'NAS_TOTP_KEYRING', 'NAS_BACKUP_KEK', 'NAS_BACKUP_KEYRING')
# Settings that belong to the NAS. Paths, ports and addresses belong to the machine and stay behind.
KEPT = re.compile(r'NAS_(SECRET|USER|TOTP_\w+|BACKUP_(KEK|KEYRING|KEY_VERSION)|OIDC_\w+|LDAP_\w+|GOOGLE_CALENDAR_\w+|VAPID_\w+|DEFAULT_QUOTA_BYTES|PASSWORD_MIN_LENGTH)')


# Files of the locations connected in the web page (rust/src/backup_connections.rs).
CONNECTION = re.compile(r'(c-[0-9a-f]{10})(\.conf|\.json|-[0-9a-f]{8}\.hosts)')

# Keys of encrypted storage pools (scripts/storage_pool_agent.py), by the id of the pool.
POOL_KEYS = '.shnas-pool-keys'
POOL_KEY = (re.compile(r'[A-Za-z0-9-]{1,64}'), re.compile(r'[0-9a-f]{64}'))


def read_settings(path):
    """Values exactly as written, quotes included, so they can be written again unchanged."""
    lines = (line.split('=', 1) for line in path.read_text().splitlines() if re.match(r'[A-Z][A-Z0-9_]*=', line))
    return {name: value for name, value in lines}


def plain(value):
    return value[1:-1] if len(value) > 1 and value[0] == value[-1] and value[0] in '\'"' else value


def keys(password, salt):
    both = hashlib.scrypt(password.encode(), salt=salt, n=2**16, r=8, p=1, maxmem=2**27, dklen=64)
    return both[:32], both[32:]


def openssl(key, data, *mode):
    # The key goes through a pipe: arguments are visible to every user of the machine.
    read, write = os.pipe()
    try:
        os.write(write, key.hex().encode())
        os.close(write)
        done = subprocess.run(['openssl', 'enc', '-aes-256-cbc', '-pbkdf2', '-pass', f'fd:{read}', *mode], input=data, capture_output=True, pass_fds=[read])
    except FileNotFoundError:
        raise SystemExit('openssl is needed: sudo apt install openssl')
    finally:
        os.close(read)
    if done.returncode:
        raise SystemExit('openssl could not process the recovery kit')
    return done.stdout


def lock(content, password):
    salt = secrets.token_bytes(16)
    secret, seal = keys(password, salt)
    data = openssl(secret, json.dumps(content).encode())
    encode = lambda value: base64.b64encode(value).decode()
    return json.dumps({'format': FORMAT, 'v': 1, 'salt': encode(salt), 'data': encode(data), 'mac': hmac.new(seal, salt + data, 'sha256').hexdigest()}, indent=1) + '\n'


def unlock(text, password):
    try:
        kit = json.loads(text)
        version = kit['v'] if kit['format'] == FORMAT else None
        salt, data, mac = base64.b64decode(kit['salt']), base64.b64decode(kit['data']), str(kit['mac'])
    except (ValueError, KeyError, TypeError):
        raise SystemExit('this is not a shNAS recovery kit')
    if version != 1:
        raise SystemExit('this recovery kit needs a newer version of shNAS')
    secret, seal = keys(password, salt)
    if not hmac.compare_digest(hmac.new(seal, salt + data, 'sha256').hexdigest().encode(), mac.encode()):
        raise SystemExit('wrong password, or the recovery kit is damaged')
    return json.loads(openssl(secret, data, '-d'))


def ask(password_file, new=False):
    if password_file:
        password = Path(password_file).read_text().rstrip('\n')
    else:
        password = getpass.getpass('Password for the recovery kit: ')
        if new and getpass.getpass('Again: ') != password:
            raise SystemExit('the passwords differ')
    if new and len(password) < MIN_PASSWORD:
        raise SystemExit(f'use at least {MIN_PASSWORD} characters: whoever opens the kit can read every backup')
    return password


def read_connections(folder):
    """Sign-ins of the locations connected in the web page, by file name."""
    found = {}
    for path in sorted(folder.iterdir()) if folder.is_dir() else ():
        if CONNECTION.fullmatch(path.name):
            with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW)) as file:
                found[path.name] = file.read(1 << 20)
    return found


def read_pool_keys(root, db):
    try:
        pools = [row[0] for row in db.execute("SELECT id FROM storage_pools WHERE encrypted=1 AND state NOT IN ('creating','removed') ORDER BY id")]
    except sqlite3.OperationalError:  # a database from before there were encrypted pools
        return {}
    found = {}
    for pool in pools:
        try:
            with os.fdopen(os.open(root / POOL_KEYS / f'{pool}.key', os.O_RDONLY | os.O_NOFOLLOW)) as file:
                found[pool] = file.read(65)
        except FileNotFoundError:
            found[pool] = ''
        if not POOL_KEY[1].fullmatch(found[pool]):
            raise SystemExit(f'the key of storage pool {pool} is missing in {root / POOL_KEYS}')
    return found


def collect(env):
    settings = read_settings(env)
    missing = [name for name in NEEDED if not plain(settings.get(name, ''))]
    if missing:
        raise SystemExit(f'{env} has no ' + ', '.join(missing))
    root = Path(plain(settings.get('NAS_DATA_ROOT', '/srv/shnas-data')))
    connections = root / '.shnas-rclone' / 'rclone.conf'
    rclone = connections.read_text() if connections.exists() else ''
    connected = read_connections(connections.parent / 'connections')
    locations, pool_keys = [], {}
    if (root / '.shnas.db').exists():
        db = sqlite3.connect(f'file:{root}/.shnas.db?mode=ro', uri=True, timeout=10)
        # Only a location with a copy of the accounts can bring a NAS back.
        locations = [row[0] for row in db.execute("SELECT target FROM backup_schedules WHERE deleted=0 AND scope='system' GROUP BY target ORDER BY MAX(COALESCE(last_run,0)) DESC")]
        pool_keys = read_pool_keys(root, db)
        db.close()
    for location in locations:
        name = managed(location)
        if name and name + '.conf' not in connected:
            raise SystemExit(f'the sign-in for {location} is missing in {connections.parent}/connections')
    return {'created': int(time.time()), 'settings': {name: value for name, value in settings.items() if KEPT.fullmatch(name)}, 'rclone': rclone, 'connections': connected, 'locations': locations, 'pool_keys': pool_keys}


def managed(location):
    match = re.match(r'rclone://(c-[0-9a-f]{10})/', location)
    return match and match[1]


def covered(content, location):
    """What the note says about a location. For one connected in the web page it changes with the
    sign-in; kits from before those were included do not count."""
    name = managed(location)
    if not name:
        return b'shnas/recovery-kit/v1\0' + location.encode()
    updated = json.loads(content['connections'].get(name + '.json', '{}')).get('updated', 0)
    return b'shnas/recovery-kit/v2\0' + location.encode() + f'\0{updated}'.encode()


def remember(root, content):
    """Leave a note for the admin screen: when the kit was made and what it covers, without any secret.
    The server secret signs each location, so the note says nothing to anyone else."""
    sign = lambda what: hmac.new(plain(content['settings']['NAS_SECRET']).encode(), what, 'sha256').hexdigest()
    marks = [sign(covered(content, location)) for location in content['locations']]
    marks += [sign(b'shnas/recovery-kit/pool/v1\0' + pool.encode()) for pool in content['pool_keys']]
    note, part = root / '.shnas-recovery-kit.json', root / f'.shnas-recovery-kit.{secrets.token_hex(16)}.part'
    try:
        with os.fdopen(os.open(part, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644), 'w') as file:
            json.dump({'v': 1, 'created': content['created'], 'locations': marks}, file)
        os.chmod(part, 0o644)
        os.replace(part, note)
    except OSError as error:
        part.unlink(missing_ok=True)
        print(f'The admin screen will keep asking for a recovery kit: {note} could not be written ({error.strerror}).')


def save(path, env, password_file):
    if path.exists() or path.is_symlink():
        raise SystemExit(f'{path} already exists')
    try:
        content = collect(env)
    except PermissionError as error:
        raise SystemExit(f'cannot read {error.filename}; run this with sudo')
    text = lock(content, ask(password_file, new=True))
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as file:
        file.write(text)
    if os.geteuid() == 0 and os.environ.get('SUDO_UID', '').isdigit() and os.environ.get('SUDO_GID', '').isdigit():
        os.chown(path, int(os.environ['SUDO_UID']), int(os.environ['SUDO_GID']))
    print(f'Wrote {path}. Keep it and its password away from this server.')
    remember(Path(plain(read_settings(env).get('NAS_DATA_ROOT', '/srv/shnas-data'))), content)
    show(content)


def show(content):
    print('made:', time.strftime('%Y-%m-%d %H:%M', time.localtime(content['created'])))
    for location in content['locations']:
        print('backup location:', location)
    if content.get('pool_keys'):
        print('keys of encrypted storage pools:', len(content['pool_keys']))
    if not content['locations']:
        print('No backup of the whole NAS is set up yet. Turn it on under Admin > Backup schedules, then save a new kit.')


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('action', choices=('save', 'check'))
    p.add_argument('file', type=Path)
    p.add_argument('--password-file', help='read the password from this file instead of asking')
    a = p.parse_args()
    if a.action == 'save':
        save(a.file, REPO / '.env', a.password_file)
    else:
        show(unlock(a.file.read_text(), ask(a.password_file)))


if __name__ == '__main__':
    sys.exit(main())
