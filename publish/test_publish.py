import json
import unittest
from pathlib import Path

import publish

CATALOG = [
    {"name": "a", "title": "A", "about": "", "files": ["a.exe"]},
    {"name": "b", "title": "B", "about": "", "files": ["b.exe", "c.exe"]},
]


def released(**versions):
    files = {t["name"]: [{"name": f} for f in t["files"]] for t in CATALOG}
    return {"tools": [{"name": n, "version": v, "files": files[n]} for n, v in versions.items()]}


class Publish(unittest.TestCase):
    def test_only_what_changed_is_built(self):
        now = {"a": "0.1.3", "b": "0.1.8"}
        self.assertEqual(publish.plan(CATALOG, None, now), ["a", "b"])
        self.assertEqual(publish.plan(CATALOG, released(a="0.1.3", b="0.1.7"), now), ["b"])
        self.assertEqual(publish.plan(CATALOG, released(a="0.1.3", b="0.1.8"), now), [])
        self.assertEqual(publish.plan(CATALOG, released(b="0.1.8"), now), ["a"], "a new tool")

    def test_a_new_file_means_a_new_build(self):
        last = released(a="0.1.3", b="0.1.8")
        last["tools"][1]["files"].pop()
        self.assertEqual(publish.plan(CATALOG, last, {"a": "0.1.3", "b": "0.1.8"}), ["b"])

    def test_an_older_state_is_never_published(self):
        with self.assertRaises(SystemExit):
            publish.plan(CATALOG, released(a="0.1.10", b="0.1.8"), {"a": "0.1.9", "b": "0.1.8"})

    def test_a_new_description_is_published_without_a_build(self):
        last = {"tools": [{**t, "version": "1.0.0", "commit": "x", "changes": []} for t in CATALOG]}
        self.assertFalse(publish.told_anew(CATALOG, last))
        self.assertTrue(publish.told_anew([{**CATALOG[0], "about": "New"}, CATALOG[1]], last))
        self.assertTrue(publish.told_anew(CATALOG[:1], last), "one was removed")

    def test_only_the_version_of_the_tool_is_set(self):
        toml = '[package]\nname = "a"\nversion = "0.1.0"\n\n[dependencies]\nx = { version = "1.0" }\n'
        self.assertEqual(
            publish.set_version(toml, "a", "0.1.9", False), toml.replace("0.1.0", "0.1.9")
        )
        lock = '[[package]]\nname = "aa"\nversion = "0.1.0"\n\n[[package]]\nname = "a"\nversion = "0.1.0"\n'
        out = publish.set_version(lock, "a", "0.1.9", True)
        self.assertIn('name = "aa"\nversion = "0.1.0"', out)
        self.assertIn('name = "a"\nversion = "0.1.9"', out)

    def test_the_catalog_fits_the_folders(self):
        catalog = json.loads((publish.ROOT / "publish" / "catalog.json").read_text("utf-8"))
        folders = {p.parent.name for p in publish.ROOT.glob("*/Cargo.toml")}
        self.assertEqual({t["name"] for t in catalog}, folders)
        for tool in catalog:
            text = (publish.ROOT / tool["name"] / "Cargo.toml").read_text("utf-8")
            publish.base_version(text)
            self.assertIn(tool["name"] + ".exe", tool["files"])
            self.assertIn(tool["stop"], ["self", "end", "ask"])
        names = [f for t in catalog for f in t["files"]]
        self.assertEqual(len(names), len(set(names)), "they all go into one folder")


if __name__ == "__main__":
    unittest.main()
