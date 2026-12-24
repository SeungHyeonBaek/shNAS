#!/usr/bin/env python3
"""The host services must work for any data folder and address, not only on one server."""
import json, os, shutil, sqlite3, subprocess, sys, tempfile, unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / 'scripts'))
sys.dont_write_bytecode = True
import install_host_services as host


class HostServiceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        base = Path(self.tmp.name)
        self.repo, self.data, self.dest = base / 'repo', base / 'my data', base / 'dest'
        self.data.mkdir()
        (self.repo / 'scripts').mkdir(parents=True)
        shutil.copytree(REPO / 'deploy/systemd', self.repo / 'deploy/systemd')
        shutil.copytree(REPO / 'deploy/app-center', self.repo / 'deploy/app-center')
        for script in ['install_host_services.py', 'app_center_manifest.py', *(row[0] for row in host.SERVICES.values()), *(part for parts in host.PARTS.values() for part in parts)]:
            shutil.copy(REPO / 'scripts' / script, self.repo / 'scripts')
        (self.repo / '.env').write_text(f"NAS_DATA_ROOT='{self.data}'\nNAS_PUBLIC_ORIGIN=https://nas.example.com\n")

    def run_install(self, *args):
        return subprocess.run([sys.executable, '-B', 'scripts/install_host_services.py', '--dest', str(self.dest), *args],
                              cwd=self.repo, capture_output=True, text=True)

    def files(self):
        return sorted(str(path.relative_to(self.dest)) for path in self.dest.rglob('*') if path.is_file())

    def test_waits_for_the_first_start(self):
        # Anything written to the data folder earlier would make shNAS refuse to start.
        refused = self.run_install()
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn('docker compose up -d', refused.stderr)
        self.assertFalse(self.dest.exists())

    def test_install_run_and_remove(self):
        sqlite3.connect(self.data / '.shnas.db').close()
        (self.data / '.shnas.db').touch()
        done = self.run_install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(len(self.files()), 1 + 3 * 3 + 3 + 6)  # shared settings, three timers, pools at boot and their two parts, App Center
        self.assertEqual((self.dest / 'etc/shnas/host.env').read_text(),
                         f'SHNAS_DATA_ROOT="{self.data.resolve()}"\nSHNAS_TLS_HOST="nas.example.com"\n')
        code = self.dest / 'usr/local/libexec/shnas'
        env = {'PATH': os.environ['PATH'], 'SHNAS_DATA_ROOT': str(self.data)}
        for script, args in (('storage_health_collector.py', []), ('observability_collector.py', ['--no-docker'])):
            ran = subprocess.run([sys.executable, str(code / script), *args], env=env, capture_output=True, text=True)
            self.assertEqual(ran.returncode, 0, ran.stderr)
        seen = json.loads((self.data / '.observability/current.json').read_text())
        self.assertTrue(seen['storage']['available'])
        self.assertNotIn('tls.invalid', [row['key'] for row in seen['alerts']])
        self.assertTrue((self.data / '.storage-health/host-observation.json').is_file())
        self.assertEqual(self.run_install('--remove').returncode, 0)
        self.assertEqual(self.files(), ['etc/shnas/app-center/catalog.json', 'etc/shnas/app-center/config.json', 'etc/shnas/host.env'])
        self.assertTrue((self.data / '.shnas.db').is_file())

    def test_the_update_button_needs_an_install_from_source(self):
        (self.data / '.shnas.db').touch()
        self.assertIn('skipped', self.run_install('--only', 'updater').stdout)
        self.assertFalse((self.data / '.updater').exists())
        with (self.repo / '.env').open('a') as env:
            env.write('COMPOSE_FILE=compose.yaml:compose.build.yaml\n')
        done = self.run_install('--only', 'updater')
        self.assertEqual(done.returncode, 0, done.stderr)
        units = self.dest / 'etc/systemd/system'
        self.assertIn(f'"{self.repo}/scripts/update.py" --agent "{self.data.resolve()}"', (units / 'shnas-updater.service.d/local.conf').read_text())
        self.assertIn(f'PathExists={self.data.resolve()}/.updater/inbox/request.json', (units / 'shnas-updater.path.d/local.conf').read_text())
        self.assertEqual(((self.data / '.updater').stat().st_mode & 0o777, (self.data / '.updater/inbox').stat().st_mode & 0o777), (0o755, 0o700))
        self.assertEqual(self.run_install('--only', 'updater', '--remove').returncode, 0)
        self.assertFalse([name for name in self.files() if 'updater' in name])

    def test_only_one_service(self):
        (self.data / '.shnas.db').touch()
        self.assertEqual(self.run_install('--only', 'storage-health').returncode, 0)
        self.assertFalse([name for name in self.files() if any(other in name for other in ('pool', 'observability', 'app-center'))])

    def test_app_center_uses_this_address_and_folder(self):
        (self.data / '.shnas.db').touch()
        self.assertEqual(self.run_install('--only', 'app-center').returncode, 0)
        cfg = json.loads((self.dest / 'etc/shnas/app-center/config.json').read_text())
        self.assertEqual((cfg['origin'], cfg['backend'], cfg['listen_port']), ('https://nas.example.com', 'http://127.0.0.1:56534', 0))
        extra = (self.dest / 'etc/systemd/system/shnas-app-center.service.d/local.conf').read_text()
        self.assertIn(f'ReadWritePaths="{self.data.resolve()}/.app-center"', extra)
        self.assertTrue((self.data / '.app-center').is_dir())

    def test_apps_open_under_the_address_from_setup(self):
        (self.data / '.shnas.db').touch()
        with (self.repo / '.env').open('a') as env:
            env.write('NAS_APP_DOMAIN=apps.nas.example.com\n')
        self.assertEqual(self.run_install('--only', 'app-center').returncode, 0)
        cfg = json.loads((self.dest / 'etc/shnas/app-center/config.json').read_text())
        self.assertEqual(cfg['public_base'], 'apps.nas.example.com')

    def test_addresses_without_a_public_certificate_are_not_watched(self):
        for values in ({}, {'NAS_PUBLIC_ORIGIN': ''}, {'NAS_PUBLIC_ORIGIN': 'https://nas.home.arpa', 'NAS_SITE_TLS': 'tls internal'}):
            self.assertIn('SHNAS_TLS_HOST=""', host.host_env(values)[0])
        for path in ('/srv/a"b', '/srv/a\\b', '/srv/$HOME'):
            with self.assertRaises(SystemExit):
                host.host_env({'NAS_DATA_ROOT': path})

    def test_units_and_scripts_name_no_particular_server(self):
        for name, (script, _) in host.SERVICES.items():
            folder = 'app-center' if name == 'app-center' else 'systemd'
            for path in (REPO / 'scripts' / script, REPO / f'deploy/{folder}/shnas-{name}.service'):
                self.assertNotRegex(path.read_text(), r'/home/|shnas\.cloud', path.name)


if __name__ == '__main__':
    unittest.main()
