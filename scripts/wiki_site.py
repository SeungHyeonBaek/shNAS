#!/usr/bin/env python3
"""Turn docs/wiki into a website of plain files, and check the documents.

    python3 scripts/wiki_site.py check              links, code paths and the table of contents
    python3 scripts/wiki_site.py build OUTPUT       write the website

The documents are the only source: Home.md decides the order and the groups in the menu. It needs
the `markdown` package. Diagrams are drawn while building, by Mermaid in a browser (`playwright`
with Chromium), so readers load no diagram code; with --no-diagrams their text is shown instead.
"""
import argparse, hashlib, html, json, os, re, shutil, subprocess, sys, urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
WIKI, SITE = REPO / 'docs/wiki', REPO / 'docs/site'
SOURCE = 'https://github.com/SeungHyeonBaek/shNAS'
MERMAID = ('https://cdn.jsdelivr.net/npm/mermaid@11.4.1/dist/mermaid.min.js', 'a43bc1afd446f9c4cc66ac5dd45d02e8d65e26fc5344ec0ef787f88d6ddb6f9e')
FENCE = re.compile(r'^```(\w*)\n(.*?)^```$', re.M | re.S)
LINK = re.compile(r'(!?)\[([^\]]*)\]\(([^)\s]+)\)')
# Paths of this repository as the documents write them. A pattern such as `scripts/app_center*.py` has to match something.
CODE_PATH = re.compile(r'`((?:rust|web|scripts|deploy|android|clients|docs|\.github)/[\w./*@-]+|(?:compose[\w.]*\.yaml|install\.sh|Dockerfile[\w.]*|\.env\.example))`')


def slug(text):
    """The anchor GitHub gives a heading, so that links work in both places."""
    text = re.sub(r'[`*]|\[([^\]]*)\]\([^)]*\)', lambda m: m[1] or '', text).strip().lower()
    return re.sub(r'[^\w\- ]', '', text).replace(' ', '-')


def headings(text):
    """(level, title, anchor) of every heading outside code."""
    seen, found = {}, []
    for marks, title in re.findall(r'^(#{1,4}) (.+?)\s*$', FENCE.sub('', text), re.M):
        anchor = slug(title)
        seen[anchor] = seen.get(anchor, -1) + 1
        found.append((len(marks), re.sub(r'[`*]', '', title), anchor + (f'-{seen[anchor]}' if seen[anchor] else '')))
    return found


def contents(home):
    """[(group, [(file, title, description)])] from the tables of Home.md."""
    groups = []
    for part in re.split(r'^## ', home, flags=re.M)[1:]:
        rows = re.findall(r'^\| \[([^\]]+)\]\(([\w-]+)\.md\) \| (.+?) \|$', part, re.M)
        if rows:
            groups.append((part.split('\n', 1)[0].strip(), [(name, title, about) for title, name, about in rows]))
    return groups


def check(pages):
    problems, order = [], [name for _, rows in contents(pages['Home']) for name, _, _ in rows]
    problems += [f'Home.md: {name}.md is not in the contents' for name in sorted(set(pages) - set(order) - {'Home'})]
    problems += [f'Home.md: {name} is in the contents twice' for name in sorted({name for name in order if order.count(name) > 1})]
    schema = re.search(r'pub const SCHEMA_VERSION: i64 = (\d+);', (REPO / 'rust/src/db.rs').read_text())[1]
    for text in ('지금 스키마 버전은 {}입니다', '{{{}인가}}', '버전이 {}보다 높으면'):
        if text.format(schema) not in pages['Data-Model']:
            problems.append(f'Data-Model.md: the schema version is {schema} now ({text.format(schema)})')
    anchors = {name: {anchor for _, _, anchor in headings(text)} for name, text in pages.items()}
    for name, text in pages.items():
        say = lambda what: problems.append(f'{name}.md: {what}')
        if [level for level, _, _ in headings(text)].count(1) != 1 or not text.startswith('# '):
            say('needs exactly one title, on the first line')
        plain = FENCE.sub('', text)
        for _, _, target in LINK.findall(plain):
            page, _, anchor = target.partition('#')
            if re.match(r'https?://', target):
                continue
            if page.endswith('.md') and '/' not in page:
                if page[:-3] not in pages:
                    say(f'no such page: {target}')
                elif anchor and anchor not in anchors[page[:-3]]:
                    say(f'no such heading: {target}')
            elif not page:
                if anchor not in anchors[name]:
                    say(f'no such heading: {target}')
            elif not (WIKI / page).exists():
                say(f'no such file: {target}')
        for path in CODE_PATH.findall(plain):
            if not (any(REPO.glob(path.rstrip('/'))) if '*' in path else (REPO / path).exists()):
                say(f'no such code: {path}')
        for word in re.findall(r'/home/ubuntu|(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?![\w.])', text):
            if not re.match(r'(127|10|172|192\.168|0\.0\.0\.0|169\.254|100\.64|224|239|192\.0\.2|198\.51|203\.0)', word):
                say(f'belongs to one server: {word}')
    return problems


