#!/usr/bin/env python3
"""Install shNAS on this machine and show the address to open.

Checks the machine, asks where the NAS is used from, writes the settings (scripts/setup.py),
builds and starts it. Safe to run again: it goes on where it stopped and never replaces settings.
"""
import argparse, os, platform, re, shlex, shutil, subprocess, sys, time, urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
KOREAN = (os.environ.get('LC_ALL') or os.environ.get('LC_MESSAGES') or os.environ.get('LANG') or '').startswith('ko')
FREE_GB, MEMORY_GB = 12, 3


def say(korean, english):
    print(korean if KOREAN else english, flush=True)


def stop(korean, english):
    raise SystemExit(korean if KOREAN else english)


def step(korean, english):
    print(flush=True)
    say('▶ ' + korean, '▶ ' + english)


def quiet(*argv):
    try:
        return subprocess.run(argv, capture_output=True, text=True, cwd=REPO)
    except FileNotFoundError:
        return subprocess.CompletedProcess(argv, 127, '', 'not found')


def docker_command():
    """How this person may use Docker: directly or through sudo."""
    if not shutil.which('docker'):
        stop('Docker가 없습니다. 아래 명령으로 설치한 뒤 다시 실행하세요.\n  curl -fsSL https://get.docker.com | sudo sh\n(Docker가 제공하는 공식 설치 방법입니다. https://docs.docker.com/engine/install/)',
             'Docker is missing. Install it with the command below, then run this again.\n  curl -fsSL https://get.docker.com | sudo sh\n(This is the official way of Docker. https://docs.docker.com/engine/install/)')
    direct = quiet('docker', 'info')
    if direct.returncode == 0:
        command = ['docker']
    elif 'permission denied' in direct.stderr.lower() and shutil.which('sudo'):
        say('Docker를 쓰려면 관리자 권한이 필요합니다. 비밀번호를 물을 수 있습니다.', 'Docker needs administrator rights here, so you may be asked for your password.')
        if subprocess.run(['sudo', 'docker', 'info'], stdout=subprocess.DEVNULL).returncode:
            stop('Docker를 사용할 수 없습니다.', 'Docker cannot be used.')
        command = ['sudo', 'docker']
    else:
        stop('Docker가 실행 중이 아닙니다. "sudo systemctl start docker"로 켜세요.\n' + direct.stderr.strip()[-500:],
             'Docker is not running. Start it with "sudo systemctl start docker".\n' + direct.stderr.strip()[-500:])
    if quiet(*command, 'compose', 'version').returncode:
        stop('Docker Compose가 없습니다. https://docs.docker.com/compose/install/linux/', 'Docker Compose is missing. https://docs.docker.com/compose/install/linux/')
    return command


def listening(tables=('/proc/net/tcp', '/proc/net/tcp6')):
    """TCP ports some program already answers on."""
    ports = set()
    for table in tables:
        try:
            rows = Path(table).read_text().splitlines()[1:]
        except OSError:
            continue
        ports |= {int(row.split()[1].rpartition(':')[2], 16) for row in rows if row.split()[3] == '0A'}
    return ports


def memory_gb(text):
    return int(re.search(r'MemTotal:\s+(\d+)', text)[1]) / 1024 ** 2


def check_machine(folder):
    if platform.system() != 'Linux':
        stop('리눅스에 설치하는 프로그램입니다.', 'This installs on Linux.')
    if platform.machine() not in ('x86_64', 'aarch64'):
        stop(f'지원하지 않는 프로세서입니다: {platform.machine()} (64비트 x86 또는 ARM이 필요합니다)', f'Unsupported processor: {platform.machine()} (64-bit x86 or ARM is needed)')
    while not folder.exists():
        folder = folder.parent
    free = shutil.disk_usage(folder).free / 1024 ** 3
    if free < FREE_GB:
        stop(f'디스크에 {FREE_GB}GB 이상 비어 있어야 합니다. 지금 {free:.1f}GB 남았습니다: {folder}', f'{FREE_GB} GB of free disk space is needed; {free:.1f} GB is left at {folder}')
    memory = memory_gb(Path('/proc/meminfo').read_text())
    if memory < MEMORY_GB:
        say(f'주의: 메모리가 {memory:.1f}GB라 서버를 만드는 중에 멈출 수 있습니다. 스왑을 {MEMORY_GB}GB 이상 켜 두세요.', f'Note: with {memory:.1f} GB of memory the build may stop. Turn on at least {MEMORY_GB} GB of swap first.')
    return memory


def ask(question, default):
    try:
        return input(f'{question} [{default}]: ').strip() or default
    except EOFError:
        return default


