#!/usr/bin/env python3
"""update.py against real Docker and git, with a tiny stand-in for shNAS that can be broken on purpose."""
import json, os, re, shutil, socket, sqlite3, subprocess, sys, tempfile, time, unittest, urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
CADDY = re.search(r'caddy@sha256:[0-9a-f]+', (REPO / 'compose.https.yaml').read_text())[0]
NAME = 'shnas-update-test'
COMPOSE = f'''name: {NAME}
services:
  web:
    image: {NAME}-app:local
    build: .
    command: sh /web.sh
    init: true
    user: "${{NAS_UID}}"
    environment: {{XDG_DATA_HOME: /tmp, XDG_CONFIG_HOME: /tmp}}
    ports: ["127.0.0.1:${{NAS_WEB_PORT}}:8080"]
    volumes: ["${{NAS_DATA_ROOT}}:/data"]
  worker:
    image: {NAME}-app:local
    command: sh /worker.sh
    init: true
  renderer:
    image: {NAME}-renderer:local
    build: {{context: ., dockerfile: Dockerfile.renderer}}
    command: sleep 600
    init: true
  engine:  # like pdf-engine, without a name for its image
    build: {{context: ., dockerfile: Dockerfile.renderer}}
    command: sleep 600
    init: true
'''


class UpdateTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='shnas-update-'))
        self.upstream, self.repo, self.data, self.state = (self.tmp / name for name in ('upstream', 'repo', 'data', 'state'))
        (self.upstream / 'scripts').mkdir(parents=True)
        self.data.mkdir()
        shutil.copy(REPO / 'scripts/update.py', self.upstream / 'scripts')
        (self.upstream / '.gitignore').write_text('.env\n__pycache__\n')
        (self.upstream / 'compose.yaml').write_text(COMPOSE)
        (self.upstream / 'Dockerfile').write_text(f'FROM {CADDY}\nCOPY web.sh worker.sh *.db /\n')
        (self.upstream / 'Dockerfile.renderer').write_text(f'FROM {NAME}-app:local\n')
        self.git(self.upstream, 'init', '-q', '-b', 'master')
        self.release('one', schema=1)
        self.git(self.tmp, 'clone', '-q', str(self.upstream), str(self.repo))
        with socket.socket() as probe:
            probe.bind(('127.0.0.1', 0))
            self.port = probe.getsockname()[1]
        (self.repo / '.env').write_text(f'NAS_WEB_PORT={self.port}\nNAS_DATA_ROOT={self.data}\nNAS_UID={os.getuid()}\n')
        (self.data / 'photo.jpg').write_bytes(b'a photo')
        shutil.copy(self.upstream / 'new.db', self.data / '.shnas.db')
        self.compose('build', 'web')
        self.compose('build', 'renderer', 'engine')
        self.compose('up', '-d')

    def tearDown(self):
        self.compose('down', '-v', '--timeout', '1', check=False)
        for image in ('app', 'renderer', 'engine'):
            subprocess.run(['docker', 'image', 'rm', f'{NAME}-{image}:{"latest" if image == "engine" else "local"}', f'{NAME}-{image}:before-update'], capture_output=True)
        for image in self.unnamed():
            subprocess.run(['docker', 'image', 'rm', image], capture_output=True)
        shutil.rmtree(self.tmp)

    def unnamed(self):
        """Images of this project that no tag names: nobody would ever remove them."""
        every = subprocess.run(['docker', 'image', 'ls', '--quiet', '--no-trunc', '--filter', 'dangling=true'], check=True, capture_output=True, text=True).stdout.split()
        label = '{{.Id}} {{range $name, $value := .Config.Labels}}{{if eq $name "com.docker.compose.project"}}{{$value}}{{end}}{{end}}'
        lines = [subprocess.run(['docker', 'image', 'inspect', '--format', label, image], capture_output=True, text=True).stdout for image in set(every)]
        return {line.split()[0] for line in lines if line.split()[1:] == [NAME]}

    def git(self, where, *args):
        return subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@example.com', *args], cwd=where, check=True, capture_output=True, text=True).stdout.strip()

    def compose(self, *args, check=True):
        return subprocess.run(['docker', 'compose', *args], cwd=self.repo, check=check, capture_output=True, text=True).stdout

    def release(self, name, schema, status='ok', worker='sleep 600', row='', **files):
        """Publish a version whose first start converts the database, as the real server does."""
        database = self.upstream / 'new.db'
        database.unlink(missing_ok=True)
        db = sqlite3.connect(database)
        db.executescript(f'''CREATE TABLE schema_migrations(version INTEGER);INSERT INTO schema_migrations VALUES({schema});
            CREATE TABLE upload_sessions(state TEXT, updated INTEGER);CREATE TABLE notes(text TEXT);INSERT INTO notes VALUES('{row}');''')
        db.close()
        (self.upstream / 'web.sh').write_text(f'''[ -e /data/{name} ] || cp /new.db /data/.shnas.db; touch /data/{name}\nexec caddy respond --listen :8080 '{json.dumps({"status": status, "name": name})}'\n''')
        (self.upstream / 'worker.sh').write_text(worker + '\n')
        for path, text in files.items():
            (self.upstream / {'dockerfile': 'Dockerfile', 'compose': 'compose.yaml'}[path]).write_text(text)
        self.git(self.upstream, 'add', '-A')
        self.git(self.upstream, 'commit', '-q', '-m', f'version {name}')

    def update(self, *args):
        code = f"import sys;sys.path.insert(0,'scripts');import update;update.FREE=0;sys.argv=['update.py',*{['--state', str(self.state), '--wait', '6', *args]}];update.main()"
        done = subprocess.run([sys.executable, '-B', '-c', code], cwd=self.repo, capture_output=True, text=True)
        return done.returncode, done.stdout + done.stderr

    def ask(self, **request):
        (self.data / '.updater/inbox/request.json').write_text(json.dumps(request))

    def serve(self, before='pass'):
        """One run of the host service; `before` can break it on purpose."""
        code = f"import os,sys;sys.path.insert(0,'scripts');import update;update.FREE=0;{before};sys.argv=['update.py',*{['--state', str(self.state), '--wait', '6', '--agent', str(self.data)]}];update.main()"
        done = subprocess.run([sys.executable, '-B', '-c', code], cwd=self.repo, capture_output=True, text=True)
        status = self.data / '.updater/status.json'
        return done.returncode, json.loads(status.read_text()) if status.exists() else None, done.stdout + done.stderr

    def now(self):
        with urllib.request.urlopen(f'http://127.0.0.1:{self.port}/api/health', timeout=5) as reply:
            name = json.load(reply)['name']
        db = sqlite3.connect(self.data / '.shnas.db')
        found = name, db.execute('SELECT version FROM schema_migrations').fetchone()[0], self.git(self.repo, 'log', '-1', '--format=%s')
        db.close()
        self.assertEqual((self.data / 'photo.jpg').read_bytes(), b'a photo')
        return found

    def note(self):
        db = sqlite3.connect(self.data / '.shnas.db')
        text = db.execute('SELECT text FROM notes').fetchone()[0]
        db.close()
        return text

    def started(self):
        return subprocess.run(['docker', 'inspect', '-f', '{{.State.StartedAt}}', f'{NAME}-web-1'], capture_output=True, text=True).stdout

    def test_update_and_every_way_back(self):
        code, shown = self.update()
        self.assertEqual((code, 'up to date' in shown), (0, True), shown)

        self.release('two', schema=2, row='from two')
        code, shown = self.update('--check')
        self.assertEqual((code, 'version two' in shown), (0, True), shown)
        self.assertEqual(self.now(), ('one', 1, 'version one'))
        code, shown = self.update()
        self.assertEqual(code, 0, shown)
        self.assertEqual(self.now(), ('two', 2, 'version two'))
        copies = list(self.state.glob('*/shnas.db'))
        self.assertEqual([len(copies), self.state.stat().st_mode & 0o777], [1, 0o700])

        with self.subTest('a version that cannot be built never stops the NAS'):
            before = self.started()
            good = (self.upstream / 'Dockerfile').read_text()
            self.release('three', schema=3, dockerfile=good + 'RUN false\n')
            code, shown = self.update()
            self.assertEqual((code, 'still running' in shown), (1, True), shown)
            self.assertEqual((self.now(), self.started()), (('two', 2, 'version two'), before))

        with self.subTest('a version that needs a missing setting never stops the NAS'):
            self.release('four', schema=3, dockerfile=good, compose=COMPOSE + '    environment: {NEW: "${NAS_NEW:?missing}"}\n')
            code, shown = self.update()
            self.assertEqual((code, 'NAS_NEW' in shown), (1, True), shown)
            self.assertEqual((self.now(), self.started()), (('two', 2, 'version two'), before))

        with self.subTest('a version that converts the database and then fails is undone'):
            self.release('five', schema=3, status='broken', compose=COMPOSE + f'  extra: {{image: "{NAME}-app:local", command: sleep 600, init: true, labels: {{com.shnas.writer: "true"}}}}\n')
            code, shown = self.update()
            self.assertEqual((code, 'running again' in shown), (1, True), shown)
            self.assertTrue((self.data / 'five').exists())
            self.assertEqual((self.now(), self.note()), (('two', 2, 'version two'), 'from two'))
            left = subprocess.run(['docker', 'ps', '-aq', '--filter', f'name={NAME}-extra'], capture_output=True, text=True).stdout
            self.assertEqual(left, '', 'a service that only the failed version has is gone')

        with self.subTest('an image tag never points at the failed version'):
            self.compose('up', '-d', '--force-recreate')
            self.assertEqual(self.wait_for_name(), 'two')

        with self.subTest('a worker that keeps failing counts, and data saved meanwhile stays'):
            self.release('six', schema=2, worker='exit 1', row='saved meanwhile')
            code, shown = self.update()
            self.assertEqual((code, 'worker is' in shown), (1, True), shown)
            self.assertEqual(self.now(), ('two', 2, 'version two'))
            self.assertEqual(self.note(), 'saved meanwhile')

        with self.subTest('no version that failed or was replaced takes up space'):
            self.assertEqual(self.unnamed(), set())

        with self.subTest('own changes and own commits are never overwritten'):
            (self.repo / 'worker.sh').write_text('mine\n')
            code, shown = self.update()
            self.assertEqual((code, 'worker.sh' in shown), (1, True), shown)
            self.git(self.repo, 'commit', '-qam', 'mine')
            code, shown = self.update()
            self.assertEqual((code, 'would lose them' in shown), (1, True), shown)

    def test_update_from_the_web_page(self):
        desk = self.data / '.updater'
        (desk / 'inbox').mkdir(parents=True)
        desk.chmod(0o755)
        self.release('two', schema=2, row='from two')
        code, seen, shown = self.serve()
        self.assertEqual(code, 0, shown)
        self.assertEqual((code, seen['state'], seen['count'], seen['changes'], seen['error']), (0, 'idle', 1, ['version two'], None), shown)

        with self.subTest('only the version the administrator saw is installed'):
            self.ask(action='apply', revision='0' * 40)
            _, seen, shown = self.serve()
            self.assertEqual((seen['error']['code'], self.now()[0]), ('plan-changed', 'one'), shown)

        with self.subTest('an unexpected error reaches the page'):
            self.ask(action='apply', revision=seen['latest'])
            _, seen, shown = self.serve('update.layout=lambda:{}["image"]')
            self.assertEqual((seen['state'], seen['error']['code'], seen['error']['update'], self.now()[0]), ('idle', 'failed', True, 'one'), shown)

        with self.subTest('anything else in the inbox is thrown away'):
            for bad in ('not json', '[]', '{"action":"apply","revision":"--upload-pack=x"}', '{"action":"run"}'):
                (desk / 'inbox/request.json').write_text(bad)
                self.assertEqual(self.serve()[0], 0, bad)
                self.assertEqual((list((desk / 'inbox').iterdir()), self.now()[0]), ([], 'one'), bad)
            secret = self.tmp / 'secret'
            secret.write_text('{"action":"apply"}')
            (desk / 'inbox/request.json').symlink_to(secret)
            self.assertEqual((self.serve()[0], secret.exists(), list((desk / 'inbox').iterdir())), (0, True, []))
            (desk / 'inbox/request.json').mkdir()
            self.assertEqual((self.serve()[0], list((desk / 'inbox').iterdir())), (0, []))

        with self.subTest('a power cut while switching is undone at the next start'):
            self.ask(action='apply', revision=seen['latest'])
            code, seen, shown = self.serve('update.start=lambda plan,wait:(update.run("docker","compose","up","-d","--no-build"),update.time.sleep(2),os._exit(9))')
            self.assertEqual((code, seen['state'], self.now()[:2]), (9, 'switching', ('two', 2)), shown)
            code, seen, shown = self.serve()
            self.assertEqual((code, seen['state'], seen['error']['code'], self.now()), (0, 'idle', 'rolled-back', ('one', 1, 'version one')), shown)
            self.assertEqual(self.serve()[1]['error']['code'], 'rolled-back')  # still shown after a later check
        (self.data / 'two').unlink()

        self.ask(action='apply', revision=seen['latest'])
        code, seen, shown = self.serve()
        self.assertEqual((code, seen['state'], seen['count'], seen['error'], seen['updated']['to']), (0, 'idle', 0, None, seen['latest']), shown)
        self.assertEqual(self.now(), ('two', 2, 'version two'))

        with self.subTest('a swapped folder is refused'):
            desk.rename(self.data / 'moved')
            (self.tmp / 'elsewhere/inbox').mkdir(parents=True)
            desk.symlink_to(self.tmp / 'elsewhere')
            self.assertNotEqual(self.serve()[0], 0)
            self.assertEqual([path.name for path in (self.tmp / 'elsewhere').iterdir()], ['inbox'])

    def wait_for_name(self):
        for _ in range(30):
            try:
                return self.now()[0]
            except OSError:
                time.sleep(.3)


