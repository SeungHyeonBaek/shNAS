#!/usr/bin/env python3
"""Update a shNAS that was installed with scripts/setup.py: sudo python3 scripts/update.py

Everything slow happens while the NAS keeps running. Then it stops for a moment, the database is
copied, and the new version starts. If that version does not become healthy, the previous one
comes back with the database it had. Stored files are never touched.
"""
import argparse, fcntl, json, os, shutil, sqlite3, subprocess, sys, time, urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
STATE = Path('/var/lib/shnas-updates')
KEEP = 3  # database copies from earlier updates
FREE = 8 * 1024**3


class Failed(Exception):
    pass


def run(*argv, **kw):
    done = subprocess.run(argv, cwd=REPO, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, **kw)
    if done.returncode:
        raise Failed(f"{' '.join(argv[:4])}: {(done.stderr or done.stdout).strip()[-1500:]}")
    return done.stdout.strip()


def git(*argv):
    # With sudo the checkout still belongs to the person who cloned it.
    owner = REPO.stat()
    other = {'user': owner.st_uid, 'group': owner.st_gid, 'extra_groups': []} if os.geteuid() == 0 and owner.st_uid else {}
    home = {}
    if other:
        import pwd
        home = {'env': {**os.environ, 'HOME': pwd.getpwuid(owner.st_uid).pw_dir}}
    return run('git', *argv, **other, **home)


def newer():
    """(current commit, new commit, titles of what changed); refuses a checkout with changes of its own."""
    changed = git('status', '--porcelain', '--untracked-files=no')
    if changed:
        raise Failed('files of shNAS itself were changed here, so an update could overwrite them:\n' + changed)
    try:
        branch = git('rev-parse', '--abbrev-ref', '--symbolic-full-name', '@{upstream}')
    except Failed:
        raise Failed('this checkout follows no branch; run: git switch master')
    git('fetch', '--quiet', branch.split('/', 1)[0])
    old, new = git('rev-parse', 'HEAD'), git('rev-parse', branch)
    if old == new:
        return old, new, []
    if git('merge-base', old, new) != old:
        raise Failed(f'this checkout has commits that {branch} does not; an update would lose them')
    return old, new, git('log', '--no-merges', '--format=%s', f'{old}..{new}').splitlines()


def layout():
    config = json.loads(run('docker', 'compose', 'config', '--format', 'json'))
    services = config['services']
    if 'build' not in services['web']:
        raise Failed('this NAS runs prebuilt images; use scripts/official_update.py')
    data = next(Path(mount['source']) for mount in services['web']['volumes'] if mount['target'] == '/data')
    ours = [name for name, service in services.items() if service.get('image') == services['web']['image']]
    # `web` first: docrender copies the server out of it.
    built = sorted((name for name, service in services.items() if 'build' in service), key=lambda name: name != 'web')
    port = next(port for port in services['web']['ports'] if port['target'] == 8080)
    return {'data': data, 'ours': ours, 'built': {name: services[name]['image'] for name in built},
            'health': f"http://{port.get('host_ip') or '127.0.0.1'}:{port['published']}/api/health".replace('0.0.0.0', '127.0.0.1')}


def schema(database):
    db = sqlite3.connect(f'file:{database}?mode=ro', uri=True, timeout=10)
    try:
        return db.execute('SELECT max(version) FROM schema_migrations').fetchone()[0]
    finally:
        db.close()


def uploading(database):
    db = sqlite3.connect(f'file:{database}?mode=ro', uri=True, timeout=10)
    try:
        return db.execute("SELECT count(*) FROM upload_sessions WHERE state IN ('created','uploading') AND updated>?", (int(time.time()) - 120,)).fetchone()[0]
    finally:
        db.close()


def copy_database(source, target):
    a, b = sqlite3.connect(f'file:{source}?mode=ro', uri=True), sqlite3.connect(target)
    try:
        a.backup(b)
        if b.execute('PRAGMA quick_check').fetchone()[0] != 'ok':
            raise Failed('the copy of the database is damaged; nothing was changed')
    finally:
        a.close()
        b.close()


def restore_database(copy, target):
    owner = target.stat()
    fresh = target.with_name('.shnas.db.restore')
    shutil.copyfile(copy, fresh)
    os.chmod(fresh, owner.st_mode & 0o777)
    if os.geteuid() == 0:
        os.chown(fresh, owner.st_uid, owner.st_gid)
    # A journal of the new version must not be replayed into the old database.
    for suffix in ('-wal', '-shm'):
        target.with_name(target.name + suffix).unlink(missing_ok=True)
    fresh.replace(target)


def healthy(url, seconds):
    until, seen = time.monotonic() + seconds, 'no answer'
    while time.monotonic() < until:
        try:
            with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(url, timeout=5) as reply:
                seen = json.load(reply).get('status')
                if seen == 'ok':
                    return
        except (OSError, ValueError) as error:
            seen = error
        time.sleep(1)
    raise Failed(f'the server did not become healthy: {seen}')


def start(plan, wait):
    run('docker', 'compose', 'up', '-d', '--no-build')
    healthy(plan['health'], wait)
    # A worker that cannot start keeps restarting; the web page alone would hide that.
    time.sleep(3)
    for line in run('docker', 'compose', 'ps', '--all', '--format', 'json', *plan['ours']).splitlines():
        rows = json.loads(line)
        for row in rows if isinstance(rows, list) else [rows]:
            if row['State'] != 'running':
                raise Failed(f"{row['Service']} is {row['State']}")


