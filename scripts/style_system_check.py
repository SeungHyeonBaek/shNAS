#!/usr/bin/env python3
"""Check the web UI's single design-system stylesheet.

The shell loads exactly one stylesheet (web/shnas.css). The optional Persona4 theme ships
as its own bundle and is swapped in by theme-assets-r215.js. Every CSS file in web/ (vendor
excluded) must be reachable from a page or script, so retired stylesheets cannot linger.
The design tokens, dark theme, density, reduced-motion and focus rules that the rest of
the UI relies on must stay defined.
"""
from pathlib import Path
import json
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
REQUIRED_TOKENS = ("--paper", "--panel", "--ink", "--muted", "--line", "--lime", "--focus", "--danger", "--r", "--font")
REQUIRED_RULES = {
    "dark-theme": "html[data-theme=dark]",
    "system-dark": "prefers-color-scheme:dark",
    "density": "html[data-density=",
    "reduced-motion": "prefers-reduced-motion:reduce",
    "focus-visible": ":focus-visible",
    "safe-area": "safe-area-inset-bottom",
    "keyboard-viewport": "var(--ui-viewport-height,100dvh)",
    "default-theme-hides-persona4": "html:not([data-custom-theme=persona4])",
}
# The count may go down; raising it needs a deliberate edit here. Most of it sits in the media
# section carried over from the pre-r236 viewer stylesheets, which had to beat the old cascade.
MAX_IMPORTANT = 260


def stylesheet_links(html):
    return re.findall(r'<link\b[^>]*rel="stylesheet"[^>]*href="([^"]+)"', html)


def evaluate(web):
    checks = {}
    html = (web / "index.html").read_text(encoding="utf-8")
    links = stylesheet_links(html)
    checks["shell-loads-one-stylesheet"] = len(links) == 1 and links[0].startswith("/assets/shnas.css?v=")
    css_path = web / "shnas.css"
    css = css_path.read_text(encoding="utf-8") if css_path.exists() else ""
    checks["stylesheet-present"] = bool(css)
    missing_tokens = [t for t in REQUIRED_TOKENS if not re.search(re.escape(t) + r"\s*:", css)]
    checks["design-tokens-defined"] = not missing_tokens
    missing_rules = [name for name, needle in REQUIRED_RULES.items() if needle not in css]
    checks["required-rules-present"] = not missing_rules
    checks["no-remote-imports"] = not re.search(r"@import|url\((?![\"']?data:)", css)
    important = css.count("!important")
    checks["important-within-budget"] = important <= MAX_IMPORTANT
    sources = "".join(p.read_text(encoding="utf-8", errors="replace") for p in web.glob("*.html")) + \
        "".join(p.read_text(encoding="utf-8", errors="replace") for p in web.glob("*.js"))
    orphans = sorted(p.name for p in web.glob("*.css") if f"/assets/{p.name}" not in sources)
    checks["no-orphaned-stylesheets"] = not orphans
    return {
        "passed": all(checks.values()),
        "checks": checks,
        "missing_tokens": missing_tokens,
        "missing_rules": missing_rules,
        "important": important,
        "orphaned_stylesheets": orphans,
        "stylesheets": links,
    }


def main(argv):
    web = Path(argv[1]) if len(argv) > 1 else ROOT / "web"
    report = evaluate(web)
    print(json.dumps(report, indent=2))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
