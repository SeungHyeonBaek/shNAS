#!/usr/bin/env python3
"""Add or remove features of this NAS: sudo python3 scripts/components.py [add|remove] NAME

Without a name it lists them. A NAS starts with little, and each feature brings its own service.
Removing one keeps its settings and never touches stored files, so it can be added again.

The App Center in the web page leads here too, through `update.py --agent`.
"""
import argparse, contextlib, json, os, re, shutil, subprocess, sys
from pathlib import Path

import update
from update import Failed

REPO = Path(__file__).resolve().parents[1]
FILE = 'compose.components.yaml'
ALL = {part['name']: part for part in json.loads((REPO / 'rust/src/components.json').read_text())}
ROOM_MB = 1024  # stays free on the disk


def parse(text):
    pairs = (line.split('=', 1) for line in text.splitlines() if '=' in line and not line.lstrip().startswith('#'))
    return {name.strip(): re.sub(r"""^(['"])(.*)\1$""", r'\2', value.strip()) for name, value in pairs}


def words(value, separator):
    return [word.strip() for word in (value or '').split(separator) if word.strip()]


def chosen(values):
    """Names of the installed features. An install from before there was a choice has all of that
    time; the scanner had a profile of its own, and one elsewhere in the network is not ours."""
    profiles = words(values.get('COMPOSE_PROFILES'), ',')
    if FILE in words(values.get('COMPOSE_FILE'), ':'):
        return [name for name in ALL if name in profiles]
    scanner = {'apps', '*'} & set(profiles) or values.get('NAS_ANTIVIRUS_URL', '').rstrip('/') == ALL.get('antivirus', {}).get('address', '-')
    return [name for name, part in ALL.items() if (name != 'antivirus' or scanner) and (not part.get('later') or {name, '*'} & set(profiles))]


def with_needs(names):
    found = set(names)
    while more := {need for name in found for need in ALL[name].get('needs', [])} - found:
        found |= more
    return [name for name in ALL if name in found]


def rewrite(text, names):
    """The same settings with this choice; every other line stays as it is, and so do profiles of
    the person who runs this NAS. `apps` was the scanner's before there was a choice."""
    own = [word for word in words(parse(text).get('COMPOSE_PROFILES'), ',') if word not in ALL and word not in ('apps', '*')]
    names = [*names, *own]
    files = words(parse(text).get('COMPOSE_FILE'), ':') or ['compose.yaml']
    if FILE not in files:
        # Before the files of the person who runs this NAS, so theirs still have the last word.
        files.insert(1 + max(i for i, name in enumerate(files) if name in ('compose.yaml', 'compose.build.yaml') or not i), FILE)
    for name, value in (('COMPOSE_FILE', ':'.join(files)), ('COMPOSE_PROFILES', ','.join(names))):
        line = f'{name}={value}'
        text, found = re.subn(rf'^{name}=.*$', lambda _: line, text, count=1, flags=re.M)
        if not found:
            text = text.rstrip('\n') + f'\n{line}\n'
    return text


