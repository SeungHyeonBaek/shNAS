#!/usr/bin/env python3
"""Document rendering sidecar.

Office, RAW, PSD and font files are parsed by large third-party code paths that
have a long history of memory-safety bugs. This service keeps that code in its
own container: it accepts bytes on stdin-like request bodies, shells out to
LibreOffice or ImageMagick, and returns PDF or JPEG bytes. It holds no database
handle, no session state and no mount of the principal data tree, so a crash or
a compromise here cannot reach user files.

The web tier authenticates the caller; this service only trusts a shared secret
and refuses anything outside the declared conversion matrix.
"""
import base64
import hashlib
import hmac
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HOST = os.environ.get('DOCRENDER_HOST', '0.0.0.0')
PORT = int(os.environ.get('DOCRENDER_PORT', '8090'))
SECRET = os.environ.get('DOCRENDER_SECRET', '').encode()
MAX_BODY = int(os.environ.get('DOCRENDER_MAX_BODY', str(256 * 1024 * 1024)))
TIMEOUT = int(os.environ.get('DOCRENDER_TIMEOUT', '120'))
PREVIEW_EDGE = int(os.environ.get('DOCRENDER_PREVIEW_EDGE', '1600'))

# suffix -> (family, target). The family decides which tool runs.
OFFICE_SUFFIXES = {
    '.doc': 'writer', '.docx': 'writer', '.odt': 'writer', '.rtf': 'writer',
    '.dot': 'writer', '.dotx': 'writer', '.wps': 'writer', '.pages': 'writer',
    '.xls': 'calc', '.xlsx': 'calc', '.ods': 'calc', '.xlsm': 'calc',
    '.csv': 'calc', '.tsv': 'calc', '.numbers': 'calc',
    '.ppt': 'impress', '.pptx': 'impress', '.odp': 'impress',
    '.pps': 'impress', '.ppsx': 'impress', '.key': 'impress',
}
# Raster sources ImageMagick can decode but browsers cannot.
IMAGE_SUFFIXES = {'.psd', '.psb', '.ai', '.eps', '.ps', '.xps', '.ttf', '.otf',
                  '.dng', '.cr2', '.cr3', '.nef', '.arw', '.orf', '.rw2', '.raf',
                  '.pef', '.srw', '.dcr', '.x3f', '.svg', '.ico', '.tga', '.pcx',
                  '.xcf', '.dds', '.exr', '.hdr', '.jp2', '.j2k',
                  '.tif', '.tiff', '.heic', '.heif'}
HEIF_SUFFIXES = {'.heic', '.heif'}
# What a file listing can show a real picture for. PDF is included because a cover
# page tells a person far more than a generic document glyph.
THUMBNAIL_SUFFIXES = set(OFFICE_SUFFIXES) | IMAGE_SUFFIXES | {'.pdf'}
# Plain text has no cover page, so its opening lines are typeset into one instead.
TEXT_THUMBNAIL_SUFFIXES = {'.txt', '.md', '.log', '.csv', '.tsv', '.json', '.yml',
                           '.yaml', '.xml', '.ini', '.conf', '.toml', '.sql',
                           '.js', '.mjs', '.ts', '.py', '.java', '.c', '.cc',
                           '.cpp', '.h', '.hpp', '.go', '.rs', '.rb', '.php',
                           '.sh', '.bash', '.css', '.html', '.htm', '.tex'}
TEXT_THUMBNAIL_BYTES = 4096
TEXT_THUMBNAIL_LINES = 14
# Ceiling on how many members one listing reports, so a crafted archive with
# millions of entries cannot exhaust memory on either side of the wire.
ARCHIVE_MAX_ENTRIES = int(os.environ.get('DOCRENDER_ARCHIVE_MAX_ENTRIES', '20000'))
# What libarchive will list and extract members from.
ARCHIVE_SUFFIXES = {'.zip', '.7z', '.rar', '.tar', '.gz', '.tgz', '.bz2', '.tbz2',
                    '.xz', '.txz', '.iso', '.cab', '.lzh', '.cbz', '.cbr', '.jar',
                    '.war', '.apk', '.lz4', '.zst', '.arj', '.z'}


