#!/usr/bin/env python3
"""A RAID pool made by the real agent with real mdadm keeps its files through a restart of the machine,
also when the disks come back under other names or one of them is dead.

It makes arrays and edits /etc/fstab, so it only runs on a throw-away machine of GitHub Actions."""
import argparse, hashlib, json, os, re, sqlite3, subprocess, sys, time, uuid
from pathlib import Path
import r203_http_regression as f
from r205_recovery_http import freeport

AGENT = Path(__file__).resolve().with_name('storage_pool_agent.py')
ROOT, DISKS = Path('/srv/shnas-e2e'), Path('/srv/shnas-e2e-disks')
POOL, TARGET = 'tank', ROOT / 'teams/tank'
KEYS, SHARED = Path('/etc/shnas/pool-keys'), ROOT / '.shnas-pool-keys'


def sudo(*command, ok=True):
    done = subprocess.run(['sudo', *map(str, command)], capture_output=True, text=True)
    if ok and done.returncode:
        raise AssertionError(f"{' '.join(map(str, command))}: {done.stdout}{done.stderr}\n{Path('/proc/mdstat').read_text()}")
    return done


def db(sql, *values):
    with sqlite3.connect(ROOT / '.shnas.db', timeout=20) as conn:
        rows = conn.execute(sql, values).fetchall()
    conn.close()
    return rows


def agent(*args):
    return sudo('env', f'SHNAS_DATA_ROOT={ROOT}', 'python3', '-B', AGENT, *args, ok=False)


def ask(operation, **payload):
    """What an administrator orders in the web page, done by the agent."""
    order = str(uuid.uuid4())
    db("INSERT INTO storage_pool_intents(id,pool_id,operation,payload,state,requested) VALUES(?,'p1',?,?,'pending',?)", order, operation, json.dumps(payload), int(time.time()))
    said = agent('--json')
    state, detail = db('SELECT state,detail FROM storage_pool_intents WHERE id=?', order)[0]
    assert state == 'succeeded', (operation, state, detail, said.stdout[-1500:], said.stderr[-1500:])


def pool():
    return db("SELECT device,state,attach_state FROM storage_pools WHERE id='p1'")[0]


def members():
    return sorted(row[0] for row in db("SELECT device FROM storage_pool_members WHERE pool_id='p1'"))


def plug(*names):
    """Disks appear, in this order."""
    return [sudo('losetup', '--find', '--show', DISKS / name).stdout.strip() for name in names]


def shut_down():
    for place in (TARGET, Path('/srv/shnas-pools') / POOL):
        sudo('umount', place, ok=False)
    for volume in Path('/dev/mapper').glob(f'shnas-{POOL}*'):
        sudo('cryptsetup', 'close', volume.name)
    for array in Path('/sys/block').glob('md*'):
        sudo('mdadm', '--stop', f'/dev/{array.name}')
    for line in sudo('losetup', '--list', '--noheadings', '-O', 'NAME,BACK-FILE').stdout.splitlines():
        if str(DISKS) in line:
            sudo('losetup', '--detach', line.split()[0])
    sudo('rm', '-f', '/run/shnas-storage-pools')
    sudo('udevadm', 'settle')


def settle():
    """Until Linux has finished what it does to the disks in the background."""
    for _ in range(120):
        if not any(word in Path('/proc/mdstat').read_text() for word in ('resync', 'recovery', 'reshape')):
            return
        time.sleep(1)
    raise AssertionError(Path('/proc/mdstat').read_text())


def arrays():
    return sorted(path.name for path in Path('/sys/block').glob('md*'))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--web', type=Path, required=True)
    a = p.parse_args()
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        raise SystemExit('this test changes the disks setup of the machine; it only runs on GitHub Actions')
    sudo('mkdir', '-p', ROOT, DISKS)
    sudo('chown', os.getuid(), ROOT, DISKS)
    with f.server(a.binary.resolve(), ROOT, a.web.resolve(), freeport()):
        pass
    for name in 'abcdefg':
        with open(DISKS / name, 'wb') as disk:
            disk.truncate(300 << 20)
    for encrypted in (False, True):
        restart(encrypted)
    grow()
    for encrypted in (False, True):
        heal(encrypted)
    full_pair()
    print('all passed')