class RealFiles(unittest.TestCase):
    def test_every_built_service_of_the_real_compose_files_has_an_image(self):
        with tempfile.TemporaryDirectory(prefix='shnas-update-') as tmp:
            home = Path(tmp)
            for source in (*REPO.glob('compose*.yaml'), REPO / '.env.example', REPO / 'rust/src/components.json', *(REPO / 'scripts' / name for name in ('setup.py', 'update.py', 'components.py'))):
                (home / source.relative_to(REPO)).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(source, home / source.relative_to(REPO))
            subprocess.run([sys.executable, '-B', 'scripts/setup.py', '--features', 'all'], cwd=home, check=True, capture_output=True)
            done = subprocess.run([sys.executable, '-B', '-c', "import json,sys;sys.path.insert(0,'scripts');import update;plan=update.layout();print(json.dumps([list(plan['built'].items()),plan['ours'],str(plan['data'])]))"],
                                  cwd=home, capture_output=True, text=True)
            self.assertEqual(done.returncode, 0, done.stderr)
            built, ours, data = json.loads(done.stdout)
            self.assertEqual(built[0], ['web', 'shnas-rust:local'])
            self.assertIn(['pdf-engine', 'shnas-pdf-engine'], built)
            self.assertTrue({'web', 'webdav', 'worker', 'maintenance-controller', 'docker-helper'} <= set(ours))
            self.assertEqual(data, str(home.resolve() / 'data'))


if __name__ == '__main__':
    unittest.main()
