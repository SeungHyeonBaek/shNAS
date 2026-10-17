#!/usr/bin/env python3
"""Candidate readiness: kernel/Office readiness and authenticated text extraction.

The deployed r205 image retains its embedded script. This file is copied into
new candidate images, where the renderer's /health includes a sandboxed Office
preflight. Keep the text sentinel as an independent authenticated API check.
"""
import http.client
import json
import os
import signal
import sys
import time
import urllib.request

SENTINEL = 'shnas-renderer-readiness'
MAX_RESPONSE_BYTES = 4096
DEADLINE_SECONDS = 4.0  # Below the Compose healthcheck's five-second timeout.


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def json_response(opener, request, deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError('renderer-readiness-timeout')
    with opener.open(request, timeout=min(3.0, remaining)) as response:
        raw = response.read(MAX_RESPONSE_BYTES + 1)
        if (response.status != 200 or len(raw) > MAX_RESPONSE_BYTES
                or time.monotonic() >= deadline):
            return None
        body = json.loads(raw)
        return body if isinstance(body, dict) else None


def ready(port, secret):
    if not secret or type(port) is not int or not 1 <= port <= 65535:
        return False
    try:
        deadline = time.monotonic() + DEADLINE_SECONDS
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
        health = json_response(opener, urllib.request.Request(f'http://127.0.0.1:{port}/health'), deadline)
        if not health or health.get('status') != 'ok':
            return False
        sandbox, office = health.get('sandbox'), health.get('office')
        if (not isinstance(sandbox, dict) or sandbox.get('available') is not True
                or not isinstance(office, dict) or office.get('available') is not True
                or office.get('engine') != 'libreofficekit'
                or office.get('preflight') != 'synthetic-document-at-startup'):
            return False
        req = urllib.request.Request(f'http://127.0.0.1:{port}/render/text',
            data=SENTINEL.encode(), headers={'Content-Type':'application/octet-stream',
            'x-docrender-suffix':'.txt', 'x-docrender-auth':secret})
        body = json_response(opener, req, deadline)
        return (body is not None and type(body.get('v')) is int and body['v'] in (1, 2)
                and body.get('text') == SENTINEL and body.get('truncated') is False)
    except (OSError, ValueError, TypeError, http.client.HTTPException):
        return False


def expired(_signum, _frame):
    raise TimeoutError('renderer-readiness-timeout')


def main():
    try:
        port = int(os.environ.get('DOCRENDER_PORT', '8090'))
    except ValueError:
        return 1
    # A socket timeout alone restarts after each successful read. An absolute
    # process deadline also bounds peers that trickle response headers/body.
    # This standalone Linux healthcheck owns its signal timer.
    signal.signal(signal.SIGALRM, expired)
    signal.setitimer(signal.ITIMER_REAL, DEADLINE_SECONDS)
    try:
        return 0 if ready(port, os.environ.get('DOCRENDER_SECRET', '')) else 1
    except TimeoutError:
        return 1
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)


if __name__ == '__main__':
    sys.exit(main())
