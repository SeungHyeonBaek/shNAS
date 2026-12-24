"""The media server for televisions, asked the way a television asks. Needs root, and runs in a network
of its own with two made-up addresses, so that nothing is called into the real one.

    sudo python3 scripts/dlna_e2e.py --binary rust/target/debug/shnas
"""
import argparse, http.client, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time
import xml.etree.ElementTree as xml
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--inside', action='store_true', help=argparse.SUPPRESS)
options = parser.parse_args()
OWNER, HOME, AWAY, PORT, CALLS = 1000, '192.168.77.1', '203.0.113.5', 8200, ('239.255.255.250', 1900)
ID, FILMS, SECRET, CROWD = '0123456789abcdef' * 2, 'a' * 16, 'b' * 16, 'c' * 16
CONTENT, CONNECTION = ('urn:schemas-upnp-org:service:' + name + ':1' for name in ('ContentDirectory', 'ConnectionManager'))
DIDL = '{urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/}'
TITLE = '{http://purl.org/dc/elements/1.1/}title'


def check(name, ok, detail=''):
    print('ok  ' if ok else 'FAIL', name, '' if ok else detail, flush=True)
    if not ok:
        raise SystemExit(1)


def until(what, seconds=20):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if what():
            return True
        time.sleep(.1)
    return False


def ask(method, path, body=None, headers=None, source=HOME, host=f'{HOME}:{PORT}'):
    """Status, headers and content."""
    line = http.client.HTTPConnection(HOME, PORT, timeout=10, source_address=(source, 0))
    try:
        line.request(method, path, body, {'Host': host} | (headers or {}))
        reply = line.getresponse()
        return reply.status, reply.headers, reply.read()
    finally:
        line.close()


def soap(place, service, action, headers=None, **values):
    inside = ''.join(f'<{name}>{value}</{name}>' for name, value in values.items())
    body = ('<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body>'
            f'<u:{action} xmlns:u="{service}">{inside}</u:{action}></s:Body></s:Envelope>')
    status, _, raw = ask('POST', place, body, {'SOAPACTION': f'"{service}#{action}"', 'Content-Type': 'text/xml'} | (headers or {}))
    tree = xml.fromstring(raw)
    if status != 200:
        return int(tree.find('.//{urn:schemas-upnp-org:control-1-0}errorCode').text)
    return {node.tag: node.text or '' for node in tree[0][0]}


def browse(number, flag='BrowseDirectChildren', start=0, count=0, sort='', **more):
    reply = soap('/control/content', CONTENT, 'Browse', ObjectID=number, BrowseFlag=flag, Filter='*', StartingIndex=start,
                 RequestedCount=count, SortCriteria=sort, **more)
    if isinstance(reply, int):
        return reply
    nodes = list(xml.fromstring(reply['Result']))
    assert int(reply['NumberReturned']) == len(nodes), reply
    return nodes, int(reply['TotalMatches'])


def titles(nodes):
    return [node.find(TITLE).text for node in nodes]


