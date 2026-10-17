#!/usr/bin/env python3
"""Keep the owner-approved r209 styles and visible document structure fixed.

Only release metadata and stylesheet cache-busting tokens are normalized. CSS
content, stylesheet order, asset names, accessibility markup and visible HTML
remain strict. Updating the approved baseline is an explicit review operation.
"""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[1]


def normalized_visible(html):
    visible = re.sub(r'<script\b[^>]*>.*?</script>', '', html, flags=re.S)
    visible = re.sub(r'<meta name="shnas-release" content="[^"]*">',
                     '<meta name="shnas-release" content="RELEASE">', visible)
    return re.sub(r'<link\b[^>]*rel="stylesheet"[^>]*>',
                  lambda match: re.sub(r'([?&])v=[^&"\s>]*', r'\1v=RELEASE', match[0]), visible)


def main():
    expected = json.loads((ROOT / 'scripts/fixtures/r209_style_baseline.json').read_text())
    css = {str(p.relative_to(ROOT / 'web')): hashlib.sha256(p.read_bytes()).hexdigest()
           for p in (ROOT / 'web').rglob('*.css')}
    visible = normalized_visible((ROOT / 'web/index.html').read_text())
    checks = {
        'css_inventory_and_content_unchanged': css == expected['css'],
        'stylesheet_references_unchanged': re.findall(r'<link[^>]*rel="stylesheet"[^>]*>', visible) == expected['stylesheet_tags'],
        'visible_html_unchanged': hashlib.sha256(visible.encode()).hexdigest() == expected['visible_html_sha256'],
    }
    print(json.dumps({'passed': all(checks.values()), 'baseline': expected['base_commit'],
                      'css_files': len(css), 'checks': checks}, indent=2))
    return 0 if all(checks.values()) else 1


if __name__ == '__main__':
    raise SystemExit(main())
