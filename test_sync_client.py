import tempfile
import unittest
from pathlib import Path

import sync_client


class SyncClientTests(unittest.TestCase):
    def test_remote_paths_are_relative_and_posix(self):
        self.assertEqual(sync_client.remote_path("/a\\b/c/"), "a/b/c")
        for value in ("../secret", "a/../secret", "a//b", "a/./b"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                sync_client.remote_path(value)

    def test_dav_resources_encode_each_component(self):
        self.assertEqual(sync_client.ShnasClient.dav_resource("home", "a file/한글.txt"),
                         "dav/home/a file/한글.txt")
        self.assertEqual(sync_client.ShnasClient.dav_resource("team:123", "notes.txt"),
                         "dav/team/123/notes.txt")

    def test_manifest_is_atomic_and_symlinks_are_skipped(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "nested").mkdir()
            (root / "nested" / "note.txt").write_text("note", encoding="utf-8")
            (root / sync_client.MANIFEST_NAME).write_text("old", encoding="utf-8")
            try:
                (root / "link").symlink_to(root / "nested" / "note.txt")
            except OSError:
                pass
            files = sync_client.local_files(root)
            self.assertEqual(set(files), {"nested/note.txt"})
            path = root / sync_client.MANIFEST_NAME
            sync_client.save_manifest(path, {"version": 1, "files": {
                "nested/note.txt": {"local_size": 4}}})
            self.assertEqual(sync_client.load_manifest(path)["version"], 1)
            self.assertEqual(sync_client.load_manifest(path)["files"]["nested/note.txt"]["local_size"], 4)

    def test_conflict_name_does_not_overwrite_previous_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "report.txt"
            source.write_text("current", encoding="utf-8")
            first = sync_client.copy_conflict(source)
            second = sync_client.copy_conflict(source)
            self.assertNotEqual(first, second)
            self.assertEqual(first.read_text(encoding="utf-8"), "current")
            self.assertEqual(second.read_text(encoding="utf-8"), "current")


if __name__ == "__main__":
    unittest.main()