def diagrams(sources, out):
    """Draw each diagram twice, for light and dark screens. Returns {text: file name without ending}."""
    names = {text: hashlib.sha256(text.encode()).hexdigest()[:16] for text in sources}
    out.mkdir(parents=True, exist_ok=True)
    todo = [text for text in sources if not all((out / f'{names[text]}-{look}.svg').exists() for look in ('light', 'dark'))]
    if not todo:
        return names
    from playwright.sync_api import sync_playwright
    cache = Path(os.environ.get('XDG_CACHE_HOME', Path.home() / '.cache')) / 'shnas-wiki/mermaid.js'
    if not cache.exists():
        cache.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(MERMAID[0], timeout=60) as answer:
            data = answer.read()
        cache.with_suffix('.part').write_bytes(data)
        cache.with_suffix('.part').replace(cache)
    if hashlib.sha256(cache.read_bytes()).hexdigest() != MERMAID[1]:
        raise SystemExit(f'{cache} is not the Mermaid this script knows; delete it and try again')
    looks = {
        'light': {'primaryColor': '#f0f6dc', 'primaryBorderColor': '#7d9a2e', 'primaryTextColor': '#181d17', 'lineColor': '#667061', 'secondaryColor': '#eef0e9', 'tertiaryColor': '#f7f8f4', 'background': '#ffffff', 'mainBkg': '#f0f6dc', 'clusterBkg': '#f7f8f4', 'clusterBorder': '#cdd3c4', 'edgeLabelBackground': '#ffffff', 'noteBkgColor': '#fff4dc', 'noteTextColor': '#181d17', 'noteBorderColor': '#cdb27a'},
        'dark': {'darkMode': True, 'primaryColor': '#2b3520', 'primaryBorderColor': '#a5c43f', 'primaryTextColor': '#eef2e7', 'lineColor': '#a3ad9b', 'secondaryColor': '#23291f', 'tertiaryColor': '#1b201a', 'background': '#171b16', 'mainBkg': '#2b3520', 'clusterBkg': '#1b201a', 'clusterBorder': '#3a4237', 'edgeLabelBackground': '#171b16', 'noteBkgColor': '#3a3220', 'noteTextColor': '#eef2e7', 'noteBorderColor': '#7d6a3c', 'attributeBackgroundColorOdd': '#1b201a', 'attributeBackgroundColorEven': '#23291f'},
    }
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        for look, colours in looks.items():
            page = browser.new_page()
            page.set_content('<body></body>')
            page.add_script_tag(path=str(cache))
            # Labels as SVG text: an <img> shows no HTML inside a picture.
            page.evaluate('o=>mermaid.initialize(o)', {'startOnLoad': False, 'securityLevel': 'strict', 'theme': 'base', 'htmlLabels': False, 'flowchart': {'htmlLabels': False, 'curve': 'basis'},
                          'themeVariables': {**colours, 'fontSize': '15px', 'fontFamily': 'Pretendard, "Apple SD Gothic Neo", "Malgun Gothic", "Noto Sans KR", "Noto Sans CJK KR", sans-serif'}})
            for text in todo:
                try:
                    svg = page.evaluate('async([id,text])=>{const {svg}=await mermaid.render(id,text);const box=new DOMParser().parseFromString(svg,"text/html").querySelector("svg");const [,,w,h]=box.getAttribute("viewBox").split(" ").map(Number);box.setAttribute("width",Math.ceil(w));box.setAttribute("height",Math.ceil(h));box.style.maxWidth="";return new XMLSerializer().serializeToString(box)}', [f'd{names[text]}', text])
                except Exception as error:
                    raise SystemExit(f'a diagram cannot be drawn:\n{text}\n{str(error)[:500]}')
                (out / f'{names[text]}-{look}.svg').write_text(svg, encoding='utf8')
            page.close()
        browser.close()
    return names


