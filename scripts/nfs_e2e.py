"""The NFS server with the NFS client of Linux itself. Needs root and mounts in a namespace of its own.

    sudo python3 scripts/nfs_e2e.py --binary rust/target/debug/shnas [--speed]
"""
import argparse, ctypes, json, os, random, shutil, signal, subprocess, tempfile, time
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--speed', action='store_true', help='also measure reading, writing and small files')
parser.add_argument('--port', type=int, default=20490)
options = parser.parse_args()
OWNER = 1000


def must(*command, **more):
    done = subprocess.run([str(part) for part in command], capture_output=True, text=True, timeout=120, **more)
    assert done.returncode == 0, (command, done.stdout[-500:], done.stderr[-500:])
    return done.stdout


def fails(action, *wanted):
    try:
        action()
    except OSError as error:
        assert not wanted or error.errno in wanted, error
        return
    raise AssertionError('this should have been refused')


def until(check, seconds=20):
    for _ in range(seconds * 10):
        if check():
            return
        time.sleep(.1)
    raise AssertionError('waited in vain')


class Nas:
    def __init__(self, folder):
        self.data, self.control = folder / 'data', folder / 'control'
        # The owner of the files may not be able to reach the place where the program was built.
        folder.mkdir()
        self.program = shutil.copy2(options.binary, folder / 'shnas')
        for place in (self.data / 'shared', self.data / 'teams/one', self.data / 'homes/someone', self.control):
            place.mkdir(parents=True)
        (self.data / '.shnas.db').write_text('the database')
        for place in [folder, *folder.rglob('*')]:
            os.chown(place, OWNER, OWNER)
        folder.chmod(0o755)
        self.share()
        self.start()

    def share(self, write=True, clients=('127.0.0.1',), network=True):
        exports = [{'id': f'{number:016x}', 'name': name, 'path': path, 'clients': list(clients), 'write': write, 'any_port': False}
                   for number, name, path in ((1, 'shared', 'shared'), (2, 'one', 'teams/one'))]
        staged = self.control / 'new'
        staged.write_text(json.dumps({'v': 1, 'network': network, 'exports': exports}))
        os.replace(staged, self.control / 'nfs.json')

    def start(self):
        """Something else than this program starts the server: a new process closes the files this one
        has open, and closing one on NFS waits for the server."""
        env = {'NAS_NFS_CONTROL': str(self.control), 'NAS_NFS_DATA': str(self.data), 'NAS_NFS_PORT': str(options.port)}
        again = 'while [ -e nfs.json ]; do "$0" nfs-server & echo $! > pid; wait $!; sleep .5; done'
        self.keeper = subprocess.Popen(['sh', '-c', again, str(self.program)], env=env, cwd=self.control,
                                       user=OWNER, group=OWNER, extra_groups=[], umask=0o007)
        until(lambda: self.status().get('listening'))

    def restart(self):
        (self.control / 'status.json').unlink()
        os.kill(int((self.control / 'pid').read_text()), signal.SIGTERM)
        until(lambda: self.status().get('listening'))

    def end(self):
        (self.control / 'nfs.json').unlink(missing_ok=True)
        os.kill(int((self.control / 'pid').read_text()), signal.SIGKILL)
        self.keeper.wait(10)

    def status(self):
        try:
            return json.loads((self.control / 'status.json').read_text())
        except (OSError, ValueError):
            return {}


def mount(name, place, more=''):
    place.mkdir(exist_ok=True)
    return subprocess.run(['mount', '-t', 'nfs', '-o', f'vers=3,tcp,nolock,soft,timeo=100,retrans=5,port={options.port},mountport={options.port}{more}',
                           f'127.0.0.1:/{name}', str(place)], capture_output=True, text=True, timeout=60)


def everyday(nas, here):
    """What people and programs do with files."""
    shared = nas.data / 'shared'
    big = random.Random(1).randbytes(40_000_000)
    (here / 'big.bin').write_bytes(big)
    assert (shared / 'big.bin').read_bytes() == big and (here / 'big.bin').read_bytes() == big
    kind = (shared / 'big.bin').stat()
    assert (kind.st_uid, kind.st_mode & 0o777) == (OWNER, 0o660), oct(kind.st_mode)
    with open(here / 'log.txt', 'a') as log:
        for number in range(500):
            log.write(f'line {number}\n')
    assert (shared / 'log.txt').read_text().count('\n') == 500
    with open(here / 'big.bin', 'r+b') as file:
        file.seek(20_000_000)
        file.write(b'in the middle')
        file.truncate(30_000_000)
    assert (shared / 'big.bin').read_bytes() == (big[:20_000_000] + b'in the middle' + big[20_000_013:])[:30_000_000]
    tree = here / '가족 사진/2024/여름'
    tree.mkdir(parents=True)
    for number in range(3000):
        (tree / f'사진 {number:04}.txt').write_text(str(number))
    assert sorted(os.listdir(tree)) == [f'사진 {number:04}.txt' for number in range(3000)]
    assert must('du', '-s', '--apparent-size', here / '가족 사진')
    must('cp', '-r', here / '가족 사진', here / 'copy')
    must('diff', '-r', here / '가족 사진', here / 'copy')
    (here / 'copy').rename(here / 'moved')
    must('rm', '-r', here / 'moved')
    assert not (shared / 'moved').exists()
    assert len(list((shared / '#recycle/moved/2024/여름').iterdir())) == 3000
    must('tar', '-C', here / '가족 사진', '-cf', here / 'all.tar', '.')
    (here / 'run.sh').write_text('#!/bin/sh\necho it runs\n')
    (here / 'run.sh').chmod(0o755)
    assert must(here / 'run.sh') == 'it runs\n'
    os.utime(here / 'run.sh', ns=(10**18, 10**18 + 5))
    assert (shared / 'run.sh').stat().st_mtime_ns == 10**18 + 5
    env = {**os.environ, 'GIT_CONFIG_GLOBAL': '/dev/null', 'HOME': '/nonexistent'}
    git = ['git', '-c', 'safe.directory=*', '-c', 'user.name=a', '-c', 'user.email=a@example.org', '-C', here / 'code']
    (here / 'code').mkdir()
    must(*git, 'init', '-q', env=env)
    (here / 'code/a').write_text('a')
    must(*git, 'add', '.', env=env)
    must(*git, 'commit', '-qm', 'one', env=env)
    must(*git, 'fsck', '--strict', env=env)
    # Another user of the computer has the same rights.
    must('sh', '-c', f'echo hello > "{here}/from-user" && cat "{here}/from-user"', user=12345, group=12345, extra_groups=[])
    space = os.statvfs(here)
    assert space.f_blocks > space.f_bavail > 0
    # An open file that is deleted can still be read by the program that has it open.
    with open(here / 'open', 'w+') as file:
        file.write('still here')
        file.flush()
        (here / 'open').unlink()
        file.seek(0)
        assert file.read() == 'still here'
    print('files: written, changed, listed, copied, moved, deleted into the recycle folder, run, and a git repository')


