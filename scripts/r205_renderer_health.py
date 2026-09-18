#!/usr/bin/env python3
"""Readiness must prove the required authenticated API, not just an HTTP liveness page."""
import json
import os
import sys
import urllib.request

SENTINEL = 'shnas-renderer-readiness'
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

def ready(port, secret):
    if not secret or not 1 <= port <= 65535:
        return False
    req = urllib.request.Request(f'http://127.0.0.1:{port}/render/text',
        data=SENTINEL.encode(), headers={'Content-Type':'application/octet-stream',
        'x-docrender-suffix':'.txt', 'x-docrender-auth':secret})
    try:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
        with opener.open(req, timeout=3) as response:
            raw = response.read(4097)
            if response.status != 200 or len(raw) > 4096:
                return False
            body = json.loads(raw)
            return isinstance(body, dict) and body.get('v') == 1 and body.get('text') == SENTINEL and body.get('truncated') is False
    except (OSError, ValueError, TypeError):
        return False

if __name__ == '__main__':
    try:
        port = int(os.environ.get('DOCRENDER_PORT', '8090'))
    except ValueError:
        sys.exit(1)
    sys.exit(0 if ready(port, os.environ.get('DOCRENDER_SECRET', '')) else 1)