def size_of(svg):
    found = re.search(r'<svg[^>]*?\swidth="(\d+)"', svg), re.search(r'<svg[^>]*?\sheight="(\d+)"', svg)
    return [int(x[1]) for x in found]


def body(text, drawn, out):
    """HTML of one document."""
    import markdown
    kept = []

    def fence(match):
        kind, code = match[1], match[2]
        if kind == 'mermaid' and code in drawn:
            width, height = size_of((out / f'{drawn[code]}-light.svg').read_text(encoding='utf8'))
            pictures = ''.join(f'<img class="on-{look}" src="diagrams/{drawn[code]}-{look}.svg" width="{width}" height="{height}" alt="" loading="lazy">' for look in ('light', 'dark'))
            kept.append(f'<figure class="diagram" role="img" aria-label="그림: 아래 글이 같은 내용을 설명합니다" tabindex="0">{pictures}</figure>')
        else:
            kept.append(f'<pre tabindex="0"><code>{html.escape(code.rstrip())}</code></pre>')
        return f'\n\nKEPT{len(kept) - 1}KEPT\n\n'

    page = LINK.sub(lambda m: f'{m[1]}[{m[2]}]({page_of(m[3])})', FENCE.sub(fence, text))
    made = markdown.markdown(page, extensions=['tables', 'sane_lists', 'attr_list'], output_format='html')
    anchors = iter(headings(text))

    def heading(match):
        _, _, anchor = next(anchors)
        level = match[1]
        link = '' if level == '1' else f' <a class="anchor" href="#{anchor}" aria-label="이 제목의 주소">#</a>'
        return f'<h{level} id="{anchor}">{match[2]}{link}</h{level}>'

    made = re.sub(r'<h([1-4])>(.*?)</h\1>', heading, made, flags=re.S)
    made = made.replace('<table>', '<div class="table" tabindex="0"><table>').replace('</table>', '</table></div>')
    made = re.sub(r'<blockquote>\s*<p><strong>(주의|참고)', r'<blockquote class="\1"><p><strong>\1', made)
    return re.sub(r'<p>KEPT(\d+)KEPT</p>', lambda m: kept[int(m[1])], made)


def page_of(target):
    page, mark, anchor = target.partition('#')
    if re.match(r'https?://', target) or not page.endswith('.md'):
        return target
    return ('index' if page == 'Home.md' else page[:-3].lower()) + '.html' + mark + anchor


def changed(name):
    done = subprocess.run(['git', 'log', '-1', '--format=%cs', '--', f'docs/wiki/{name}.md'], cwd=REPO, capture_output=True, text=True)
    return done.stdout.strip()


def template(title, about, main, menu, version, extra=''):
    return f'''<!doctype html>
<html lang="ko">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>{html.escape(title)}</title>
<meta name="description" content="{html.escape(about, quote=True)}">
<meta name="color-scheme" content="light dark">
<link rel="icon" href="icon.svg">
<link rel="stylesheet" href="style.css?v={version}">
<script src="site.js?v={version}" defer></script>
<body{extra}>
<a class="skip" href="#main">본문으로 건너뛰기</a>
<header>
  <button id="menuButton" aria-expanded="false" aria-controls="menu">목차</button>
  <a class="brand" href="index.html"><img src="icon.svg" width="28" height="28" alt="">shNAS 위키</a>
  <form id="search" role="search"><input id="query" type="search" placeholder="위키에서 찾기" aria-label="위키에서 찾기" autocomplete="off" aria-controls="results"><kbd>/</kbd><div id="results" hidden></div></form>
  <a class="source" href="{SOURCE}">GitHub</a>
</header>
<div class="frame">
<nav id="menu" aria-label="문서 목차">{menu}</nav>
{main}
</div>
</body>
</html>
'''