def save(path, text):
    """In one step, with the owner and the permissions the file had: it holds the keys."""
    seen, fresh = path.stat(), path.with_name('.env.new')
    fresh.unlink(missing_ok=True)
    with os.fdopen(os.open(fresh, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as file:
        file.write(text)
        if os.geteuid() == 0:
            os.fchown(file.fileno(), seen.st_uid, seen.st_gid)
        os.fchmod(file.fileno(), seen.st_mode & 0o777)
        file.flush()
        os.fsync(file.fileno())
    fresh.replace(path)


def available_mb():
    return int(re.search(r'MemAvailable:\s+(\d+)', Path('/proc/meminfo').read_text())[1]) // 1024


def compose(values, *argv):
    """Compose with a choice that is not in .env yet."""
    choice = {name: values[name] for name in ('COMPOSE_FILE', 'COMPOSE_PROFILES')}
    return update.run('docker', 'compose', *argv, env={**os.environ, **choice})


def room(parts, force):
    need = sum(part['disk_mb'] for part in parts)
    place = Path(update.run('docker', 'info', '--format', '{{.DockerRootDir}}'))
    if need and place.exists() and shutil.disk_usage(place).free < (need + ROOM_MB) * 1024**2:
        raise Failed(f'{(need + ROOM_MB) / 1024:.1f} GiB of free space is needed at {place}', 'no-space')
    memory = sum(part['memory_mb'] for part in parts)
    if memory > available_mb() and not force:
        raise Failed(f'about {memory} MB of memory is needed and {available_mb()} MB is free', 'no-memory')


def drop(values, services):
    """Removes these containers. Compose leaves them running when only their profile is gone."""
    if services:
        compose({**values, 'COMPOSE_PROFILES': ','.join(ALL)}, 'rm', '--stop', '--force', *services)


def settle(wait=180):
    """Brings the containers in line with .env, in case a change was cut off after writing it."""
    values = parse((update.REPO / '.env').read_text())
    if FILE not in words(values.get('COMPOSE_FILE'), ':'):
        return
    drop(values, [part['service'] for name, part in ALL.items() if name not in chosen(values)])
    update.run('docker', 'compose', 'up', '-d', '--no-build')
    update.healthy(update.layout()['health'], wait)


def change(name, on, wait=180, force=False, tell=lambda stage: None):
    """Returns the names that were added or removed, and nothing when there was nothing to do."""
    env = update.REPO / '.env'
    before = env.read_text()
    have = chosen(parse(before))
    if on:
        want = [part for part in ALL if part in have or part in with_needs([name])]
    else:
        users = [other for other in have if name in ALL[other].get('needs', [])]
        if users:
            raise Failed(f"{name} is needed by {', '.join(users)}; remove that first", 'needed')
        want = [other for other in have if other != name]
    moved = [part for part in ALL if (part in have) != (part in want)]
    if on and not moved and ALL[name].get('later') and FILE not in words(parse(before).get('COMPOSE_FILE'), ':'):
        # Somebody started it by hand. The server learns of it only from a choice that is written down.
        moved = [name]
    if not moved:
        settle(wait)
        return []
    after = rewrite(before, want)
    values, parts = parse(after), [ALL[part] for part in moved]
    services = json.loads(compose(values, 'config', '--format', 'json'))['services']
    health = update.layout()['health']
    images = {}
    if on:
        room(parts, force)
        tell('preparing')
        for part in parts:
            service = services[part['service']]
            try:
                if 'build' in service:
                    compose(values, 'build', part['service'])
                elif subprocess.run(['docker', 'image', 'inspect', service['image']], capture_output=True).returncode:
                    compose(values, 'pull', '--quiet', part['service'])
            except Failed as error:
                raise Failed(str(error), 'build-failed')
    else:
        old = {'COMPOSE_FILE': parse(before).get('COMPOSE_FILE', 'compose.yaml'), 'COMPOSE_PROFILES': parse(before).get('COMPOSE_PROFILES', '')}
        running = json.loads(compose(old, 'config', '--format', 'json'))
        for part in parts:
            service = running['services'][part['service']]
            images[part['service']] = service.get('image') or f"{running['name']}-{part['service']}"
    tell('switching')
    save(env, after)
    try:
        if not on:
            compose(old, 'rm', '--stop', '--force', *images)
        update.run('docker', 'compose', 'up', '-d', '--no-build')
        update.healthy(health, wait)
    except BaseException as error:
        save(env, before)
        if on:
            with contextlib.suppress(Failed):
                drop(values, [part['service'] for part in parts])
        update.run('docker', 'compose', 'up', '-d', '--no-build')
        update.healthy(health, wait)
        if isinstance(error, Failed):
            raise Failed(str(error), 'rolled-back')
        raise
    used = {service.get('image') for service in services.values()}
    for image in set(images.values()) - used:
        # Gives the space back, also from the copy an update kept. Docker refuses when something
        # else still uses it.
        for tag in {image, image if '@' in image else image.rsplit(':', 1)[0] + ':before-update'}:
            subprocess.run(['docker', 'image', 'rm', tag], capture_output=True)
    return moved


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('action', nargs='?', choices=('list', 'add', 'remove'), default='list')
    p.add_argument('name', nargs='?', choices=ALL)
    p.add_argument('--force', action='store_true', help='add it even with little memory')
    p.add_argument('--state', type=Path, default=update.STATE, help=argparse.SUPPRESS)
    p.add_argument('--wait', type=int, default=180, help=argparse.SUPPRESS)
    a = p.parse_args()
    if not (update.REPO / '.env').exists():
        raise SystemExit('no .env yet; run ./install.sh first')
    if a.action == 'list':
        have = chosen(parse((update.REPO / '.env').read_text()))
        for name, part in ALL.items():
            print(f"{'on ' if name in have else 'off'} {name:10} {part['memory_mb']:5} MB memory {part['disk_mb']:5} MB disk")
        return
    if not a.name:
        p.error('which one? ' + ', '.join(ALL))
    try:
        with update.only_one(a.state):
            if update.recover(a.state, a.wait):
                raise Failed('an update that was cut off has been undone; run this again')
            moved = change(a.name, a.action == 'add', a.wait, a.force, lambda stage: print({'preparing': 'Preparing; the NAS keeps running.', 'switching': 'Switching over.'}[stage], flush=True))
    except Failed as error:
        raise SystemExit(str(error))
    print(('Added: ' if a.action == 'add' else 'Removed: ') + ', '.join(moved) if moved else 'Nothing to do.')


if __name__ == '__main__':
    sys.exit(main())
