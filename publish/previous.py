"""Fetch one consistent release. An empty release list is the only bootstrap signal."""

import json
import os
import subprocess
import time
from pathlib import Path


def gh(*args):
    for attempt in range(3):
        try:
            return subprocess.check_output(["gh", *args], text=True, encoding="utf-8")
        except subprocess.CalledProcessError:
            if attempt == 2:
                raise
            time.sleep(2 ** attempt)


def fetch(repo, folder):
    folder.mkdir()
    releases = json.loads(gh("release", "list", "--repo", repo, "--limit", "1",
                             "--exclude-drafts", "--exclude-pre-releases", "--json", "tagName"))
    if releases == []:
        print("No published releases. Building all tools.")
        return
    tag = releases[0]["tagName"]
    if not tag:
        raise ValueError("Previous release has no tag")
    gh("release", "download", tag, "--repo", repo, "--pattern", "tools.json",
       "--pattern", "*.exe", "--dir", str(folder), "--clobber")
    listing = json.loads((folder / "tools.json").read_text(encoding="utf-8"))
    if listing["release"] != tag or listing["schema"] != 1 or not listing["tools"]:
        raise ValueError(f"Invalid previous manifest for {tag}")
    for tool in listing["tools"]:
        for item in tool["files"]:
            if not (folder / item["name"]).is_file():
                raise FileNotFoundError(item["name"])


if __name__ == "__main__":
    fetch(os.environ["GITHUB_REPOSITORY"], Path("last"))