def authorised(handler):
    if not SECRET:
        return False
    supplied = handler.headers.get('X-Docrender-Auth', '')
    return hmac.compare_digest(SECRET.decode(), supplied)


def run(argv, timeout):
    return subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True,
                          timeout=timeout)


def convert_office(source, workspace, target):
    """LibreOffice writes next to the source, so it gets a throwaway profile."""
    profile = workspace / 'profile'
    argv = ['soffice', '-env:UserInstallation=file://' + str(profile),
            '--headless', '--norestore', '--invisible', '--nolockcheck',
            '--nodefault', '--nofirststartwizard',
            '--convert-to', target, '--outdir', str(workspace / 'out'),
            str(source)]
    result = run(argv, TIMEOUT)
    produced = workspace / 'out' / (source.stem + '.' + target.split(':')[0])
    if produced.is_file() and produced.stat().st_size:
        return produced
    detail = (result.stderr or result.stdout or b'')[-400:].decode('utf-8', 'replace')
    raise RuntimeError('office-convert-failed: ' + detail)


def convert_image(source, workspace):
    """One flattened, downscaled JPEG. Layered formats collapse to the composite."""
    rasterise = source
    if source.suffix.lower() in HEIF_SUFFIXES:
        # ImageMagick in the sidecar has TIFF/RAW delegates but not a HEIF
        # delegate on Alpine. Decode through libheif before rasterising.
        rasterise = workspace / 'heif.jpg'
        result = run(['heif-convert', '--quiet', '-q', '84', str(source), str(rasterise)], TIMEOUT)
        if not rasterise.is_file() or not rasterise.stat().st_size:
            detail = (result.stderr or result.stdout or b'')[-400:].decode('utf-8', 'replace')
            raise RuntimeError('heif-convert-failed: ' + detail)
    produced = workspace / 'preview.jpg'
    # [0] takes the first frame/page; -flatten composites PSD layers on white.
    argv = ['magick', str(rasterise) + '[0]', '-auto-orient', '-background', 'white',
            '-flatten', '-resize', '%dx%d>' % (PREVIEW_EDGE, PREVIEW_EDGE),
            '-quality', '84', str(produced)]
    result = run(argv, TIMEOUT)
    if produced.is_file() and produced.stat().st_size:
        return produced
    detail = (result.stderr or result.stdout or b'')[-400:].decode('utf-8', 'replace')
    raise RuntimeError('image-convert-failed: ' + detail)


def convert_thumbnail(source, workspace, suffix, edge):
    """A small square-bounded JPEG for a file listing.

    An Office document goes through PDF first because ImageMagick cannot rasterise
    OOXML; a PDF, PSD or RAW is rasterised directly by ImageMagick, which reaches
    ghostscript for the PostScript family.
    """
    rasterise = source
    if suffix in OFFICE_SUFFIXES:
        rasterise = convert_office(source, workspace, 'pdf')
    produced = workspace / 'thumb.jpg'
    argv = ['magick', '-density', '110', str(rasterise) + '[0]', '-auto-orient',
            '-background', 'white', '-flatten', '-alpha', 'remove',
            '-resize', '%dx%d>' % (edge, edge), '-quality', '80', str(produced)]
    result = run(argv, TIMEOUT)
    if produced.is_file() and produced.stat().st_size:
        return produced
    detail = (result.stderr or result.stdout or b'')[-400:].decode('utf-8', 'replace')
    raise RuntimeError('thumbnail-convert-failed: ' + detail)


