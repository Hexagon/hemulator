"""Run with: python3 -m unittest discover -s .github/scripts"""
import contextlib
import io
import pathlib
import tempfile
import unittest
from unittest import mock

import update_changelog as u


class Changelog(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.changelog = pathlib.Path(folder.name, "CHANGELOG.md")
        self.notes = pathlib.Path(folder.name, "notes.md")
        self.notes.write_text("## What's Changed\n* A change\n", encoding="utf-8")

    def release(self, tag):
        arguments = ["", str(self.changelog), tag, "2027-01-02", str(self.notes)]
        with mock.patch("sys.argv", arguments), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(u.main(), 0)
        return self.changelog.read_text(encoding="utf-8") if self.changelog.exists() else ""

    def test_the_newest_release_is_first(self):
        self.release("v0.0.9")
        text = self.release("v0.0.10")
        self.assertTrue(text.startswith(u.HEADER))
        self.assertLess(text.index("## [v0.0.10]"), text.index("## [v0.0.9]"))
        self.assertIn("\n### What's Changed\n", text)

    def test_a_release_is_added_once(self):
        self.assertEqual(self.release("v0.0.9"), self.release("v0.0.9"))

    def test_pre_releases_are_not_added(self):
        before = self.release("v0.0.9")
        self.assertEqual(self.release("v0.0.10-1"), before)
        self.assertEqual(self.release("v0.0.9.1"), before)


if __name__ == "__main__":
    unittest.main()
