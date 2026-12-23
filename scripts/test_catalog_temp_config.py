"""Static placement contracts; Docker/SQLite behavior is tested separately.

Read the repository's explicit service blocks without resolving environment
variables, contacting Docker, or importing an optional YAML dependency.
"""
from pathlib import Path
import re
import unittest


COMPOSE = Path(__file__).resolve().parents[1] / 'compose.yaml'


def named_blocks(text):
    starts = list(re.finditer(r'(?m)^  ([a-zA-Z0-9_-]+):[^\n]*\n', text))
    return {
        match.group(1): text[match.end():starts[index + 1].start() if index + 1 < len(starts) else len(text)]
        for index, match in enumerate(starts)
    }


def section(block, name):
    found = re.search(r'(?ms)^    ' + re.escape(name) + r':\n(.*?)(?=^    [a-zA-Z_]|\Z)', block)
    return found.group(1) if found else ''


def list_items(block):
    return re.findall(r'(?m)^      - ([^\n]+)$', block)


class CatalogTempConfigTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        raw = COMPOSE.read_text()
        service_text, volume_text = raw.split('\nvolumes:\n', 1)
        cls.services = named_blocks(service_text)
        cls.volumes = named_blocks(volume_text.split('\nnetworks:\n', 1)[0])
        cls.catalog = cls.services['catalog-worker']

    def test_only_catalog_sqlite_uses_the_disk_temp_volume(self):
        mounts = {name: list_items(section(body, 'volumes')) for name, body in self.services.items()}
        users = {name for name, values in mounts.items() if any('catalog-sqlite-temp' in value for value in values)}
        self.assertEqual(users, {'catalog-worker'})
        self.assertEqual(mounts['catalog-worker'], [
            '${NAS_DATA_ROOT:-/srv/shnas-data}:/data',
            'catalog-sqlite-temp:/var/tmp',
        ])
        # An empty named-volume declaration uses Docker's disk volume; adding
        # tmpfs driver options would reintroduce a memory-backed spill limit.
        self.assertEqual(self.volumes['catalog-sqlite-temp'].strip(), '')

    def test_sqlite_override_is_service_scoped_and_existing_pdf_temp_is_unchanged(self):
        actual = {}
        for name, body in self.services.items():
            values = dict(re.findall(r'(?m)^      (SQLITE_TMPDIR|TMPDIR|TMP|TEMP): ([^\n]+)$', section(body, 'environment')))
            if values:
                actual[name] = values
        self.assertEqual(actual, {
            'catalog-worker': {'SQLITE_TMPDIR': '/var/tmp'},
            'pdf-engine': {'TEMP': '/tmp/stirling-pdf', 'TMP': '/tmp/stirling-pdf', 'TMPDIR': '/tmp/stirling-pdf'},
        })

    def test_worker_restrictions_and_small_general_tmpfs_are_preserved(self):
        self.assertRegex(self.catalog, r'(?m)^    user: "1000:1000"$')
        self.assertRegex(self.catalog, r'(?m)^    read_only: true$')
        self.assertRegex(self.catalog, r'(?m)^    cap_drop: \["ALL"\]$')
        self.assertRegex(self.catalog, r'(?m)^    security_opt: \["no-new-privileges:true"\]$')
        self.assertEqual(list_items(section(self.catalog, 'tmpfs')), ['/tmp:rw,noexec,nosuid,size=32m'])

    def test_runtime_and_renderer_image_pins_are_unchanged(self):
        # Every runtime role runs the one released shnas-rust image; the tag
        # itself changes per release, so only its uniformity is pinned here.
        tags = {}
        for name in ('web', 'webdav', 'worker', 'archive-dedup-worker', 'maintenance-controller', 'docker-helper', 'catalog-worker', 'media-worker'):
            found = re.search(r'(?m)^    image: shnas-rust:([A-Za-z0-9._-]+)$', self.services[name])
            with self.subTest(service=name):
                self.assertIsNotNone(found)
                tags[name] = found.group(1)
        self.assertEqual(len(set(tags.values())), 1, tags)
        self.assertRegex(self.services['docrender'], r'(?m)^    image: shnas-docrender-rust:r205-qa9-verified$')


if __name__ == '__main__':
    unittest.main(verbosity=2)
