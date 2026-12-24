#!/usr/bin/env python3
"""Update a shNAS that was installed with scripts/setup.py: sudo python3 scripts/update.py

Everything slow happens while the NAS keeps running. Then it stops for a moment, the database is
copied, and the new version starts. If that version does not become healthy, the previous one
comes back with the database it had. Stored files are never touched.

The button in the web page leads here too: the `updater` service of install_host_services.py runs
`--agent`, which checks for a new version and carries out what an administrator asked for.
"""
import argparse, contextlib, fcntl, json, os, re, shutil, sqlite3, stat, subprocess, sys, time, traceback, urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
STATE = Path('/var/lib/shnas-updates')
KEEP = 3  # database copies from earlier updates
FREE = 8 * 1024**3


class Failed(Exception):
    def __init__(self, message, code='failed'):
        super().__init__(message)
        self.code = code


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
        raise Failed('files of shNAS itself were changed here, so an update could overwrite them:\n' + changed, 'local-changes')
    try:
        branch = git('rev-parse', '--abbrev-ref', '--symbolic-full-name', '@{upstream}')
    except Failed:
        raise Failed('this checkout follows no branch; run: git switch master', 'no-branch')
    try:
        git('fetch', '--quiet', branch.split('/', 1)[0])
    except Failed as error:
        raise Failed(str(error), 'offline')
    old, new = git('rev-parse', 'HEAD'), git('rev-parse', branch)
    if old == new:
        return old, new, []
    if git('merge-base', old, new) != old:
        raise Failed(f'this checkout has commits that {branch} does not; an update would lose them', 'local-changes')
    return old, new, git('log', '--no-merges', '--format=%s', f'{old}..{new}').splitlines()


