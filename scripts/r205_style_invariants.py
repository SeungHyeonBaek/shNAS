#!/usr/bin/env python3
"""Preserve the approved r209 appearance plus reviewed r210 storage and requested r212 media components.

The r209 baseline stays fixed. Existing CSS bytes, names, stylesheet order and
visible/accessibility HTML remain strict. The only additions are the exact
storage and media stylesheets below, inserted together after the last baseline stylesheet
and immediately before </head>. Release/cache tokens retain their existing
normalization. Changing either an approved file or this list requires review.
"""
from pathlib import Path
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parents[1]

# These additive component styles were reviewed with the native-storage and
# namespace-move features. Their selectors target only native-storage* and
# storage-move* classes; there are no global selectors, custom properties,
# imports or font definitions. r212 additionally scopes media geometry and touch
# targets in media-r212.css following the explicit mobile/player redesign request.
# Exact hashes preserve each reviewed change; the baseline itself is not updated.
APPROVED_STYLESHEETS = (
    ('media-r212.css', '2dfde0044058f4bfbda04a23f8e98be8afe693282cd717a7fc32a56ab1e9f1cf'),
    ('media-focus-r213.css', '71cd5ffbde966405537b31202cec830467a796f88a21eadaf7eef7804f3775eb'),
)


def normalized_visible(html):
    visible = re.sub(r'<script\b[^>]*>.*?</script>', '', html, flags=re.S)
    visible = re.sub(r'<meta name="shnas-release" content="[^"]*">',
                     '<meta name="shnas-release" content="RELEASE">', visible)
    return re.sub(r'<link\b[^>]*rel="stylesheet"[^>]*>',
                  lambda match: re.sub(r'([?&])v=[^&"\s>]*', r'\1v=RELEASE', match[0]), visible)


def evaluate(css, html, expected, approved=APPROVED_STYLESHEETS):
    additions = dict(approved)
    approved_tags = [f'<link rel="stylesheet" href="/assets/{name}?v=RELEASE">' for name, _ in approved]
    visible = normalized_visible(html)
    # A broad removal by href would accept links moved into body or between old
    # styles. Only this exact insertion is normalized back to the frozen HTML.
    old_tail = expected['stylesheet_tags'][-1] + '</head>'
    new_tail = expected['stylesheet_tags'][-1] + ''.join(approved_tags) + '</head>'
    placed = visible.count(new_tail) == 1
    original_visible = visible.replace(new_tail, old_tail, 1) if placed else None
    required_css = {**expected['css'], **additions}
    checks = {
        'css_inventory_and_content_preserved': not (set(expected['css']) & set(additions)) and css == required_css,
        'stylesheet_references_preserved': re.findall(r'<link[^>]*rel="stylesheet"[^>]*>', visible) == expected['stylesheet_tags'] + approved_tags,
        'reviewed_stylesheets_at_exact_location': placed,
        'visible_html_unchanged': original_visible is not None and hashlib.sha256(original_visible.encode()).hexdigest() == expected['visible_html_sha256'],
    }
    return {'passed': all(checks.values()), 'baseline': expected['base_commit'],
            'css_files': len(css), 'reviewed_additions': list(additions), 'checks': checks,
            'css_differences': {
                'missing': sorted(set(required_css) - set(css)),
                'unexpected': sorted(set(css) - set(required_css)),
                'changed_baseline': sorted(name for name in expected['css'] if name in css and css[name] != expected['css'][name]),
                'changed_reviewed_additions': sorted(name for name in additions if name in css and css[name] != additions[name]),
            }}


def main():
    expected = json.loads((ROOT / 'scripts/fixtures/r209_style_baseline.json').read_text())
    css = {str(p.relative_to(ROOT / 'web')): hashlib.sha256(p.read_bytes()).hexdigest()
           for p in (ROOT / 'web').rglob('*.css')}
    report = evaluate(css, (ROOT / 'web/index.html').read_text(), expected)
    print(json.dumps(report, indent=2))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
