#!/usr/bin/env python3
"""components.py against real Docker, with a tiny stand-in for shNAS: features come, go, and fail without harm."""
import json, os, re, shutil, socket, subprocess, sys, tempfile, unittest, urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / 'scripts'))
import components

CADDY = re.search(r'caddy@sha256:[0-9a-f]+', (REPO / 'compose.https.yaml').read_text())[0]
NAME = 'shnas-parts-test'
COMPOSE = f'''name: {NAME}
services:
  web:
    image: {CADDY}
    build: .
    command: sh -c 'exec caddy respond --listen :8080 "{{\\"status\\":\\"$${{HEALTH:-ok}}\\",\\"parts\\":\\"$$NAS_COMPONENTS\\"}}"'
    init: true
    environment: {{XDG_DATA_HOME: /tmp, XDG_CONFIG_HOME: /tmp}}
    ports: ["127.0.0.1:${{NAS_WEB_PORT}}:8080"]
    volumes: ["${{NAS_DATA_ROOT}}:/data"]
  drive:
    image: {NAME}-drive:local
    build: {{context: ., dockerfile: Dockerfile.drive}}
    command: sleep 600
    init: true
    volumes: ["kept:/kept"]
  scanner:
    image: {CADDY}
    command: sleep 600
    init: true
  editor:
    image: {CADDY}
    command: sleep 600
    init: true
volumes:
  kept:
'''
CHOICE = '''services:
  web: {environment: {NAS_COMPONENTS: "${COMPOSE_PROFILES-}"}}
  drive: {profiles: [drive]}
  scanner: {profiles: [antivirus]}
  editor: {profiles: [editor]}
'''
PARTS = [
    {'name': 'drive', 'service': 'drive', 'memory_mb': 1, 'disk_mb': 1},
    {'name': 'antivirus', 'service': 'scanner', 'memory_mb': 1, 'disk_mb': 1},
    {'name': 'editor', 'service': 'editor', 'needs': ['antivirus'], 'memory_mb': 1, 'disk_mb': 1},
]