def layout():
    config = json.loads(run('docker', 'compose', 'config', '--format', 'json'))
    services = config['services']
    if 'build' not in services['web']:
        raise Failed('this NAS runs prebuilt images; use scripts/official_update.py', 'prebuilt')
    data = next(Path(mount['source']) for mount in services['web']['volumes'] if mount['target'] == '/data')
    ours = [name for name, service in services.items() if service.get('image') == services['web']['image']]
    # `web` first: docrender copies the server out of it.
    built = sorted((name for name, service in services.items() if 'build' in service), key=lambda name: name != 'web')
    port = next(port for port in services['web']['ports'] if port['target'] == 8080)
    return {'data': data, 'ours': ours, 'project': config['name'], 'known': list(services),
            # Compose names the image itself when the file does not.
            'built': {name: services[name].get('image') or f"{config['name']}-{name}" for name in built},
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


def drop_unknown_writers(plan):
    """A service that only the other version has. It would go on writing files, and maintenance,
    which stops every writer, would not know it."""
    rows = run('docker', 'ps', '--all', '--filter', f"label=com.docker.compose.project={plan['project']}", '--filter', 'label=com.shnas.writer=true',
               '--format', '{{.ID}} {{.Label "com.docker.compose.service"}}')
    gone = [identity for identity, service in (row.split() for row in rows.splitlines()) if service not in plan['known']]
    if gone:
        run('docker', 'rm', '--force', *gone)


def start(plan, wait):
    drop_unknown_writers(plan)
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


def journal(state, value):
    path = state / 'running.json'
    if value is None:
        path.unlink(missing_ok=True)
        return
    fresh = state / 'running.new'
    with open(fresh, 'w') as file:
        json.dump(value, file)
        file.flush()
        os.fsync(file.fileno())
    fresh.replace(path)


def identities(tag):
    """What a tag names now: nothing, one image, or the same one on several lines."""
    return run('docker', 'image', 'ls', '--quiet', '--no-trunc', tag).split()


def drop(outdated, kept):
    """Remove versions of the images that nothing needs any more. Docker itself keeps those in use."""
    for identity in set(outdated) - set(kept.values()):
        subprocess.run(['docker', 'image', 'rm', identity], capture_output=True)


def go_back(state, step, wait):
    """Undo an update from its journal. Safe to repeat, also after a power cut halfway through."""
    if step['stopped']:
        plan = layout()
        run('docker', 'compose', 'stop', *plan['ours'])
        database = plan['data'] / '.shnas.db'
        # The old server refuses a database the new one has already converted. Otherwise the
        # current one stays, with everything that was saved in the meantime.
        if step['copy'] and schema(step['copy']) != schema(database):
            restore_database(Path(step['copy']), database)
    failed = {identity for image in step['images'] for identity in identities(image)}
    for image, identity in step['images'].items():
        run('docker', 'tag', identity, image)
    git('reset', '--quiet', '--keep', step['old'])
    if step['stopped']:
        start(layout(), wait)
    journal(state, None)
    # What did not work takes up as much space as what does.
    drop(failed.union(step.get('outdated', [])), step['images'])


def recover(state, wait=180):
    try:
        step = json.loads((state / 'running.json').read_text())
    except FileNotFoundError:
        return False
    print('An earlier update was cut off; going back to the previous version.', flush=True)
    go_back(state, step, wait)
    return True


def update(state, force=False, wait=180, expected=None, tell=lambda stage: None):
    old, new, changes = newer()
    if expected and expected != new:
        raise Failed('a newer version appeared in the meantime; look at the changes again', 'plan-changed')
    if not changes:
        print('shNAS is up to date.')
        return False
    plan = layout()
    database = plan['data'] / '.shnas.db'
    if not os.access(database, os.R_OK | os.W_OK):
        raise Failed('run this with sudo')
    if uploading(database) and not force:
        raise Failed('someone is uploading right now; try again later, or add --force (uploads continue after the restart)', 'uploads-active')
    for place in (state, Path(run('docker', 'info', '--format', '{{.DockerRootDir}}'))):
        if place.exists() and shutil.disk_usage(place).free < FREE:
            raise Failed(f'{FREE // 1024**3} GiB of free space is needed at {place}', 'no-space')
    if shutil.disk_usage(state).free < 2 * database.stat().st_size:
        raise Failed(f'not enough free space for a copy of the database at {state}', 'no-space')

    print(f'Building the new version ({len(changes)} changes). shNAS keeps running; this can take 10 to 30 minutes.', flush=True)
    previous = {}
    for image in plan['built'].values():
        try:
            previous[image] = run('docker', 'image', 'inspect', '--format', '{{.Id}}', image)
        except Failed:
            pass  # this one was never built here
    saved = {image: image.rsplit(':', 1)[0] + ':before-update' for image in previous}
    outdated = [identity for tag in saved.values() for identity in identities(tag)]
    for image, tag in saved.items():
        run('docker', 'tag', previous[image], tag)

    step = {'old': old, 'images': previous, 'outdated': outdated, 'stopped': False, 'copy': None}
    journal(state, step)
    tell('building')
    try:
        git('merge', '--quiet', '--ff-only', new)
        after = layout()  # also refuses a new version that needs a setting .env does not have
        if after['data'] != plan['data']:
            raise Failed('the new version would use another data folder')
        for name in after['built']:
            run('docker', 'compose', 'build', '--build-arg', f'SHNAS_SOURCE_REVISION={new}', name)
    except BaseException as error:
        go_back(state, step, wait)
        print('Nothing was changed; the previous version is still running.', file=sys.stderr)
        if isinstance(error, Failed):
            raise Failed(str(error), 'build-failed')
        raise

    folder = state / time.strftime('%Y%m%d-%H%M%S')
    folder.mkdir(mode=0o700)
    print('Switching over.', flush=True)
    tell('switching')
    stopped = time.monotonic()
    step['stopped'] = True
    journal(state, step)
    try:
        run('docker', 'compose', 'stop', *plan['ours'])
        copy_database(database, folder / 'shnas.db')
        step['copy'] = str(folder / 'shnas.db')
        journal(state, step)
        shutil.copy2(REPO / '.env', folder / 'env')
        (folder / 'env').chmod(0o600)
        (folder / 'version').write_text(old + '\n')
        start(after, wait)
    except BaseException as error:
        print(f'The new version did not start: {error}\nGoing back to the previous version.', file=sys.stderr, flush=True)
        go_back(state, step, wait)
        raise Failed(f'the previous version is running again; your files and settings are as before ({error})', 'rolled-back')
    journal(state, None)
    print(f'Updated to {new[:7]}; shNAS was away for {time.monotonic() - stopped:.0f} seconds.')
    drop(outdated, previous)
    for folder in sorted(path for path in state.iterdir() if (path / 'shnas.db').exists())[:-KEEP]:
        shutil.rmtree(folder)
    try:
        host_services()
    except Failed as error:
        print(f'note: run scripts/install_host_services.py again; {error}', file=sys.stderr)
    return True


@contextlib.contextmanager
def only_one(state, queue=False):
    try:
        state.mkdir(mode=0o700, parents=True, exist_ok=True)
        lock = open(state / 'update.lock', 'w')
    except PermissionError:
        raise Failed('run this with sudo')
    with lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | (0 if queue else fcntl.LOCK_NB))
        except BlockingIOError:
            raise Failed('an update is already running', 'busy')
        yield


