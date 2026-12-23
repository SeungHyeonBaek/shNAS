#!/usr/bin/env python3
"""A RAID pool made by the real agent with real mdadm keeps its files through a restart of the machine,
also when the disks come back under other names or one of them is dead.

It makes arrays and edits /etc/fstab, so it only runs on a throw-away machine of GitHub Actions."""
import argparse, json, os, sqlite3, subprocess, sys, time, uuid
from pathlib import Path
import r203_http_regression as f
from r205_recovery_http import freeport

AGENT = Path(__file__).resolve().with_name('storage_pool_agent.py')
ROOT, DISKS = Path('/srv/shnas-e2e'), Path('/srv/shnas-e2e-disks')
POOL, TARGET = 'tank', ROOT / 'teams/tank'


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
    for array in Path('/sys/block').glob('md*'):
        sudo('mdadm', '--stop', f'/dev/{array.name}')
    for line in sudo('losetup', '--list', '--noheadings', '-O', 'NAME,BACK-FILE').stdout.splitlines():
        if str(DISKS) in line:
            sudo('losetup', '--detach', line.split()[0])
    sudo('rm', '-f', '/run/shnas-storage-pools')
    sudo('udevadm', 'settle')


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
    for name in 'abc':
        with open(DISKS / name, 'wb') as disk:
            disk.truncate(300 << 20)
    first = plug('a', 'b')
    db("INSERT INTO storage_pools(id,name,level,state,created) VALUES('p1',?,'raid1','creating',?)", POOL, int(time.time()))
    ask('create', name=POOL, level='raid1', devices=first, filesystem='ext4')
    before = pool()[0]
    ask('attach', array=before, attach_path=f'teams/{POOL}', filesystem='ext4')
    assert os.path.ismount(TARGET), 'attached'
    sudo('sh', '-c', f'echo keep-me > {TARGET}/letter.txt && sync')
    for _ in range(60):
        if 'resync' not in Path('/proc/mdstat').read_text():
            break
        time.sleep(1)
    print('ok   made and attached as', before, members())

    # The disks come back in another order, and Linux numbers the array as it likes.
    shut_down()
    assert sudo('touch', TARGET / 'lost.txt', ok=False).returncode, 'writing to the bare folder has to fail'
    print('ok   without the pool nothing can be written to its folder')
    second = plug('c', 'b', 'a')[1:]
    sudo('mdadm', '--assemble', '--scan', ok=False)
    sudo('udevadm', 'settle')
    print('     after the restart Linux calls it', arrays(), 'on', second)
    said = agent('--start')
    now = pool()
    assert (TARGET / 'letter.txt').read_text() == 'keep-me\n', (now, said.stdout, said.stderr, Path('/proc/mdstat').read_text())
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
    assert (TARGET / 'letter.txt').read_text() == 'keep-me\n', (pool(), said.stdout, said.stderr, Path('/proc/mdstat').read_text())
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
    shut_down()
    print('all passed')


if __name__ == '__main__':
    sys.exit(main())