def convert_text_thumbnail(source, workspace, edge):
    """Typeset the opening lines of a text file into a small page image.

    A configuration file or a script has no cover page, but its first lines are
    exactly what a person scans a listing for.
    """
    raw = source.read_bytes()[:TEXT_THUMBNAIL_BYTES]
    text = raw.decode('utf-8', 'replace').replace('\t', '    ')
    lines = text.splitlines()[:TEXT_THUMBNAIL_LINES]
    body = '\n'.join(line[:64] for line in lines) or ' '
    caption = workspace / 'caption.txt'
    caption.write_text(body, encoding='utf-8')
    produced = workspace / 'thumb.jpg'
    # pango: renders UTF-8 with the installed CJK fonts. label: has no shaping and
    # would draw Korean as boxes.
    argv = ['magick', '-background', 'white', '-fill', '#252621',
            '-font', 'Noto-Sans-CJK-KR', '-pointsize', '13',
            'pango:@' + str(caption), '-bordercolor', 'white', '-border', '10',
            '-resize', '%dx%d>' % (edge, edge), '-quality', '80', str(produced)]
    result = run(argv, min(TIMEOUT, 45))
    if produced.is_file() and produced.stat().st_size:
        return produced
    # Without pango support, fall back to the plain text renderer.
    argv = ['magick', '-background', 'white', '-fill', '#252621', '-pointsize', '13',
            'text:' + str(caption), '-bordercolor', 'white', '-border', '10',
            '-resize', '%dx%d>' % (edge, edge), '-quality', '80', str(produced)]
    result = run(argv, min(TIMEOUT, 45))
    if produced.is_file() and produced.stat().st_size:
        return produced
    detail = (result.stderr or result.stdout or b'')[-400:].decode('utf-8', 'replace')
    raise RuntimeError('text-thumbnail-failed: ' + detail)


def archive_listing(source, suffix):
    """A read-only table of contents. Nothing is unpacked to disk."""
    # libarchive covers zip, tar, 7z, rar, rar5, iso, cab and the compressors.
    # mtree is used rather than the human-readable listing because a name containing
    # spaces cannot be recovered from column-split output. `--format` is rejected in
    # list mode, so the archive is re-serialised through `-c @archive` instead.
    result = run(['bsdtar', '-cf', '-', '--format=mtree',
                  '--options=!all,type,size,time', '@' + str(source)],
                 min(TIMEOUT, 60))
    if result.returncode != 0:
        detail = (result.stderr or b'')[-300:].decode('utf-8', 'replace')
        raise RuntimeError('archive-list-failed: ' + detail)
    entries = []
    # Names are escaped byte by byte, so the lines are parsed as bytes and only the
    # unescaped result is decoded.
    for line in result.stdout.splitlines():
        if not line or line.startswith(b'#') or line.startswith(b'/set'):
            continue
        name, _, rest = line.strip().partition(b' ')
        if not name:
            continue
        fields = {}
        for token in rest.split():
            key, _, value = token.partition(b'=')
            fields[key] = value.decode('ascii', 'replace')
        stamp = fields.get(b'time', '')
        entries.append({'name': _mtree_unescape(name),
                        'directory': fields.get(b'type') == 'dir',
                        'size': int(fields[b'size']) if fields.get(b'size', '').isdigit() else 0,
                        'modified': int(float(stamp)) if stamp.replace('.', '', 1).isdigit() else 0})
        if len(entries) >= ARCHIVE_MAX_ENTRIES:
            break
    return entries


def _mtree_unescape(name):
    """Undo mtree's \\ooo octal escaping, which is applied per byte.

    Non-ASCII names arrive as one escape per UTF-8 byte, so the bytes are rebuilt
    first and decoded once at the end. A leading ./ is dropped.
    """
    out, index = bytearray(), 0
    while index < len(name):
        byte = name[index:index + 1]
        if byte == b'\\' and index + 4 <= len(name):
            octal = name[index + 1:index + 4]
            if len(octal) == 3 and all(48 <= digit <= 55 for digit in octal):
                out.append(int(octal, 8))
                index += 4
                continue
        out += byte
        index += 1
    text = out.decode('utf-8', 'replace')
    return text[2:] if text.startswith('./') else text