def call(wanted, source=HOME, man='"ssdp:discover"'):
    """Calls for a server like a television and returns the answers of one second."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as voice:
        voice.bind((source, 0))
        voice.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(HOME))
        voice.sendto(f'M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: {man}\r\nMX: 1\r\nST: {wanted}\r\n\r\n'.encode(), CALLS)
        voice.settimeout(1)
        answers = []
        try:
            while True:
                answers.append(voice.recv(2048).decode())
        except TimeoutError:
            return answers


def main():
    others = [f'192.168.77.{number}' for number in range(2, 7)]
    for command in ('link set lo up', f'link add tv0 type dummy', f'addr add {HOME}/24 dev tv0', f'addr add {AWAY}/24 dev tv0',
                    *(f'addr add {other}/24 dev tv0' for other in others), 'link set tv0 multicast on up', 'route add 224.0.0.0/4 dev tv0'):
        subprocess.run(['ip', *command.split()], check=True)
    with tempfile.TemporaryDirectory(prefix='shnas-dlna-') as temp:
        os.chmod(temp, 0o755)
        data, control, program = Path(temp) / 'data', Path(temp) / 'control', shutil.copy2(options.binary, Path(temp) / 'shnas')
        films = data / 'teams/one'
        for place in (films / '시즌 1', films / '.hidden', data / 'teams/crowd', data / 'shared', data / 'homes/someone', control):
            place.mkdir(parents=True)
        subprocess.run(['ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'testsrc=duration=20:size=320x240:rate=15', '-f', 'lavfi', '-i',
                        'sine=duration=20', '-c:v', 'mpeg4', '-c:a', 'aac', films / '여행 & <바다>.mp4'], check=True)
        film = (films / '여행 & <바다>.mp4').read_bytes()
        (films / '여행 & <바다>.srt').write_text('1\n00:00:00,000 --> 00:00:02,000\n안녕\n')
        for name in ('Episode 10.mkv', 'Episode 2.mkv', 'notes.txt', '.secret.mp4', '시즌 1/song.mp3', '.hidden/x.mp4', 'back\\slash.mp4'):
            (films / name).write_bytes(b'x' * 1000)
        (films / 'way out.mp4').symlink_to(data / 'homes/someone/private.mp4')
        (data / 'homes/someone/private.mp4').write_bytes(b'private')
        for number in range(500):
            (data / f'teams/crowd/{number:03}{"x" * 230}.mp4').write_bytes(b'')
        with open(films / 'large.mp4', 'wb') as large:
            large.truncate(5_000_000_000)
        for place in [control, *control.rglob('*'), data, *data.rglob('*')]:
            os.chown(place, OWNER, OWNER, follow_symlinks=False)

        def show(*folders, network=True):
            staged = control / 'new'
            staged.write_text(json.dumps({'v': 1, 'network': network, 'id': ID, 'folders': [
                {'key': key, 'name': name, 'path': path} for key, name, path in folders]}))
            os.replace(staged, control / 'dlna.json')

        def answers():
            with socket.socket() as probe:
                probe.settimeout(2)
                return probe.connect_ex((HOME, PORT)) == 0

        def listen():
            ears = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            ears.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            ears.bind(('', 1900))
            ears.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, socket.inet_aton(CALLS[0]) + socket.inet_aton(HOME))
            ears.setblocking(False)
            return ears
        ears = listen()

        def heard():
            out = []
            while True:
                try:
                    out.append(ears.recv(2048).decode())
                except BlockingIOError:
                    return [text for text in out if text.startswith('NOTIFY')]

        env = {'NAS_DLNA_CONTROL': str(control), 'NAS_DLNA_DATA': str(data), 'NAS_DLNA_PAUSED': '6'}
        one = (FILMS, '영화', 'teams/one')
        show()
        server = subprocess.Popen([program, 'dlna-server'], env=env, user=OWNER, group=OWNER, extra_groups=[])
        try:
            check('without a folder nothing is open', until((control / 'status.json').exists) and not answers() and not call('ssdp:all'))
            show(one, (SECRET, 'wrong', 'homes/someone'))
            check('it opens when a folder is shown', until(answers))
            said = []
            check('and says so in the network', until(lambda: said.extend(heard()) or sum('ssdp:alive' in text for text in said) >= 5), said)

            found = call('urn:schemas-upnp-org:device:MediaServer:1')
            check('a television finds it', len(found) == 1 and f'LOCATION: http://{HOME}:{PORT}/device.xml' in found[0], found)
            check('everything it is, when asked for all', len(call('ssdp:all')) == 5)
            check('other calls are not answered', not call('urn:other') and not call('ssdp:all', man='other'))
            check('nor is anybody outside the home', not call('ssdp:all', source=AWAY))
            try:
                got = ask('GET', '/device.xml', source=AWAY)
            except (ConnectionError, http.client.HTTPException):
                got = None
            check('who gets no page either', got is None, got)
            check('a name instead of an address is refused', ask('GET', '/device.xml', host='evil.example:8200')[0] == 403)

            status, headers, raw = ask('GET', '/device.xml')
            device = xml.fromstring(raw)
            space = '{urn:schemas-upnp-org:device-1-0}'
            check('it describes itself', status == 200 and device.find(f'.//{space}UDN').text == 'uuid:01234567-89ab-cdef-0123-456789abcdef', raw)
            for service in device.iter(f'{space}service'):
                description = xml.fromstring(ask('GET', service.find(f'{space}SCPDURL').text)[2])
                space2 = '{urn:schemas-upnp-org:service-1-0}'
                known = {node.find(f'{space2}name').text for node in description.iter(f'{space2}stateVariable')}
                used = {node.text for node in description.iter(f'{space2}relatedStateVariable')}
                check('every argument has a type', used <= known, used - known)
                place, kind = service.find(f'{space}controlURL').text, service.find(f'{space}serviceType').text
                for action in description.iter(f'{space2}action'):
                    name = action.find(f'{space2}name').text
                    wanted = [node.find(f'{space2}name').text for node in action.iter(f'{space2}argument') if node.find(f'{space2}direction').text == 'out']
                    values = {'ObjectID': 0, 'BrowseFlag': 'BrowseMetadata'} if name == 'Browse' else {'ConnectionID': 0}
                    reply = soap(place, kind, name, **values)
                    check(f'{name} answers as described', isinstance(reply, dict) and list(reply) == wanted, reply)

            nodes, total = browse('0')
            check('only the shown folder is there', titles(nodes) == ['영화'] and total == 1, titles(nodes))
            top = nodes[0].get('id')
            nodes, total = browse(top)
            check('folders first, then what can be played, in the order of people',
                  titles(nodes) == ['시즌 1', 'Episode 2', 'Episode 10', 'large', '여행 & <바다>'], titles(nodes))
            check('nothing hidden, no link and no text', total == 5)
            check('in parts', titles(browse(top, start=1, count=2)[0]) == ['Episode 2', 'Episode 10'] and browse(top, start=1, count=2)[1] == 5)
            check('and the other way round', titles(browse(top, sort='-dc:title')[0])[1:] == ['여행 & <바다>', 'large', 'Episode 10', 'Episode 2'])
            inner = browse(nodes[0].get('id'))[0]
            check('music in a folder', titles(inner) == ['song'] and inner[0].get('parentID') == nodes[0].get('id'))
            again = browse(nodes[4].get('id'), flag='BrowseMetadata')[0]
            check('one thing by its number', titles(again) == ['여행 & <바다>'] and again[0].get('parentID') == top)
            check('mistakes have their numbers', [browse('nothing'), browse(SECRET), browse(top, flag='x'), soap('/control/content', CONTENT, 'Destroy')] == [701, 701, 402, 401])
            samsung = {'User-Agent': 'DLNADOC/1.50 SEC_HHP_[TV] Samsung'}
            reply = soap('/control/content', CONTENT, 'Browse', samsung, ObjectID=top, BrowseFlag='BrowseDirectChildren')
            check('MKV under the name Samsung plays', 'video/x-mkv' in reply['Result'] and 'video/x-matroska' not in reply['Result'])
            reply = soap('/control/content', CONTENT, 'Browse', ObjectID=top, BrowseFlag='BrowseDirectChildren')
            check('and under its own for the others', 'video/x-matroska' in reply['Result'] and 'video/x-mkv' not in reply['Result'])

            address = nodes[4].find(f'{DIDL}res').text
            path = address.removeprefix(f'http://{HOME}:{PORT}')
            status, headers, raw = ask('GET', path)
            check('the whole film', (status, raw == film, headers['Content-Type']) == (200, True, 'video/mp4'), (status, len(raw)))
            check('with what televisions want to know', 'DLNA.ORG_OP=01' in headers['contentFeatures.dlna.org'] and headers['transferMode.dlna.org'] == 'Streaming', headers)
            status, headers, raw = ask('GET', path, headers={'Range': 'bytes=1000-1999'})
            check('a part of it', (status, raw) == (206, film[1000:2000]) and headers['Content-Range'] == f'bytes 1000-1999/{len(film)}', headers)
            check('a part outside', ask('GET', path, headers={'Range': f'bytes={len(film)}-'})[0] == 416)
            status, headers, raw = ask('HEAD', path)
            check('only the head', (status, raw, headers['Content-Length']) == (200, b'', str(len(film))), headers)
            caption = ask('GET', headers['CaptionInfo.sec'].removeprefix(f'http://{HOME}:{PORT}'))
            check('subtitles beside it', '안녕' in caption[2].decode(), caption)
            played = subprocess.run(['ffmpeg', '-v', 'error', '-ss', '12', '-i', address, '-t', '2', '-f', 'null', '-'], capture_output=True, text=True, timeout=60)
            check('a player jumps into it', played.returncode == 0 and not played.stderr, played.stderr)
            large = nodes[3].find(f'{DIDL}res')
            raw = ask('GET', large.text.removeprefix(f'http://{HOME}:{PORT}'), headers={'Range': 'bytes=4999999990-'})
            check('files of more than 4 GB', large.get('size') == '5000000000' and (raw[0], raw[2]) == (206, bytes(10)), raw[:2])

            import base64
            number = lambda name: base64.urlsafe_b64encode(name.encode()).decode().rstrip('=')
            for wrong in ('way out.mp4', '.secret.mp4', '.hidden/x.mp4', '../../homes/someone/private.mp4', '/etc/passwd', 'notes.txt', '시즌 1', 'back\\slash.mp4'):
                got = ask('GET', f'/media/{FILMS}.{number(wrong)}.mp4')
                check(f'{wrong} is not given', got[0] == 404 and b'private' not in got[2], got)
            check('nor another folder', ask('GET', f'/media/{SECRET}.{number("private.mp4")}.mp4')[0] == 404)
            bomb = '<!DOCTYPE a [<!ENTITY b SYSTEM "file:///etc/passwd">]><a><b><c><ObjectID>&b;</ObjectID></c></b></a>'
            check('no tricks with XML', b'errorCode>402<' in ask('POST', '/control/content', bomb)[2])
            check('no endless questions', ask('POST', '/control/content', 'x' * 70000)[0] == 413)
            with socket.create_server((HOME, 9000)) as other:
                other.settimeout(3)
                got = ask('SUBSCRIBE', '/events/content', headers={'CALLBACK': f'<http://{HOME}:9000/>', 'NT': 'upnp:event', 'TIMEOUT': 'Second-300'})
                try:
                    other.accept()
                    called = True
                except TimeoutError:
                    called = False
                check('a subscription is taken but never called', got[0] == 200 and got[1]['SID'] and not called, got)

            began = time.monotonic()
            size = subprocess.run(['curl', '-s', '-o', '/dev/null', '-r', '0-1999999999', '-w', '%{size_download}', large.text], capture_output=True, text=True).stdout
            check('2 GB arrive', size == '2000000000', size)
            print(f'     {2000 / (time.monotonic() - began):.0f} MB/s', flush=True)
            def play(source):
                line = socket.create_connection((HOME, PORT), source_address=(source, 0), timeout=10)
                line.sendall(f'GET {large.text.removeprefix(f"http://{HOME}:{PORT}")} HTTP/1.1\r\nHost: {HOME}\r\n\r\n'.encode())
                try:
                    return line, line.recv(20).split()[1]
                except (ConnectionError, IndexError):
                    return line, b'closed'

            many = [play(others[0]) for _ in range(34)]
            codes = [code for _, code in many]
            check('one device plays at most 16 and connects 32 times', [codes.count(code) for code in (b'200', b'503', b'closed')] == [16, 16, 2], codes)
            check('which is not felt by the others', titles(browse('0')[0]) == ['영화'])
            more = [play(other) for other in others[1:] for _ in range(13)]
            codes = [code for _, code in more]
            check('at most 64 are served at once', (codes.count(b'200'), codes.count(b'503')) == (48, 4), codes)
            check('and the lists still answer', titles(browse('0')[0]) == ['영화'])
            time.sleep(8)
            check('a film nobody watches any more gives its place away', play(HOME)[1] == b'200' and play(others[0])[1] == b'200')
            for line, _ in many + more:
                line.close()
            show(one, (CROWD, 'crowd', 'teams/crowd'))
            check('many files', until(lambda: browse(CROWD) != 701 and browse(CROWD)[1] == 500, 5))
            deaf = socket.socket()
            deaf.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 2048)
            deaf.connect((HOME, PORT))
            body = f'<a><b><u:Browse xmlns:u="{CONTENT}"><ObjectID>{CROWD}</ObjectID><BrowseFlag>BrowseDirectChildren</BrowseFlag></u:Browse></b></a>'
            deaf.sendall(f'POST /control/content HTTP/1.1\r\nHost: {HOME}\r\nContent-Length: {len(body)}\r\n\r\n{body}'.encode() * 20)  # more than the kernel keeps
            time.sleep(9)
            got = b''
            try:
                while piece := deaf.recv(1 << 16):
                    got += piece
            except ConnectionResetError:
                pass
            check('nor does a list nobody reads', 0 < got.count(b'</s:Envelope>') < 20, len(got))
            slow = play(HOME)[0]
            subprocess.run(['ip', 'addr', 'add', '10.9.8.7/24', 'dev', 'tv0'], check=True)
            heard()
            check('a new network is told', until(lambda: any('http://10.9.8.7:8200/' in text for text in heard()), 5))
            subprocess.run(['ip', 'addr', 'del', '10.9.8.7/24', 'dev', 'tv0'], check=True)
            time.sleep(2)
            check('without a break in what is played', len(slow.recv(1 << 16)) > 0 and len(call('ssdp:all')) == 5)

            heard()
            show(one, (SECRET, 'more', 'shared'))
            check('a second folder appears', until(lambda: titles(browse('0')[0]) == ['영화', 'more'], 5))
            slow.recv(1 << 20)
            show((SECRET, 'more', 'shared'))
            check('a hidden one is gone', until(lambda: browse(top) == 701, 5))
            slow.settimeout(10)
            got = 0
            try:
                while piece := slow.recv(1 << 20):
                    got += len(piece)
            except ConnectionResetError:
                pass
            check('and what was playing ends', got < 100_000_000, got)
            show((SECRET, 'more', 'shared'), network=False)
            check('turned off, it closes', until(lambda: not answers(), 5))
            check('and says goodbye', until(lambda: any('ssdp:byebye' in text for text in heard()), 5))
            alone = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            ears.close()
            alone.bind(('', 1900))
            show(one)
            said = lambda: json.loads((control / 'status.json').read_text())
            check('a program that keeps the calls to itself is told', until(lambda: said()['problem'] == 'calls-port-in-use'), said())
            check('and films are served all the same', said()['listening'] and titles(browse('0')[0]) == ['영화'])
            alone.close()
            check('once it is gone, calls are heard', until(lambda: said()['problem'] == '') and len(call('ssdp:all')) == 5)
            ears = listen()
            show(one, network=False)
            check('it closes again', until(lambda: not answers(), 5))
            with socket.create_server(('0.0.0.0', PORT)):
                show(one)
                check('a port in use is told', until(lambda: json.loads((control / 'status.json').read_text())['problem'] == 'port-in-use'))
            check('and used once it is free', until(lambda: json.loads((control / 'status.json').read_text())['listening']))
            with socket.create_connection((HOME, PORT), timeout=60) as quiet:
                quiet.sendall(b'POST /control/content HTTP/1.1\r\n')
                began = time.monotonic()
                quiet.recv(1000)
                check('a question that never ends is not waited for', 25 < time.monotonic() - began < 40, time.monotonic() - began)
            subprocess.run([program, 'dlna-healthcheck'], env=env, check=True, user=OWNER, group=OWNER, extra_groups=[])
            heard()
            server.send_signal(signal.SIGTERM)
            check('it stops when told', server.wait(5) == 0 and any('ssdp:byebye' in text for text in heard()))
        finally:
            server.kill()
            server.wait()
    print('all good')


if options.inside:
    main()
else:
    raise SystemExit(subprocess.run(['unshare', '-n', '-m', sys.executable, __file__, '--binary', options.binary.resolve(), '--inside']).returncode)