class Settings(unittest.TestCase):
    def test_only_the_choice_changes_in_the_settings(self):
        before = '# keys\nNAS_SECRET=a=b\nCOMPOSE_FILE=compose.yaml:compose.build.yaml:mine.yaml\nNAS_X="1 2"\n'
        after = components.rewrite(before, ['smb', 'nfs'])
        self.assertEqual(after, '# keys\nNAS_SECRET=a=b\nCOMPOSE_FILE=compose.yaml:compose.build.yaml:compose.components.yaml:mine.yaml\nNAS_X="1 2"\nCOMPOSE_PROFILES=smb,nfs\n')
        self.assertEqual(components.rewrite(after, []), after.replace('smb,nfs', ''))
        self.assertIn('\nCOMPOSE_PROFILES=pdf,media\n', components.rewrite('A=1\nCOMPOSE_PROFILES="apps,smb,media"\n', ['pdf']))
        self.assertEqual(components.parse('A="x:y"\nB=\'z\'\nC=a"b\n'), {'A': 'x:y', 'B': 'z', 'C': 'a"b'})
        self.assertIn('COMPOSE_FILE=compose.yaml:compose.components.yaml\n', components.rewrite('A=1\n', []))

    def test_an_older_install_has_everything_it_had(self):
        old = {'COMPOSE_FILE': 'compose.yaml', 'COMPOSE_PROFILES': 'apps', 'NAS_ANTIVIRUS_URL': 'http://clamav:3310'}
        later = {name for name, part in components.ALL.items() if part.get('later')}
        self.assertEqual(components.chosen(old), [name for name in components.ALL if name not in later])
        # What came later is there where somebody started it by hand.
        for profiles in ('apps,sftp', '*'):
            self.assertEqual(components.chosen({**old, 'COMPOSE_PROFILES': profiles}), list(components.ALL))
        self.assertNotIn('antivirus', components.chosen({}))
        # A scanner elsewhere in the network is not a container of ours; one without an address is.
        self.assertNotIn('antivirus', components.chosen({'NAS_ANTIVIRUS_URL': 'http://192.168.0.5:3310'}))
        self.assertIn('antivirus', components.chosen({'COMPOSE_PROFILES': 'apps'}))
        self.assertEqual(components.chosen({'COMPOSE_FILE': 'compose.yaml:' + components.FILE, 'COMPOSE_PROFILES': 'office,own,smb'}), ['smb', 'office'])
        self.assertEqual(components.with_needs(['office']), ['antivirus', 'office'])

    def test_the_real_compose_files_start_only_what_was_chosen(self):
        if not shutil.which('docker'):
            self.skipTest('docker is required')
        with tempfile.TemporaryDirectory() as temp:
            env = Path(temp) / 'env'
            env.write_text((REPO / '.env.example').read_text())

            def services(files, profiles):
                settings = {key: value for key, value in os.environ.items() if not key.startswith(('NAS_', 'COMPOSE_'))}
                done = subprocess.run(['docker', 'compose', '--env-file', str(env), 'config', '--format', 'json'], cwd=REPO, capture_output=True, text=True,
                                      env={**settings, 'COMPOSE_PROJECT_NAME': 'x', 'COMPOSE_FILE': files, 'COMPOSE_PROFILES': profiles})
                self.assertEqual(done.returncode, 0, done.stderr)
                return json.loads(done.stdout)['services']
            whole = 'compose.yaml:compose.build.yaml'
            before = services(whole, 'apps')
            everything = services(whole, 'apps,sftp')
            self.assertEqual(set(everything) - set(before), {'sftp'}, 'an update starts nothing new')
            optional = {part['service']: name for name, part in components.ALL.items()}
            self.assertLessEqual(set(optional), set(everything))
            light = services(f'{whole}:{components.FILE}', '')
            self.assertEqual(set(light), set(everything) - set(optional))
            for service, name in optional.items():
                self.assertEqual(set(services(f'{whole}:{components.FILE}', name)), set(light) | {service})
            # Everything that runs our own program has to know what was left out.
            ours = {name for name, service in everything.items() if service.get('image') == everything['web']['image']}
            told = {name for name, service in services(f'{whole}:{components.FILE}', ','.join(components.ALL)).items() if 'NAS_COMPONENTS' in service.get('environment', {})}
            self.assertEqual(told, ours)


