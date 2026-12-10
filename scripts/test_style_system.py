"""Unit tests for style_system_check.py using small temporary web roots."""
from pathlib import Path
import tempfile
import unittest

from style_system_check import REQUIRED_RULES, REQUIRED_TOKENS, evaluate

GOOD_CSS = ":root{" + "".join(f"{t}:0;" for t in REQUIRED_TOKENS) + "}\n" + "\n".join(f"/* {n} */ {v}{{}}" for n, v in REQUIRED_RULES.items())
GOOD_HTML = '<!doctype html><html><head><link rel="stylesheet" href="/assets/shnas.css?v=1"></head><body></body></html>'


class StyleSystemTests(unittest.TestCase):
    def web(self, html=GOOD_HTML, css=GOOD_CSS, extra=None):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (root / "index.html").write_text(html)
        (root / "shnas.css").write_text(css)
        for name, text in (extra or {}).items():
            (root / name).write_text(text)
        return root

    def test_complete_system_passes(self):
        report = evaluate(self.web())
        self.assertTrue(report["passed"], report)

    def test_second_stylesheet_in_shell_fails(self):
        html = GOOD_HTML.replace("</head>", '<link rel="stylesheet" href="/assets/extra.css"></head>')
        report = evaluate(self.web(html=html, extra={"extra.css": "a{}"}))
        self.assertFalse(report["checks"]["shell-loads-one-stylesheet"])

    def test_orphaned_stylesheet_fails(self):
        report = evaluate(self.web(extra={"old.css": "a{}"}))
        self.assertEqual(report["orphaned_stylesheets"], ["old.css"])
        self.assertFalse(report["passed"])

    def test_stylesheet_loaded_by_script_is_not_orphaned(self):
        report = evaluate(self.web(extra={"theme.css": "a{}", "loader.js": "load('/assets/theme.css?v=1')"}))
        self.assertTrue(report["checks"]["no-orphaned-stylesheets"], report)

    def test_missing_token_fails(self):
        report = evaluate(self.web(css=GOOD_CSS.replace("--lime:0;", "")))
        self.assertEqual(report["missing_tokens"], ["--lime"])

    def test_missing_dark_theme_fails(self):
        report = evaluate(self.web(css=GOOD_CSS.replace("html[data-theme=dark]", "")))
        self.assertIn("dark-theme", report["missing_rules"])

    def test_remote_import_fails_but_data_uri_passes(self):
        self.assertTrue(evaluate(self.web(css=GOOD_CSS + 'a{background:url("data:image/svg+xml,x")}'))["checks"]["no-remote-imports"])
        self.assertFalse(evaluate(self.web(css=GOOD_CSS + "a{background:url(https://x.invalid/a.png)}"))["checks"]["no-remote-imports"])

    def test_important_budget(self):
        report = evaluate(self.web(css=GOOD_CSS + "a{color:red!important}" * 500))
        self.assertFalse(report["checks"]["important-within-budget"])

    def test_live_repository_passes(self):
        report = evaluate(Path(__file__).resolve().parents[1] / "web")
        self.assertTrue(report["passed"], report)


if __name__ == "__main__":
    unittest.main()
