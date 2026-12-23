#!/usr/bin/env python3
"""There is one version number. Everything that shows or records it must agree with rust/Cargo.toml."""
import re, sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]


def problems(repo=REPO):
    read = lambda name: (repo / name).read_text()
    version = re.search(r'^version = "(\d+\.\d+\.\d+)"$', read('rust/Cargo.toml'), re.M)
    if not version:
        return ['rust/Cargo.toml: the version must look like 2.3.0']
    version, found = version[1], []
    locked = re.search(r'name = "shnas"\nversion = "([^"]+)"', read('rust/Cargo.lock'))
    if not locked or locked[1] != version:
        found.append(f'rust/Cargo.lock does not say {version}')
    newest = re.search(r'^## (\S+)', read('CHANGELOG.md'), re.M)
    if not newest or newest[1] != version:
        found.append(f'CHANGELOG.md does not start with {version}')
    for path in sorted((repo / 'rust/src').glob('*.rs')):
        if re.search(r'"(version|release)":"', path.read_text()):
            found.append(f'{path.name}: a version is written by hand; use env!("CARGO_PKG_VERSION")')
    return found


if __name__ == '__main__':
    found = problems()
    print('\n'.join(found) or 'version ok')
    sys.exit(bool(found))
