#!/usr/bin/env python3
"""First-time setup: write .env with fresh secrets and prepare the data folder.

Never touches an existing .env. The first administrator's password is printed once.
"""
import argparse, base64, json, os, re, secrets, sys
from pathlib import Path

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


def prepare(root):
    """Create the data root owned by the service account; return False if that needs root."""
    for path in (root, root / '.shnas-rclone'):
        path.mkdir(mode=0o700, parents=True, exist_ok=True)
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


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--user', default='owner', help='first administrator (default: owner)')
    p.add_argument('--data-root', type=Path, default=REPO / 'data')
    p.add_argument('--port', type=int, default=8080)
    p.add_argument('--office-url', default='http://127.0.0.1:56533', help='address browsers use to reach the Office editor')
    a = p.parse_args()
    env = REPO / '.env'
    if env.exists() or env.is_symlink():
        raise SystemExit('.env already exists; it holds the keys to your data, so setup will not replace it.')
    if not re.fullmatch(r'[a-z][a-z0-9_-]{2,31}', a.user) or a.user == 'admin':
        raise SystemExit('--user: 3-32 characters, a-z 0-9 _ -, starting with a letter, and not "admin"')
    root, password, kek = a.data_root.resolve(), secrets.token_urlsafe(18), key()
    if root.exists() and any(entry.name != '.shnas-rclone' for entry in root.iterdir()):
        raise SystemExit(f'{root} is not empty; choose another --data-root')
    text = render((REPO / '.env.example').read_text(), {
        'COMPOSE_FILE': 'compose.yaml:compose.build.yaml' + (':compose.disks.yaml' if disks_supported() else ''),
        'NAS_WEB_PORT': a.port, 'NAS_DATA_ROOT': root, 'NAS_USER': a.user, 'NAS_PASSWORD': password,
        'NAS_SECRET': key(), 'NAS_BOOTSTRAP_TOKEN': key(), 'NAS_DOCRENDER_SECRET': key(),
        'NAS_OFFICE_JWT_SECRET': key(), 'NAS_OFFICE_PUBLIC_URL': a.office_url, 'NAS_SMB_PASSWORD': secrets.token_urlsafe(18),
        'NAS_TOTP_KEYRING': "'" + json.dumps({'1': key()}) + "'", 'NAS_BACKUP_KEK': kek,
        'NAS_BACKUP_KEYRING': base64.b64encode(json.dumps({'1': key()}, separators=(',', ':')).encode()).decode(),
    })
    owned = prepare(root)
    with os.fdopen(os.open(env, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as file:
        file.write(text)
    print(f'Wrote {env}. Back it up: without it, encrypted backups and 2FA cannot be recovered.')
    print(f'\n  user:     {a.user}\n  password: {password}\n')
    print('Next:')
    if not owned:
        print(f'  sudo chown -R {APP_ID}:{APP_ID} {root}')
    print(f'  docker compose build web\n  docker compose up -d\n  open http://127.0.0.1:{a.port}')


if __name__ == '__main__':
    sys.exit(main())
