#!/usr/bin/env python3
"""The network drive (SMB) of shNAS.

shNAS writes who may open which folder to access.json (rust/src/smb.rs). This program checks
that file, turns it into settings for Samba, keeps Samba and the two services that make the NAS
appear in Windows Explorer and the Finder running, and closes connections that lost a right.
On a NAS that opens at its address at home it also answers for NAME.local, drive or no drive.
It trusts nothing in the file: names and paths of any other shape stop the network drive.
"""
import hashlib, ipaddress, json, os, re, signal, subprocess, sys, time
from pathlib import Path

CONTROL = Path(os.environ.get('NAS_SMB_CONTROL', '/run/shnas-smb'))
WORK = Path('/run/network-drive')
DATA = Path('/shares')
OWNER = 1000  # uid and gid all files of the NAS belong to
NAME = os.environ.get('NAS_SMB_NAME') or 'SHNAS'
AT_HOME = os.environ.get('NAS_SITE_KIND') == 'home'
# What the Finder and other devices are told; the image links /etc/avahi/services to these.
SERVICES = {'smb.service': '<service><type>_smb._tcp</type><port>445</port></service><service><type>_device-info._tcp</type><port>9</port><txt-record>model=RackMac</txt-record></service>',
            'web.service': '<service><type>_https._tcp</type><port>443</port></service>'}
FIXED = os.environ.get('NAS_SMB_INTERFACES', '').split()
RECYCLE_DAYS = int(os.environ.get('NAS_SMB_RECYCLE_DAYS') or 30)
RECYCLE = '#recycle'

USER = re.compile(r'[A-Za-z0-9][A-Za-z0-9_.-]{0,63}')
SHARE = re.compile(r'[A-Za-z0-9][A-Za-z0-9 _.-]{0,79}')
PLACE = re.compile(r'shared|homes/[A-Za-z0-9_-]{1,64}|teams/[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}(/[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}){0,3}')
HASH = re.compile(r'[0-9A-F]{32}')
INTERFACE = re.compile(r'[A-Za-z0-9_.:*/-]{1,64}')
# Home networks and private VPNs. An address on the internet is never answered.
PRIVATE = [ipaddress.ip_network(value) for value in
           ('127.0.0.0/8', '10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', '169.254.0.0/16', '100.64.0.0/10', '::1/128', 'fc00::/7', 'fe80::/10')]
VIRTUAL = ('lo', 'docker', 'br-', 'veth', 'virbr', 'cni', 'flannel', 'cali', 'podman', 'lxc', 'lxd', 'vnet', 'tap')
# What shNAS keeps for itself, and the names of files it is still writing.
HIDDEN = ['.shnas.db*', '.trash', '.versions', '.uploads', '.thumbs', '.previews', '.shnas-sync-state', '.zfs',
          '.*.' + '?' * 32 + '.part', '.*.' + '?' * 32 + '.copy', '.dav-' + '?' * 22]

GLOBAL = f'''[global]
   server role = standalone server
   workgroup = WORKGROUP
   netbios name = {NAME}
   server string = shNAS
   passdb backend = smbpasswd:{WORK}/smbpasswd
   username map = {WORK}/usermap
   map to guest = Never
   restrict anonymous = 2
   server min protocol = SMB2_10
   server signing = mandatory
   disable netbios = yes
   smb ports = 445
   bind interfaces only = yes
   hosts allow = {' '.join(map(str, PRIVATE))}
   hosts deny = ALL
   hostname lookups = no
   access based share enum = yes
   pid directory = {WORK}
   lock directory = {WORK}/lock
   cache directory = {WORK}/cache
   ncalrpc dir = {WORK}/ncalrpc
   log file = /dev/stdout
   max log size = 0
   log level = 1
   load printers = no
   printcap name = /dev/null
   disable spoolss = yes
   use sendfile = yes
   vfs objects = recycle catia fruit streams_xattr
   ea support = yes
   fruit:metadata = stream
   fruit:resource = stream
   fruit:locking = none
   fruit:nfs_aces = no
   fruit:veto_appledouble = no
   fruit:wipe_intentionally_left_blank_rfork = yes
   fruit:delete_empty_adfiles = yes
   recycle:repository = {RECYCLE}
   recycle:keeptree = yes
   recycle:versions = yes
   recycle:touch = yes
   recycle:directory_mode = 0770
   recycle:exclude = *.tmp ~$* .DS_Store ._*
   guest ok = no
   browseable = yes
   idmap config * : range = 2000000000-2000000001
   create mask = 0660
   directory mask = 2770
   hide dot files = yes
   veto files = /{'/'.join(HIDDEN)}/
   delete veto files = no
   follow symlinks = no
   wide links = no
'''