def restart(encrypted):
    print('== encrypted' if encrypted else '== plain')
    text = 'locked-away' if encrypted else 'in-the-open'  # not the same: the disks still hold what the run before wrote
    first = plug('a', 'b')
    db("INSERT INTO storage_pools(id,name,level,state,created,encrypted) VALUES('p1',?,'raid1','creating',?,?)", POOL, int(time.time()), encrypted)
    ask('create', name=POOL, level='raid1', devices=first, filesystem='ext4', encrypted=encrypted)
    before = pool()[0]
    ask('attach', array=before, attach_path=f'teams/{POOL}', filesystem='ext4')
    assert os.path.ismount(TARGET), 'attached'
    sudo('sh', '-c', f'echo {text} > {TARGET}/letter.txt && sync')
    settle()
    print('ok   made and attached as', before, members())

    # The disks come back in another order, and Linux numbers the array as it likes.
    shut_down()
    assert sudo('touch', TARGET / 'lost.txt', ok=False).returncode, 'writing to the bare folder has to fail'
    print('ok   without the pool nothing can be written to its folder')
    seen = text.encode() in (DISKS / 'a').read_bytes()
    assert seen != encrypted, 'the text on the disk itself'
    print('ok   on the disk itself the text', 'can be read' if seen else 'cannot be read')
    if encrypted:
        # As on a new server: only the copy from the recovery kit is there.
        assert sudo('cat', KEYS / 'p1.key').stdout == (SHARED / 'p1.key').read_text() != ''
        assert (SHARED / 'p1.key').stat().st_mode & 0o777 == 0o600 and SHARED.stat().st_mode & 0o777 == 0o700
        sudo('rm', KEYS / 'p1.key')
    second = plug('c', 'b', 'a')[1:]
    sudo('mdadm', '--assemble', '--scan', ok=False)
    sudo('udevadm', 'settle')
    print('     after the restart Linux calls it', arrays(), 'on', second)
    said = agent('--start')
    now = pool()
    assert (TARGET / 'letter.txt').read_text() == text + '\n', (now, said.stdout, said.stderr, Path('/proc/mdstat').read_text())
    assert now[0] == '/dev/' + arrays()[0] and now[1] == 'active', now
    assert members() == sorted(second), (members(), second)
    print('ok   after a restart the files are there, on', now[0], members())
    sudo('umount', TARGET)
    sudo('mount', TARGET)
    line = next(x for x in Path('/etc/fstab').read_text().splitlines() if str(TARGET) in x)
    assert line.startswith('UUID=') and (TARGET / 'letter.txt').exists(), line
    print('ok   fstab finds it by itself:', line)

    # One disk is dead when the machine starts.
    shut_down()
    alone = plug('b')
    sudo('udevadm', 'settle')
    sudo('mdadm', '--incremental', alone[0], ok=False)
    print('     with one disk Linux leaves it', Path('/proc/mdstat').read_text().splitlines()[1:3])
    said = agent('--start')
    assert (TARGET / 'letter.txt').read_text() == text + '\n', (pool(), said.stdout, said.stderr, Path('/proc/mdstat').read_text())
    assert pool()[1] == 'degraded', pool()
    print('ok   with one disk dead the files are there and the pool says degraded')

    # A pool that is gone is failed, and comes back by itself when the disks do.
    shut_down()
    agent('--json')
    assert pool()[1] == 'failed', pool()
    plug('a', 'b')
    sudo('mdadm', '--assemble', '--scan', ok=False)
    sudo('udevadm', 'settle')
    agent('--json')
    assert pool()[1] in ('active', 'degraded') and (TARGET / 'letter.txt').exists(), pool()
    print('ok   a pool that was missing is used again:', pool())

    ask('detach', attach_path=f'teams/{POOL}')
    assert str(TARGET) not in Path('/etc/fstab').read_text() and not TARGET.exists(), 'detached'
    print('ok   detaching leaves neither the folder nor the line in fstab')
    ask('delete', array=pool()[0], mount_point=f'/srv/shnas-pools/{POOL}', wipe=True)
    db("DELETE FROM storage_pools")
    shut_down()


