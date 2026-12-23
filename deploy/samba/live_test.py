#!/usr/bin/env python3
"""Drives the built SMB image with a real client: rights, revocation, recycle bin, refusals.

    python3 deploy/samba/live_test.py IMAGE

Uses a private Docker network and a temporary folder. Nothing of a running NAS is touched.
"""
import json, os, subprocess, sys, tempfile, time, uuid
from pathlib import Path

IMAGE = sys.argv[1]
TAG = 'shnas-smb-test-' + uuid.uuid4().hex[:8]
CAPS = ['CHOWN', 'KILL', 'NET_BIND_SERVICE', 'SETGID', 'SETUID']  # as in compose.yaml


# Asks the whole network who has a name, as browsers do for .local.
WHO_IS = '''import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.settimeout(2)
name = b"".join(bytes([len(p)]) + p.encode() for p in sys.argv[1].split(".")) + b"\\0"
s.sendto(b"\\0\\7\\0\\0\\0\\1\\0\\0\\0\\0\\0\\0" + name + b"\\0\\1\\0\\1", ("224.0.0.251", 5353))
try:
    reply = s.recv(1500); print(socket.inet_ntoa(reply[-4:]) if reply[7] else "")
except TimeoutError:
    print("")
'''


def sh(*command, check=True, **extra):
    done = subprocess.run(command, capture_output=True, text=True, **extra)
    if check and done.returncode:
        raise SystemExit(f'{command}: {done.stdout}{done.stderr}')
    return done.stdout + done.stderr


def expect(label, condition, detail=''):
    if not condition:
        print(sh('docker', 'logs', '--tail', '40', TAG, check=False))
        raise SystemExit(f'FAILED {label}: {detail}')
    print(f'ok  {label}', flush=True)