def shaped(pattern, value):
    if not isinstance(value, str) or not pattern.fullmatch(value):
        raise ValueError(f'refused: {value!r}')
    return value


def check(raw):
    """What access.json says, or ValueError if any part of it is not what shNAS writes."""
    data = json.loads(raw)
    if not isinstance(data, dict) or data.get('v') != 1 or not isinstance(data.get('network'), bool):
        raise ValueError('refused: not an access list of version 1')
    accounts, names, shares = {}, set(), {}
    for row in data['accounts']:
        name = shaped(USER, row['name'])
        if name.lower() in names:
            raise ValueError(f'refused: {name} twice')
        names.add(name.lower())
        accounts[name] = shaped(HASH, row['nt'])
    for row in data['shares']:
        name, place = shaped(SHARE, row['name']), shaped(PLACE, row['path'])
        if name.lower() in {other.lower() for other in shares} | {'global', 'homes', 'printers'} or '..' in place:
            raise ValueError(f'refused: folder {name}')
        write, read = ({shaped(USER, user) for user in row[key]} for key in ('write', 'read'))
        if not write | read <= accounts.keys():
            raise ValueError(f'refused: unknown account for {name}')
        if write | read:
            shares[name] = {'path': place, 'write': write, 'read': read - write}
    return {'network': data['network'], 'accounts': accounts, 'shares': shares}


def system_ids(names):
    """A number per account that stays the same while others come and go."""
    ids = {}
    for name in sorted(names, key=str.lower):
        number = 100000 + int(hashlib.sha256(name.lower().encode()).hexdigest()[:12], 16) % 1_000_000_000
        while number in ids.values():
            number += 1
        ids[name] = number
    return ids


def render(access, interfaces, exists=lambda path: True):
    ids = system_ids(access['accounts'])
    login = {name: f'n{number}' for name, number in ids.items()}
    conf = [GLOBAL + f"   interfaces = {' '.join(interfaces)}\n"]
    for name, share in access['shares'].items():
        if not exists(DATA / share['path']):
            continue
        everyone, write = (' '.join(sorted(login[user] for user in users)) for users in (share['write'] | share['read'], share['write']))
        conf.append(f"[{name}]\n   path = {DATA / share['path']}\n   valid users = {everyone}\n   read only = yes\n"
                    # Here and not above: IPC$ would inherit it and list no folders.
                    "   force user = shnasfs\n   force group = shnas\n" + (f'   write list = {write}\n' if write else ''))
    no_password = 'X' * 32
    return {
        'smb.conf': '\n'.join(conf),
        # The last line keeps every name that is not listed, such as root, out.
        'usermap': ''.join(f'!{login[name]} = {name}\n' for name in ids) + '!nobody = *\n',
        'passwd': ''.join(f'{login[name]}:x:{number}:{OWNER}::/:/sbin/nologin\n' for name, number in ids.items()),
        # Samba needs an entry for its guest account to list folders. It is disabled.
        'smbpasswd': ''.join(f"{login[name]}:{ids[name]}:{no_password}:{nt}:[U          ]:LCT-00000001:\n" for name, nt in access['accounts'].items())
                     + f'nobody:65534:{no_password}:{no_password}:[DU         ]:LCT-00000001:\n',
    }


def lost_something(old, new):
    """Accounts whose open connections allow more than they should now."""
    lost = {name for name, nt in old['accounts'].items() if new['accounts'].get(name) != nt}
    for name, share in old['shares'].items():
        now = new['shares'].get(name)
        if not now or now['path'] != share['path']:
            lost |= share['write'] | share['read']
        else:
            lost |= share['write'] - now['write'] | share['read'] - now['read'] - now['write']
    return lost


def home_addresses(text):
    """Private addresses of this machine from `ip -o addr`, without those of containers."""
    found = []
    for line in text.splitlines():
        parts = line.split()
        if len(parts) < 4 or parts[2] not in ('inet', 'inet6') or parts[1].startswith(VIRTUAL):
            continue
        address = ipaddress.ip_interface(parts[3])
        if not address.is_link_local and any(address.version == net.version and address.ip in net for net in PRIVATE):
            found.append((parts[1], str(address)))
    return found