def grow():
    print('== more disks for an encrypted pool')
    disks = plug('d', 'e', 'f', 'g')
    db("INSERT INTO storage_pools(id,name,level,state,created,encrypted) VALUES('p1',?,'raid5','creating',?,1)", POOL, int(time.time()))
    ask('create', name=POOL, level='raid5', devices=disks[:3], filesystem='ext4', encrypted=True)
    ask('attach', array=pool()[0], attach_path=f'teams/{POOL}', filesystem='ext4')
    settle()
    size = lambda: os.statvfs(TARGET).f_blocks * os.statvfs(TARGET).f_frsize >> 20
    before = size()
    ask('grow', array=pool()[0], devices=disks[3:])
    settle()
    agent('--json')
    assert size() > before * 1.4, (before, size(), Path('/proc/mdstat').read_text())
    print('ok   the files have more room:', before, 'MB, then', size(), 'MB')
    ask('detach', attach_path=f'teams/{POOL}')
    ask('delete', array=pool()[0], mount_point=f'/srv/shnas-pools/{POOL}', wipe=True)
    for _ in range(20):  # Linux takes the name of a stopped array away a moment later.
        if arrays():
            time.sleep(0.25)
    left = arrays(), sudo('ls', KEYS, SHARED).stdout, [disk for disk in disks if sudo('blkid', '-p', disk, ok=False).stdout]
    assert not left[0] and '.key' not in left[1] and not left[2], ('the array, the key and the marks on the disks are gone', left, Path('/proc/mdstat').read_text())
    db("DELETE FROM storage_pools")
    shut_down()
    print('ok   deleting it with its disks takes the key away')


def idle(what):
    """Until the pool has finished what it does in the background and nothing is left to start."""
    quiet = 0
    for _ in range(90):
        said = agent('--json')
        seen = json.loads((ROOT / '.storage-health/device-inventory.json').read_text())['arrays'].get(pool()[0], {})
        quiet = quiet + 1 if not seen.get('action') else 0
        if quiet == 3:
            return seen
        time.sleep(1)
    raise AssertionError((what, seen, said.stdout, said.stderr, sudo('btrfs', 'filesystem', 'show', TARGET, ok=False).stdout))


def fill():
    """Until not one block more can be given to a file."""
    count = 0
    for size in (1024, 256, 64, 16, 4, 1):
        while not sudo('fallocate', '-l', f'{size}M', TARGET / f'fill{count}', ok=False).returncode:
            count += 1
    sudo('sync')


def disks():
    return [tuple(map(int, line)) for line in re.findall(r'devid\s+\d+ size (\d+) used (\d+) path /dev', sudo('btrfs', 'filesystem', 'show', '--raw', TARGET).stdout)]


def two_copies(new):
    profiles = sudo('btrfs', 'filesystem', 'df', TARGET).stdout
    state = (pool(), members(), profiles, disks())
    assert pool()[1] == 'active' and new in members() and not any(name.startswith('missing-') for name in members()), state
    assert 'single' not in profiles.replace('GlobalReserve, single', '') and 'DUP' not in profiles, state


def full_pair():
    print('== a full pool of two disks')
    db("INSERT INTO storage_pools(id,name,level,engine,state,created,encrypted) VALUES('p1',?,'raid1','btrfs','creating',?,0)", POOL, int(time.time()))
    ask('create', name=POOL, level='raid1', devices=plug('h', 'i'), filesystem='btrfs', encrypted=False)
    device = pool()[0]
    ask('attach', array=device, attach_path=f'teams/{POOL}', filesystem='btrfs')
    sudo('chmod', '777', TARGET)
    (TARGET / 'letter.txt').write_text('still here')
    fill()
    kept = disks()
    shut_down()
    plug('h')
    sudo('udevadm', 'settle')
    agent('--start')
    assert pool()[1] == 'degraded', pool()
    new = plug('k')[0]
    ask('add-spare', array=device, device=new)
    idle('replace')
    two_copies(new)
    assert (TARGET / 'letter.txt').read_text() == 'still here'
    ask('scrub', array=device)
    assert idle('check')['damage'] == {'found': 0, 'lost': 0}
    sudo('touch', TARGET / 'writable')
    # Room is kept back again, for the next time.
    assert disks()[0][0] == kept[0][0], (kept, disks())
    print('ok   a new disk took the place of the dead one:', disks())
    ask('detach', attach_path=f'teams/{POOL}')
    ask('delete', array=device, mount_point=f'/srv/shnas-pools/{POOL}', wipe=True)
    db("DELETE FROM storage_pools")
    shut_down()