def main():
    root = Path(tempfile.mkdtemp(prefix='shnas-smb-'))
    data, control = root / 'data', root / 'control'
    for folder in ('homes/a1', 'homes/b1', 'teams/t1', 'shared'):
        (data / folder).mkdir(parents=True)
        (data / folder / f'{folder.replace("/", "-")}.txt').write_text(folder)
    (data / 'homes/a1/.trash').mkdir()
    control.mkdir()
    client = f'{TAG}-client'

    def nt(password):
        return sh('docker', 'exec', client, 'python3', '-c', MD4, password).strip()

    def publish(accounts, shares, network=True):
        text = json.dumps({'v': 1, 'network': network, 'accounts': [{'name': name, 'nt': nt(password)} for name, password in accounts.items()],
                           'shares': [{'name': name, 'path': path, 'write': write, 'read': read} for name, path, write, read in shares]})
        write_raw(text)

    def write_raw(text):
        sh('docker', 'run', '--rm', '-i', '-v', f'{control}:/c', '--entrypoint', 'sh', IMAGE, '-c',
           'cat >/c/.new && chown 1000:1000 /c/.new && chmod 640 /c/.new && mv /c/.new /c/access.json', input=text)

    def smb(share, user, password, command='ls', server=TAG):
        return sh('docker', 'exec', client, 'smbclient', '-m', 'SMB3', f'//{server}/{share}', '-U', f'{user}%{password}', '-c', command, check=False)

    def listed(user, password):
        text = sh('docker', 'exec', client, 'smbclient', '-g', '-m', 'SMB3', '-L', TAG, '-U', f'{user}%{password}', check=False)
        return sorted(line.split('|')[1] for line in text.splitlines() if line.startswith('Disk|')) if 'LOGON_FAILURE' not in text else None

    def wait(label, test, seconds=25):
        until = time.time() + seconds
        while not (value := test()):
            if time.time() > until:
                expect(label, False)
            time.sleep(.5)
        expect(label, True)
        return value

    try:
        sh('docker', 'network', 'create', '--subnet', '10.231.250.0/28', TAG)
        sh('docker', 'run', '--rm', '-v', f'{root}:/r', '--entrypoint', 'sh', IMAGE, '-c', 'chown -R 1000:1000 /r/data /r/control; chmod 770 /r/control')
        sh('docker', 'run', '-d', '--name', client, '--network', TAG, '--entrypoint', 'sh', 'alpine:3.24', '-c', 'sleep 900')
        # The client needs the internet once; the server never does.
        sh('docker', 'exec', client, 'apk', 'add', '-q', '--no-cache', 'samba-client', 'python3')
        sh('docker', 'run', '-d', '--name', TAG, '--network', TAG, '--read-only', '--init', '--cap-drop', 'ALL',
           *(part for cap in CAPS for part in ('--cap-add', cap)), '--security-opt', 'no-new-privileges:true', '--group-add', '1000', '-e', 'NAS_SITE_KIND=home',
           '--tmpfs', '/run/network-drive:mode=755', '--tmpfs', '/run/avahi-daemon', '--tmpfs', '/tmp', '--tmpfs', '/var/lib/samba', '--tmpfs', '/var/log/samba',
           *(part for name in ('shared', 'homes', 'teams') for part in ('-v', f'{data / name}:/shares/{name}')), '-v', f'{control}:/run/shnas-smb', IMAGE)
        time.sleep(2)
        expect('no list, no open port', 'refused' in smb('shared', 'a', 'b').lower(), smb('shared', 'a', 'b'))

        where = lambda: sh('docker', 'exec', client, 'python3', '-c', WHO_IS, 'shnas.local').strip()
        address = sh('docker', 'inspect', '-f', '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}', TAG).strip()
        wait('shnas.local is found with the drive off', lambda: where() == address)
        expect('and Explorer is told nothing', 'wsdd' not in sh('docker', 'exec', TAG, 'ps', '-ef'))

        people = {'alice': 'alice-pass', 'bob.k': 'bob-pass'}
        folders = [('shared', 'shared', ['alice'], ['bob.k']), ('Family photos', 'teams/t1', ['alice'], ['bob.k']),
                   ('alice', 'homes/a1', ['alice'], []), ('bob.k', 'homes/b1', ['bob.k'], [])]
        publish(people, folders)
        wait('each person sees only their folders', lambda: listed('alice', 'alice-pass') == ['Family photos', 'alice', 'shared'])
        expect('also the second person', listed('bob.k', 'bob-pass') == ['Family photos', 'bob.k', 'shared'], listed('bob.k', 'bob-pass'))
        expect('names ignore case', 'homes-a1.txt' in smb('alice', 'ALICE', 'alice-pass'))
        expect('internal folders are hidden', '.trash' not in smb('alice', 'alice', 'alice-pass'))
        expect("someone else's folder stays closed", 'ACCESS_DENIED' in smb('alice', 'bob.k', 'bob-pass'))
        expect('read only means read only', 'ACCESS_DENIED' in smb('shared', 'bob.k', 'bob-pass', 'put /etc/hostname x'))
        expect('and no deleting', 'ACCESS_DENIED' in smb('shared', 'bob.k', 'bob-pass', 'del shared.txt') and (data / 'shared/shared.txt').exists())
        for user, password in (('alice', 'wrong'), ('root', ''), ('nobody', ''), ('shnasfs', ''), ('', ''), ('n100000', 'alice-pass')):
            expect(f'refused: {user or "anonymous"}', listed(user, password) is None, listed(user, password))

        smb('alice', 'alice', 'alice-pass', 'put /etc/hostname new.txt; mkdir sub; put /etc/hostname sub/b.txt')
        made = (data / 'homes/a1/new.txt').stat()
        expect('files belong to the NAS', (made.st_uid, made.st_gid, made.st_mode & 0o007) == (1000, 1000, 0), oct(made.st_mode))
        smb('alice', 'alice', 'alice-pass', 'del sub\\b.txt')
        expect('deleted files go to the recycle bin', '#recycle' in smb('alice', 'alice', 'alice-pass') and 'b.txt' in smb('alice', 'alice', 'alice-pass', 'ls "#recycle\\sub\\*"'))
        old = sh('docker', 'exec', TAG, 'python3', '-c', 'import os,sys;sys.path.insert(0,"/usr/local/bin");import network_drive as n;from pathlib import Path;os.setgid(1000);os.setuid(1000);r=Path("/shares/homes/a1");print(n.empty_recycle(r,30));f=r/"#recycle/sub/b.txt";os.utime(f,(1,1));print(n.empty_recycle(r,30),f.exists())')
        expect('and leave it after 30 days', old.split() == ['0', '1', 'False'], old)

        # An open connection must end when its right does.
        held = subprocess.Popen(['docker', 'exec', '-i', client, 'smbclient', '-m', 'SMB3', f'//{TAG}/bob.k', '-U', 'bob.k%bob-pass'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        held.stdin.write('ls\n'); held.stdin.flush(); time.sleep(1.5)
        keep = subprocess.Popen(['docker', 'exec', '-i', client, 'smbclient', '-m', 'SMB3', f'//{TAG}/alice', '-U', 'alice%alice-pass'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        keep.stdin.write('ls\n'); keep.stdin.flush(); time.sleep(1.5)
        publish({'alice': 'alice-pass', 'bob.k': 'new-pass'}, folders)
        time.sleep(4)
        try:
            text = held.communicate('put /etc/hostname after-revoke.txt\nquit\n', timeout=30)[0]
        except BrokenPipeError:
            text = 'the client gave up'
        expect('a replaced password ends open connections', not (data / 'homes/b1/after-revoke.txt').exists(), text)
        text = keep.communicate('put /etc/hostname still.txt\nquit\n', timeout=30)[0]
        expect('others stay connected', (data / 'homes/a1/still.txt').exists(), text)
        expect('the old password is refused', listed('bob.k', 'bob-pass') is None)
        expect('the new one works', listed('bob.k', 'new-pass') == ['Family photos', 'bob.k', 'shared'])

        folders[1] = ('Family photos', 'teams/t1', ['bob.k'], ['alice'])
        publish({'alice': 'alice-pass', 'bob.k': 'new-pass'}, folders)
        wait('rights can be swapped', lambda: 'ACCESS_DENIED' in smb('Family photos', 'alice', 'alice-pass', 'put /etc/hostname y') and 'putting file' in smb('Family photos', 'bob.k', 'new-pass', 'put /etc/hostname z'))
        publish({'alice': 'alice-pass'}, [folders[0][:2] + (['alice'], []), folders[2]])
        wait('a person can be removed', lambda: listed('bob.k', 'new-pass') is None)
        expect('and a team folder', listed('alice', 'alice-pass') == ['alice', 'shared'], listed('alice', 'alice-pass'))

        status = json.loads(sh('docker', 'exec', '-u', '1000:1000', TAG, 'cat', '/run/shnas-smb/status.json'))
        expect('the NAS learns the address', abs(status['time'] - time.time()) < 60 and any(value.startswith('10.231.250.') for value in status['addresses']), status)
        running = sh('docker', 'exec', TAG, 'ps', '-ef')
        expect('Explorer and Finder are told', 'wsdd' in running and 'avahi-daemon' in running, running)
        settings = sh('docker', 'exec', TAG, 'testparm', '-s', '/run/network-drive/smb.conf')
        expect('the name is still found', where() == address, where())
        expect('Samba accepts every setting', 'Unknown parameter' not in settings and 'WARNING' not in settings.upper().replace('WEAK CRYPTO', ''), settings)
        expect('wide links stay off', 'wide links = Yes' not in settings)

        write_raw('{"v":1,"network":true,"accounts":[{"name":"x\\n[evil]","nt":"0"}],"shares":[]}')
        wait('a list of another shape closes the network drive', lambda: 'refused' in smb('shared', 'alice', 'alice-pass').lower())
        publish(people, folders)
        wait('and a good one opens it again', lambda: listed('alice', 'alice-pass'))
        publish({}, [], network=False)
        wait('off means no open port', lambda: 'refused' in smb('shared', 'alice', 'alice-pass').lower())
        expect('the container stays healthy', sh('docker', 'exec', TAG, 'python3', '/usr/local/bin/network_drive.py', 'health', check=False) == '')
        began = time.time()
        sh('docker', 'stop', TAG)
        expect('stops quickly', time.time() - began < 9, time.time() - began)
    finally:
        if os.environ.get('KEEP'):
            return print(TAG, root)
        sh('docker', 'rm', '-f', TAG, client, check=False)
        sh('docker', 'network', 'rm', TAG, check=False)
        sh('docker', 'run', '--rm', '-v', f'{root}:/r', '--entrypoint', 'sh', IMAGE, '-c', f'chown -R {os.getuid()}:{os.getgid()} /r', check=False)
        subprocess.run(['rm', '-r', str(root)])


MD4 = '''
import struct,sys
def md4(m):
    n=len(m)*8;m+=b"\\x80";m+=b"\\0"*((56-len(m))%64)+struct.pack("<Q",n)
    h=[0x67452301,0xefcdab89,0x98badcfe,0x10325476];r=lambda x,s:((x<<s)|(x>>(32-s)))&0xffffffff
    for o in range(0,len(m),64):
        x=struct.unpack("<16I",m[o:o+64]);a,b,c,d=h
        for f,k,ix,sh in ((lambda b,c,d:(b&c)|(~b&d),0,range(16),(3,7,11,19)),(lambda b,c,d:(b&c)|(b&d)|(c&d),0x5a827999,[i+4*j for i in range(4) for j in range(4)],(3,5,9,13)),(lambda b,c,d:b^c^d,0x6ed9eba1,(0,8,4,12,2,10,6,14,1,9,5,13,3,11,7,15),(3,9,11,15))):
            for n_,i in enumerate(ix):
                a,b,c,d=d,r((a+(f(b,c,d)&0xffffffff)+x[i]+k)&0xffffffff,sh[n_%4]),b,c
        h=[(p+q)&0xffffffff for p,q in zip(h,(a,b,c,d))]
    return struct.pack("<4I",*h).hex().upper()
print(md4(sys.argv[1].encode("utf-16le")))
'''

if __name__ == '__main__':
    main()