def replace(path, text, mode=0o600):
    staged = path.with_name(path.name + '.new')
    with os.fdopen(os.open(staged, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, mode), 'w') as file:
        os.fchmod(file.fileno(), mode)
        file.write(text)
    os.replace(staged, path)


def empty_recycle(root, days, now=None):
    """Remove what was deleted over SMB more than `days` ago. Never follows a link."""
    limit, removed = (now or time.time()) - days * 86400, 0
    if not (root / RECYCLE).is_dir() or (root / RECYCLE).is_symlink():
        return 0
    for _, folders, files, handle in os.fwalk(root / RECYCLE, topdown=False, follow_symlinks=False):
        for name in files:
            try:
                if os.stat(name, dir_fd=handle, follow_symlinks=False).st_atime < limit:
                    os.unlink(name, dir_fd=handle)
                    removed += 1
            except OSError:
                pass
        for name in folders:
            try:
                if os.stat(name, dir_fd=handle, follow_symlinks=False).st_mtime < limit:
                    os.rmdir(name, dir_fd=handle)  # only when empty
            except OSError:
                pass
    return removed


def say(text):
    print(f'network drive: {text}', flush=True)


def run(*command):
    return subprocess.run(command, capture_output=True, text=True, timeout=20)


class Service:
    """A program that is started again when it ends, but not over and over."""

    def __init__(self, name):
        self.name, self.command, self.process, self.started = name, None, None, 0

    def want(self, command, again=False):
        if command != self.command or again:
            self.stop()
            self.command = command
            self.started = 0
        if command and (not self.process or self.process.poll() is not None) and time.monotonic() - self.started > 15:
            if self.process and self.started:
                say(f'{self.name} ended ({self.process.returncode}); starting it again')
            self.started = time.monotonic()
            # A session of its own: Samba ends its whole process group, which would include this program.
            self.process = subprocess.Popen(command, stdin=subprocess.DEVNULL, start_new_session=True)

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(8)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        self.process = None


