#!/usr/bin/env python3
"""scripts/install.py: what it chooses, refuses and goes on with. Docker is a stand-in here."""
import contextlib, io, os, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest import mock

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / 'scripts'))
import install

REAL_RUN = subprocess.run


class InstallTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name) / 'repo'
        (self.repo / 'scripts').mkdir(parents=True)
        for name in ('.env.example', 'compose.yaml', 'compose.build.yaml', 'compose.components.yaml', 'rust/src/components.json', 'scripts/setup.py', 'scripts/components.py', 'scripts/update.py'):
            (self.repo / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(REPO / name, self.repo / name)
        self.commands, self.broken, self.asked = [], '', []

    def run_program(self, argv, **kw):
        if 'scripts/setup.py' in argv:
            return REAL_RUN(argv, **kw)
        self.commands.append(' '.join(map(str, argv)))
        return subprocess.CompletedProcess(argv, int(bool(self.broken) and self.broken in self.commands[-1]), '', '')

    def answer(self, question):
        self.asked.append(question)
        return self.answers.pop(0)

    def install(self, *args, ports=(), memory=8, answers=None):
        self.answers = list(answers or [])
        shown, stdin = io.StringIO(), mock.Mock(isatty=lambda: answers is not None)
        with mock.patch.multiple(install, REPO=self.repo, KOREAN=False, check_machine=lambda folder: memory, docker_command=lambda: ['docker'],
                                 listening=lambda: set(ports), healthy=lambda port: True), \
                mock.patch.object(install.subprocess, 'run', self.run_program), mock.patch('builtins.input', self.answer), \
                mock.patch.object(sys, 'argv', ['install.py', *args]), mock.patch.object(sys, 'stdin', stdin), contextlib.redirect_stdout(shown):
            install.main()
        return shown.getvalue(), install_settings(self.repo)

    def refused(self, *args, **kw):
        with self.assertRaises(SystemExit) as stop, contextlib.redirect_stderr(io.StringIO()):
            self.install(*args, **kw)
        self.assertNotIn(stop.exception.code, (0, None))
        return str(stop.exception.code)

    def test_enter_alone_gives_a_nas_for_the_home(self):
        shown, env = self.install('--home', '192.168.0.7')
        self.assertEqual((env['NAS_SITE_KIND'], env['NAS_SITE_HOST']), ('home', '192.168.0.7'))
        self.assertIn('  https://shnas.local\n  https://192.168.0.7\n', shown)
        self.assertIn(env['NAS_PASSWORD'], shown)
        self.assertEqual([c for c in self.commands if 'docker' in c], ['docker compose build web', 'docker compose up -d'])
        with mock.patch('builtins.input', return_value=''), mock.patch.object(install, 'KOREAN', False), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(install.choose(), ['--home'])

    def test_questions_lead_to_a_domain_or_this_computer(self):
        shown, env = self.install(answers=['4', '2', '', '2', 'nas.example.org', '7', '2', 'n'])
        self.assertEqual(env['NAS_PUBLIC_ORIGIN'], 'https://nas.example.org')
        self.assertEqual(env['COMPOSE_PROFILES'], 'smb,antivirus,documents')
        self.assertFalse(any('install_host_services' in c for c in self.commands))
        (self.repo / '.env').unlink()
        shown, env = self.install(answers=['3', '', 'y'])
        self.assertNotIn('compose.https.yaml', env['COMPOSE_FILE'])
        self.assertIn('http://127.0.0.1:8080\n', shown)
        self.assertTrue(any('install_host_services' in c for c in self.commands))

    def test_a_port_in_use_is_named_before_anything_is_written(self):
        self.assertIn('443', self.refused('--home', '192.168.0.7', ports=[443]))
        self.assertIn('80', self.refused('--url', 'https://nas.example.org', ports=[80]))
        self.assertFalse((self.repo / '.env').exists())
        self.assertEqual(self.commands, [])
        _, env = self.install('--url', 'https://nas.example.org', '--own-proxy', ports=[80, 443, 8080, 8090])
        self.assertEqual(env['NAS_WEB_PORT'], '8091')

    def test_running_it_again_goes_on_and_keeps_the_settings(self):
        self.broken = 'compose build'
        self.assertIn('again', self.refused('--local'))
        before = (self.repo / '.env').read_text()
        self.broken = ''
        shown, env = self.install('--yes', ports=[80, 443, 8080])
        self.assertEqual((self.repo / '.env').read_text(), before)
        self.assertNotIn(env['NAS_PASSWORD'], shown)
        self.refused('--home', '192.168.0.7')
        self.assertEqual((self.repo / '.env').read_text(), before)

    def test_it_starts_light_and_says_what_share_links_need(self):
        shown, env = self.install('--local')
        self.assertEqual(env['COMPOSE_PROFILES'], '')
        self.assertIn('compose.components.yaml', env['COMPOSE_FILE'].split(':'))
        self.assertIn('add the virus scanner', shown)
        (self.repo / '.env').unlink()
        shown, env = self.install('--local', '--features', 'office')
        self.assertEqual(env['COMPOSE_PROFILES'], 'antivirus,office')
        self.assertNotIn('add the virus scanner', shown)

    def test_choices_that_do_not_go_together_are_refused(self):
        self.refused('--local', '--url', 'https://nas.example.org')
        self.refused('--recover', 'nas.kit')
        self.refused('--local', '--no-such-choice')
        self.assertFalse((self.repo / '.env').exists())

    def test_used_ports_are_read_from_the_system(self):
        table = self.repo / 'tcp'
        table.write_text('  sl  local_address rem_address   st\n   0: 00000000:0050 00000000:0000 0A 0\n   1: 0100007F:01BB 0100007F:1234 01 0\n')
        self.assertEqual(install.listening((str(table), str(table) + '-missing')), {80})
        self.assertAlmostEqual(install.memory_gb('MemTotal:        2097152 kB\nMemFree: 1 kB\n'), 2)


def install_settings(repo):
    with mock.patch.object(install, 'REPO', repo):
        return install.settings()


if __name__ == '__main__':
    unittest.main()