@unittest.skipUnless(shutil.which('docker'), 'docker is required')
class Changes(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='shnas-parts-'))
        self.repo, self.data, self.state = (self.tmp / name for name in ('repo', 'data', 'state'))
        for folder in (self.repo / 'scripts', self.repo / 'rust/src', self.data):
            folder.mkdir(parents=True)
        for name in ('update.py', 'components.py'):
            shutil.copy(REPO / 'scripts' / name, self.repo / 'scripts')
        (self.repo / 'rust/src/components.json').write_text(json.dumps(PARTS))
        (self.repo / 'compose.yaml').write_text(COMPOSE)
        (self.repo / 'compose.components.yaml').write_text(CHOICE)
        (self.repo / 'Dockerfile').write_text(f'FROM {CADDY}\n')
        (self.repo / 'Dockerfile.drive').write_text(f'FROM {CADDY}\nRUN echo drive > /drive\n')
        with socket.socket() as probe:
            probe.bind(('127.0.0.1', 0))
            self.port = probe.getsockname()[1]
        self.env = self.repo / '.env'
        self.env.write_text(f'NAS_WEB_PORT={self.port}\nNAS_DATA_ROOT={self.data}\nCOMPOSE_FILE=compose.yaml:compose.components.yaml\nCOMPOSE_PROFILES=\nNAS_SECRET=s\n')
        self.env.chmod(0o600)
        self.compose('up', '-d', '--no-build')

    def tearDown(self):
        subprocess.run(['docker', 'compose', '--profile', '*', 'down', '-v', '--timeout', '1'], cwd=self.repo, capture_output=True)
        subprocess.run(['docker', 'image', 'rm', f'{NAME}-drive:local'], capture_output=True)
        shutil.rmtree(self.tmp)

    def compose(self, *args):
        return subprocess.run(['docker', 'compose', *args], cwd=self.repo, check=True, capture_output=True, text=True).stdout

    def program(self, *args, before='pass'):
        args = [*args, '--state', str(self.state), '--wait', '6']
        code = f"import sys;sys.path.insert(0,'scripts');import components,update;{before};sys.argv=['x',*{args}];components.main()"
        # The agent runs as the program the systemd service starts, which is not the same as importing it.
        how = ['scripts/update.py', *args] if '--agent' in args else ['-c', code]
        done = subprocess.run([sys.executable, '-B', *how], cwd=self.repo, capture_output=True, text=True)
        return done.returncode, done.stdout + done.stderr

    def now(self):
        """What runs, and what the server was told."""
        running = sorted(json.loads(line)['Service'] for line in self.compose('ps', '--format', 'json').splitlines())
        with urllib.request.urlopen(f'http://127.0.0.1:{self.port}/', timeout=5) as reply:
            return running, json.load(reply)['parts']

    def image(self):
        return subprocess.run(['docker', 'image', 'inspect', f'{NAME}-drive:local'], capture_output=True).returncode == 0

    def test_features_come_and_go(self):
        self.assertEqual(self.now(), (['web'], ''))
        code, shown = self.program('add', 'drive')
        self.assertEqual((code, self.now()), (0, (['drive', 'web'], 'drive')), shown)
        self.assertEqual(self.env.stat().st_mode & 0o777, 0o600)
        self.assertTrue(self.env.read_text().endswith('COMPOSE_PROFILES=drive\nNAS_SECRET=s\n'))
        self.compose('exec', 'drive', 'sh', '-c', 'echo mine > /kept/note')
        code, shown = self.program('add', 'editor')
        self.assertIn('Added: antivirus, editor', shown)
        self.assertEqual(self.now(), (['drive', 'editor', 'scanner', 'web'], 'drive,antivirus,editor'))
        self.assertIn('Nothing to do', self.program('add', 'antivirus')[1])

        code, shown = self.program('remove', 'antivirus')
        self.assertEqual((code, 'needed by editor' in shown), (1, True), shown)
        self.assertEqual(self.program('remove', 'editor')[0], 0)
        self.assertTrue(self.image())
        code, shown = self.program('remove', 'drive')
        self.assertEqual((code, self.now(), self.image()), (0, (['scanner', 'web'], 'antivirus'), False), shown)
        self.assertEqual(self.program('add', 'drive')[0], 0)
        self.assertEqual(self.compose('exec', 'drive', 'cat', '/kept/note'), 'mine\n')

    def test_what_fails_leaves_everything_as_it_was(self):
        before = self.env.read_text()
        with self.subTest('no room'):
            code, shown = self.program('add', 'drive', before="components.ROOM_MB=10**9")
            self.assertEqual((code, 'free space is needed' in shown), (1, True), shown)
            code, shown = self.program('add', 'drive', before="components.available_mb=lambda:0")
            self.assertEqual((code, 'memory is needed' in shown), (1, True), shown)
        with self.subTest('it cannot be built'):
            drive = self.repo / 'Dockerfile.drive'
            good = drive.read_text()
            drive.write_text(good + 'RUN false\n')
            self.assertEqual(self.program('add', 'drive')[0], 1)
            drive.write_text(good)
        with self.subTest('the server does not come back'):
            choice = self.repo / 'compose.components.yaml'
            good = choice.read_text()
            choice.write_text(good.replace('NAS_COMPONENTS:', 'HEALTH: "${COMPOSE_PROFILES:+broken}", NAS_COMPONENTS:'))
            code, shown = self.program('add', 'drive')
            self.assertEqual((code, 'did not become healthy' in shown), (1, True), shown)
            self.assertEqual(self.now(), (['web'], ''))
            choice.write_text(good)
        self.assertEqual(self.env.read_text(), before)

    def test_a_change_that_was_cut_off_is_finished(self):
        self.assertEqual(self.program('add', 'drive')[0], 0)
        self.assertEqual(self.program('add', 'editor')[0], 0)
        desk = self.data / '.updater'
        (desk / 'inbox').mkdir(parents=True)
        desk.chmod(0o755)
        # The power went after the settings were written: one feature should be gone and one there.
        self.env.write_text(self.env.read_text().replace('=drive,antivirus,editor', '=antivirus,editor'))
        self.compose('--profile', 'editor', 'stop', '--timeout', '1', 'editor')
        answer = desk / 'components.json'
        answer.write_text(json.dumps({'v': 1, 'state': 'switching', 'name': 'drive', 'installed': False}))
        self.program('--agent', str(self.data))
        told = json.loads(answer.read_text())
        self.assertEqual((told['state'], told['error'], self.now()), ('idle', None, (['editor', 'scanner', 'web'], 'antivirus,editor')))
        answer.write_text(json.dumps({'v': 1, 'state': 'preparing', 'name': 'drive', 'installed': True}))
        self.program('--agent', str(self.data))
        told = json.loads(answer.read_text())
        self.assertEqual((told['state'], told['error']['code'], told['name']), ('idle', 'interrupted', 'drive'))

    def test_an_install_without_a_choice_gets_one_when_something_is_removed(self):
        self.compose('down', '--timeout', '1')
        self.env.write_text(f'NAS_WEB_PORT={self.port}\nNAS_DATA_ROOT={self.data}\nCOMPOSE_PROFILES=apps\n')
        self.compose('build', 'drive')
        self.compose('up', '-d', '--no-build')
        self.assertEqual(self.now()[0], ['drive', 'editor', 'scanner', 'web'])
        code, shown = self.program('remove', 'drive')
        self.assertEqual((code, self.now()), (0, (['editor', 'scanner', 'web'], 'antivirus,editor')), shown)
        self.assertFalse(self.image())

    def test_what_was_started_by_hand_can_be_installed(self):
        parts = json.loads(json.dumps(PARTS))
        next(part for part in parts if part['name'] == 'drive')['later'] = True
        (self.repo / 'rust/src/components.json').write_text(json.dumps(parts))
        self.compose('build', 'drive')
        for profiles in ('apps,drive', '*'):
            self.env.write_text(f'NAS_WEB_PORT={self.port}\nNAS_DATA_ROOT={self.data}\nCOMPOSE_PROFILES={profiles}\n')
            self.compose('up', '-d', '--no-build')
            self.assertEqual(self.now()[1], '', 'the server knows of no choice')
            code, shown = self.program('add', 'drive')
            self.assertEqual((code, self.now()), (0, (['drive', 'editor', 'scanner', 'web'], 'drive,antivirus,editor')), shown)

    def test_the_web_page_asks_through_the_inbox(self):
        desk = self.data / '.updater'
        (desk / 'inbox').mkdir(parents=True)
        desk.chmod(0o755)
        (desk / 'status.json').write_text('{"v":1,"state":"idle","count":3}')

        def ask(**request):
            (desk / 'inbox/request.json').write_text(json.dumps({'action': 'component', **request}))
            code, shown = self.program('--agent', str(self.data))
            self.assertEqual((code, list((desk / 'inbox').iterdir())), (0, []), shown)
            answer = desk / 'components.json'
            return json.loads(answer.read_text()) if answer.exists() else None
        told = ask(name='editor', installed=True)
        self.assertEqual((told['state'], told['error'], self.now()[1]), ('idle', None, 'antivirus,editor'))
        self.assertEqual(ask(name='antivirus', installed=False)['error']['code'], 'needed')
        self.assertEqual(ask(name='web', installed=False)['error']['code'], 'failed')
        # The answer to an update stays as it was.
        self.assertEqual(json.loads((desk / 'status.json').read_text())['count'], 3)
        self.assertEqual(self.now()[1], 'antivirus,editor')


if __name__ == '__main__':
    unittest.main()