def build(pages, out, draw=True):
    groups = contents(pages['Home'])
    flat = [(name, title, about) for _, rows in groups for name, title, about in rows]
    out.mkdir(parents=True, exist_ok=True)
    drawn = diagrams(sorted({code for text in pages.values() for kind, code in FENCE.findall(text) if kind == 'mermaid'}), out / 'diagrams') if draw else {}
    keep = {f'{name}-{look}.svg' for name in drawn.values() for look in ('light', 'dark')}
    for old in (out / 'diagrams').glob('*.svg'):
        if old.name not in keep:
            old.unlink()
    shutil.copy(REPO / 'web/icon.svg', out / 'icon.svg')
    version = hashlib.sha256()
    for asset in ('style.css', 'site.js'):
        shutil.copy(SITE / asset, out / asset)
        version.update((SITE / asset).read_bytes())
    version, index = version.hexdigest()[:10], []

    def menu(current):
        part = lambda group, rows: f'<section><h2>{html.escape(group)}</h2><ul>' + ''.join(
            f'<li><a href="{name.lower()}.html"{" aria-current=page" if name == current else ""}>{html.escape(title)}</a></li>' for name, title, _ in rows) + '</ul></section>'
        return ''.join(part(*group) for group in groups)

    for place, (name, title, about) in enumerate(flat):
        text = pages[name]
        toc = ''.join(f'<li class="l{level}"><a href="#{anchor}">{html.escape(words)}</a></li>' for level, words, anchor in headings(text) if level in (2, 3))
        step = lambda at, words, kind: f'<a class="{kind}" href="{flat[at][0].lower()}.html"><small>{words}</small>{html.escape(flat[at][1])}</a>' if 0 <= at < len(flat) else '<span></span>'
        main = f'''<main id="main"><article>{body(text, drawn, out / 'diagrams')}</article>
<footer><nav class="steps" aria-label="이전과 다음">{step(place - 1, '이전', 'before')}{step(place + 1, '다음', 'after')}</nav>
<p>고친 날 {changed(name) or '확인 못 함'} · <a href="{SOURCE}/edit/master/docs/wiki/{name}.md">이 문서 고치기</a> · 코드와 다르면 코드가 맞습니다.</p></footer></main>
<aside aria-label="이 쪽의 목차"><h2>이 쪽에서</h2><ul>{toc}</ul></aside>'''
        (out / f'{name.lower()}.html').write_text(template(f'{title} - shNAS 위키', about, main, menu(name), version), encoding='utf8')
        parts = re.split(r'^#{1,4} .*$', LINK.sub(lambda m: m[2], FENCE.sub(' ', text)), flags=re.M)[1:]
        for (_, words, anchor), part in zip(headings(text), parts):
            index.append([place, words, anchor, ' '.join(re.sub(r'[`*|>]|-{3,}', ' ', part).split())])
    home = pages['Home']
    intro = re.split(r'^## ', home, flags=re.M)[0]
    cards = ''.join(f'<section><h2>{html.escape(group)}</h2><ul>' + ''.join(f'<li><a href="{name.lower()}.html"><b>{html.escape(title)}</b><span>{html.escape(about.replace("`", ""))}</span></a></li>' for name, title, about in rows) + '</ul></section>' for group, rows in groups)
    main = f'<main id="main" class="home"><div class="intro">{body(intro, drawn, out / "diagrams")}</div><div class="groups">{cards}</div></main>'
    (out / 'index.html').write_text(template('shNAS 위키', 'shNAS가 어떻게 만들어졌는지 설명하는 문서', main, menu('Home'), version, ' class="at-home"'), encoding='utf8')
    missing = '<main id="main"><article><h1>없는 쪽입니다</h1><p>주소가 바뀌었을 수 있습니다. 왼쪽 목차나 검색으로 찾아보세요.</p><p><a href="index.html">위키 첫 화면</a></p></article></main>'
    (out / '404.html').write_text(template('없는 쪽 - shNAS 위키', '', missing, menu(''), version), encoding='utf8')
    (out / 'search.json').write_text(json.dumps({'pages': [[f'{name.lower()}.html', title] for name, title, _ in flat], 'parts': index}, ensure_ascii=False, separators=(',', ':')), encoding='utf8')
    known = {f'{name.lower()}.html' for name in pages if name != 'Home'} | {'index.html', '404.html'}
    for old in out.glob('*.html'):
        if old.name not in known:
            old.unlink()
    print(f'{len(flat)} pages, {len(drawn)} diagrams, {len(index)} parts to search in {out}')


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('action', choices=('check', 'build'))
    p.add_argument('output', type=Path, nargs='?')
    p.add_argument('--no-diagrams', action='store_true')
    a = p.parse_args()
    pages = {path.stem: path.read_text(encoding='utf8') for path in sorted(WIKI.glob('*.md'))}
    problems = check(pages)
    for problem in problems:
        print(problem)
    if problems:
        return 1
    if a.action == 'check':
        print(f'{len(pages)} pages are fine')
    elif not a.output:
        p.error('build needs a folder to write to')
    else:
        build(pages, a.output, not a.no_diagrams)
    return 0


if __name__ == '__main__':
    sys.exit(main())