class NetworkDrive:
    def __init__(self):
        self.samba, self.windows, self.mac = Service('smbd'), Service('wsdd'), Service('avahi-daemon')
        self.access, self.files, self.addresses, self.raw, self.told_names = None, {}, [], None, None
        self.reported = self.looked = self.cleaned = 0
        self.cleaner = self.told = None

    def read(self):
        try:
            raw = (CONTROL / 'access.json').read_bytes()
        except FileNotFoundError:
            return None
        if raw != self.raw:
            self.raw = raw
            try:
                return check(raw)
            except (ValueError, KeyError, TypeError, AttributeError) as error:
                say(f'the list of folders is not usable, so no folder is open ({error})')
                return None
        return self.access

    def apply(self, access, addresses):
        if not access or not access['accounts']:
            if self.samba.command:
                say('off')
            self.samba.want(None)
            self.announce(addresses, False)
            self.access, self.files, self.addresses = access, {}, []
            return
        fixed = [value for value in FIXED if INTERFACE.fullmatch(value)]
        # The machine itself must reach the server too: the check below and Samba's own tools.
        interfaces = list(dict.fromkeys(['127.0.0.1'] + fixed + [address for _, address in addresses]))
        files = render(access, interfaces, lambda path: path.is_dir() and path.resolve() == path)
        if files != self.files:
            for name, text in files.items():
                replace(WORK / name, (Path('/etc/passwd.image').read_text() if name == 'passwd' else '') + text, 0o644 if name == 'passwd' else 0o600)
            moved = addresses != self.addresses or not self.samba.process
            closed = set() if moved else self.reload(access)
            self.samba.want(['smbd', '-F', '--no-process-group', '-s', f'{WORK}/smb.conf'], again=moved or closed is None)
            say(f"{len(access['accounts'])} accounts, {len(access['shares'])} folders" + (f'; signed out {len(closed)}' if closed else ''))
            self.announce(addresses, True)
        self.access, self.files, self.addresses = access, files, addresses

    def reload(self, access):
        """Samba reads the new settings; whoever lost a right has to connect again. None if that failed."""
        lost = {f'n{number}' for name, number in system_ids(self.access['accounts']).items() if name in lost_something(self.access, access)}
        conf = ('-s', f'{WORK}/smb.conf')
        try:
            if run('smbcontrol', *conf, 'all', 'reload-config').returncode:
                return None
            if not lost:
                return lost
            # An answer means the message before it was handled: nobody can come back on the old settings.
            if 'PONG' not in run('smbcontrol', *conf, str(self.samba.process.pid), 'ping').stdout:
                return None
            sessions = json.loads(run('smbstatus', *conf, '-p', '-j').stdout)['sessions'].values()
            for pid in {int(row['server_id']['pid']) for row in sessions if row['username'] in lost}:
                try:
                    os.kill(pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
            return lost
        except (OSError, ValueError, KeyError, AttributeError, subprocess.SubprocessError):
            return None

    def announce(self, addresses, drive):
        """Show the drive in Explorer (WS-Discovery) and the Finder (Bonjour); answer for the name of the NAS."""
        names = list(dict.fromkeys(name for name, _ in addresses))
        self.windows.want(['wsdd', '--shortlog', '--hostname', NAME, '--workgroup', 'WORKGROUP', '--user', 'nobody:nogroup',
                           *(part for name in names for part in ('--interface', name))] if names and drive else None)
        shown = [name for name, wanted in (('smb.service', drive), ('web.service', AT_HOME)) if wanted and names]
        changed, self.told_names = (names, shown) != self.told_names, (names, shown)
        if shown and changed:
            for name, text in SERVICES.items():
                (WORK / name).unlink(missing_ok=True)
                if name in shown:
                    replace(WORK / name, f'<service-group><name replace-wildcards="yes">%h</name>{text}</service-group>\n', 0o644)
            replace(WORK / 'avahi.conf', f"[server]\nhost-name={NAME}\nenable-dbus=no\nallow-interfaces={','.join(names)}\n[publish]\npublish-hinfo=no\npublish-workstation=no\n", 0o644)
        self.mac.want(['avahi-daemon', '--file', f'{WORK}/avahi.conf', '--no-chroot', '--no-rlimits'] if shown else None, again=bool(shown) and changed)

    def report(self):
        alive = not self.samba.command or self.samba.process and self.samba.process.poll() is None
        addresses = [address.split('/')[0] for _, address in self.addresses]
        fixed = [value.split('/')[0] for value in FIXED if re.fullmatch(r'[0-9.]+(/\d+)?', value) and not value.startswith('127.')]
        open_at = list(dict.fromkeys(addresses + fixed)) if self.samba.command else []
        if alive and (open_at != self.told or time.time() - self.reported >= 30):
            self.told, self.reported = open_at, time.time()
            replace(CONTROL / 'status.json', json.dumps({'v': 1, 'time': int(self.reported), 'addresses': open_at}), 0o644)

    def clean(self):
        """Once a day, as the owner of the files and in a process of its own."""
        if RECYCLE_DAYS > 0 and time.time() - self.cleaned > 86400 and self.access:
            self.cleaned = time.time()
            places = [share['path'] for share in self.access['shares'].values()]
            self.cleaner = subprocess.Popen([sys.executable, __file__, 'clean', *places], user=OWNER, group=OWNER, extra_groups=[])
        elif self.cleaner:
            self.cleaner.poll()

    def step(self):
        access = self.read()
        if time.monotonic() - self.looked > 30 or access is not self.access:
            self.looked = time.monotonic()
            found = home_addresses(run('ip', '-o', 'addr').stdout) if AT_HOME or access and access['network'] else []
            self.apply(access, found)
        for service in (self.samba, self.windows, self.mac):
            service.want(service.command)
        self.report()
        self.clean()


def main():
    if sys.argv[1:] == ['health']:
        raise SystemExit(time.time() - json.loads((CONTROL / 'status.json').read_text())['time'] > 90)
    if sys.argv[1:2] == ['clean']:
        removed = sum(empty_recycle(DATA / place, RECYCLE_DAYS) for place in sys.argv[2:])
        return say(f'{removed} files deleted more than {RECYCLE_DAYS} days ago removed for good') if removed else None
    for name in ('', 'lock', 'cache', 'ncalrpc'):
        (WORK / name).mkdir(mode=0o755, exist_ok=True)
    Path('/var/lib/samba/private').mkdir(mode=0o700, parents=True, exist_ok=True)
    replace(WORK / 'passwd', Path('/etc/passwd.image').read_text(), 0o644)
    drive, going = NetworkDrive(), [True]
    for number in (signal.SIGTERM, signal.SIGINT):
        signal.signal(number, lambda *_: going.clear())
    while going:
        drive.step()
        time.sleep(1)
    for service in (drive.mac, drive.windows, drive.samba):
        service.stop()


if __name__ == '__main__':
    main()
