"""Regression tests for strict baseline preservation and reviewed additions."""
import hashlib
from pathlib import Path
import unittest

from r205_style_invariants import APPROVED_STYLESHEETS, APPROVED_PREPEND, APPROVED_RETAINED, APPROVED_MARKUP, evaluate, normalized_visible


def digest(raw):
    return hashlib.sha256(raw.encode()).hexdigest()


class StyleInvariantTests(unittest.TestCase):
    def setUp(self):
        # Small complete fixtures include a vendor asset. Tests do not waive
        # missing vendor files in a partial checkout of the real repository.
        self.baseline_css = {'app.css': digest('body{color:black}'),
                             'vendor/editor.css': digest('.editor{display:grid}')}
        self.approved = (('storage-native.css', digest('.native-storage{display:grid}')),
                         ('storage-moves.css', digest('.storage-moves{display:grid}')))
        self.tags = [f'<link rel="stylesheet" href="/assets/{name}?v=RELEASE">' for name in self.baseline_css]
        self.new_tags = [f'<link rel="stylesheet" href="/assets/{name}?v=RELEASE">' for name, _ in self.approved]
        self.base_html = ('<!doctype html><html><head><title>Files</title>'
                          '<meta name="shnas-release" content="r209">'
                          + ''.join(self.tags) + '</head><body><main id="files" class="workspace" '
                          'aria-label="Files">My files</main><script src="app.js"></script></body></html>')
        self.expected = {'base_commit': 'fixed-test-baseline', 'css': self.baseline_css,
                         'stylesheet_tags': self.tags,
                         'visible_html_sha256': digest(normalized_visible(self.base_html))}
        self.html = self.base_html.replace('</head>', ''.join(self.new_tags) + '</head>')
        self.css = {**self.baseline_css, **dict(self.approved)}

    def report(self, css=None, html=None):
        return evaluate(self.css if css is None else css, self.html if html is None else html,
                        self.expected, self.approved)

    def test_exact_reviewed_additions_preserve_the_frozen_baseline(self):
        report = self.report()
        self.assertTrue(report['passed'], report)
        self.assertEqual(report['baseline'], 'fixed-test-baseline')

    def test_release_and_stylesheet_cache_tokens_keep_existing_normalization(self):
        html = self.html.replace('content="r209"', 'content="r210"').replace('?v=RELEASE', '?v=new-build')
        html = html.replace('<script src="app.js"></script>', '<script>newBehavior()</script>')
        self.assertTrue(self.report(html=html)['passed'])

    def test_existing_css_content_change_fails(self):
        css = {**self.css, 'app.css': digest('body{color:red}')}
        report = self.report(css=css)
        self.assertFalse(report['passed'])
        self.assertEqual(report['css_differences']['changed_baseline'], ['app.css'])

    def test_missing_vendor_css_is_never_accepted(self):
        css = dict(self.css)
        del css['vendor/editor.css']
        report = self.report(css=css)
        self.assertFalse(report['passed'])
        self.assertEqual(report['css_differences']['missing'], ['vendor/editor.css'])

    def test_existing_asset_rename_fails(self):
        css = dict(self.css)
        css['renamed.css'] = css.pop('app.css')
        self.assertFalse(self.report(css=css)['passed'])

    def test_unreviewed_new_stylesheet_fails_even_without_a_link(self):
        css = {**self.css, 'extra.css': digest('body{display:none}')}
        report = self.report(css=css)
        self.assertFalse(report['passed'])
        self.assertEqual(report['css_differences']['unexpected'], ['extra.css'])

    def test_reviewed_stylesheet_mutation_or_global_override_fails(self):
        for source in ('.native-storage{display:none}', 'body{display:none}', ':root{--color:red}'):
            with self.subTest(source=source):
                report = self.report(css={**self.css, 'storage-native.css': digest(source)})
                self.assertFalse(report['passed'])
                self.assertEqual(report['css_differences']['changed_reviewed_additions'], ['storage-native.css'])

    def test_missing_reviewed_stylesheet_fails(self):
        css = dict(self.css)
        del css['storage-native.css']
        self.assertFalse(self.report(css=css)['passed'])

    def test_visible_text_structure_and_accessibility_changes_fail(self):
        for before, after in [('My files', 'Other files'), ('class="workspace"', 'class="changed"'),
                              ('aria-label="Files"', 'aria-label="Changed"'), ('<main ', '<section '),
                              ('</main>', '</main><p>Unreviewed content</p>')]:
            with self.subTest(change=before):
                report = self.report(html=self.html.replace(before, after))
                self.assertFalse(report['passed'])
                self.assertFalse(report['checks']['visible_html_unchanged'])

    def test_existing_stylesheet_order_change_fails(self):
        html = self.html.replace(''.join(self.tags), ''.join(reversed(self.tags)))
        self.assertFalse(self.report(html=html)['checks']['stylesheet_references_preserved'])

    def test_existing_link_movement_fails_even_if_stylesheet_order_stays_the_same(self):
        html = self.html.replace(self.tags[0], '').replace('<title>', self.tags[0] + '<title>')
        report = self.report(html=html)
        self.assertTrue(report['checks']['stylesheet_references_preserved'])
        self.assertFalse(report['checks']['visible_html_unchanged'])
        self.assertFalse(report['passed'])

    def test_new_links_cannot_move_to_body_even_with_the_same_stylesheet_order(self):
        html = self.html.replace(''.join(self.new_tags), '').replace('</body>', ''.join(self.new_tags) + '</body>')
        report = self.report(html=html)
        self.assertTrue(report['checks']['stylesheet_references_preserved'])
        self.assertFalse(report['checks']['reviewed_stylesheets_at_exact_location'])
        self.assertFalse(report['passed'])

    def test_new_links_cannot_move_before_existing_styles(self):
        html = self.html.replace(''.join(self.new_tags), '').replace(self.tags[0], ''.join(self.new_tags) + self.tags[0])
        self.assertFalse(self.report(html=html)['passed'])

    def test_new_links_cannot_be_reordered_duplicated_or_omitted(self):
        replacements = (''.join(reversed(self.new_tags)), ''.join(self.new_tags) + self.new_tags[0], self.new_tags[0])
        for replacement in replacements:
            with self.subTest(replacement=replacement):
                self.assertFalse(self.report(html=self.html.replace(''.join(self.new_tags), replacement))['passed'])

    def test_new_link_attributes_and_non_release_queries_remain_strict(self):
        for replacement in (self.new_tags[0].replace('<link ', '<link media="print" '),
                            self.new_tags[0].replace('?v=', '?theme=other&v=')):
            with self.subTest(replacement=replacement):
                self.assertFalse(self.report(html=self.html.replace(self.new_tags[0], replacement))['passed'])

    def test_approved_addition_cannot_override_an_existing_baseline_file(self):
        collision = (('app.css', self.css['app.css']),) + self.approved
        self.assertFalse(evaluate(self.css, self.html, self.expected, collision)['passed'])

    def test_first_layer_requires_exact_content_and_location(self):
        specs = (('ui-system-r214.css', digest('.component{color:green}')),)
        tag = '<link rel="stylesheet" href="/assets/ui-system-r214.css?v=RELEASE">'
        css = {**self.css, **dict(specs)}
        html = self.html.replace(self.tags[0], tag + self.tags[0])
        report = lambda content: evaluate(css, content, self.expected, self.approved, prepend=specs)
        self.assertTrue(report(html)['passed'])
        for bad in [self.html.replace('</head>', tag+'</head>'), html+tag,
                    html.replace(tag, tag.replace('<link ', '<link media="print" ')),
                    self.html.replace('</body>', tag+'</body>')]:
            self.assertFalse(report(bad)['passed'])
        css['ui-system-r214.css'] = digest('body{display:none}')
        self.assertFalse(report(html)['passed'])

    def test_real_reviewed_component_bytes_match_the_explicit_allowlist(self):
        root = Path(__file__).resolve().parents[1] / 'web'
        for name, expected in APPROVED_STYLESHEETS + APPROVED_PREPEND + APPROVED_RETAINED:
            with self.subTest(asset=name):
                self.assertEqual(hashlib.sha256((root / name).read_bytes()).hexdigest(), expected)

    def test_optional_theme_and_select_label_are_exact_scoped_exceptions(self):
        import json
        from r205_style_invariants import ROOT
        expected=json.loads((ROOT/'scripts/fixtures/r209_style_baseline.json').read_text())
        css={str(p.relative_to(ROOT/'web')):hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'web').rglob('*.css')}
        html=(ROOT/'web/index.html').read_text()
        def valid(value):
            reviewed=json.loads((ROOT/'scripts/fixtures/r217_appcenter_style.json').read_text())
            refinement=json.loads((ROOT/'scripts/fixtures/r218_ui_style.json').read_text())
            design=json.loads((ROOT/'scripts/fixtures/r219_ui_style.json').read_text())
            alignment=json.loads((ROOT/'scripts/fixtures/r220_ui_style.json').read_text())
            return evaluate(css,value,expected,prepend=((alignment['stylesheet'],alignment['sha256']),(reviewed['stylesheet'],reviewed['sha256']))+APPROVED_PREPEND,retained=APPROVED_RETAINED+((refinement['stylesheet'],refinement['sha256']),(design['stylesheet'],design['sha256'])),markup=tuple(tuple(x) for x in alignment['markup'])+tuple(tuple(x) for x in design['markup'])+APPROVED_MARKUP+tuple(tuple(x) for x in reviewed['markup']))['passed']
        self.assertTrue(valid(html))
        self.assertFalse(valid(html.replace('id="appCenterHeading"','id="unreviewedHeading"')))
        self.assertFalse(valid(html.replace('data-page="appcenter"','data-page="admin"')))
        for old,new in [('name="shnas-optional-theme"','name="other"'),('class="file-select"><input id="selectAll"','class="wrong"><input id="selectAll"'),('content="persona4"','content="unreviewed"')]:
            self.assertFalse(valid(html.replace(old,new)))
        self.assertFalse(valid(html.replace(APPROVED_MARKUP[0][0],'')+APPROVED_MARKUP[0][0]))
        self.assertFalse(valid(html.replace('data-i18n-label="files.selectAll"','data-i18n-label="files.notAll"')))

if __name__ == '__main__':
    unittest.main(verbosity=2)
