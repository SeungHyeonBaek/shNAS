#!/usr/bin/env python3
"""The SFTP container with the programs people use: sftp, scp, ssh, rclone, restic and rsync. As root, because
the server gets folders of the right owners. It starts one container from the service `sftp` of
compose.yaml, under another name and port, and removes it again.

    sudo python3 scripts/sftp_e2e.py --image shnas-rust:local
"""
import argparse, base64, contextlib, hashlib, json, os, re, shutil, socket, stat, subprocess, sys, tempfile, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
NAME = 'shnas-sftp-e2e'
SECRET = 'abcde-fghij-kmnpq-rstuv'
OTHER = 'vwxyz-23456-789ab-cdefg'


def run(*argv, **more):
    return subprocess.run(argv, **{'capture_output': True, 'text': True, 'timeout': 300, **more})


def freeport():
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--image', required=True)
    p.add_argument('--files', type=int, default=1000, help='how many small files to copy')
    p.add_argument('--without-programs', action='store_true', help='leave out rclone and restic')
    a = p.parse_args()
    if not a.without_programs and not (shutil.which('rclone') and shutil.which('restic')):
        raise SystemExit('install rclone and restic, or leave them out with --without-programs')
    if os.geteuid():
        raise SystemExit('run this as root')
    failed = []

    def check(name, ok, detail=''):
        print('ok  ' if ok else 'FAIL', name, '' if ok else str(detail)[-1500:], flush=True)
        failed.extend([] if ok else [name])

    def soon(done, seconds=6):
        until = time.monotonic() + seconds
        while not (result := done()) and time.monotonic() < until:
            time.sleep(.2)
        return result

    temp = Path(tempfile.mkdtemp(prefix='shnas-sftp-'))
    try:
        temp.chmod(0o755)
        data, control, status, keys = (temp / name for name in ('data', 'control', 'status', 'keys'))
        for folder, owner, mode in ((control, 1000, 0o770), (status, 0, 0o755), (keys, 0, 0o700), (data, 1000, 0o755)):
            folder.mkdir()
            os.chown(folder, owner, owner)
            folder.chmod(mode)
        for folder in ('shared', 'homes', 'homes/id-anna', 'homes/id-kim', 'teams', 'teams/t1', 'homes/id-anna/#recycle'):
            (data / folder).mkdir()
            os.chown(data / folder, 1000, 1000)
            (data / folder).chmod(0o700)
        (data / 'shared/for-all.txt').write_text('shared')
        old = data / 'homes/id-anna/#recycle/old.txt'
        old.write_text('deleted long ago')
        for path in (data / 'shared/for-all.txt', old):
            os.chown(path, 1000, 1000)
        os.utime(old, (1, 1))

        port = freeport()
        for name, kind in (('id', 'ed25519'), ('other', 'ed25519'), ('rsa', 'rsa')):
            assert run('ssh-keygen', '-q', '-t', kind, '-N', '', '-C', '', '-f', str(temp / name)).returncode == 0
        public = {name: ' '.join((temp / f'{name}.pub').read_text().split()[:2]) for name in ('id', 'other', 'rsa')}
        hashes = {secret: run('openssl', 'passwd', '-6', secret).stdout.strip() for secret in (SECRET, OTHER)}

        def folder(name, path, write=True, room=None):
            return {'name': name, 'path': path, 'write': write, 'room': room}

        def tell(on=True, keys=None, **changes):
            accounts = {'anna': (SECRET, True, [folder('home', 'homes/id-anna'), folder('shared', 'shared', False), folder('가족', 'teams/t1')]),
                        'kim': (SECRET, False, [folder('home', 'homes/id-kim')]), 'nas': (OTHER, True, [folder('home', 'homes/id-kim', False)])} | changes
            text = json.dumps({'v': 1, 'on': on, 'accounts': [
                {'name': name, 'password': hashes[one[0]] if one[0] else '', 'keys': (keys or {}).get(name, []), 'grant': {'keep_deleted': one[1], 'folders': one[2]}} for name, one in accounts.items() if one]})
            fresh = control / '.access.json.new'
            fresh.write_text(text)
            os.chown(fresh, 1000, 1000)
            fresh.chmod(0o640)
            fresh.replace(control / 'access.json')

        # The service as it is in compose.yaml, with other places around it.
        env = {key: value for key, value in os.environ.items() if not key.startswith(('NAS_', 'COMPOSE_'))} | {'COMPOSE_PROFILES': 'sftp'}
        whole = run('docker', 'compose', '--env-file', '.env.example', '-f', 'compose.yaml', 'config', '--format', 'json', cwd=REPO, env=env)
        assert whole.returncode == 0, whole.stderr
        service = json.loads(whole.stdout)['services']['sftp']
        for key in ('depends_on', 'profiles', 'labels'):
            service.pop(key, None)
        service.update(container_name=NAME, image=a.image, restart='no')
        service['environment']['NAS_SFTP_PORT'] = str(port)
        places = {'/shares/shared': data / 'shared', '/shares/homes': data / 'homes', '/shares/teams': data / 'teams',
                  '/run/shnas-sftp': control, '/run/shnas-sftp-status': status, '/var/lib/shnas-sftp': keys}
        assert {one['target'] for one in service['volumes']} == set(places), service['volumes']
        service['volumes'] = [{'type': 'bind', 'source': str(places[one['target']]), 'target': one['target'], 'read_only': one.get('read_only', False)} for one in service['volumes']]
        (temp / 'compose.json').write_text(json.dumps({'name': NAME, 'services': {'sftp': service}}))
        compose = ('docker', 'compose', '-f', str(temp / 'compose.json'))
        started = run(*compose, 'up', '-d')
        assert started.returncode == 0, started.stderr

        def told():
            with contextlib.suppress(OSError, ValueError):
                return json.loads((status / 'status.json').read_text())
            return {}

        def answers():
            with socket.socket() as probe:
                probe.settimeout(2)
                return probe.connect_ex(('127.0.0.1', port)) == 0

        def logs():
            done = run('docker', 'logs', NAME)
            return done.stdout + done.stderr

        check('it reports before anybody may sign in', soon(lambda: told().get('time'), 20), logs())
        check('and nothing listens yet', not told().get('listening') and not answers(), told())
        tell()
        check('with an account the port opens', soon(answers), (told(), logs()))
        check('the page learns of it', soon(lambda: told().get('listening'), 4), told())

        ask = temp / 'ask.sh'
        ask.write_text('#!/bin/sh\necho "$SFTP_TEST_SECRET"\n')
        ask.chmod(0o755)
        options = ['-o', 'StrictHostKeyChecking=no', '-o', f'UserKnownHostsFile={temp}/known', '-o', 'PreferredAuthentications=password',
                   '-o', 'NumberOfPasswordPrompts=1', '-o', 'LogLevel=ERROR', '-F', '/dev/null']

        def secret(value=SECRET):
            return {**os.environ, 'SSH_ASKPASS': str(ask), 'SSH_ASKPASS_REQUIRE': 'force', 'SFTP_TEST_SECRET': value}

        def sftp(commands, user='anna', password=SECRET):
            done = run('sftp', *options, '-o', 'BatchMode=no', '-P', str(port), '-b', '-', f'{user}@127.0.0.1', input=commands, env=secret(password))
            return done.returncode, done.stdout + done.stderr

        def ssh(*argv, user='anna', password=SECRET, **more):
            done = run('ssh', *options, '-p', str(port), *argv[:-1], f'{user}@127.0.0.1', *([argv[-1]] if argv and argv[-1] else []), env=secret(password), stdin=subprocess.DEVNULL, **more)
            return done.returncode, done.stdout + done.stderr

        # Who gets in.
        code, seen = sftp('pwd\nls -1 /\nls -l /shared\n')
        check('the start is the own folder, and beside it are the others', code == 0 and '/home' in seen and '가족' in seen and 'for-all.txt' in seen, seen)
        check('a wrong password opens nothing', sftp('ls\n', password=OTHER)[0] != 0)
        for user in ('root', '_root', '_nas', 'sshd', 'nobody', 'eve'):
            check(f'neither does the name {user}', sftp('ls\n', user=user)[0] != 0)
        check('somebody called nas gets in like everybody', sftp('ls\n', user='nas', password=OTHER)[0] == 0)
        prints = {base64.b64encode(hashlib.sha256(base64.b64decode(line.split()[2])).digest()).decode().rstrip('=')
                  for line in run('ssh-keyscan', '-p', str(port), '127.0.0.1').stdout.splitlines() if not line.startswith('#')}
        check('the fingerprints on the page are those of the server', len(prints) == 3 and prints == {one['sha256'] for one in told()['host_keys']}, (prints, told()))

        # Files and nothing else.
        for what in ('id', '', '/bin/sh', 'sftp-worker', 'scp -t /home', 'rsync --server . /home', 'shnas-sftp; id'):
            code, seen = ssh(what)
            answer = {'rsync': 'two colons', 'scp': 'Use a newer scp'}.get(what.split(' ')[0], 'SFTP and rsync only')
            check(f'no command: {what or "a shell"}', code == 1 and answer in seen and 'uid=' not in seen, (code, seen))
        code, seen = ssh('-tt', '')
        check('and no terminal', code != 0 and 'PTY allocation request failed' in seen, (code, seen))
        for how in (('-L', f'{freeport()}:127.0.0.1:{port}'), ('-D', str(freeport()))):
            local = int(how[1].split(':')[0])
            tunnel = subprocess.Popen(['ssh', *options, '-N', *how, '-p', str(port), 'anna@127.0.0.1'], env=secret(), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            time.sleep(1.5)
            data_back = b''
            with contextlib.suppress(OSError), socket.create_connection(('127.0.0.1', local), 3) as through:
                through.settimeout(3)
                if how[0] == '-D':
                    through.sendall(b'\x05\x01\x00')
                    through.recv(2)
                    through.sendall(b'\x05\x01\x00\x01\x7f\x00\x00\x01' + port.to_bytes(2, 'big'))
                data_back = through.recv(100)
            check(f'no way into the network with {how[0]}', b'SSH' not in data_back and not data_back.startswith(b'\x05\x00'), data_back)
            tunnel.terminate()
            tunnel.wait()
        code, seen = ssh('-N', '-o', 'ExitOnForwardFailure=yes', '-R', f'{freeport()}:127.0.0.1:{port}', '')
        check('nor back with -R', code != 0 and 'forwarding failed' in seen, (code, seen))

        # Files as they went.
        local = temp / 'local'
        local.mkdir()
        big = local / 'big.bin'
        big.write_bytes(os.urandom(1 << 20) * 200)
        same = lambda path: path.exists() and hashlib.sha256(path.read_bytes()).digest() == hashlib.sha256(big.read_bytes()).digest()
        home = data / 'homes/id-anna'
        before = time.monotonic()
        code, seen = sftp(f'put {big}\n')
        up = 200 / (time.monotonic() - before)
        before = time.monotonic()
        sftp(f'get big.bin {local}/back.bin\n')
        down = 200 / (time.monotonic() - before)
        check(f'200 MB go up ({up:.0f} MB/s) and come back ({down:.0f} MB/s)', code == 0 and same(home / 'big.bin') and same(local / 'back.bin'), seen)
        info = (home / 'big.bin').stat()
        check('they belong to the NAS and to nobody else', (info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)) == (1000, 1000, 0o660), info)
        with open(home / 'big.bin', 'r+b') as cut:
            cut.truncate(70_000_000)
        code, seen = sftp(f'reput {big}\n')
        check('a transfer that was cut off goes on', code == 0 and same(home / 'big.bin'), seen)
        done = run('scp', *options, '-P', str(port), str(big), 'anna@127.0.0.1:copy.bin', env=secret())
        check('scp works', done.returncode == 0 and same(home / 'copy.bin'), done.stderr)
        done = run('scp', '-O', *options, '-P', str(port), str(big), 'anna@127.0.0.1:no.bin', env=secret())
        check('an old scp is told why not', done.returncode != 0 and 'newer scp' in done.stderr, done.stderr)
        code, seen = sftp('mkdir 사진\nrename copy.bin 사진/copy.bin\nrm big.bin\nls -l 사진\n')
        check('move and delete', code == 0 and same(home / '사진/copy.bin') and same(home / '#recycle/big.bin') and not (home / 'big.bin').exists(), seen)
        check('what others share can only be read', sftp(f'put {ask} /shared/new\n')[0] != 0 and sftp('rm /shared/for-all.txt\n')[0] != 0 and (data / 'shared/for-all.txt').exists())
        check('nothing of others is in reach', sftp('ls /home/../../homes/id-kim\n')[0] != 0 and sftp('ls /etc\n')[0] != 0)
        check('what was deleted long ago is gone for good', soon(lambda: not old.exists(), 10))

        # rclone and restic, as the page explains them.
        config = {**os.environ, 'RCLONE_CONFIG': str(temp / 'rclone.conf'), 'RESTIC_PASSWORD': 'x', 'RESTIC_CACHE_DIR': str(temp / 'cache')}
        if not a.without_programs:
            def rclone(*argv, **more):
                done = run('rclone', *argv, env=config, **more)
                return done.returncode, done.stdout + done.stderr
            rclone('config', 'create', 'nas', 'sftp', 'host=127.0.0.1', f'port={port}', 'user=anna', 'shell_type=none')
            code, seen = rclone('config', 'password', 'nas', 'pass', SECRET)
            check('rclone knows the NAS', code == 0, seen)
            many = temp / 'many'
            for number in range(a.files):
                (many / str(number % 10)).mkdir(parents=True, exist_ok=True)
                (many / str(number % 10) / f'{number}.txt').write_bytes(os.urandom(4096))
            before = time.monotonic()
            code, seen = rclone('copy', str(many), 'nas:many', '--transfers', '8')
            took = time.monotonic() - before
            check(f'{a.files} small files with eight transfers ({a.files / took:.0f} files/s)', code == 0, seen)
            code, seen = rclone('check', str(many), 'nas:many', '--download')
            check('and all are the same', code == 0 and '0 differences' in seen, seen)
            shutil.rmtree(many / '3')
            code, seen = rclone('sync', str(many), 'nas:many')
            check('a sync deletes what is gone', code == 0 and not (home / 'many/3/3.txt').exists() and (home / '#recycle/many/3/3.txt').exists(), seen)
            code, seen = rclone('about', 'nas:')
            check('how much is free', code == 0 and 'Free' in seen, seen)
            rclone('config', 'create', 'kim', 'sftp', 'host=127.0.0.1', f'port={port}', 'user=kim', 'shell_type=none')
            rclone('config', 'password', 'kim', 'pass', SECRET)

            def restic(*argv):
                done = run('restic', '-r', 'rclone:kim:backup', *argv, env=config)
                return done.returncode, done.stdout + done.stderr
            steps = [('init',), ('backup', str(many)), ('backup', str(local)), ('forget', '--keep-last', '1', '--group-by', '', '--prune'), ('check', '--read-data')]
            results = [restic(*step) for step in steps]
            check('restic makes, tidies and checks its backups', all(code == 0 for code, _ in results), results)
            check('and what it tidied up is gone', not (data / 'homes/id-kim/#recycle').exists())
            code, seen = restic('restore', 'latest', '--target', str(temp / 'restored'))
            check('and gives them back', code == 0 and same(temp / 'restored' / big.relative_to('/')), seen)

        # Inside: who does what.
        def idle(user='anna', password=SECRET):
            session = subprocess.Popen(['sftp', *options, '-o', 'BatchMode=no', '-P', str(port), f'{user}@127.0.0.1'], env=secret(password),
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            session.stdin.write('pwd\n')
            session.stdin.flush()
            for line in session.stdout:
                if '/home' in line:
                    break
            return session

        def inside():
            """User id, seccomp mode, no-new-privileges, capabilities and program of every process."""
            text = run('docker', 'exec', NAME, 'sh', '-c', 'for p in /proc/[0-9]*; do cat $p/status $p/cmdline 2>/dev/null | tr "\\0" " "; echo; echo ====; done').stdout
            found = []
            for one in text.split('====\n'):
                field = dict(re.findall(r'^(Uid|Seccomp|NoNewPrivs|CapEff|CapBnd):\s+(\w+)', one, re.M))
                if field:
                    found.append((int(field['Uid']), int(field['Seccomp']), int(field['NoNewPrivs']), int(field['CapEff'], 16), one.strip().splitlines()[-1]))
            return found

        sessions = [idle() for _ in range(8)] + [idle('kim') for _ in range(4)]
        found = inside()
        workers = [one for one in found if 'sftp-worker' in one[4]]
        check('files are read by a confined process of the NAS', len(workers) == 12 and all((uid, mode, fixed, caps) == (1000, 2, 1, 0) for uid, mode, fixed, caps, _ in workers), found)
        people = {uid for uid, *_ in found if uid >= 100000}
        check('and people are somebody else, without any rights', len(people) == 2 and all(caps == 0 for uid, _, _, caps, _ in found if uid >= 100000), found)
        memory = run('docker', 'stats', '--no-stream', '--format', '{{.MemUsage}} {{.PIDs}}', NAME).stdout.strip()
        print(f'     12 sessions: {memory} processes', flush=True)

        # What was taken away ends at once.
        def connected(session):
            """The program sftp waits for the next command and does not say that its ssh is gone."""
            states = run('ps', '--ppid', str(session.pid), '-o', 'stat=').stdout.split()
            return session.poll() is None and any(not state.startswith('Z') for state in states)

        def ended(session, seconds=5):
            before = time.monotonic()
            return soon(lambda: not connected(session), seconds) and max(time.monotonic() - before, .01)
        anna, kim = sessions[0], sessions[8]
        check('both are connected', connected(anna) and connected(kim))
        tell(anna=(OTHER, True, [folder('home', 'homes/id-anna')]))
        took = ended(anna)
        check(f'a new password ends idle connections with the old one ({took and round(took, 1)} s)', took, inside())
        check('and only those', connected(kim))
        check('the old one opens nothing any more', sftp('ls\n')[0] != 0)
        check('the new one does', sftp('ls\n', password=OTHER)[0] == 0)
        writing = subprocess.Popen(['sftp', '-l', '80000', *options, '-o', 'BatchMode=no', '-P', str(port), '-b', '-', 'kim@127.0.0.1'], env=secret(),
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        writing.stdin.write(f'put {big}\n')
        writing.stdin.close()
        writing.stdin = None
        check('an upload is running', soon(lambda: (data / 'homes/id-kim/big.bin').exists()))
        tell(kim=None)
        check('it ends when the account goes', ended(writing) and ended(kim), inside())
        tell()
        session = soon(lambda: sftp('ls\n')[0] == 0) and idle()
        check('a new session is there', connected(session))
        tell(anna=(SECRET, True, [folder('home', 'homes/id-anna', write=False), folder('shared', 'shared', False), folder('가족', 'teams/t1')]))
        check('so does a session when a folder can only be read from now on', ended(session))
        code, seen = sftp(f'put {ask} new\n')
        check('and then nothing can be written', code != 0 and not (home / 'new').exists(), seen)
        tell(anna=(SECRET, True, [folder('home', 'homes/id-anna', room=1 << 20)]))
        time.sleep(2)
        code, seen = sftp(f'put {big} large\n')
        check('a full folder says so', code != 0 and (home / 'large').stat().st_size <= 1 << 20, seen)
        session = idle()
        tell(anna=(SECRET, True, [folder('home', 'homes/id-anna', room=1 << 30)]))
        time.sleep(2)
        out, _ = session.communicate(f'put {big} large\nquit\n', timeout=60)
        check('and an open session learns when there is room again', same(home / 'large'), out)
        for session in sessions:
            session.kill()
            session.communicate()

        # Keys, beside a password and instead of one.
        def key(*names, user='anna', **more):
            argv = ['sftp', *options[:4], '-o', 'PreferredAuthentications=publickey', '-o', 'IdentitiesOnly=yes', '-o', 'BatchMode=yes', '-o', 'LogLevel=ERROR', '-F', '/dev/null',
                    *(part for name in names for part in ('-i', str(temp / name))), '-P', str(port)]
            if more:
                return subprocess.Popen([*argv, f'{user}@127.0.0.1'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            done = run(*argv, '-b', '-', f'{user}@127.0.0.1', input='pwd\n')
            return done.returncode, done.stdout + done.stderr
        own = [folder('home', 'homes/id-anna')]
        tell(anna=(SECRET, True, own))
        check('no key opens an account that has none', key('id')[0] != 0)
        both = idle()
        tell(anna=(SECRET, True, own), keys={'anna': [public['id'], public['rsa']]})
        check('a key opens it', soon(lambda: key('id')[0] == 0), logs()[-800:])
        check('so does an RSA key', key('rsa')[0] == 0)
        check('another key does not, nor the right one for somebody else', key('other')[0] != 0 and key('id', user='kim')[0] != 0)
        check('one key more ends nothing', connected(both))
        check('and the password still works', sftp('ls\n')[0] == 0)
        many = []
        for number in range(8):
            run('ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(temp / f'many{number}'))
            many.append(f'many{number}')
        check('many keys on a device do not lock it out', key(*many, 'id')[0] == 0)
        done = run('ssh', *options[:4], '-o', 'IdentitiesOnly=yes', '-o', 'BatchMode=yes', '-F', '/dev/null', '-i', str(temp / 'id'), '-p', str(port), 'anna@127.0.0.1', 'id', stdin=subprocess.DEVNULL)
        check('a key opens no shell either', done.returncode == 1 and 'SFTP and rsync only' in done.stdout + done.stderr, done)
        by_key = key('id', open=True)
        by_key.stdin.write('pwd\n')
        by_key.stdin.flush()
        check('a session with a key', any('/home' in line for line in by_key.stdout) and connected(by_key))
        tell(anna=('', True, own), keys={'anna': [public['rsa']]})
        check('it ends when the key is taken back', ended(by_key) and ended(both), inside())
        check('that key opens nothing any more, the other does', key('id')[0] != 0 and key('rsa')[0] == 0)
        check('without a password none fits', all(sftp('ls\n', password=word)[0] != 0 for word in (SECRET, '*', '')))
        for session in (by_key, both):
            session.kill()
            session.communicate()
        files = run('docker', 'exec', NAME, 'sh', '-c', 'stat -c "%n %u %a" /etc/ssh/keys/*').stdout
        check('the keys belong to root, a file for each account', files.split('\n')[:-1] == [f'/etc/ssh/keys/{name} 0 644' for name in ('anna', 'kim', 'nas')], files)
        tell()

        # rsync, over the same connection.
        def rsync(*argv, password=SECRET, **more):
            done = run('rsync', '-e', ' '.join(['ssh', *options, '-p', str(port)]), *argv, env=secret(password), **more)
            return done.returncode, done.stdout + done.stderr
        anna, kim = 'anna@127.0.0.1::', 'kim@127.0.0.1::'
        check('rsync is offered', told().get('rsync') == 'ready', told())
        soon(lambda: rsync(anna)[0] == 0)
        code, seen = rsync(anna)
        check('it lists the folders', code == 0 and [line.split()[0] for line in seen.splitlines()] == ['home', 'shared', '가족'], seen)
        tree = temp / 'tree'
        (tree / '사진 2026').mkdir(parents=True)
        (tree / '사진 2026/바다.txt').write_text('sea')
        (tree / 'run').write_text('#!/bin/sh\n')
        os.chown(tree / 'run', 5, 6)
        (tree / 'run').chmod(0o4755)  # after the owner, which takes this mark away
        os.link(tree / 'run', tree / 'same')
        (tree / 'link').symlink_to('/etc/passwd')
        os.mkfifo(tree / 'pipe')
        code, seen = rsync('-a', f'{tree}/', f'{anna}home/new/')
        check('at the top of a folder nothing new is made', code != 0 and not (home / 'new').exists(), seen)
        for folder_there in (home / 'r', data / 'homes/id-kim/mirror'):
            folder_there.mkdir()
            os.chown(folder_there, 1000, 1000)
        code, seen = rsync('-aH', f'{tree}/', f'{anna}home/r/one/')
        check('a folder goes up', code == 0 and (home / 'r/one/사진 2026/바다.txt').read_text() == 'sea', seen)
        kinds = [entry for entry in (home / 'r').rglob('*') if not (entry.is_dir() or entry.is_file()) or entry.is_symlink()]
        info = (home / 'r/one/run').stat()
        check('there it is only files, and they belong to the NAS', not kinds and (info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)) == (1000, 1000, 0o755), (kinds, info))
        code, seen = rsync('-aH', f'{anna}home/r/one/', f'{temp}/returned/')
        back = temp / 'returned'
        info = (back / 'run').lstat()
        check('and it comes back with links, owners and rights', code == 0 and os.readlink(back / 'link') == '/etc/passwd' and stat.S_ISFIFO((back / 'pipe').lstat().st_mode)
              and (info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode), info.st_nlink) == (5, 6, 0o4755, 2), (seen, info))
        code, seen = rsync('-aH', '--stats', f'{tree}/', f'{anna}home/r/one/')
        check('the second time nothing is sent', code == 0 and 'files transferred: 0' in seen, seen)
        # Owner and rights that need no note, after others that did.
        plain = temp / 'plain'
        plain.mkdir()
        (plain / 'a').write_text('a')
        os.chown(plain / 'a', 1000, 1000)
        results = []
        for mode in (0o444, 0o644):
            (plain / 'a').chmod(mode)
            results.append(rsync('-a', f'{plain}/', f'{anna}home/r/plain/'))
        code, seen = rsync('-a', f'{anna}home/r/plain/', f'{temp}/plain-back/')
        check('rights can change again and again', all(code == 0 for code, _ in results) and stat.S_IMODE((temp / 'plain-back/a').stat().st_mode) == 0o644, (results, seen))
        (temp / 'names').write_text('사진 2026/바다.txt\n')
        code, seen = rsync('-a', f'--files-from={temp}/names', f'{anna}home/r/one/', f'{temp}/chosen/')
        check('a list of files works in both directions', code == 0 and (temp / 'chosen/사진 2026/바다.txt').exists() and rsync('-aR', f'{tree}/./사진 2026', f'{anna}home/r/three/')[0] == 0 and (home / 'r/three/사진 2026/바다.txt').exists(), seen)
        code, seen = rsync('-aH', '--link-dest=../one', f'{tree}/', f'{anna}home/r/two/')
        check('a second generation takes no space', code == 0 and (home / 'r/two/run').stat().st_ino == (home / 'r/one/run').stat().st_ino, seen)
        begin = time.monotonic()
        code, seen = rsync('-a', str(big), f'{anna}home/r/big')
        up = 200 / (time.monotonic() - begin)
        begin = time.monotonic()
        back_code, _ = rsync('-a', f'{anna}home/r/big', str(temp / 'big-back'))
        down = 200 / (time.monotonic() - begin)
        check(f'rsync: 200 MB go up ({up:.0f} MB/s) and come back ({down:.0f} MB/s)', code == back_code == 0 and same(home / 'r/big') and same(temp / 'big-back'), seen)
        # Refused every time. That it says why gets lost now and then (3 of 100): rsync ends before it has read the line.
        tries = [rsync('-a', str(tree / 'run'), f'{anna}shared/for-all.txt') for _ in range(4)]
        check('what others share can only be read here too', all(code for code, _ in tries) and any('read only' in seen for _, seen in tries) and (data / 'shared/for-all.txt').read_text() == 'shared' and rsync('-a', f'{anna}shared/for-all.txt', str(temp / 'got'))[0] == 0, tries)
        code, seen = rsync('-a', '--delete', f'{tree}/', f'{anna}home/r/one/')
        check('nothing is deleted for good where deleted files are kept', code != 0 and 'refuse' in seen, seen)
        (data / 'homes/id-kim/.versions').mkdir()
        (data / 'homes/id-kim/.versions/keep').write_text('kept')
        (data / 'homes/id-kim/mirror/old').write_text('old')
        run('chown', '-R', '1000:1000', str(data / 'homes/id-kim'))
        code, seen = rsync('-a', '--delete', f'{tree}/', f'{kim}home/mirror/')
        check('a login for backups may delete', code == 0 and not (data / 'homes/id-kim/mirror/old').exists() and (data / 'homes/id-kim/mirror/run').exists(), seen)
        rsync('-a', '--delete', '--delete-excluded', '--force', f'{tree}/', f'{kim}home/')
        check('but not what is hidden', (data / 'homes/id-kim/.versions/keep').read_text() == 'kept')

        # Into what is hidden, out of the folder, and with options that are not for clients.
        for name in ('.versions', '.trash'):
            (home / name / 'v').mkdir(parents=True, exist_ok=True)
            (home / name / 'keep').write_text('secret')
            os.utime(home / name / 'keep', (1000000000, 1000000000))
        run('chown', '-R', '1000:1000', str(home))
        evil = temp / 'evil'
        (evil / '.versions').mkdir(parents=True)
        (evil / '.versions/keep').write_text('evil')
        one = str(tree / '사진 2026/바다.txt')
        # What a hidden file looks like from outside: name, size and time, but not what is in it.
        guess = temp / 'guess'
        for name in ('keep', '.versions/keep'):
            (guess / name).parent.mkdir(parents=True, exist_ok=True)
            (guess / name).write_text('SECRET')
            os.utime(guess / name, (1000000000, 1000000000))
        rsync('-a', f'{evil}/', f'{anna}home/r/')
        (evil / '.versions/keep').write_text('evil again')

        def untouched():
            return all(sorted(str(entry.relative_to(home / name)) for entry in (home / name).rglob('*')) == ['keep', 'v'] and (home / name / 'keep').read_text() == 'secret' for name in ('.versions', '.trash'))
        tries = [['-a', one, f'{anna}home/{place}'] for place in ('.versions/x', '.versions/', '.versions/keep', '.versions/v', './.versions//x', 'r/../.versions/x', '.trash/x')]
        tries += [['-a', f'{tree}/', f'{anna}home/{place}'] for place in ('.versions/', 'r/../.versions/', '.versions/v')]
        tries += [['-a', '-b', f'--backup-dir={place}', one, f'{anna}home/r/'] for place in ('.versions', '../.versions', '/.versions')]
        tries += [['-a', '--partial-dir=/.versions', one, f'{anna}home/r/'], ['-a', '--inplace', '--append', one, f'{anna}home/.versions/keep'], ['-a', '--mkpath', one, f'{anna}home/.versions/new/x'],
                  ['-aR', f'{evil}/./.versions/keep', f'{anna}home/'], ['-a', f'{evil}/', f'{anna}home/'], ['-a', '--link-dest=/.versions', f'{evil}/.versions/keep', f'{anna}home/r/'],
                  ['-a', '--delete', '--delete-excluded', f'{evil}/', f'{anna}home/'], ['-a', '--filter=!', f'{evil}/', f'{anna}home/']]
        tries += [['-a', '-b', f'--backup-dir={place}', f'{evil}/', f'{anna}home/r/'] for place in ('/', '..', '/.versions', '../.versions')]
        tries += [['-a', '-b', '--suffix=ersions', '--backup-dir=/', f'{evil}/', f'{anna}home/r/'], ['-a', '--partial-dir=../.versions', one, f'{anna}home/r/'], ['-a', '--no-whole-file', '--inplace', f'{guess}/', f'{anna}home/']]
        tries += [['-a', *more, f'--{kind}-dest={place}', f'{guess}/', f'{anna}home/r/{kind}/'] for kind in ('link', 'copy', 'compare') for place in ('/', '../..', '/.versions', '../../.versions') for more in ([], ['--size-only'])]
        reached = [argv for argv in tries if rsync(*argv) and not untouched()]
        check(f'{len(tries)} ways to write into what is hidden', not reached, reached)
        (temp / 'names').write_text('.versions/keep\n')
        taken = [str(entry) for entry in home.rglob('*') if entry.is_file() and entry.relative_to(home).parts[0] not in ('.versions', '.trash') and entry.stat().st_size == 6 and entry.read_text() == 'secret']
        check('nor to bring it to where it can be read', not taken, taken)
        out = temp / 'out'
        for argv in [['-a', f'{anna}home/{place}', str(out)] for place in ('.versions/keep', '.versions/', 'r/../.versions/', './.trash', '')] + [['-a', '--filter=!', f'{anna}home/', str(out)], ['-a', f'--files-from={temp}/names', f'{anna}home/', str(out)]]:
            rsync(*argv)
        check('and none to read it', out.exists() and not [entry for entry in out.rglob('*') if 'secret' == (entry.read_text(errors='ignore') if entry.is_file() and entry.stat().st_size < 100 else '')])
        rsync('-a', one, f'{anna}home/../id-kim/x')
        rsync('-a', f'{anna}home/../id-kim/', str(temp / 'other'))
        check('nor a way to somebody else', not (data / 'homes/id-kim/x').exists() and not (temp / 'other/run').exists())
        for argv in (['-aA'], ['-aX'], ['-a', '--remove-source-files'], ['-a', '-M--fake-super'], ['-a', '-M--log-file=/tmp/x'], ['-a', '--copy-devices'], ['-a', '--write-devices'], ['-a', '--temp-dir=/tmp'], ['-a', '--compare-dest=/r/one'], ['-a', '--partial-dir=/r']):
            code, seen = rsync(*argv, *([one, f'{anna}home/r/'] if argv[-1] not in ('--remove-source-files', '--copy-devices') else [f'{anna}home/r/big', str(temp / 'gone')]))
            check(f'refused: {argv[-1]}', code != 0 and (home / 'r/big').exists(), seen)
        code, seen = rsync('-a', one, 'anna@127.0.0.1:home/')
        check('one colon is explained', code != 0 and 'two colons' in seen, seen)
        code, seen = rsync('--rsync-path=touch /shares/homes/id-anna/bad; rsync', '-a', one, f'{anna}home/r/')
        check('and no other command is run', code != 0 and not (home / 'bad').exists(), seen)

        def going(*argv):
            return subprocess.Popen(['rsync', '-e', ' '.join(['ssh', *options, '-p', str(port)]), '--bwlimit=20000', *argv], env=secret(), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        writing = going('-a', str(big), f'{anna}home/r/slow')
        check('rsync is confined as well', soon(lambda: len([one for one in inside() if '--config=' in one[4]]) >= 2)
              and all(one[:4] == (1000, 2, 1, 0) for one in inside() if '--config=' in one[4]), inside())
        tell(anna=(OTHER, True, own))
        begin = time.monotonic()
        out, _ = writing.communicate(timeout=20)
        check(f'it ends with the password it came with ({time.monotonic() - begin:.1f} s)', writing.returncode != 0 and time.monotonic() - begin < 7, out)
        check('and leaves nothing half written', soon(lambda: not [*(home / 'r').glob('.slow.*'), *(home / 'r').glob('slow')]), list((home / 'r').glob('.slow.*')))
        tell(anna=(SECRET, True, [folder('home', 'homes/id-anna', room=30 << 20)]))
        time.sleep(2)
        out, _ = going('-a', str(big), f'{anna}home/r/slow').communicate(timeout=30)
        left = [*(home / 'r').glob('.slow.*'), *(home / 'r').glob('slow')]
        check('a folder that becomes full stops it', 'This folder is full.' in out and not left, (out, left))
        again = going('-a', '--inplace', '--ignore-times', '--whole-file', str(big), f'{anna}home/r/big')
        out, _ = again.communicate(timeout=60)
        check('but not what only replaces something', again.returncode == 0 and same(home / 'r/big'), out)
        tell(anna=(SECRET, True, [folder('home', 'homes/id-anna', room=0)]))
        time.sleep(2)
        code, seen = rsync('-a', one, f'{anna}home/r/late')
        check('and a full one takes nothing', code != 0 and 'Full, and only to be read' in seen and rsync('-a', f'{anna}home/r/big', str(temp / 'big-again'))[0] == 0, seen)
        check('its settings are gone with the session', soon(lambda: 'conf' not in run('docker', 'exec', NAME, 'ls', '/run/sftp').stdout), run('docker', 'exec', NAME, 'ls', '/run/sftp').stdout)
        for name in ('.versions', '.trash'):
            shutil.rmtree(home / name)
        tell()
        check('after all of them nobody is left behind', soon(lambda: not [one for one in inside() if one[0] >= 1000], 8), inside())

        # Strangers.
        crowd = []
        for _ in range(40):
            one = socket.create_connection(('127.0.0.1', port), 3)
            one.settimeout(3)
            crowd.append(one)
        greeted = 0
        for one in crowd:
            with contextlib.suppress(OSError):
                greeted += one.recv(20).startswith(b'SSH')
        check('one address does not take all the places', greeted == 16, greeted)
        for one in crowd:
            one.close()
        check('and the places come back', soon(lambda: sftp('ls\n')[0] == 0, 8))
        for noise in (b'GET / HTTP/1.1\r\n\r\n', b'\x00' * 500, os.urandom(4000)):
            with contextlib.suppress(OSError), socket.create_connection(('127.0.0.1', port), 3) as one:
                one.sendall(noise)
        check('noise changes nothing', sftp('ls\n')[0] == 0)

        run('docker', 'restart', NAME)
        check('it comes back as the same server', soon(answers, 20) and prints == {one['sha256'] for one in told()['host_keys']} and sftp('ls\n')[0] == 0, logs())
        check('its health is told', run('docker', 'exec', NAME, 'shnas', 'sftp-healthcheck').returncode == 0)
        (control / 'access.json').write_text('{"v":1,"on":true,"accounts":"all"}')
        check('a file it does not understand closes it', soon(lambda: not answers()))
        tell()
        soon(answers)
        tell(on=False)
        check('turned off, nobody is answered', soon(lambda: not answers()))
        noise = [line for line in logs().splitlines() if 'panicked' in line or 'Unsupported option' in line or 'Deprecated option' in line or 'a session failed' in line]
        check('and nothing went wrong inside', not noise, noise[:5])
        if failed:
            print(logs()[-6000:])
    finally:
        run('docker', 'rm', '-f', NAME)
        shutil.rmtree(temp, ignore_errors=True)
    raise SystemExit(f'failed: {failed}' if failed else 0)


if __name__ == '__main__':
    main()
