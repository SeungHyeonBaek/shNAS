#!/usr/bin/env python3
"""Fail when the behavior-only release changes pre-existing styles or visible HTML."""
from pathlib import Path
import hashlib,json,re
root=Path(__file__).resolve().parents[1]
expected=json.loads((root/'scripts/fixtures/qa14_style_baseline.json').read_text())
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
css={str(p.relative_to(root/'web')):sha(p) for p in (root/'web').rglob('*.css')}
html=(root/'web/index.html').read_text()
visible=re.sub(r'<script\b[^>]*>.*?</script>','',html,flags=re.S)
checks={'css_inventory_and_content_unchanged':css==expected['css'],'stylesheet_references_unchanged':re.findall(r'<link[^>]*rel="stylesheet"[^>]*>',html)==expected['stylesheet_tags'],'visible_html_unchanged':hashlib.sha256(visible.encode()).hexdigest()==expected['visible_html_sha256']}
print(json.dumps({'passed':all(checks.values()),'css_files':len(css),'checks':checks},indent=2))
raise SystemExit(0 if all(checks.values()) else 1)