def choose():
    """Arguments for scripts/setup.py from one or two plain questions."""
    say('어디에서 접속할까요?\n  1) 집 안의 PC와 휴대폰 (가장 쉬움)\n  2) 집 밖에서도, 내 도메인으로\n  3) 이 컴퓨터에서만',
        'Where will you open it from?\n  1) PCs and phones at home (easiest)\n  2) Anywhere, at a domain name of my own\n  3) This computer only')
    while True:
        answer = ask('1, 2, 3', '1')
        if answer == '1':
            return ['--home']
        if answer == '3':
            return []
        if answer == '2':
            say('도메인이 이 기기를 가리키고, 공유기에서 80번과 443번 포트가 열려 있어야 합니다.', 'The name must point to this machine, and ports 80 and 443 must be open in the router.')
            name = ask('주소' if KOREAN else 'Address', 'nas.example.com').removeprefix('https://').strip('/')
            if name != 'nas.example.com':
                return ['--url', f'https://{name}']
            say('본인의 도메인을 입력하세요.', 'Enter a name you own.')


def choose_features():
    say('무엇을 함께 설치할까요? 나중에 앱 센터에서 언제든 더하거나 뺄 수 있습니다.\n  1) 가볍게: 파일, 사진, 동기화, 백업만 (메모리 약 100MB)\n  2) 추천: 네트워크 드라이브, 공유 링크에 필요한 백신, 문서 미리보기도 (약 1.2GB)\n  3) 모두: Office와 PDF 편집도 (약 2.5GB, 디스크 12GB 더)',
        'What should come with it? You can add and remove features in the App Center at any time.\n  1) Light: files, photos, sync and backups only (about 100 MB of memory)\n  2) Recommended: also the network drive, the virus scanner share links need, and document previews (about 1.2 GB)\n  3) Everything: also Office and PDF editing (about 2.5 GB, 12 GB more disk)')
    while True:
        answer = ask('1, 2, 3', '1')
        if answer in ('1', '2', '3'):
            return {'1': 'light', '2': 'smb,antivirus,documents', '3': 'all'}[answer]


def settings():
    lines = (REPO / '.env').read_text().splitlines()
    return dict(line.split('=', 1) for line in lines if '=' in line and not line.startswith('#'))


def address(values):
    if values.get('NAS_PUBLIC_ORIGIN'):
        return values['NAS_PUBLIC_ORIGIN']
    if values.get('NAS_SITE_KIND') == 'home':
        return 'https://' + values['NAS_SITE_HOST']
    return f"http://127.0.0.1:{values.get('NAS_WEB_PORT', '8080')}"


