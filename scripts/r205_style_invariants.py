#!/usr/bin/env python3
"""Preserve immutable baseline assets and allow only exact, requested UI additions.
The r214 system layer must precede legacy styles; media components stay at the tail.
Release tokens and scripts are normalized, but visible markup and ordering are not waived.
"""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[1]
APPROVED_STYLESHEETS=(
 ('media-r212.css','2dfde0044058f4bfbda04a23f8e98be8afe693282cd717a7fc32a56ab1e9f1cf'),
 ('media-focus-r213.css','71cd5ffbde966405537b31202cec830467a796f88a21eadaf7eef7804f3775eb'),
)
APPROVED_PREPEND=(('ui-system-r214.css','4911aaca1689dcd44917c91508c5be97aab3297ce2ea6ef161dae580a6dd61cf'),)
def normalized_visible(html):
 visible=re.sub(r'<script\b[^>]*>.*?</script>','',html,flags=re.S)
 visible=re.sub(r'<meta name="shnas-release" content="[^"]*">','<meta name="shnas-release" content="RELEASE">',visible)
 return re.sub(r'<link\b[^>]*rel="stylesheet"[^>]*>',lambda m:re.sub(r'([?&])v=[^&"\s>]*',r'\1v=RELEASE',m[0]),visible)
def evaluate(css,html,expected,approved=APPROVED_STYLESHEETS,prepend=()):
 additions={**dict(approved),**dict(prepend)}
 tags=lambda specs:[f'<link rel="stylesheet" href="/assets/{name}?v=RELEASE">' for name,_ in specs]
 tail_tags=tags(approved);first_tags=tags(prepend);visible=normalized_visible(html)
 old_first=expected['stylesheet_tags'][0];new_first=''.join(first_tags)+old_first
 prepended=visible.count(new_first)==1
 old_tail=expected['stylesheet_tags'][-1]+'</head>'
 new_tail=expected['stylesheet_tags'][-1]+''.join(tail_tags)+'</head>'
 placed=visible.count(new_tail)==1
 original=visible.replace(new_first,old_first,1).replace(new_tail,old_tail,1) if placed and prepended else None
 required={**expected['css'],**additions}
 checks={
  'css_inventory_and_content_preserved':not(set(expected['css'])&set(additions)) and len(additions)==len(approved)+len(prepend) and css==required,
  'stylesheet_references_preserved':re.findall(r'<link[^>]*rel="stylesheet"[^>]*>',visible)==first_tags+expected['stylesheet_tags']+tail_tags,
  'reviewed_stylesheets_at_exact_location':placed and prepended,
  'visible_html_unchanged':original is not None and hashlib.sha256(original.encode()).hexdigest()==expected['visible_html_sha256'],
 }
 return {'passed':all(checks.values()),'baseline':expected['base_commit'],'css_files':len(css),'reviewed_additions':list(additions),'checks':checks,'css_differences':{
  'missing':sorted(set(required)-set(css)),'unexpected':sorted(set(css)-set(required)),
  'changed_baseline':sorted(n for n in expected['css'] if n in css and css[n]!=expected['css'][n]),
  'changed_reviewed_additions':sorted(n for n in additions if n in css and css[n]!=additions[n])}}
def main():
 expected=json.loads((ROOT/'scripts/fixtures/r209_style_baseline.json').read_text())
 css={str(p.relative_to(ROOT/'web')):hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'web').rglob('*.css')}
 report=evaluate(css,(ROOT/'web/index.html').read_text(),expected,prepend=APPROVED_PREPEND)
 print(json.dumps(report,indent=2));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
