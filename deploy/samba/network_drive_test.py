#!/usr/bin/env python3
"""The parts of the network drive that need no Samba. live_test.py drives the built image."""
import copy, json, os, re, tempfile, unittest
from unittest import mock
from pathlib import Path

import network_drive as drive

NT = '8846F7EAEE8FB117AD06BDD830B7586C'
GOOD = {'v': 1, 'network': True,
        'accounts': [{'name': 'Ann', 'nt': NT}, {'name': 'bob.k', 'nt': NT}],
        'shares': [{'name': 'shared', 'path': 'shared', 'write': ['Ann'], 'read': ['bob.k']},
                   {'name': 'Family photos', 'path': 'teams/pool-1/0b1c', 'write': [], 'read': ['bob.k']},
                   {'name': 'bob.k 2', 'path': 'homes/id-bob', 'write': ['bob.k'], 'read': []}]}


def with_change(change):
    data = copy.deepcopy(GOOD)
    change(data)
    return json.dumps(data)


class NetworkDrive(unittest.TestCase):
    def test_a_list_of_any_other_shape_is_refused(self):
        drive.check(json.dumps(GOOD))
        changes = {
            'version': lambda d: d.update(v=2),
            'switch': lambda d: d.update(network='yes'),
            'line break in a name': lambda d: d['accounts'][0].update(name='x\n[evil]'),
            'percent in a name': lambda d: d['accounts'][0].update(name='%U'),
            'same name twice': lambda d: d['accounts'][0].update(name='BOB.K'),
            'hash': lambda d: d['accounts'][0].update(nt='x'),
            'way out': lambda d: d['shares'][2].update(path='homes/../.shnas.db'),
            'absolute path': lambda d: d['shares'][2].update(path='/etc'),
            'all homes': lambda d: d['shares'][2].update(path='homes'),
            'dots inside a pool path': lambda d: d['shares'][1].update(path='teams/a/..'),
            'settings in a folder name': lambda d: d['shares'][1].update(name='a]\nroot preexec = x'),
            'global': lambda d: d['shares'][1].update(name='Global'),
            'unknown person': lambda d: d['shares'][1].update(read=['eve']),
            'folder twice': lambda d: d['shares'][1].update(name='SHARED'),
        }
        for label, change in changes.items():
            with self.subTest(label), self.assertRaises(ValueError):
                drive.check(with_change(change))

    def test_settings_name_exactly_who_may_do_what(self):
        access = drive.check(json.dumps(GOOD))
        ids = drive.system_ids(access['accounts'])
        ann, bob = f"n{ids['Ann']}", f"n{ids['bob.k']}"
        files = drive.render(access, ['127.0.0.1'])
        common, photos, home = re.split(r'\n\[', files['smb.conf'])[1:]
        self.assertIn(f"valid users = {' '.join(sorted([ann, bob]))}\n", common)
        self.assertIn(f'write list = {ann}\n', common)
        self.assertNotIn('write list', photos)
        self.assertIn(f'valid users = {bob}\n', home)
        self.assertEqual(files['smb.conf'].count('read only = yes'), 3)
        self.assertTrue(files['usermap'].endswith('!nobody = *\n'))
        self.assertIn(f'nobody:65534:{"X" * 32}:{"X" * 32}:[DU', files['smbpasswd'])
        self.assertNotIn('Family photos', drive.render(access, [], lambda path: 'teams' not in str(path))['smb.conf'])
        # A number must not move to someone else while connections are open.
        self.assertEqual(drive.system_ids(['zed', 'Ann', 'aaa'])['Ann'], ids['Ann'])

    def test_the_fixed_settings_stay_strict(self):
        for line in ('map to guest = Never', 'restrict anonymous = 2', 'server min protocol = SMB2_10', 'server signing = mandatory',
                     'bind interfaces only = yes', 'hosts deny = ALL', 'guest ok = no', 'follow symlinks = no', 'wide links = no', 'delete veto files = no'):
            self.assertIn(f'   {line}\n', drive.GLOBAL)
        for name in ('.trash', '.versions', '.uploads', '.thumbs', '.previews', '.shnas-sync-state', '.zfs', '.shnas.db*'):
            self.assertIn(name, drive.HIDDEN)

    def test_only_who_lost_a_right_is_signed_out(self):
        old = drive.check(json.dumps(GOOD))
        lost = lambda change: drive.lost_something(old, drive.check(with_change(change)))
        self.assertEqual(lost(lambda d: None), set())
        self.assertEqual(lost(lambda d: d['shares'][0].update(write=['Ann', 'bob.k'], read=[])), set())
        self.assertEqual(lost(lambda d: d['shares'][0].update(write=[], read=['Ann', 'bob.k'])), {'Ann'})
        self.assertEqual(lost(lambda d: d['shares'].pop(1)), {'bob.k'})
        self.assertEqual(lost(lambda d: d['shares'][2].update(path='homes/other')), {'bob.k'})
        self.assertEqual(lost(lambda d: d['accounts'][0].update(nt=NT[::-1])), {'Ann'})

    def test_only_private_addresses_of_the_machine_itself(self):
        text = """1: lo    inet 127.0.0.1/8 scope host lo
2: eth0    inet 192.168.0.5/24 brd 192.168.0.255 scope global eth0
2: eth0    inet 203.0.113.9/24 scope global eth0
2: eth0    inet6 fe80::1/64 scope link
2: eth0    inet6 fd00::5/64 scope global
3: tailscale0    inet 100.66.1.2/32 scope global tailscale0
4: docker0    inet 172.17.0.1/16 scope global docker0
5: br-12ab    inet 172.18.0.1/16 scope global br-12ab"""
        self.assertEqual(drive.home_addresses(text), [('eth0', '192.168.0.5/24'), ('eth0', 'fd00::5/64'), ('tailscale0', '100.66.1.2/32')])

    def test_the_recycle_bin_forgets_old_files_and_follows_no_link(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'keep').mkdir()
            (root / '#recycle/a').mkdir(parents=True)
            for name in ('keep/file', '#recycle/a/old', '#recycle/new'):
                (root / name).write_text('x')
            os.utime(root / 'keep/file', (1, 1))
            os.utime(root / '#recycle/a/old', (1, 1))
            (root / '#recycle/link').symlink_to(root / 'keep')
            self.assertEqual(drive.empty_recycle(root, 30), 1)
            self.assertTrue((root / 'keep/file').exists() and (root / '#recycle/new').exists())
            self.assertFalse((root / '#recycle/a/old').exists())
            (root / 'other').mkdir()
            (root / 'other/#recycle').symlink_to(root / 'keep')
            self.assertEqual(drive.empty_recycle(root / 'other', 30), 0)

    def test_the_name_is_answered_without_the_drive_only_on_a_nas_at_home(self):
        with tempfile.TemporaryDirectory() as work:
            for at_home, on, expected in ((False, False, []), (True, False, ['web.service']), (True, True, ['smb.service', 'web.service']), (False, True, ['smb.service'])):
                nas = drive.NetworkDrive()
                nas.windows.want, nas.mac.want = mock.Mock(), mock.Mock()
                with mock.patch.multiple(drive, WORK=Path(work), AT_HOME=at_home):
                    nas.announce([('eth0', '192.168.0.7/24')], on)
                    nas.announce([('eth0', '192.168.0.7/24')], on)
                    self.assertEqual(sorted(path.name for path in Path(work).glob('*.service')), expected)
                    self.assertEqual([bool(call.args[0]) for call in nas.windows.want.call_args_list], [on, on])
                    self.assertEqual([(bool(call.args[0]), call.kwargs['again']) for call in nas.mac.want.call_args_list], [(bool(expected), bool(expected)), (bool(expected), False)])
                    nas.announce([], on)
                    self.assertIsNone(nas.mac.want.call_args.args[0])
                    for path in Path(work).glob('*.service'):
                        path.unlink()

    def test_compose_gives_the_service_folders_only(self):
        text = (Path(__file__).resolve().parents[2] / 'compose.yaml').read_text()
        block = re.split(r'\n(?:  # Antivirus|  [a-z-]+:\n)', text.split('\n  samba:\n', 1)[1])[0]
        mounts = [line.strip()[2:] for line in block.split('    volumes:\n', 1)[1].splitlines() if line.startswith('      - ')]
        data = '${NAS_DATA_ROOT:-/srv/shnas-data}'
        self.assertEqual(mounts, [f'{data}/{name}:/shares/{name}' for name in ('shared', 'homes', 'teams')] + ['samba-state:/var/lib/samba', 'samba-control:/run/shnas-smb'])
        for secret in ('NAS_SECRET', 'PASSWORD', 'KEYRING', 'docker.sock', 'privileged: true'):
            self.assertNotIn(secret, block)
        self.assertIn('cap_drop: ["ALL"]', block)
        self.assertIn('read_only: true', block)


if __name__ == '__main__':
    unittest.main()