def extract_member(source, name):
    """Return the bytes of one archive member.

    `-O` writes the member to stdout instead of restoring it, so nothing is ever
    created on disk and a crafted path cannot escape anywhere. The name still gets
    checked, because a pattern is matched rather than compared literally: a member
    called `*` would otherwise pull the whole archive.
    """
    if not name or name.startswith('/') or '\\' in name:
        raise RuntimeError('archive-member-invalid')
    parts = [part for part in name.split('/') if part]
    if not parts or any(part in ('.', '..') for part in parts):
        raise RuntimeError('archive-member-invalid')
    # bsdtar treats the argument as a shell-style pattern, and there is no flag to
    # disable that, so a name carrying wildcards is refused outright.
    if any(char in name for char in '*?[]'):
        raise RuntimeError('archive-member-invalid')
    # A directory name matches everything beneath it, and bsdtar would concatenate
    # those children into one stream. The archive's own directory decides whether
    # this name is a regular file, and how long it is.
    listed = next((entry for entry in archive_listing(source, source.suffix.lower())
                   if entry['name'].rstrip('/') == name.rstrip('/')), None)
    if listed is None:
        raise RuntimeError('archive-member-missing: not listed')
    if listed['directory']:
        raise RuntimeError('archive-member-is-directory')
    result = subprocess.run(['bsdtar', '-xOf', str(source), '--', name],
                            stdin=subprocess.DEVNULL, capture_output=True,
                            timeout=TIMEOUT)
    if result.returncode != 0:
        detail = (result.stderr or b'')[-300:].decode('utf-8', 'replace')
        raise RuntimeError('archive-member-missing: ' + detail)
    if not result.stdout:
        raise RuntimeError('archive-member-missing: empty')
    if len(result.stdout) != listed['size']:
        raise RuntimeError('archive-member-size-mismatch')
    return result.stdout


