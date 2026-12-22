#!/usr/bin/env python3
"""A fresh clone must be installable: setup fills every secret and every image can be obtained."""
import json, os, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]


class SetupTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self.tmp.name) / 'repo'
        (self.repo / 'scripts').mkdir(parents=True)
        for name in ('.env.example', 'compose.yaml', 'compose.build.yaml', 'scripts/setup.py'):
            shutil.copy(REPO / name, self.repo / name)

    def tearDown(self):
        self.tmp.cleanup()

    def run_setup(self, *args):
        return subprocess.run([sys.executable, 'scripts/setup.py', *args], cwd=self.repo, capture_output=True, text=True)

    def test_env_is_complete_private_and_never_replaced(self):
        first = self.run_setup()
        self.assertEqual(first.returncode, 0, first.stderr)
        env = self.repo / '.env'
        text = env.read_text()
        self.assertEqual(env.stat().st_mode & 0o777, 0o600)
        self.assertNotIn('=replace-with', text)
        self.assertNotEqual(self.run_setup().returncode, 0)
        self.assertEqual(env.read_text(), text)

    def test_rejects_setup_account_and_used_data_root(self):
        self.assertNotEqual(self.run_setup('--user', 'admin').returncode, 0)
        used = Path(self.tmp.name) / 'used'
        used.mkdir()
        (used / 'photo.jpg').write_text('x')
        self.assertNotEqual(self.run_setup('--data-root', str(used)).returncode, 0)
        self.assertFalse((self.repo / '.env').exists())

    @unittest.skipUnless(shutil.which('docker'), 'docker is required')
    def test_every_default_service_image_is_built_or_pinned_to_a_registry(self):
        self.assertEqual(self.run_setup().returncode, 0)
        env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))}
        shown = subprocess.run(['docker', 'compose', 'config', '--format', 'json'], cwd=self.repo, env=env, capture_output=True, text=True)
        self.assertEqual(shown.returncode, 0, shown.stderr)
        services = json.loads(shown.stdout)['services']
        built = {s.get('image') for s in services.values() if s.get('build')}
        for name, service in services.items():
            image = service.get('image')
            self.assertTrue(service.get('build') or image in built or '@sha256:' in (image or ''), f'{name}: {image} cannot be obtained')
        self.assertEqual(json.loads(services['web']['environment']['NAS_TOTP_KEYRING']).keys(), {'1'})


if __name__ == '__main__':
    unittest.main()