class Desk:
    """Where the web page leaves a request and reads the result: `.updater` in the data folder.

    The server owns the data folder but not this one, and it may write only into `inbox`. Every
    file is opened relative to the checked folder, so a swapped folder or link leads nowhere.
    """
    FLAGS = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC

    def __init__(self, data):
        self.folder = os.open(data / '.updater', self.FLAGS)
        seen = os.fstat(self.folder)
        if seen.st_uid != os.geteuid() or seen.st_mode & 0o022:
            raise Failed('.updater in the data folder is not private')
        self.inbox = os.open('inbox', self.FLAGS, dir_fd=self.folder)

    def take(self):
        """The request, or None. It is removed first, so a bad one cannot come back."""
        try:
            file = os.open('request.json', os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC, dir_fd=self.inbox)
        except FileNotFoundError:
            return None
        except OSError:
            file = None
        try:
            regular = file is not None and stat.S_ISREG(os.fstat(file).st_mode)
            raw = os.read(file, 4096) if regular else b''
        finally:
            if file is not None:
                os.close(file)
        try:
            os.unlink('request.json', dir_fd=self.inbox)
        except IsADirectoryError:
            shutil.rmtree('request.json', dir_fd=self.inbox)
        try:
            value = json.loads(raw)
            if value['action'] == 'check' or value['action'] == 'apply' and re.fullmatch('[0-9a-f]{40}', value['revision']):
                return value
            if value['action'] == 'component' and re.fullmatch('[a-z]{1,20}', value['name']) and type(value['installed']) is bool:
                return value
        except (ValueError, TypeError, KeyError):
            pass
        return None

    def read(self, name='status.json'):
        try:
            with open(os.open(name, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=self.folder)) as file:
                return json.load(file)
        except (OSError, ValueError):
            return {}

    def write(self, file_name='status.json', /, **values):
        with contextlib.suppress(FileNotFoundError):
            os.unlink('status.new', dir_fd=self.folder)
        with open(os.open('status.new', os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o644, dir_fd=self.folder), 'w') as file:
            os.fchmod(file.fileno(), 0o644)
            json.dump({'v': 1, 'changed': int(time.time()), **values}, file, ensure_ascii=False)
        os.replace('status.new', file_name, src_dir_fd=self.folder, dst_dir_fd=self.folder)


def features():
    """`scripts/components.py`. It uses this very module, also when this one runs as a program."""
    sys.modules.setdefault('update', sys.modules[__name__])
    import components
    return components


