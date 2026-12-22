#!/usr/bin/env python3
"""The App Center installed by install_host_services.py must open through shNAS itself, with no extra port."""
import argparse, json, os, shutil, socket, sqlite3, stat, subprocess, sys, tempfile, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / 'scripts'))
from r205_foundation_http import Client, server, verifier
from install_host_services import app_center_python


def free_port():
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    binary, checks = p.parse_args().binary.resolve(), []

    def check(name, passed, detail=''):
        checks.append(bool(passed))
        print(('ok   ' if passed else 'FAIL ') + name, '' if passed else detail, flush=True)

    with tempfile.TemporaryDirectory(prefix='shnas-ac-') as tmp:
        base, port = Path(tmp), free_port()
        repo, data, dest = base / 'repo', base / 'data', base / 'dest'
        data.mkdir(mode=0o700)
        (repo / 'scripts').mkdir(parents=True)
        for name in ('install_host_services.py', 'app_center.py', 'app_center_manifest.py'):
            shutil.copy(REPO / 'scripts' / name, repo / 'scripts')
        shutil.copytree(REPO / 'deploy/app-center', repo / 'deploy/app-center')
        (repo / '.env').write_text(f'NAS_DATA_ROOT={data}\nNAS_WEB_PORT={port}\n')
        with server(binary, data, REPO / 'web', port):
            pass
        with sqlite3.connect(data / '.shnas.db') as db:
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            for name, role in (('boss', 'admin'), ('person', 'user')):
                db.execute('INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,0,?,?,0,0)',
                           (name, name, role, verifier(), 'active', int(time.time())))
        db.close()
        subprocess.run([sys.executable, '-B', 'scripts/install_host_services.py', '--dest', str(dest), '--only', 'app-center'], cwd=repo, check=True)
        config = dest / 'etc/shnas/app-center/config.json'
        cfg = json.loads(config.read_text())
        check('the service opens no port of its own', cfg['listen_port'] == 0 and cfg['socket'] == str(data / '.app-center/control.sock'), cfg)
        cfg['public_base'] = 'apps.example.com'
        config.write_text(json.dumps(cfg))
        subprocess.run([sys.executable, '-B', 'scripts/install_host_services.py', '--dest', str(dest), '--only', 'app-center'], cwd=repo, check=True)
        cfg = json.loads(config.read_text())
        check('installing again keeps settings made by hand', cfg['public_base'] == 'apps.example.com')
        check('settings are private', stat.S_IMODE(config.stat().st_mode) == 0o600)
        # Only the folders move into the test directory; Docker and the firewall are left alone.
        cfg.update(state_root=str(base / 'state'), library_root=str(base / 'library'), catalog=str(config.with_name('catalog.json')),
                   firewall=False, private_listeners=False, public_base='')
        config.write_text(json.dumps(cfg))
        with server(binary, data, REPO / 'web', port) as nas:
            boss, person, nobody = Client(nas.base), Client(nas.base), Client(nas.base)
            boss.login('boss')
            person.login('person')
            origin = {'Origin': nas.base}
            path = '/api/v2/app-center/'
            status, body = boss.request('GET', path + 'catalog')
            check('without the service the page can say so', status == 404 and body['error']['code'] == 'not-found', (status, body))
            # The service sees only the Python environment the installer makes for it.
            app_center_python(dest)
            code = dest / 'usr/local/libexec/shnas'
            command = [str(code / 'app-center-python/bin/python3'), '-I', '-B', str(code / 'app-center/app_center.py'), '--config', str(config)]
            service = subprocess.Popen(command)
            try:
                sock = Path(cfg['socket'])
                for _ in range(150):
                    status, body = boss.request('GET', path + 'catalog')
                    if status == 200:
                        break
                    if service.poll() is not None:
                        raise SystemExit('the App Center stopped right after starting')
                    time.sleep(.1)
                check('an administrator opens the App Center', status == 200 and body['can_manage'] is True, (status, body))
                check('only the shNAS account may use the socket', stat.S_IMODE(sock.stat().st_mode) == 0o600)
                status, body = person.request('GET', path + 'catalog')
                check('other people only see the list', status == 200 and body['can_manage'] is False, (status, body))
                check('a visitor is refused', nobody.request('GET', path + 'catalog')[0] == 401)
                status, manifest = boss.request('GET', path + 'addons/template')
                preview = {'v': 1, 'manifest': manifest}
                status, plan = boss.request('POST', path + 'addons/preview', preview, headers=origin)
                check('an administrator previews an add-on', status == 200 and plan.get('plan_id'), (status, plan))
                check('other people cannot', person.request('POST', path + 'addons/preview', preview, headers=origin)[0] == 403)
                check('another site cannot', boss.request('POST', path + 'addons/preview', preview, headers={'Origin': 'https://evil.example'})[0] == 403)
                token, boss.csrf = boss.csrf, 'wrong'
                check('a wrong CSRF token is refused', boss.request('POST', path + 'addons/preview', preview, headers=origin)[0] == 403)
                boss.csrf = token
                status, body = boss.request('POST', path + 'addons/register', {**preview, 'expected_plan': plan['plan_id']}, headers=origin)
                check('an administrator registers an add-on', status == 200 and body['registered'], (status, body))
                status, body = boss.request('GET', path + 'catalog')
                check('the add-on is listed', [app['id'] for app in body['apps']] == [manifest['id']], body)
            finally:
                service.terminate()
                service.wait(30)
            status, body = boss.request('GET', path + 'catalog')
            check('a stopped service is reported', status in (404, 503), (status, body))
            # The data folder belongs to the container, so a swapped folder must not be trusted.
            shutil.rmtree(sock.parent)
            (base / 'elsewhere').mkdir()
            sock.parent.symlink_to(base / 'elsewhere')
            check('a replaced socket folder is refused', subprocess.run(command, capture_output=True, timeout=30).returncode != 0 and not list((base / 'elsewhere').iterdir()))
    print(json.dumps({'passed': all(checks), 'count': len(checks)}))
    return 0 if all(checks) else 1


if __name__ == '__main__':
    raise SystemExit(main())