def host_services():
    """Copies of the host services live outside the checkout; refresh those that were installed."""
    units = Path('/etc/systemd/system')
    if os.geteuid() or not Path('/etc/shnas/host.env').exists():
        return
    from install_host_services import SERVICES
    names = [name for name in SERVICES if any((units / f'shnas-{name}.{kind}').exists() for kind in ('service', 'timer'))]
    if names:
        run(sys.executable, 'scripts/install_host_services.py', *[part for name in names for part in ('--only', name)])


def update(state, force=False, wait=180):
    old, new, changes = newer()
    if not changes:
        print('shNAS is up to date.')
        return False
    plan = layout()
    database = plan['data'] / '.shnas.db'
    if not os.access(database, os.R_OK | os.W_OK):
        raise Failed('run this with sudo')
    if uploading(database) and not force:
        raise Failed('someone is uploading right now; try again later, or add --force (uploads continue after the restart)')
    for place in (state, Path(run('docker', 'info', '--format', '{{.DockerRootDir}}'))):
        if place.exists() and shutil.disk_usage(place).free < FREE:
            raise Failed(f'{FREE // 1024**3} GiB of free space is needed at {place}')
    if shutil.disk_usage(state).free < 2 * database.stat().st_size:
        raise Failed(f'not enough free space for a copy of the database at {state}')

    print(f'Building the new version ({len(changes)} changes). shNAS keeps running; this can take 10 to 30 minutes.', flush=True)
    previous = {}
    for image in plan['built'].values():
        try:
            previous[image] = run('docker', 'image', 'inspect', '--format', '{{.Id}}', image)
        except Failed:
            pass  # this one was never built here
    saved = {image: image.rsplit(':', 1)[0] + ':before-update' for image in previous}
    outdated = [run('docker', 'image', 'ls', '--quiet', '--no-trunc', tag) for tag in saved.values()]
    for image, tag in saved.items():
        run('docker', 'tag', previous[image], tag)

    def back():
        for image, identity in previous.items():
            run('docker', 'tag', identity, image)
        git('reset', '--quiet', '--keep', old)

    git('merge', '--quiet', '--ff-only', new)
    try:
        after = layout()  # also refuses a new version that needs a setting .env does not have
        if after['data'] != plan['data']:
            raise Failed('the new version would use another data folder')
        for name in after['built']:
            run('docker', 'compose', 'build', '--build-arg', f'SHNAS_SOURCE_REVISION={new}', name)
    except BaseException:
        back()
        print('Nothing was changed; the previous version is still running.', file=sys.stderr)
        raise

    folder = state / time.strftime('%Y%m%d-%H%M%S')
    folder.mkdir(mode=0o700)
    print('Switching over.', flush=True)
    stopped, copy = time.monotonic(), None
    try:
        run('docker', 'compose', 'stop', *plan['ours'])
        copy_database(database, folder / 'shnas.db')
        copy = folder / 'shnas.db'
        shutil.copy2(REPO / '.env', folder / 'env')
        (folder / 'env').chmod(0o600)
        (folder / 'version').write_text(old + '\n')
        start(after, wait)
    except BaseException as error:
        print(f'The new version did not start: {error}\nGoing back to the previous version.', file=sys.stderr, flush=True)
        run('docker', 'compose', 'stop', *after['ours'])
        # The old server refuses a database the new one has already converted. Otherwise the
        # current one stays, with everything that was saved in the meantime.
        if copy and schema(copy) != schema(database):
            restore_database(copy, database)
        back()
        start(plan, wait)
        raise Failed('the previous version is running again; your files and settings are as before')
    print(f'Updated to {new[:7]}; shNAS was away for {time.monotonic() - stopped:.0f} seconds.')
    for identity in outdated:
        if identity and identity not in previous.values():
            subprocess.run(['docker', 'image', 'rm', identity], capture_output=True)
    for folder in sorted(path for path in state.iterdir() if (path / 'shnas.db').exists())[:-KEEP]:
        shutil.rmtree(folder)
    try:
        host_services()
    except Failed as error:
        print(f'note: run scripts/install_host_services.py again; {error}', file=sys.stderr)
    return True


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--check', action='store_true', help='only show what is new')
    p.add_argument('--force', action='store_true', help='update even while someone is uploading')
    p.add_argument('--state', type=Path, default=STATE, help=argparse.SUPPRESS)
    p.add_argument('--wait', type=int, default=180, help=argparse.SUPPRESS)
    a = p.parse_args()
    if not (REPO / '.env').exists():
        raise SystemExit('no .env yet; run scripts/setup.py first')
    try:
        if a.check:
            changes = newer()[2]
            print('\n'.join([f'{len(changes)} changes:', *('  ' + title for title in changes)]) if changes else 'shNAS is up to date.')
            return
        try:
            a.state.mkdir(mode=0o700, parents=True, exist_ok=True)
            lock = open(a.state / 'update.lock', 'w')
        except PermissionError:
            raise Failed('run this with sudo')
        with lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise Failed('an update is already running')
            update(a.state, a.force, a.wait)
    except Failed as error:
        raise SystemExit(str(error))


if __name__ == '__main__':
    main()
