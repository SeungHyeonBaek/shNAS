#!/usr/bin/env python3
"""Preserve immutable baseline assets and allow only exact, requested UI additions.
The r215 system layer replaces r214 at the first layer; immutable r214 bytes remain; media components stay at the tail.
Release tokens and scripts are normalized, but visible markup and ordering are not waived.
"""
from pathlib import Path
import hashlib,json,re
ROOT=Path(__file__).resolve().parents[1]
APPROVED_STYLESHEETS=(
 ('media-r212.css','2dfde0044058f4bfbda04a23f8e98be8afe693282cd717a7fc32a56ab1e9f1cf'),
 ('media-focus-r213.css','71cd5ffbde966405537b31202cec830467a796f88a21eadaf7eef7804f3775eb'),
 ('storage-native.css','46e47b1ff34e39ad6777cbf7dbfc5f34b086fff76f157975235be29fce1ab81a'),
 ('storage-moves.css','2d13427d27f99ac4fc9e3f77f49d494ebae3afd0c7342ac8b77f890692870d28'),
)
APPROVED_PREPEND=(("ui-system-r215.css","20edcad88b431d955824fe61f2e94b679b30a645932fbcfe56dd89743251e1e8"),)
APPROVED_RETAINED=(("ui-system-r214.css","4911aaca1689dcd44917c91508c5be97aab3297ce2ea6ef161dae580a6dd61cf"),)
APPROVED_MARKUP=(
 ('<meta id="shnasThemeAnchor" name="shnas-optional-theme" content="persona4">','<link rel="stylesheet" href="/assets/persona4-theme.css?v=RELEASE">'),
 ('<label class="file-select"><input id="selectAll" type="checkbox" data-i18n-label="files.selectAll"></label>','<input id="selectAll" type="checkbox" data-i18n-label="files.selectAll">'),
)
def normalized_visible(html):
 visible=re.sub(r'<script\b[^>]*>.*?</script>','',html,flags=re.S)
 visible=re.sub(r'<meta name="shnas-release" content="[^"]*">','<meta name="shnas-release" content="RELEASE">',visible)
 return re.sub(r'<link\b[^>]*rel="stylesheet"[^>]*>',lambda m:re.sub(r'([?&])v=[^&"\s>]*',r'\1v=RELEASE',m[0]),visible)
def evaluate(css,html,expected,approved=APPROVED_STYLESHEETS,prepend=(),retained=(),markup=()):
 additions={**dict(approved),**dict(prepend),**dict(retained)}
 tags=lambda specs:[f'<link rel="stylesheet" href="/assets/{name}?v=RELEASE">' for name,_ in specs]
 tail_tags=tags(approved);first_tags=tags(prepend);visible=normalized_visible(html)
 markup_ok=True
 for new,old in markup:
  exact=visible.count(new)==1
  markup_ok=markup_ok and exact
  if exact:visible=visible.replace(new,old,1)
 old_first=expected['stylesheet_tags'][0];new_first=''.join(first_tags)+old_first
 prepended=visible.count(new_first)==1
 old_tail=expected['stylesheet_tags'][-1]+'</head>'
 new_tail=expected['stylesheet_tags'][-1]+''.join(tail_tags)+'</head>'
 placed=visible.count(new_tail)==1
 original=visible.replace(new_first,old_first,1).replace(new_tail,old_tail,1) if placed and prepended else None
 required={**expected['css'],**additions}
 checks={
  'css_inventory_and_content_preserved':not(set(expected['css'])&set(additions)) and len(additions)==len(approved)+len(prepend)+len(retained) and css==required,
  'stylesheet_references_preserved':re.findall(r'<link[^>]*rel="stylesheet"[^>]*>',visible)==first_tags+expected['stylesheet_tags']+tail_tags,
  'reviewed_stylesheets_at_exact_location':placed and prepended and markup_ok,
  'reviewed_markup_exact':markup_ok,
  'visible_html_unchanged':original is not None and hashlib.sha256(original.encode()).hexdigest()==expected['visible_html_sha256'],
 }
 return {'passed':all(checks.values()),'baseline':expected['base_commit'],'css_files':len(css),'reviewed_additions':list(additions),'checks':checks,'css_differences':{
  'missing':sorted(set(required)-set(css)),'unexpected':sorted(set(css)-set(required)),
  'changed_baseline':sorted(n for n in expected['css'] if n in css and css[n]!=expected['css'][n]),
  'changed_reviewed_additions':sorted(n for n in additions if n in css and css[n]!=additions[n])}}
def main():
 expected=json.loads((ROOT/'scripts/fixtures/r209_style_baseline.json').read_text())
 css={str(p.relative_to(ROOT/'web')):hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'web').rglob('*.css')}
 reviewed=json.loads((ROOT/'scripts/fixtures/r217_appcenter_style.json').read_text())
 refinement=json.loads((ROOT/'scripts/fixtures/r218_ui_style.json').read_text())
 design=json.loads((ROOT/'scripts/fixtures/r219_ui_style.json').read_text())
 alignment=json.loads((ROOT/'scripts/fixtures/r220_ui_style.json').read_text())
 report=evaluate(css,(ROOT/'web/index.html').read_text(),expected,prepend=((alignment['stylesheet'],alignment['sha256']),(reviewed['stylesheet'],reviewed['sha256']))+APPROVED_PREPEND,retained=APPROVED_RETAINED+((refinement['stylesheet'],refinement['sha256']),(design['stylesheet'],design['sha256'])),markup=tuple(tuple(x) for x in alignment['markup'])+tuple(tuple(x) for x in design['markup'])+APPROVED_MARKUP+tuple(tuple(x) for x in reviewed['markup']))
 print(json.dumps(report,indent=2));return 0 if report['passed'] else 1
if __name__=='__main__':raise SystemExit(main())