def boundaries(nas, here):
    fails(lambda: os.symlink('/etc/passwd', here / 'link'))
    os.symlink('../.shnas.db', nas.data / 'shared/link')
    (nas.data / 'shared/.versions').mkdir()
    names = os.listdir(here)
    assert 'link' not in names and '.versions' not in names
    fails(lambda: (here / 'link').read_text())
    fails(lambda: (here / '.versions').mkdir())
    fails(lambda: os.chown(here / 'run.sh', 5, 5))
    refused = mount('homes/someone', here.parent / 'none')
    assert refused.returncode != 0, 'other folders cannot be mounted'
    print('boundaries: no links, no hidden folders, no other owners, no other folders')


def interruptions(nas, here):
    with open(here / 'during', 'wb') as file:
        file.write(b'a' * 5_000_000)
        nas.restart()
        file.write(b'b' * 5_000_000)
    assert (nas.data / 'shared/during').read_bytes() == b'a' * 5_000_000 + b'b' * 5_000_000
    deep = here / '가족 사진/2024/여름/사진 0007.txt'
    assert deep.read_text() == '7'
    with open(deep) as file:
        nas.restart()
        assert os.fstat(file.fileno()).st_size == 1 and file.read() == '7'
    print('a restart of the server in the middle is not noticed')


def rights(nas, here):
    file = here / 'log.txt'
    nas.share(write=False)
    until(lambda: not writes(here))
    assert file.read_text().startswith('line 0')
    fails(lambda: (here / 'log.txt').unlink())
    nas.share(clients=['10.9.9.9'])
    time.sleep(2.5)
    fails(lambda: os.listdir(here / 'code'))
    fails(lambda: os.stat(here / '가족 사진/2024'))
    nas.share()
    until(lambda: writes(here))
    nas.share(network=False)
    until(lambda: nas.status().get('listening') is False)
    print('rights: a change counts within seconds, also for what is mounted already')
    nas.share()
    until(lambda: nas.status().get('listening'))


def writes(here):
    """With a new file each time: Linux keeps the error of a file that was being written when the right went."""
    try:
        (here / f'probe {time.monotonic_ns()}').write_text('x')
        return True
    except OSError:
        return False


def speed(nas, here):
    size, result = 1_000_000_000, {}
    started = time.perf_counter()
    must('dd', 'if=/dev/zero', f'of={here}/speed', 'bs=1M', f'count={size // 2**20}', 'conv=fsync')
    result['write_MBps'] = round(size / 1e6 / (time.perf_counter() - started))
    must('umount', here)
    assert mount('shared', here).returncode == 0
    started = time.perf_counter()
    must('dd', f'if={here}/speed', 'of=/dev/null', 'bs=1M')
    result['read_MBps'] = round(size / 1e6 / (time.perf_counter() - started))
    (here / 'speed').unlink()
    folder = here / 'small'
    folder.mkdir()
    started = time.perf_counter()
    for number in range(2000):
        (folder / str(number)).write_bytes(b'x' * 4096)
    result['small_files_per_s'] = round(2000 / (time.perf_counter() - started))
    started = time.perf_counter()
    must('ls', '-l', folder)
    result['list_2000_ms'] = round(1000 * (time.perf_counter() - started))
    print(json.dumps(result))


def main():
    assert os.geteuid() == 0, 'needs root'
    libc = ctypes.CDLL(None, use_errno=True)
    # A mount namespace of its own: nothing of this is seen elsewhere, and it ends with this program.
    assert libc.unshare(0x20000) == 0 and libc.mount(b'none', b'/', None, 0x4000 | 0x40000, None) == 0
    with tempfile.TemporaryDirectory(prefix='shnas-nfs-') as text:
        folder = Path(text)
        folder.chmod(0o755)
        nas, here = Nas(folder / 'nas'), folder / 'here'
        try:
            done = mount('shared', here)
            assert done.returncode == 0, done.stderr
            everyday(nas, here)
            boundaries(nas, here)
            interruptions(nas, here)
            rights(nas, here)
            if options.speed:
                speed(nas, here)
        finally:
            subprocess.run(['umount', '-l', str(here)], capture_output=True)
            nas.end()
    print('all good')


if __name__ == '__main__':
    main()
