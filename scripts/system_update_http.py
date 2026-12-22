#!/usr/bin/env python3
"""The update button end to end up to the host: who may ask, and what reaches the updater service."""
import argparse, json, sqlite3, sys, tempfile, time
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / 'scripts'))
from app_center_socket_test import free_port
from r205_foundation_http import Client, server, verifier


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    binary, checks, path = p.parse_args().binary.resolve(), [], '/api/v2/admin/system-update'

    def check(name, passed, detail=''):
        checks.append(bool(passed))
        print(('ok   ' if passed else 'FAIL ') + name, '' if passed else detail, flush=True)

    with tempfile.TemporaryDirectory(prefix='shnas-up-') as tmp:
        data, port = Path(tmp) / 'data', free_port()
        data.mkdir(mode=0o700)
        with server(binary, data, REPO / 'web', port):
            pass
        with sqlite3.connect(data / '.shnas.db') as db:
            db.execute("INSERT INTO settings(name,value) VALUES('admin_mfa_required','0') ON CONFLICT(name) DO UPDATE SET value='0'")
            for name, role in (('boss', 'admin'), ('person', 'user')):
                db.execute('INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created,guest,must_change_password) VALUES(?,?,?,?,0,?,?,0,0)',
                           (name, name, role, verifier(), 'active', int(time.time())))
        db.close()
        with server(binary, data, REPO / 'web', port) as nas:
            boss = Client(nas.base)
            boss.login('boss')
            check('an install from prebuilt images shows no button', boss.request('GET', path)[1]['supported'] is False)
            check('and takes no request', boss.request('POST', path, {'v': 1, 'action': 'check'})[0] == 409)
        with server(binary, data, REPO / 'web', port, extra_env={'NAS_SOURCE_BUILD': '1'}) as nas:
            boss, person, nobody = Client(nas.base), Client(nas.base), Client(nas.base)
            boss.login('boss')
            person.login('person')
            status, body = boss.request('GET', path)
            check('without the host service the page can say so', status == 200 and body['supported'] and not body['installed'], (status, body))
            (data / '.updater/inbox').mkdir(parents=True)
            seen, inbox = 'a' * 40, data / '.updater/inbox/request.json'
            (data / '.updater/status.json').write_text(json.dumps({'v': 1, 'state': 'idle', 'latest': seen, 'count': 1, 'checked': 1}))
            order = {'v': 1, 'action': 'apply', 'revision': seen}
            check('a visitor is refused', nobody.request('GET', path)[0] == 401 and nobody.request('POST', path, order)[0] == 401)
            check('other people are refused', person.request('GET', path)[0] == 403 and person.request('POST', path, order)[0] == 403)
            token, boss.csrf = boss.csrf, 'wrong'
            check('a wrong CSRF token is refused', boss.request('POST', path, order)[0] == 403)
            boss.csrf = token
            check('another version is refused', boss.request('POST', path, {**order, 'revision': 'b' * 40})[0] == 409)
            check('nothing reached the host so far', not inbox.exists())
            status, body = boss.request('POST', path, order)
            check('an administrator starts the update', status == 202 and body['waiting'] is True, (status, body))
            check('the host sees only the version', json.loads(inbox.read_text()) == {'action': 'apply', 'revision': seen})
            check('a second request waits its turn', boss.request('POST', path, order)[0] == 409)
        with sqlite3.connect(data / '.shnas.db') as db:
            check('the activity log names who started it', db.execute("SELECT actor_id,detail FROM audit_log WHERE action='system.update.requested'").fetchall() == [('boss', seen)])
        db.close()
    print(json.dumps({'passed': all(checks), 'count': len(checks)}))
    return 0 if all(checks) else 1


if __name__ == '__main__':
    raise SystemExit(main())
