#!/usr/bin/env python3
"""What a new owner does, on a clean machine, with nothing replaced by a stand-in:

install as the README says, sign in, turn on two-step sign-in, store a file, install the host
services, press the update button, get the old version back when the new one is broken, and
bring everything back on an empty server after the first one is lost.

It starts real `shnas-*` containers and installs system services. It therefore runs only on a
throwaway GitHub-hosted runner without any container, and there is no option to change that.
"""
import hashlib, json, os, re, subprocess, sys, tempfile, threading, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
UPDATE = '/api/v2/admin/system-update'
URL = 'http://127.0.0.1:8080'
CHECKS = []


def refuse_real_machines():
    if os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted':
        raise SystemExit('this changes the whole machine, so it runs only on a GitHub-hosted runner')
    if subprocess.run(['docker', 'ps', '-aq'], capture_output=True, text=True, check=True).stdout.strip() or Path('/etc/shnas').exists():
        raise SystemExit('this machine is already in use')


def check(name, ok, detail=''):
    assert ok, f'{name}: {detail}'
    CHECKS.append(name)
    print(f'ok   {name}', flush=True)


def run(*argv, cwd=None):
    print('$', ' '.join(map(str, argv)), flush=True)
    done = subprocess.run(argv, cwd=cwd, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert done.returncode == 0, (done.stdout + done.stderr)[-4000:]
    return done.stdout.strip()


def main():
    refuse_real_machines()
    sys.path.insert(0, str(REPO / 'scripts'))
    from r205_foundation_http import Client
    from r210_security_http import code

    # Not /tmp: the host services have a private one and would not find the folder.
    base = Path(tempfile.mkdtemp(prefix='shnas-install-', dir=Path.home()))
    upstream, nas = base / 'upstream', base / 'nas'

    def publish(title, path, change):
        file = upstream / path
        before = file.read_text()
        after = change(before)
        assert after != before, f'{path} no longer has what this test changes'
        file.write_text(after)
        run('git', '-c', 'user.name=t', '-c', 'user.email=t@example.com', 'commit', '-qam', title, cwd=upstream)
        return run('git', 'rev-parse', 'HEAD', cwd=upstream)

    def services():
        rows = [json.loads(line) for line in run('docker', 'compose', 'ps', '-a', '--format', 'json', cwd=nas).splitlines()]
        return {row['Service']: row['State'] for row in rows}

    # The checkout under test plays the published version; later versions are commits on top.
    run('git', 'init', '-q', '-b', 'master', str(upstream))
    run('sh', '-c', 'git -C "$0" archive HEAD | tar -x -C "$1"', str(REPO), str(upstream))
    run('git', 'add', '-A', cwd=upstream)
    first = publish('first version', 'README.md', lambda text: text + '\n')
    run('git', 'clone', '-q', str(upstream), str(nas))

    started = time.monotonic()
    # Not printed through run(): it shows the first password.
    # Some runners come with a program of GitHub on port 443. The installer rightly refuses the home network
    # there, so everything else is checked with an install for this computer; most runners do not have it.
    taken = [line for line in run('sudo', 'ss', '-Hltnp').splitlines() if re.search(r':443\s.*"outbound-proxy"', line)]
    if taken:
        refused = subprocess.run(['./install.sh', '--yes'], cwd=nas, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        check('a port in use is named before anything is installed', refused.returncode and 'uses port 443' in refused.stdout and not (nas / '.env').exists(), refused.stdout[-2000:])
        print('NOTE port 443 belongs to the runner: the address for the home network is not checked in this run', flush=True)
    done = subprocess.run(['./install.sh', '--yes', *['--local'] * bool(taken)], cwd=nas, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    shown = done.stdout
    if done.returncode:
        print('listening:', run('sudo', 'ss', '-Hltnp'), sep='\n')
    assert done.returncode == 0, re.sub(r'(password +)\S+', r'\1***', shown)[-4000:]
    home = URL if taken else re.search(r'^  (https://[\d.]+)$', shown, re.M)[1]
    print(f'     installed in {time.monotonic() - started:.0f} s', flush=True)

    boss = Client(URL)

    def ready():
        try:
            return boss.request('GET', '/api/health')[0] == 200
        except OSError:
            return False

    for _ in range(120):
        if ready():
            break
        time.sleep(1)
    check('the page opens after the documented step', ready(), services())
    seen = subprocess.run(['curl', '-ks', '-m', '10', home], capture_output=True).stdout
    check('and at the address for the other devices at home', b'loginForm' in seen, home)
    time.sleep(10)
    check('every service stays up', set(services().values()) == {'running'}, services())
    optional = {part['service'] for part in json.loads((nas / 'rust/src/components.json').read_text())}
    check('a new NAS is light', not optional & set(services()), services())

    user, password = (re.search(rf'^  {name} +(\S+)$', shown, re.M)[1] for name in ('user', 'password'))

    def sign_in(secret):
        status, body = boss.request('POST', '/api/v2/login', {'username': user, 'password': secret})
        assert status == 200, (status, (body or {}).get('error'))
        boss.csrf = body['csrf']

    sign_in(password)
    mine = 'a password for this throwaway machine 2026'
    status, body = boss.request('POST', '/api/v2/me/password', {'v': 1, 'current_password': password, 'new_password': mine})
    check('the first password is replaced', status == 200, (status, (body or {}).get('error')))
    sign_in(mine)
    status, body = boss.request('GET', UPDATE)
    check('admin settings wait for two-step sign-in', status == 403 and body['error']['code'] == 'admin-mfa-required', status)
    status, body = boss.request('POST', '/api/v2/security/reauth', {'v': 1, 'purpose': 'totp-enroll', 'current_password': mine})
    assert status == 200, (status, body)
    status, enrollment = boss.request('POST', '/api/v2/security/totp/enroll', {'step_up_token': body['step_up_token']})
    assert status == 200, status
    status, body = boss.request('POST', '/api/v2/security/totp/confirm', {'enrollment_id': enrollment['enrollment_id'], 'code': code(enrollment['secret'])})
    check('two-step sign-in is turned on', status == 200 and body['recovery_codes'], status)

    photo = os.urandom(1024 * 1024)
    status, body = boss.request('PUT', '/api/v2/files/upload?scope=home&path=&name=photo.bin', data=photo)
    check('a file is stored', status == 201, (status, body))

    def intact():
        with boss.opener.open(f'{URL}/api/v2/files/download?scope=home&path=photo.bin', timeout=30) as reply:
            return hashlib.sha256(reply.read()).digest() == hashlib.sha256(photo).digest()

    check('and comes back unchanged', intact())

    # Without a scanner a link leads to nothing. Then features are added, as the App Center does it.
    status, body = boss.request('POST', '/api/v2/shares', {'v': 1, 'scope': 'home', 'path': 'photo.bin', 'expires_in': 86400})
    assert status == 201, (status, body)
    link = home + body['url']
    seen = subprocess.run(['curl', '-ks', '-m', '20', link], capture_output=True).stdout
    check('without the scanner a share link hands out nothing', photo[:4096] not in seen, len(seen))
    for name in ('antivirus', 'nfs', 'sftp', 'smb'):
        before = time.monotonic()
        run('sudo', 'python3', 'scripts/components.py', 'add', name, cwd=nas)
        print(f'     {name} added in {time.monotonic() - before:.0f} s', flush=True)
    now = services()
    check('features are added one by one', set(now.values()) == {'running'} and optional & set(now) == {'clamav', 'nfs', 'sftp', 'samba'}, now)
    check('and the files are still there', ready() and intact())
    # The scanner fetches its list first; nothing unscanned is handed out until then.
    seen, until = b'', time.monotonic() + 600
    while seen != photo and time.monotonic() < until:
        time.sleep(3)
        seen = subprocess.run(['curl', '-ks', '-m', '20', link], capture_output=True).stdout
    check('a share link hands out the file once it is scanned', seen == photo, seen[:300])

    # The network drive: off at first, then the same files under a password of its own.
    drive = '/api/v2/me/network-drive'

    def smb(password, command):
        # smbclient reports a refused connection on stderr.
        return subprocess.run(['docker', 'run', '--rm', '--network', 'host', 'e2e-smbclient', 'smbclient', '-m', 'SMB3', f'//127.0.0.1/{user}',
                               '-U', f'{user}%{password}', '-c', command], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60).stdout

    subprocess.run(['docker', 'build', '-q', '-t', 'e2e-smbclient', '-'], input='FROM alpine:3.24\nRUN apk add --no-cache samba-client\n', text=True, capture_output=True, check=True)
    seen = smb('x', 'ls')
    check('no network drive before it is turned on', 'NT_STATUS_CONNECTION_REFUSED' in seen, seen)
    status, body = boss.request('POST', '/api/v2/admin/features', {'name': 'network_drive', 'enabled': True})
    check('the network drive is turned on', status == 200, (status, body))
    time.sleep(31 - time.time() % 30)  # a code works once
    status, body = boss.request('POST', '/api/v2/security/reauth', {'v': 1, 'purpose': 'network-drive-password', 'method': 'totp', 'code': code(enrollment['secret'])})
    assert status == 200, (status, body)
    status, body = boss.request('POST', drive, {'step_up_token': body['step_up_token']})
    check('a password for it is made', status == 200 and body['username'] == user, status)
    secret, until = body['password'], time.monotonic() + 40
    while 'photo.bin' not in (seen := smb(secret, 'ls')) and time.monotonic() < until:
        time.sleep(1)
    check('the file of the web page is there', 'photo.bin' in seen, seen)
    smb(secret, 'put /etc/hostname from-smb.txt')
    status, body = boss.request('GET', '/api/v2/files/list?scope=home&path=')
    check('and the other way round', 'from-smb.txt' in json.dumps(body), status)
    status, body = boss.request('GET', drive)
    check('the page knows the address and the service', status == 200 and body['running'] and body['addresses'], body)
    boss.request('POST', drive, {'revoke': True})
    time.sleep(5)
    check('without the password nobody gets in', 'photo.bin' not in smb(secret, 'ls'))

    # The same for SFTP, whose volumes and keys are new as well.
    drive = '/api/v2/me/sftp'
    status, body = boss.request('POST', '/api/v2/admin/features', {'name': 'sftp', 'enabled': True})
    check('SFTP is turned on', status == 200, (status, body))
    time.sleep(31 - time.time() % 30)
    status, body = boss.request('POST', '/api/v2/security/reauth', {'v': 1, 'purpose': 'sftp-login', 'method': 'totp', 'code': code(enrollment['secret'])})
    assert status == 200, (status, body)
    status, body = boss.request('POST', drive, {'step_up_token': body['step_up_token'], 'keep_deleted': True})
    check('a password for it is made', status == 200 and body['password'], status)
    ask = base / 'ask.sh'
    ask.write_text('#!/bin/sh\necho "$SFTP_TEST_SECRET"\n')
    ask.chmod(0o755)
    env = {**os.environ, 'SSH_ASKPASS': str(ask), 'SSH_ASKPASS_REQUIRE': 'force', 'SFTP_TEST_SECRET': body['password']}

    def sftp(commands):
        done = subprocess.run(['sftp', '-F', '/dev/null', '-o', 'StrictHostKeyChecking=no', '-o', 'UserKnownHostsFile=/dev/null', '-o', 'PreferredAuthentications=password',
                               '-o', 'NumberOfPasswordPrompts=1', '-o', 'BatchMode=no', '-P', '2222', '-b', '-', f'{user}@127.0.0.1'],
                              input=commands, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60)
        return done.stdout

    until = time.monotonic() + 40
    while 'photo.bin' not in (seen := sftp('ls -1\n')) and time.monotonic() < until:
        time.sleep(1)
    check('the file of the web page is there', 'photo.bin' in seen, seen)
    sftp('put /etc/hostname from-sftp.txt\n')
    status, body = boss.request('GET', '/api/v2/files/list?scope=home&path=')
    check('and the other way round', 'from-sftp.txt' in json.dumps(body), status)
    status, body = boss.request('GET', drive)
    check('the page knows the server and its keys', status == 200 and body['running'] and body['listening'] and len(body['host_keys']) == 3, body)
    boss.request('POST', drive, {'revoke': True})
    time.sleep(5)
    check('without the password nobody gets in', 'photo.bin' not in sftp('ls -1\n'))

    # The service that reads every file and holds the backup keys asks for the few things it needs.
    controller = ('docker', 'compose', 'exec', '-T', 'maintenance-controller')
    check('the maintenance service cannot reach Docker itself', run(*controller, 'sh', '-c', 'test -e /var/run/docker.sock && echo yes || echo no', cwd=nas) == 'no')
    run(*controller, 'shnas', 'emergency-readonly', 'on', cwd=nas)
    check('read-only mode also stops SMB, NFS and SFTP', services()['samba'] == services()['nfs'] == services()['sftp'] == 'exited', services())
    run(*controller, 'shnas', 'emergency-readonly', 'off', cwd=nas)
    check('and starts them again', services()['samba'] == services()['nfs'] == services()['sftp'] == 'running', services())

    def settle(wanted, minutes):
        """Wait like the page does, also while the server is away."""
        until, last, quiet = time.monotonic() + minutes * 60, {}, 0
        while time.monotonic() < until:
            try:
                status, body = boss.request('GET', UPDATE)
                last = body if status == 200 else last
            except OSError:
                status = 0
            state = last.get('status') or {}
            if status == 200 and not last['waiting'] and state.get('state') == 'idle' and wanted(state):
                return state
            quiet = quiet + 1 if status == 200 and not last['waiting'] and state.get('state') == 'idle' else 0
            if quiet > 40:
                break  # two minutes without anything going on: nothing will come any more
            time.sleep(3)
        raise AssertionError(('the updater never finished', last))

    run('sudo', 'python3', 'scripts/install_host_services.py', cwd=nas)
    for _ in range(30):
        status, body = boss.request('GET', '/api/v2/app-center/catalog')
        if status == 200:
            break
        time.sleep(1)
    check('the App Center opens', status == 200 and body['can_manage'], (status, body))
    seen = settle(lambda state: state.get('checked'), 5)

    # The button in the App Center: the server only leaves a note, the host's service does the work.
    parts = '/api/v2/admin/components'
    status, body = boss.request('POST', parts, {'v': 1, 'name': 'nfs', 'installed': False})
    check('a feature can be removed in the page', status == 202 and body['waiting'], (status, body))
    until, body = time.monotonic() + 300, {}
    while time.monotonic() < until:
        time.sleep(3)
        try:
            status, body = boss.request('GET', parts)
        except OSError:
            continue
        if status == 200 and not body['waiting'] and (body['status'] or {}).get('state') == 'idle':
            break
    left = [part['name'] for part in body['parts'] if part['installed']]
    check('and is gone, while the others stay', left == ['smb', 'sftp', 'antivirus'] and not body['status'].get('error') and 'nfs' not in services() and intact(), (body, services()))
    check('the updater knows this is the newest version', (seen['current'], seen['count'], seen['error']) == (first, 0, None), seen)
    check('installing left the checkout clean', run('git', 'status', '--porcelain', cwd=nas) == '')

    def button(target):
        status, body = boss.request('POST', UPDATE, {'v': 1, 'action': 'check'})
        assert status == 202, (status, body)
        offered = settle(lambda state: state.get('latest') == target and state['count'], 5)
        away, done = [0.0], threading.Event()

        def watch():
            visitor = Client(URL)
            while not done.wait(0.25):
                begun = time.monotonic()
                try:
                    ok = visitor.request('GET', '/api/health')[0] == 200
                except Exception:
                    ok = False
                away[0] += 0 if ok else time.monotonic() - begun + 0.25

        watcher = threading.Thread(target=watch, daemon=True)
        watcher.start()
        begun = time.monotonic()
        status, body = boss.request('POST', UPDATE, {'v': 1, 'action': 'apply', 'revision': offered['latest']})
        assert status == 202, (status, body)
        result = settle(lambda state: state['error'] or state['current'] == target, 45)
        done.set()
        watcher.join()
        print(f'     took {time.monotonic() - begun:.0f} s, away for about {away[0]:.0f} s', flush=True)
        return result

    def page():
        with boss.opener.open(URL, timeout=20) as reply:
            return reply.read().decode()

    second = publish('a new page', 'web/index.html', lambda text: text.replace('</body>', '<!-- second version --></body>'))
    seen = button(second)
    check('the button installs the new version', (seen['current'], seen['error']) == (second, None) and 'second version' in page(), seen)
    check('the file is still there and nobody was signed out', intact())
    check('every service runs the new version', set(services().values()) == {'running'}, services())

    broken = publish('a version that cannot start', 'compose.yaml', lambda text: text.replace('command: ["shnas", "server"]', 'command: ["shnas", "broken"]'))
    seen = button(broken)
    check('a broken version is undone by itself', (seen['current'], (seen['error'] or {}).get('code')) == (second, 'rolled-back') and 'second version' in page(), seen)
    check('with the file and the sign-in intact', intact())
    check('every service runs again', set(services().values()) == {'running'}, services())

    # A disk of its own, as if one had been plugged in. shNAS refuses the disk its data is on.
    disk = base / 'usb.img'
    run('truncate', '-s', '2G', str(disk))
    run('mkfs.ext4', '-q', str(disk))
    run('sudo', 'mkdir', '-p', '/mnt/usb')
    run('sudo', 'mount', '-o', 'loop', str(disk), '/mnt/usb')
    status, body = boss.request('GET', '/api/v2/admin/backup-targets')
    found = [item for item in body.get('targets', []) if 'usb' in str(item.get('name'))]
    check('a disk that is plugged in is offered for backups', status == 200 and found and found[0]['ready'], (status, body))
    target = found[0]['target']
    status, team = boss.request('POST', '/api/v2/folders', {'v': 1, 'name': 'Family'})
    assert status in (200, 201), (status, team)
    team = 'team:' + (team.get('folder') or team)['id']
    status, body = boss.request('PUT', f'/api/v2/files/upload?scope={team}&path=&name=team.bin', data=photo)
    assert status == 201, (status, body)
    plan = []
    for scope in ('system', 'vaults', 'shared', 'home', team):
        status, body = boss.request('POST', '/api/v2/admin/backups', {'v': 1, 'scope': scope, 'target': target, 'interval_seconds': 86400, 'keep_count': 3})
        assert status == 201, (scope, status, body)
        plan.append(body['id'])
    for schedule in plan:
        status, body = boss.request('POST', '/api/v2/admin/backups/run', {'v': 1, 'id': schedule})
        assert status in (200, 202), (status, body)
    states = {}
    for _ in range(100):
        status, body = boss.request('GET', '/api/v2/admin/backups')
        states = {item['scope']: item['last_state'] for item in body.get('schedules', [])} if status == 200 else states
        if states and all(state in ('succeeded', 'failed') for state in states.values()):
            break
        time.sleep(3)
    check('the whole NAS is saved to the disk', len(states) == 5 and set(states.values()) == {'succeeded'}, states)

    secret, kit = base / 'kit-password', base / 'nas.kit'
    secret.write_text('a password only for this test')
    reminders = lambda: [item['code'] for item in boss.request('GET', '/api/v2/admin/security-advisor')[1]['findings'] if item['code'].startswith('recovery-kit-')]
    check('the admin screen asks for a recovery kit', reminders() == ['recovery-kit-missing'], reminders())
    run('sudo', 'python3', 'scripts/recovery_kit.py', 'save', str(kit), '--password-file', str(secret), cwd=nas)
    check('and stops once there is one', reminders() == [], reminders())

    # The server is lost: the containers, the settings with the keys and every file.
    run('docker', 'compose', 'down', '-v', cwd=nas)
    run('sudo', 'rm', '-rf', str(nas))
    other = base / 'other'
    run('git', 'clone', '-q', str(upstream), str(other))
    run('git', 'checkout', '-q', second, cwd=other)
    shown = run('python3', 'scripts/setup.py', '--recover', str(kit), '--password-file', str(secret), cwd=other)
    steps = [line.strip() for line in shown.splitlines() if re.match(r'  (sudo chown|docker compose) ', line)]
    check('setup shows the way back', [step for step in steps if 'recover restore' in step] and steps[-1] == 'docker compose up -d', shown)
    for step in steps:
        print(run('sh', '-c', step, cwd=other)[-1500:], flush=True)
    for _ in range(120):
        if ready():
            break
        time.sleep(1)
    check('the recovered NAS opens', ready())
    boss = Client(URL)
    time.sleep(31)  # a code of the two-step sign-in works only once
    status, body = boss.request('POST', '/api/v2/login', {'username': user, 'password': mine, 'totp_code': code(enrollment['secret'])})
    check('the old password and two-step sign-in work there', status == 200, (status, (body or {}).get('error')))
    boss.csrf = body['csrf']
    check('with the file as it was', intact())
    with boss.opener.open(f'{URL}/api/v2/files/download?scope={team}&path=team.bin', timeout=30) as reply:
        check('and the file in the team folder', reply.read() == photo)
    status, body = boss.request('PUT', '/api/v2/files/upload?scope=home&path=&name=new.bin', data=b'new')
    check('new files can be stored', status == 201, (status, body))
    print(json.dumps({'passed': True, 'count': len(CHECKS)}))


if __name__ == '__main__':
    main()