def healthy(port):
    try:
        with urllib.request.urlopen(f'http://127.0.0.1:{port}/api/health', timeout=3) as reply:
            return reply.status == 200
    except OSError:
        return False


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--yes', action='store_true', help='ask nothing: use the choices given here, or the home network')
    p.add_argument('--local', action='store_true', help='open it on this computer only')
    p.add_argument('--host-services', action='store_true', help='also install disk health, RAID, alerts, the update button and the App Center')
    a, passed = p.parse_known_args()
    known = [word.split('=')[0] for word in passed if word.startswith('--')]
    if a.local and ('--home' in known or '--url' in known):
        p.error('--local does not go with --home or --url')
    if '--recover' in known:
        stop('복구는 scripts/setup.py --recover로 시작하세요. docs/wiki/Recovery.md에 순서가 있습니다.', 'To recover, start with scripts/setup.py --recover. The steps are in docs/wiki/Recovery.md.')

    step('이 컴퓨터를 확인합니다', 'Checking this machine')
    root = next((passed[i + 1] for i, word in enumerate(passed[:-1]) if word == '--data-root'), REPO / 'data')
    memory = check_machine(Path(root).resolve())
    docker = docker_command()
    say('준비됐습니다.', 'Ready.')

    first, login = not (REPO / '.env').exists(), ''
    if first:
        where = [] if a.local or '--home' in known or '--url' in known else ['--home'] if a.yes or not sys.stdin.isatty() else choose()
        if '--home' in where + known or '--url' in where + known and '--own-proxy' not in known:
            taken = sorted({80, 443} & listening())
            if taken:
                shown = ', '.join(map(str, taken))
                stop(f'다른 프로그램이 {shown}번 포트를 쓰고 있습니다. 그 프로그램을 끄거나, 이미 쓰는 웹 서버가 있으면 --url 주소 --own-proxy로 설치하세요.',
                     f'Another program uses port {shown}. Stop it, or if it is a web server you want to keep, install with --url ADDRESS --own-proxy.')
        if '--port' not in known and 8080 in listening():
            where += ['--port', str(next(port for port in range(8090, 8990) if port not in listening()))]
        if '--features' not in known and not a.yes and sys.stdin.isatty():
            where += ['--features', choose_features()]
        step('설정과 비밀 키를 만듭니다', 'Writing settings and secret keys')
        done = subprocess.run([sys.executable, 'scripts/setup.py', *where, *passed], cwd=REPO, stdout=subprocess.PIPE, text=True)
        if done.returncode:
            raise SystemExit(done.returncode)
        user, password = (re.search(rf'^  {name}:\s+(\S+)$', done.stdout, re.M)[1] for name in ('user', 'password'))
        login = f'  {"사용자  " if KOREAN else "user    "} {user}\n  {"비밀번호" if KOREAN else "password"} {password}'
        # Shown now as well: it is stored nowhere else in readable form for people.
        say('첫 로그인에 쓸 계정입니다. 적어 두세요.', 'The account for the first sign-in. Write it down.')
        print(login, flush=True)
        owner = re.search(r'^  (sudo chown -R .*)$', done.stdout, re.M)
        if owner:
            say('저장 폴더의 주인을 shNAS로 바꿉니다. 비밀번호를 물을 수 있습니다.', 'Handing the data folder to shNAS; you may be asked for your password.')
            subprocess.run(shlex.split(owner[1]), check=True)
    elif passed or a.local:
        stop('.env가 이미 있어 설정은 바꾸지 않습니다. 선택 없이 ./install.sh만 실행하면 이어서 설치합니다.', '.env already exists, so its settings stay. Run ./install.sh without choices to go on.')

    values = settings()
    step('서버를 만듭니다. 처음에는 기기에 따라 10분에서 1시간쯤 걸립니다', 'Building the server. The first time takes 10 minutes to an hour, depending on the machine')
    if subprocess.run([*docker, 'compose', 'build', 'web'], cwd=REPO).returncode:
        stop('서버를 만들지 못했습니다. 위의 오류를 고친 뒤 ./install.sh를 다시 실행하면 이어서 합니다.', 'The build failed. Fix the error above and run ./install.sh again to go on.')
    step('시작합니다', 'Starting')
    if subprocess.run([*docker, 'compose', 'up', '-d'], cwd=REPO).returncode:
        stop('시작하지 못했습니다. 위의 오류를 고친 뒤 ./install.sh를 다시 실행하세요.', 'It did not start. Fix the error above and run ./install.sh again.')
    until = time.monotonic() + 180
    while not healthy(values.get('NAS_WEB_PORT', '8080')):
        if time.monotonic() > until:
            stop('서버가 응답하지 않습니다. "docker compose logs web"에서 이유를 볼 수 있습니다.', 'The server does not answer. "docker compose logs web" shows why.')
        time.sleep(2)

    extra = a.host_services
    if not extra and not a.yes and sys.stdin.isatty():
        extra = ask('디스크 상태, RAID, 경고, 업데이트 버튼, 앱 센터도 설치할까요? (y/n)' if KOREAN else 'Also install disk health, RAID, alerts, the update button and the App Center? (y/n)', 'y').lower().startswith('y')
    if extra:
        step('디스크 관리와 앱 센터를 설치합니다', 'Installing disk management and the App Center')
        root = [] if os.geteuid() == 0 else ['sudo']
        if subprocess.run([*root, sys.executable, 'scripts/install_host_services.py'], cwd=REPO).returncode:
            say('이 부분은 설치하지 못했습니다. NAS는 쓸 수 있고, 나중에 다시 할 수 있습니다: sudo python3 scripts/install_host_services.py',
                'That part failed. The NAS works without it; try again later with: sudo python3 scripts/install_host_services.py')

    step('다 됐습니다', 'Done')
    home = values.get('NAS_SITE_KIND') == 'home'
    print('\n' + f"  https://{(values.get('NAS_SMB_NAME') or 'shnas').lower()}.local\n" * home + '  ' + address(values) + '\n')
    if login:
        print(login)
    if home:
        site = values['NAS_SITE_HOST']
        say(f'\n같은 집 안의 PC나 휴대폰에서 여세요. 이름으로 안 열리는 기기에서는 숫자 주소를 쓰세요. 이 기기가 만든 인증서라 브라우저가 처음에 한 번 경고합니다.\n"고급 → 계속"을 누르거나, 기기마다 http://{site}/shnas-home.crt 를 설치하면 경고가 사라집니다.\n공유기에서 이 기기의 주소({site})를 고정해 두세요.',
            f'\nOpen it on a PC or phone in the same home. Where the name does not work, use the number. This machine made the certificate, so the browser warns once.\nPress "Advanced → Continue", or install http://{site}/shnas-home.crt on each device to end the warning.\nGive this machine a fixed address ({site}) in the router.')
    elif address(values).startswith('http://127.'):
        say('\n이 컴퓨터에서만 열립니다.', '\nIt opens on this computer only.')
    parts = values.get('COMPOSE_PROFILES', '').split(',')
    if 'antivirus' not in parts:
        say('\n공유 링크를 보내려면 앱 센터에서 백신을 추가하세요. 검사하지 않은 파일은 밖으로 내보내지 않습니다.', '\nTo send share links, add the virus scanner in the App Center. Unscanned files are never handed out.')
    else:
        say('\n공유 링크와 문서 편집은 백신이 검사 목록을 내려받은 뒤에 됩니다. 처음 한 번, 몇 분 걸립니다.', '\nShare links and Office editing work once the virus scanner has its list: a few minutes, the first time only.')
    say('\n로그인한 뒤 화면의 "초기 설정 점검"이 다음에 할 일을 알려 줍니다.', '\nAfter signing in, the setup checklist shows what to do next.')


if __name__ == '__main__':
    sys.exit(main())