def heal(encrypted):
    print('== self-healing,', 'encrypted' if encrypted else 'plain')
    sizes = {'h': 2000, 'i': 2000, 'j': 4000, 'k': 4500}
    for name, size in sizes.items():
        with open(DISKS / name, 'wb') as disk:
            disk.truncate(size << 20)
    first = plug('h', 'i', 'j')
    db("INSERT INTO storage_pools(id,name,level,engine,state,created,encrypted) VALUES('p1',?,'raid1','btrfs','creating',?,?)", POOL, int(time.time()), encrypted)
    ask('create', name=POOL, level='raid1', devices=first, filesystem='btrfs', encrypted=encrypted)
    device = pool()[0]
    ask('attach', array=device, attach_path=f'teams/{POOL}', filesystem='btrfs')
    room = os.statvfs(TARGET).f_blocks * os.statvfs(TARGET).f_frsize >> 20
    assert room > 2900, ('three disks of 2000, 2000 and 4000 MB hold two copies of 4000, less a quarter kept back', room)
    assert members() == sorted(first) and pool()[1] == 'active', (members(), pool())
    print('ok   disks of different sizes give', room, 'MB on', members())
    data = os.urandom(8 << 20) * 30
    want = hashlib.sha256(data).hexdigest()
    sudo('chmod', '777', TARGET)
    (TARGET / 'film.bin').write_bytes(data)
    sudo('sync')
    same = lambda: hashlib.sha256((TARGET / 'film.bin').read_bytes()).hexdigest() == want
    forget = lambda: sudo('sh', '-c', 'sync; echo 3 > /proc/sys/vm/drop_caches')

    # Nearly all of one disk turns to rubbish without any error from the disk: wherever the file is, a copy of it is hit.
    forget()
    sudo('dd', 'if=/dev/urandom', f"of={DISKS / 'j'}", 'bs=1M', 'seek=20', 'count=1500', 'conv=notrunc')
    forget()
    assert same(), 'the good copy is read'
    ask('scrub', array=device)
    seen = idle('check')
    assert seen['damage']['found'] > 0 and seen['damage']['lost'] == 0, seen
    print('ok   1500 MB of rubbish on one disk: the file is right, and the check repaired it:', seen['damage'])

    shut_down()
    second = plug('b', 'j', 'i', 'h')[1:]
    sudo('udevadm', 'settle')
    said = agent('--start')
    assert same() and pool()[1] == 'active' and members() == sorted(second), (pool(), members(), said.stdout, said.stderr)
    print('ok   after a restart with other names the file is there, on', members())

    fill()
    assert max(size - used for size, used in disks()[:2]) < 32 << 20, disks()
    shut_down()
    plug('j', 'h')
    sudo('udevadm', 'settle')
    said = agent('--start')
    assert same() and pool()[1] == 'degraded', (pool(), members(), said.stdout, said.stderr)
    gone = next(name for name in members() if name.startswith('missing-'))
    later = sudo('sh', '-c', f'rm $(ls {TARGET}/fill* | tail -1); echo written with a disk missing > {TARGET}/later.txt', ok=False).returncode == 0
    print('ok   with one disk dead the file is there and the pool says degraded:', members())
    new = plug('k')[0]
    ask('fail-device', array=device, device=gone)
    ask('remove-device', array=device, device=gone)
    ask('add-spare', array=device, device=new)
    idle('replace')
    two_copies(new)
    assert same() and (not later or (TARGET / 'later.txt').read_text() == 'written with a disk missing\n')  # a full pool may refuse it
    sudo('sh', '-c', f'rm {TARGET}/fill*')
    print('ok   the pool was full. A new disk took its place, and there are two copies of everything again:', members())
    more = plug('g')[0]
    before = os.statvfs(TARGET).f_blocks
    ask('grow', array=device, devices=[more])
    idle('grow')
    assert os.statvfs(TARGET).f_blocks > before and more in members() and same(), (members(), before, os.statvfs(TARGET).f_blocks)
    print('ok   one more disk gives more room')
    ask('detach', attach_path=f'teams/{POOL}')
    ask('delete', array=device, mount_point=f'/srv/shnas-pools/{POOL}', wipe=True)
    left = sudo('blkid', '-c', '/dev/null', '-t', 'TYPE=btrfs', '-o', 'device', ok=False).stdout + sudo('ls', KEYS, SHARED, ok=False).stdout
    assert 'loop' not in left and '.key' not in left and not list(Path('/dev/mapper').glob(f'shnas-{POOL}*')), left
    db("DELETE FROM storage_pools")
    shut_down()
    print('ok   deleting it frees the disks')


if __name__ == '__main__':
    sys.exit(main())