def component(desk, request, state, wait):
    """Adds or removes a feature the App Center asked for; `scripts/components.py` knows how."""
    components = features()
    about, error = {'name': request['name'], 'installed': request['installed']}, None
    tell = lambda stage: desk.write('components.json', state=stage, **about)
    tell('preparing')
    try:
        if request['name'] not in components.ALL:
            raise Failed('this version does not know that feature')
        if recover(state, wait):
            raise Failed('an update that was cut off has been undone', 'rolled-back')
        components.change(request['name'], request['installed'], wait, tell=tell)
    except Failed as failure:
        error = failure
    except Exception as failure:  # the page has to say something, whatever went wrong
        traceback.print_exc()
        error = Failed(f'{type(failure).__name__}: {failure}')
    desk.write('components.json', state='idle', error={'code': error.code, 'detail': str(error)[-600:]} if error else None, **about)


def cut_off(desk, wait):
    """Finishes or gives up a feature change that died, by a power cut for example. Only the owner of
    the lock works on one, so whatever the file says is over. Nothing else could clear it."""
    left = desk.read('components.json')
    if left.get('state') not in ('preparing', 'switching'):
        return
    about, detail = {'name': left.get('name'), 'installed': left.get('installed')}, 'the work was cut off'
    if left['state'] == 'switching':
        try:
            components = features()
            components.settle(wait)
            if (about['name'] in components.chosen(components.parse((REPO / '.env').read_text()))) == about['installed']:
                detail = None
        except Exception as failure:  # an update button that works matters more
            traceback.print_exc()
            detail = f'{detail}: {failure}'
    desk.write('components.json', state='idle', error={'code': 'interrupted', 'detail': detail[-600:]} if detail else None, **about)


def agent(data, state, wait):
    desk = Desk(data)
    with only_one(state, queue=True):
        cut_off(desk, wait)
        request, last, error = desk.take() or {'action': 'check'}, desk.read(), None
        if request['action'] == 'component':
            component(desk, request, state, wait)
            return
        kept = {'updated': last.get('updated')}
        seen = {}
        if request['action'] == 'apply':  # the page would show nothing while this looks around
            desk.write(**{**last, 'state': 'building', 'error': None, 'changed': int(time.time())})
        try:
            if recover(state, wait):
                error = Failed('an update was cut off and undone', 'rolled-back')
            old, new, changes = newer()
            seen = {'current': old, 'current_date': git('log', '-1', '--format=%cs', old), 'latest': new,
                    'latest_date': git('log', '-1', '--format=%cs', new), 'count': len(changes), 'changes': [title[:200] for title in changes[:50]]}
            if request['action'] == 'apply' and not error:
                tell = lambda stage: desk.write(state=stage, **seen, **kept)
                if update(state, wait=wait, expected=request['revision'], tell=tell):
                    kept['updated'] = {'from': old, 'to': new, 'at': int(time.time())}
                    seen.update(current=new, current_date=seen['latest_date'], count=0, changes=[])
        except Failed as failure:
            error = error or failure
        except Exception as failure:  # the page has to say something, whatever went wrong
            traceback.print_exc()
            error = error or Failed(f'{type(failure).__name__}: {failure}')
        # A failed update stays on the page until the next request; a later daily check would hide it.
        failed = {'code': error.code, 'detail': str(error)[-600:], 'update': request['action'] == 'apply' or error.code == 'rolled-back'} if error else None
        if not error and request['action'] == 'check' and (last.get('error') or {}).get('update') and last.get('latest') == seen.get('latest'):
            failed = last['error']
        desk.write(state='idle', checked=int(time.time()), error=failed, **seen, **kept)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--check', action='store_true', help='only show what is new')
    p.add_argument('--force', action='store_true', help='update even while someone is uploading')
    p.add_argument('--agent', type=Path, metavar='DATA', help=argparse.SUPPRESS)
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
        if a.agent:
            agent(a.agent, a.state, a.wait)
            return
        with only_one(a.state):
            recover(a.state, a.wait)
            update(a.state, a.force, a.wait)
    except Failed as error:
        raise SystemExit(str(error))


if __name__ == '__main__':
    main()
