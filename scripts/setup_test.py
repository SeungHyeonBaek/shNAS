#!/usr/bin/env python3
"""A fresh clone must be installable: setup fills every secret and every image can be obtained."""
import hmac, json, os, shutil, sqlite3, subprocess, sys, tempfile, unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]


class SetupTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self.tmp.name) / 'repo'
        (self.repo / 'scripts').mkdir(parents=True)
        for name in ('.env.example', 'compose.yaml', 'compose.build.yaml', 'compose.disks.yaml', 'compose.https.yaml', 'compose.apps.yaml', 'compose.components.yaml', 'rust/src/components.json',
                     'scripts/setup.py', 'scripts/components.py', 'scripts/update.py', 'scripts/recovery_kit.py'):
            (self.repo / name).parent.mkdir(parents=True, exist_ok=True)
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

    def test_disk_backups_are_enabled_only_where_docker_can_mount_them(self):
        sys.path.insert(0, str(REPO / 'scripts'))
        import setup
        info = Path(self.tmp.name) / 'mountinfo'
        disks = Path(self.tmp.name) / 'mnt'
        disks.mkdir()
        for tag, expected in (('shared:1 ', True), ('', False), ('master:1 ', False)):
            info.write_text(f'1 0 8:1 / / rw {tag}- ext4 /dev/sda1 rw\n')
            self.assertEqual(setup.disks_supported(str(disks), str(info)), expected)
        info.write_text(f'1 0 8:1 / / rw shared:1 - ext4 /dev/sda1 rw\n2 1 8:2 / {disks} rw - ext4 /dev/sdb1 rw\n')
        self.assertFalse(setup.disks_supported(str(disks), str(info)))
        self.assertFalse(setup.disks_supported(str(disks), str(info) + '-missing'))

    def test_the_installer_can_be_run_as_it_comes(self):
        self.assertTrue(os.access(REPO / 'install.sh', os.X_OK))

    def test_install_steps_start_the_background_services(self):
        shown = self.run_setup().stdout
        # Schedules, thumbnails and notifications run outside the web container.
        self.assertIn('docker compose up -d\n', shown)

    def settings(self):
        return dict(line.split('=', 1) for line in (self.repo / '.env').read_text().splitlines() if '=' in line and not line.startswith('#'))

    def test_url_connects_https_office_and_passkeys_to_the_owner_address(self):
        done = self.run_setup('--url', 'https://nas.example.com')
        self.assertEqual(done.returncode, 0, done.stderr)
        env = self.settings()
        self.assertEqual(env['NAS_PUBLIC_ORIGIN'], 'https://nas.example.com')
        self.assertEqual(env['NAS_OFFICE_PUBLIC_URL'], 'https://nas.example.com/office-server')
        self.assertIn('compose.https.yaml', env['COMPOSE_FILE'])
        self.assertEqual((env['NAS_SITE_HOST'], env['NAS_SITE_TLS'], env['NAS_SITE_HSTS']), ('nas.example.com', '', '31536000'))
        self.assertIn(env['NAS_NETWORK_PREFIX'] + '.2', env['NAS_TRUSTED_PROXIES'].split(','))

    def test_apps_get_names_of_their_own(self):
        self.assertEqual(self.run_setup('--url', 'https://nas.example.com').returncode, 0)
        env = self.settings()
        self.assertEqual((env['NAS_APP_DOMAIN'], env['NAS_APP_ISSUER']), ('apps.nas.example.com', ''))
        self.assertTrue(env['COMPOSE_FILE'].endswith('compose.https.yaml:compose.apps.yaml'))
        (self.repo / '.env').unlink()
        self.assertEqual(self.run_setup('--url', 'https://nas.example.com', '--own-proxy').returncode, 0)
        self.assertEqual(self.settings()['NAS_APP_DOMAIN'], '')
        (self.repo / '.env').unlink()
        self.assertEqual(self.run_setup('--url', 'https://nas.example.com', '--own-proxy', '--app-domain', 'my-apps.example.net').returncode, 0)
        self.assertEqual(self.settings()['NAS_APP_DOMAIN'], 'my-apps.example.net')
        self.assertNotIn('compose.apps.yaml', self.settings()['COMPOSE_FILE'])
        (self.repo / '.env').unlink()
        # A wildcard above the NAS address would answer for the NAS itself.
        for args in (('--app-domain', 'apps.example.com'), ('--url', 'https://nas.example.com', '--app-domain', 'nas.example.com'),
                     ('--url', 'https://nas.example.com', '--app-domain', 'example.com'), ('--url', 'https://nas.example.com', '--app-domain', 'a b')):
            self.assertNotEqual(self.run_setup(*args).returncode, 0, args)

    def test_home_opens_at_the_address_of_this_machine_for_the_home_only(self):
        done = self.run_setup('--home', '192.168.0.7')
        self.assertEqual(done.returncode, 0, done.stderr)
        env = self.settings()
        self.assertEqual((env['NAS_SITE_KIND'], env['NAS_SITE_HOST'], env['NAS_PUBLIC_ORIGIN'], env['NAS_APP_DOMAIN']), ('home', '192.168.0.7', '', ''))
        # Docker hides who comes in over IPv6, so only IPv4 is opened.
        self.assertEqual((env['NAS_HTTP_PORT'], env['NAS_HTTPS_PORT']), ('0.0.0.0:80', '0.0.0.0:443'))
        self.assertEqual(env['NAS_OFFICE_PUBLIC_URL'], '/office-server')
        self.assertIn('compose.https.yaml', env['COMPOSE_FILE'])
        self.assertNotIn('compose.apps.yaml', env['COMPOSE_FILE'])
        self.assertIn('open https://192.168.0.7\n', done.stdout)
        (self.repo / '.env').unlink()
        for args in (('--home', '8.8.8.8'), ('--home', '127.0.0.1'), ('--home', 'nas.local'), ('--home', 'fd00::1'), ('--home', '192.168.0.7', '--url', 'https://nas.example.com')):
            self.assertNotEqual(self.run_setup(*args).returncode, 0, args)
        self.assertFalse((self.repo / '.env').exists())

    def test_photos_are_dated_in_the_zone_of_this_machine(self):
        import setup
        self.assertEqual(self.run_setup('--home', '192.168.0.7').returncode, 0)
        self.assertEqual(self.settings()['NAS_TIMEZONE'], setup.time_zone())
        with tempfile.TemporaryDirectory() as temp:
            zone = Path(temp) / 'zones/Asia/Seoul'
            zone.parent.mkdir(parents=True)
            zone.write_text('')
            link = Path(temp) / 'localtime'
            link.symlink_to(zone)
            self.assertEqual(setup.time_zone(link, Path(temp) / 'zones'), 'Asia/Seoul')
            # A copied file instead of a link says nothing about its name.
            self.assertEqual(setup.time_zone(zone, Path(temp) / 'elsewhere'), 'UTC')

    def test_features_are_chosen_by_name_and_bring_what_they_need(self):
        for given, stored in (([], ''), (['--features', 'light'], ''), (['--features', 'office, nfs'], 'nfs,antivirus,office'),
                              (['--features', 'all'], 'smb,nfs,sftp,tv,antivirus,documents,office,pdf')):
            self.assertEqual(self.run_setup(*given).returncode, 0)
            self.assertEqual(self.settings()['COMPOSE_PROFILES'], stored)
            (self.repo / '.env').unlink()
        self.assertNotEqual(self.run_setup('--features', 'office,nope').returncode, 0)
        self.assertFalse((self.repo / '.env').exists())

    def test_no_url_leaves_the_address_empty_instead_of_using_another_site(self):
        self.assertEqual(self.run_setup().returncode, 0)
        env = self.settings()
        self.assertEqual(env['NAS_PUBLIC_ORIGIN'], '')
        self.assertNotIn('compose.https.yaml', env['COMPOSE_FILE'])
        self.assertNotIn('shnas.cloud', (self.repo / '.env').read_text())

    def test_own_proxy_and_self_signed_modes(self):
        self.assertNotEqual(self.run_setup('--own-proxy').returncode, 0)
        self.assertNotEqual(self.run_setup('--url', 'https://nas.example.com', '--own-proxy', '--self-signed').returncode, 0)
        self.assertEqual(self.run_setup('--url', 'https://nas.example.com', '--own-proxy').returncode, 0)
        self.assertNotIn('compose.https.yaml', self.settings()['COMPOSE_FILE'])
        (self.repo / '.env').unlink()
        self.assertEqual(self.run_setup('--url', 'https://nas.home.arpa', '--self-signed').returncode, 0)
        env = self.settings()
        self.assertEqual((env['NAS_SITE_TLS'], env['NAS_SITE_HSTS']), ('tls internal', '0'))

    def test_only_an_address_a_certificate_can_use_is_accepted(self):
        sys.path.insert(0, str(REPO / 'scripts'))
        import setup
        self.assertEqual(setup.public_host('https://nas.example.com/'), 'nas.example.com')
        for url in ('nas.example.com', 'http://nas.example.com', 'https://nas.example.com:8443', 'https://192.168.0.5', 'https://nas',
                    'https://nas.example.com/x', 'https://a@nas.example.com', 'https://nas.example.com {'):
            with self.assertRaises(SystemExit, msg=url):
                setup.public_host(url)

    def test_network_avoids_routes_already_in_use(self):
        sys.path.insert(0, str(REPO / 'scripts'))
        import setup
        routes = Path(self.tmp.name) / 'route'
        head = 'Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n'
        routes.write_text(head + 'eth0 00000000 0100000A 3 0 0 0 00000000 0 0 0\n')
        self.assertEqual(setup.free_network(str(routes)), '10.231.76')
        routes.write_text(head + 'br0 004CE70A 00000000 1 0 0 0 00FEFFFF 0 0 0\n')  # 10.231.76.0/23
        self.assertEqual(setup.free_network(str(routes)), '10.231.78')

    def kit(self, *args, password='correct horse battery'):
        secret = Path(self.tmp.name) / 'password'
        secret.write_text(password + '\n')
        return subprocess.run([sys.executable, 'scripts/recovery_kit.py', *map(str, args), '--password-file', str(secret)], cwd=self.repo, capture_output=True, text=True)

    def test_a_recovery_kit_sets_up_a_new_server_with_the_old_keys(self):
        self.assertEqual(self.run_setup('--user', 'ann').returncode, 0)
        old, data = self.settings(), self.repo / 'data'
        (data / '.shnas-rclone/rclone.conf').write_text('[drive]\ntype = drive\ntoken = abc\n')
        with sqlite3.connect(data / '.shnas.db') as db:
            db.execute('CREATE TABLE backup_schedules(target,scope,deleted,last_run)')
            db.executemany('INSERT INTO backup_schedules VALUES(?,?,?,?)', [('rclone://old/a', 'system', 0, 5), ('rclone://c-0123456789/nas', 'system', 0, 7), ("rclone://drive/my nas", 'system', 0, 9), ('rclone://gone/x', 'system', 1, 99), ('rclone://part/x', 'home', 0, 99)])
            db.execute('CREATE TABLE storage_pools(id,encrypted,state)')
            db.executemany('INSERT INTO storage_pools VALUES(?,?,?)', [('p1', 1, 'active'), ('p2', 0, 'active'), ('p3', 1, 'removed')])
        # A location connected in the web page keeps its sign-in in files of its own.
        connected = data / '.shnas-rclone/connections'
        connected.mkdir(mode=0o700)
        parts = {'c-0123456789.json': '{"name":"c-0123456789","updated":77}', 'c-0123456789-89abcdef.hosts': 'nas ssh-ed25519 AAAA\n'}
        for name, text in {**parts, '.c-0123456789.x.staged': 'half', 'notes.txt': 'x'}.items():
            (connected / name).write_text(text)
        file = Path(self.tmp.name) / 'nas.kit'
        self.assertIn('the key of storage pool p1 is missing', self.kit('save', file).stderr)
        (data / '.shnas-pool-keys').mkdir(mode=0o700)
        (data / '.shnas-pool-keys/p1.key').write_text('ab' * 32)
        self.assertIn('the sign-in for rclone://c-0123456789/nas is missing', self.kit('save', file).stderr)
        parts['c-0123456789.conf'] = '[c-0123456789]\ntype = sftp\npass = abc-web\n'
        (connected / 'c-0123456789.conf').write_text(parts['c-0123456789.conf'])
        self.assertNotEqual(self.kit('save', file, password='short').returncode, 0)
        self.assertFalse(file.exists())
        done = self.kit('save', file)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(file.stat().st_mode & 0o777, 0o600)
        note = data / '.shnas-recovery-kit.json'
        self.assertEqual(note.stat().st_mode & 0o777, 0o644)
        signed = json.loads(note.read_text())['locations']
        self.assertEqual(len(signed), 4)
        self.assertIn(hmac.new(old['NAS_SECRET'].encode(), b'shnas/recovery-kit/pool/v1\0p1', 'sha256').hexdigest(), signed)
        self.assertIn(hmac.new(old['NAS_SECRET'].encode(), b'shnas/recovery-kit/v2\0rclone://c-0123456789/nas\x0077', 'sha256').hexdigest(), signed)
        self.assertNotIn('rclone', note.read_text())
        self.assertEqual([p.name for p in data.glob('.shnas-recovery-kit.*')], [note.name])
        secrets = [old[name].strip("'") for name in ('NAS_SECRET', 'NAS_BACKUP_KEK', 'NAS_BACKUP_KEYRING', 'NAS_TOTP_KEYRING')]
        for text in (file.read_text(), note.read_text(), done.stdout + done.stderr):
            for value in secrets + ['token = abc', 'abc-web', 'ab' * 32]:
                self.assertNotIn(value, text)
        self.assertNotEqual(self.kit('save', file).returncode, 0, 'a kit is never overwritten')
        self.assertEqual(self.kit('check', file).returncode, 0)
        self.assertIn('wrong password', self.kit('check', file, password='another password').stderr)
        changed = json.loads(file.read_text())
        changed['data'] = changed['data'][:40] + ('A' if changed['data'][40] != 'A' else 'B') + changed['data'][41:]
        damaged = Path(self.tmp.name) / 'damaged.kit'
        damaged.write_text(json.dumps(changed))
        self.assertIn('damaged', self.kit('check', damaged).stderr)

        # Another machine: nothing is left but the kit.
        shutil.rmtree(data)
        (self.repo / '.env').unlink()
        secret = str(Path(self.tmp.name) / 'password')
        self.kit('check', file)
        done = self.run_setup('--recover', str(file), '--password-file', secret, '--port', '9000')
        self.assertEqual(done.returncode, 0, done.stderr)
        new = self.settings()
        for name in ('NAS_SECRET', 'NAS_TOTP_KEYRING', 'NAS_BACKUP_KEK', 'NAS_BACKUP_KEYRING', 'NAS_USER'):
            self.assertEqual(new[name], old[name], name)
        self.assertNotEqual(new['NAS_OFFICE_JWT_SECRET'], old['NAS_OFFICE_JWT_SECRET'])
        self.assertEqual(new['NAS_WEB_PORT'], '9000')
        self.assertIn('token = abc', (data / '.shnas-rclone/rclone.conf').read_text())
        self.assertEqual({path.name: path.read_text() for path in connected.iterdir()}, parts)
        self.assertEqual({path.stat().st_mode & 0o777 for path in connected.iterdir()}, {0o600})
        self.assertEqual(connected.stat().st_mode & 0o777, 0o700)
        self.assertEqual({path.name: path.read_text() for path in (data / '.shnas-pool-keys').iterdir()}, {'p1.key': 'ab' * 32})
        self.assertEqual((data / '.shnas-pool-keys/p1.key').stat().st_mode & 0o777, 0o600)
        self.assertIn("recover restore 'rclone://drive/my nas'\n", done.stdout)
        self.assertLess(done.stdout.index('recover restore'), done.stdout.index('compose up -d'))
        self.assertNotIn('password:', done.stdout)

    @unittest.skipUnless(shutil.which('docker'), 'docker is required')
    def test_every_default_service_image_is_built_or_pinned_to_a_registry(self):
        self.assertEqual(self.run_setup('--features', 'all').returncode, 0)
        env = {k: v for k, v in os.environ.items() if not k.startswith(('NAS_', 'COMPOSE_'))}
        shown = subprocess.run(['docker', 'compose', 'config', '--format', 'json'], cwd=self.repo, env=env, capture_output=True, text=True)
        self.assertEqual(shown.returncode, 0, shown.stderr)
        config = json.loads(shown.stdout)
        self.assertEqual([name for name, volume in config['volumes'].items() if volume.get('external')], [], 'a new machine has no volumes yet')
        services = config['services']
        self.assertIn('clamav', services)
        built = {s.get('image') for s in services.values() if s.get('build')}
        for name, service in services.items():
            image = service.get('image')
            self.assertTrue(service.get('build') or image in built or '@sha256:' in (image or ''), f'{name}: {image} cannot be obtained')
        self.assertEqual(json.loads(services['web']['environment']['NAS_TOTP_KEYRING']).keys(), {'1'})


if __name__ == '__main__':
    unittest.main()
