import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import previous
import publish


class Previous(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name) / "last"

    def test_first_release(self):
        with patch("previous.gh", return_value="[]") as gh:
            previous.fetch("test/repo", self.folder)
        self.assertEqual(gh.call_count, 1)
        self.assertFalse((self.folder / "tools.json").exists())

    def test_missing_manifest_is_an_error(self):
        with patch("previous.gh", side_effect=['[{"tagName":"r1"}]', ""]):
            with self.assertRaises(FileNotFoundError):
                previous.fetch("test/repo", self.folder)

    def test_failure_is_retried_then_propagated(self):
        error = subprocess.CalledProcessError(1, ["gh"])
        with patch("previous.time.sleep"), patch("previous.subprocess.check_output", side_effect=error) as run:
            with self.assertRaises(subprocess.CalledProcessError):
                previous.fetch("test/repo", self.folder)
            self.assertEqual(run.call_count, 3)

    def test_download_pins_the_listed_tag(self):
        def gh(*args):
            if args[1] == "list":
                return '[{"tagName":"r8"}]'
            self.assertEqual(args[2], "r8")
            data = {"schema": 1, "release": "r8", "tools": [{"files": [{"name": "a.exe"}]}]}
            (self.folder / "tools.json").write_text(json.dumps(data))
            (self.folder / "a.exe").write_bytes(b"ok")
        with patch("previous.gh", side_effect=gh):
            previous.fetch("test/repo", self.folder)

    def test_embedded_icon_counts_for_both_versions(self):
        root = self.folder
        root.mkdir()
        def git(*args):
            subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                            *args], cwd=root, check=True, capture_output=True)
        git("init")
        for tool in ("vocs-win-tools", "vocs-taskmgr", "vocs-explorer"):
            (root / tool / "assets").mkdir(parents=True)
            (root / tool / "Cargo.toml").write_text('version = "0.1.0"\n')
        git("add", ".")
        git("commit", "-m", "first")
        (root / "vocs-explorer/assets/icon.png").write_bytes(b"changed")
        git("add", ".")
        git("commit", "-m", "icon")
        with patch.object(publish, "ROOT", root):
            self.assertEqual(publish.version_of("vocs-win-tools"), "0.1.2")
            self.assertEqual(publish.version_of("vocs-explorer"), "0.1.2")
            self.assertEqual(publish.version_of("vocs-taskmgr"), "0.1.1")
