#!/usr/bin/env python3
"""Renderer contract in a disposable, network-isolated container; synthetic data only.
Run with python3 inside the renderer image. No production URL/data/credential input.
"""
import base64
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
import zipfile

SECRET = 'qa8-disposable-contract-only'
PORT = 18090
checks = []

def check(name, passed, detail=None):
    checks.append({'name': name, 'passed': bool(passed), 'detail': detail})

def request(endpoint, payload=None, suffix='.txt', auth=SECRET, extra=None):
    headers = {'Content-Type': 'application/octet-stream', 'x-docrender-suffix': suffix}
    if auth is not None:
        headers['x-docrender-auth'] = auth
    headers.update(extra or {})
    req = urllib.request.Request(f'http://127.0.0.1:{PORT}' + endpoint, data=payload, headers=headers)
    try:
        response = urllib.request.urlopen(req, timeout=25)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        data = response.read(2 * 1024 * 1024)
        return response.code, dict(response.headers), data

def text_case(name, suffix, payload, sentinel):
    status, headers, data = request('/render/text', payload, suffix)
    try:
        value = json.loads(data)
    except ValueError:
        value = {}
    check(name, status == 200 and value.get('v') == 1 and sentinel in value.get('text', ''),
          {'status': status, 'bytes': len(data), 'error': value.get('error')})
    return value

def zip_bytes(entries):
    output = io.BytesIO()
    with zipfile.ZipFile(output, 'w', zipfile.ZIP_DEFLATED) as archive:
        for name, content in entries.items():
            archive.writestr(name, content)
    return output.getvalue()

def main():
    env = dict(os.environ, DOCRENDER_SECRET=SECRET, DOCRENDER_HOST='127.0.0.1',
               DOCRENDER_PORT=str(PORT), DOCRENDER_TIMEOUT='20',
               DOCRENDER_MAX_BODY=str(1024 * 1024), DOCRENDER_TEXT_MAX_BYTES='65536')
    with tempfile.TemporaryFile() as server_log:
        process = subprocess.Popen(['shnas', 'docrender'], env=env, stdout=server_log, stderr=server_log)
        try:
            for _ in range(100):
                if process.poll() is not None:
                    raise RuntimeError('isolated renderer exited')
                try:
                    status, _, body = request('/health')
                    break
                except OSError:
                    time.sleep(.1)
            else:
                raise RuntimeError('isolated renderer start timed out')
            health = json.loads(body)
            check('health-route-available', status == 200 and health.get('status') == 'ok')
            check('health-reports-all-text-extraction-tools', all(health.get('tools', {}).get(k) for k in ['soffice','magick','bsdtar','gs']))
            check('anonymous-denied', request('/render/text', b'sentinel', auth=None)[0] == 403)
            check('wrong-secret-denied', request('/render/text', b'sentinel', auth='wrong')[0] == 403)
            check('unknown-route-denied', request('/render/not-a-route', b'sentinel')[0] == 404)
            check('bad-suffix-denied', request('/render/text', b'sentinel', '.a/b')[0] == 400)
            text_case('plain-text-endpoint', '.txt', b'qa8 plain sentinel', 'qa8 plain sentinel')
            text_case('uppercase-suffix', '.TXT', b'qa8 uppercase sentinel', 'qa8 uppercase sentinel')
            text_case('utf8-content-preserved', '.txt', '문서 추출 검증 qa8'.encode(), '문서 추출 검증 qa8')
            value = text_case('control-character-normalization', '.txt', b'qa8\x00sentinel', 'qa8 sentinel')
            check('nul-not-returned', '\x00' not in value.get('text', '\x00'))
            status, headers, _ = request('/render/text', b'no-store sentinel')
            check('text-response-is-not-cacheable', status == 200 and headers.get('cache-control', headers.get('Cache-Control')) == 'no-store')
            status, _, body = request('/render/text', b'x' * 70000)
            value = json.loads(body)
            check('text-output-is-bounded-and-marked', status == 200 and value.get('truncated') is True and len(value.get('text', '').encode()) == 65536)
            check('oversized-input-rejected', request('/render/text', b'x' * (1024 * 1024 + 1))[0] == 413)
            check('unsupported-type-rejected', request('/render/text', b'sentinel', '.exe')[0] == 415)
            rtf = b'{\\rtf1\\ansi\\deff0 {\\fonttbl {\\f0 Liberation Sans;}}\\f0\\fs24 qa8-office-sentinel\\par}'
            text_case('rtf-fulltext-extraction', '.rtf', rtf, 'qa8-office-sentinel')
            status, _, pdf = request('/render/pdf', rtf, '.rtf')
            check('legacy-office-pdf-conversion-preserved', status == 200 and pdf.startswith(b'%PDF-'), {'status':status, 'bytes':len(pdf)})
            if status == 200:
                text_case('pdf-fulltext-extraction', '.pdf', pdf, 'qa8-office-sentinel')
            else:
                check('pdf-fulltext-extraction', False, 'PDF fixture conversion failed')
            docx = zip_bytes({
                '[Content_Types].xml':'<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
                '_rels/.rels':'<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
                'word/document.xml':'<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>qa8-docx-sentinel</w:t></w:r></w:p></w:body></w:document>'})
            text_case('docx-fulltext-extraction', '.docx', docx, 'qa8-docx-sentinel')
            check('invalid-pdf-rejected', request('/render/text', b'%PDF-invalid-fixture', '.pdf')[0] == 422)
            archive = zip_bytes({'sample.txt': b'qa8 archive sentinel'})
            status, _, body = request('/render/archive', archive, '.zip')
            value = json.loads(body)
            check('archive-list-preserved', status == 200 and any(e.get('name') == 'sample.txt' for e in value.get('entries', [])))
            encoded = base64.urlsafe_b64encode(b'sample.txt').decode().rstrip('=')
            status, _, data = request('/render/member', archive, '.zip', extra={'x-docrender-member':encoded, 'x-docrender-member-size':'20'})
            check('archive-member-preserved', status == 200 and data == b'qa8 archive sentinel', {'status':status})
            status, _, _ = request('/render/member', archive, '.zip', extra={'x-docrender-member':encoded,'x-docrender-member-size':'21'})
            check('archive-size-mismatch-rejected', status == 409)
            check('renderer-still-healthy-after-invalid-input', request('/health')[0] == 200)
            executable = Path('/usr/local/bin/shnas')
            print(json.dumps({'passed':all(c['passed'] for c in checks),'count':len(checks),'checks':checks,
                              'binary_sha256':hashlib.sha256(executable.read_bytes()).hexdigest(),
                              'scope':'synthetic fixtures; network none; no production mounts or credentials'}, indent=2))
            return 0 if all(c['passed'] for c in checks) else 1
        finally:
            process.terminate()
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                process.kill(); process.wait(timeout=4)

if __name__ == '__main__':
    raise SystemExit(main())