class Handler(BaseHTTPRequestHandler):
    server_version = 'shnas-docrender'
    protocol_version = 'HTTP/1.1'

    def log_message(self, fmt, *args):
        sys.stderr.write('docrender %s %s\n' % (self.address_string(), fmt % args))

    def reply(self, status, payload, content_type='application/json; charset=utf-8'):
        body = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
        self.send_response(status)
        self.send_header('Content-Type', content_type)
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Cache-Control', 'no-store')
        self.end_headers()
        if self.command != 'HEAD':
            self.wfile.write(body)

    def do_GET(self):
        if self.path == '/health':
            return self.reply(200, {'status': 'ok', 'tools': tool_report()})
        return self.reply(404, {'error': 'not-found'})

    def do_POST(self):
        if not authorised(self):
            return self.reply(403, {'error': 'forbidden'})
        if self.path not in ('/render/pdf', '/render/pptx', '/render/image',
                             '/render/archive', '/render/thumbnail', '/render/member'):
            return self.reply(404, {'error': 'not-found'})
        try:
            length = int(self.headers.get('Content-Length', '0'))
        except ValueError:
            return self.reply(400, {'error': 'bad-length'})
        if length <= 0 or length > MAX_BODY:
            return self.reply(413, {'error': 'body-too-large'})
        suffix = (self.headers.get('X-Docrender-Suffix', '') or '').lower()
        if not suffix.startswith('.') or len(suffix) > 12 or not suffix[1:].isalnum():
            return self.reply(400, {'error': 'bad-suffix'})
        workspace = Path(tempfile.mkdtemp(prefix='docrender-'))
        started = time.monotonic()
        try:
            source = workspace / ('input' + suffix)
            remaining = length
            with source.open('wb') as handle:
                while remaining:
                    chunk = self.rfile.read(min(remaining, 1024 * 1024))
                    if not chunk:
                        return self.reply(400, {'error': 'short-body'})
                    handle.write(chunk)
                    remaining -= len(chunk)
            (workspace / 'out').mkdir(exist_ok=True)
            if self.path == '/render/pptx':
                if suffix != '.pptx':
                    return self.reply(415, {'error': 'unsupported-suffix'})
                produced = convert_office(source, workspace, 'pptx')
                return self.reply(200, produced.read_bytes(),
                                  'application/vnd.openxmlformats-officedocument.presentationml.presentation')
            if self.path == '/render/pdf':
                if suffix not in OFFICE_SUFFIXES:
                    return self.reply(415, {'error': 'unsupported-suffix'})
                produced = convert_office(source, workspace, 'pdf')
                return self.reply(200, produced.read_bytes(), 'application/pdf')
            if self.path == '/render/image':
                if suffix not in IMAGE_SUFFIXES:
                    return self.reply(415, {'error': 'unsupported-suffix'})
                produced = convert_image(source, workspace)
                return self.reply(200, produced.read_bytes(), 'image/jpeg')
            if self.path == '/render/thumbnail':
                try:
                    edge = int(self.headers.get('X-Docrender-Edge', '320'))
                except ValueError:
                    return self.reply(400, {'error': 'bad-edge'})
                edge = max(64, min(1024, edge))
                if suffix in TEXT_THUMBNAIL_SUFFIXES:
                    produced = convert_text_thumbnail(source, workspace, edge)
                    return self.reply(200, produced.read_bytes(), 'image/jpeg')
                if suffix not in THUMBNAIL_SUFFIXES:
                    return self.reply(415, {'error': 'unsupported-suffix'})
                produced = convert_thumbnail(source, workspace, suffix, edge)
                return self.reply(200, produced.read_bytes(), 'image/jpeg')
            if self.path == '/render/member':
                if suffix not in ARCHIVE_SUFFIXES:
                    return self.reply(415, {'error': 'unsupported-suffix'})
                encoded = self.headers.get('X-Docrender-Member', '')
                try:
                    member = base64.urlsafe_b64decode(
                        encoded + '=' * (-len(encoded) % 4)).decode('utf-8')
                except (ValueError, UnicodeDecodeError):
                    return self.reply(400, {'error': 'bad-member'})
                # The caller states the size it expects from the listing, and the
                # extracted stream has to match it exactly. That is what rules out a
                # pattern quietly matching several members and concatenating them.
                expected = self.headers.get('X-Docrender-Member-Size', '')
                payload = extract_member(source, member)
                if len(payload) > MAX_BODY:
                    return self.reply(413, {'error': 'member-too-large'})
                if expected.isdigit() and len(payload) != int(expected):
                    return self.reply(409, {'error': 'member-size-mismatch'})
                return self.reply(200, payload, 'application/octet-stream')
            if suffix not in ARCHIVE_SUFFIXES:
                return self.reply(415, {'error': 'unsupported-suffix'})
            entries = archive_listing(source, suffix)
            return self.reply(200, {'entries': entries})
        except subprocess.TimeoutExpired:
            return self.reply(504, {'error': 'render-timeout'})
        except RuntimeError as error:
            return self.reply(422, {'error': str(error)[:300]})
        except OSError as error:
            return self.reply(500, {'error': 'render-io: %s' % error.strerror})
        finally:
            shutil.rmtree(workspace, ignore_errors=True)
            sys.stderr.write('docrender %s %s %.2fs\n'
                             % (self.path, suffix, time.monotonic() - started))


def tool_report():
    report = {}
    for name in ('soffice', 'magick', 'bsdtar'):
        report[name] = bool(shutil.which(name))
    return report


def main():
    if not SECRET:
        sys.stderr.write('docrender refuses to start without DOCRENDER_SECRET\n')
        return 2
    server = ThreadingHTTPServer((HOST, PORT), Handler)
    # Two cores: more concurrent LibreOffice processes would only thrash.
    server.daemon_threads = True
    sys.stderr.write('docrender listening on %s:%d tools=%s\n'
                     % (HOST, PORT, tool_report()))
    server.serve_forever()
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
