"""Builds the tools that changed since the last release, and writes what vocs-win-tools reads.

    python publish/publish.py build --release r12 --previous last/tools.json --out dist

A version is the first two numbers in Cargo.toml, then how many commits changed the tool. So every
merge is a new version, and nobody has to remember to raise it.

    python -m unittest discover publish
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCHEMA = 1
# Changes that nobody can notice in the program.
QUIET = ["README.md", "docs", ".gitignore", "src/ui/tests", "src/ui/tests.rs", "tests"]


def git(*args: str) -> str:
    done = subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True)
    return done.stdout.decode("utf-8").strip()


def where(tool: str) -> list[str]:
    paths = [tool, *(f":(exclude){tool}/{quiet}" for quiet in QUIET)]
    if tool == "vocs-win-tools":
        # The dashboard embeds these files with include_bytes! at compile time.
        icons = ("doctor", "explorer", "spotlight", "taskmgr")
        paths.extend(f"vocs-{name}/assets/icon.png" for name in icons)
    return paths


def base_version(cargo_toml: str) -> str:
    found = re.search(r'^version = "(\d+)\.(\d+)\.\d+"', cargo_toml, re.M)
    if not found:
        raise SystemExit("Cargo.toml has no version like 1.2.3")
    return f"{found[1]}.{found[2]}"


def version_of(tool: str) -> str:
    count = git("rev-list", "--count", "HEAD", "--", *where(tool))
    text = (ROOT / tool / "Cargo.toml").read_text(encoding="utf-8")
    return f"{base_version(text)}.{count}"


def set_version(text: str, tool: str, version: str, lock: bool) -> str:
    """Only of the tool itself, not of what it depends on."""
    before = rf'(name = "{re.escape(tool)}"\nversion = ")' if lock else r'(\A.*?^version = ")'
    flags = 0 if lock else re.M | re.S
    out, times = re.subn(before + r'[^"]*"', rf'\g<1>{version}"', text, count=1, flags=flags)
    if times != 1:
        raise SystemExit(f"The version of {tool} is not where it should be")
    return out


def changes(tool: str, since: str | None) -> list[str]:
    known = since and subprocess.run(
        ["git", "cat-file", "-e", f"{since}^{{commit}}"], cwd=ROOT, capture_output=True
    ).returncode == 0
    span = f"{since}..HEAD" if known else "HEAD"
    lines = git("log", "--format=%s", "-12", span, "--", *where(tool)).splitlines()
    # The number of the pull request says nothing to somebody who uses it.
    return [re.sub(r"\s*\(#\d+\)$", "", line) for line in lines]


def facts(path: Path) -> dict:
    data = path.read_bytes()
    return {"name": path.name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def build(tool: dict, version: str, out: Path) -> None:
    folder = ROOT / tool["name"]
    for name, lock in (("Cargo.toml", False), ("Cargo.lock", True)):
        file = folder / name
        text = file.read_bytes().decode("utf-8").replace("\r\n", "\n")
        text = set_version(text, tool["name"], version, lock)
        file.write_bytes(text.encode("utf-8"))
    subprocess.run(["cargo", "build", "--release", "--locked"], cwd=folder, check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR") or folder / "target")
    for name in tool["files"]:
        shutil.copy2(target / "release" / name, out / name)


def number(version: str) -> list[int]:
    return [int(part) for part in version.split(".")]


def told_anew(catalog: list[dict], previous: dict | None) -> bool:
    """Whether what is said about the tools changed, or which there are."""
    facts = lambda tools: [{**t, "files": 0, "version": 0, "commit": 0, "changes": 0} for t in tools]
    return facts(catalog) != facts((previous or {}).get("tools", []))


def plan(catalog: list[dict], previous: dict | None, versions: dict[str, str]) -> list[str]:
    """The tools to build. The others stay the very same files."""
    old = {t["name"]: t for t in (previous or {}).get("tools", [])}
    out = []
    for tool in catalog:
        name = tool["name"]
        last = old.get(name)
        same = last and last["version"] == versions[name]
        if last and number(last["version"]) > number(versions[name]):
            raise SystemExit(f"{name} {last['version']} is published already. This is older.")
        if not same or [f["name"] for f in last["files"]] != tool["files"]:
            out.append(name)
    return out


def notes(listing: dict, built: list[str]) -> str:
    lines = [
        "Use [**vocs-win-tools.exe**]"
        "(https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-win-tools.exe)"
        " to install the tools and keep them up to date. Each `.exe` also works by itself.",
        "",
        "The programs aren't code-signed, so Windows may warn you the first time. Choose "
        "**More info**, then **Run anyway**.",
    ]
    for tool in listing["tools"]:
        if tool["name"] in built:
            lines += ["", f"### {tool['name']} {tool['version']}"]
            lines += [f"- {change}" for change in tool["changes"]]
    lines += ["", "SHA-256", "```"]
    lines += [f"{f['sha256']}  {f['name']}" for t in listing["tools"] for f in t["files"]]
    return "\n".join([*lines, "```", ""])


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("what", choices=["plan", "build"])
    parser.add_argument("--release", default="local")
    parser.add_argument("--previous", type=Path, help="tools.json of the last release")
    parser.add_argument("--kept", type=Path, help="the files of the last release")
    parser.add_argument("--out", type=Path, default=ROOT / "dist")
    args = parser.parse_args()

    catalog = json.loads((ROOT / "publish" / "catalog.json").read_text(encoding="utf-8"))
    previous = None
    if args.previous and args.previous.exists():
        previous = json.loads(args.previous.read_text(encoding="utf-8"))
    versions = {t["name"]: version_of(t["name"]) for t in catalog}
    todo = plan(catalog, previous, versions)
    changed = bool(todo) or told_anew(catalog, previous)
    print("To build:", ", ".join(f"{n} {versions[n]}" for n in todo) or "nothing", flush=True)
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8") as file:
            file.write(f"changed={'true' if changed else 'false'}\n")
    if args.what == "plan" or not changed:
        return

    old = {t["name"]: t for t in (previous or {}).get("tools", [])}
    # Asked for before the builds change files.
    told = {n: changes(n, old.get(n, {}).get("commit")) for n in todo}
    commit = git("rev-parse", "HEAD")
    args.out.mkdir(parents=True, exist_ok=True)
    tools = []
    for tool in catalog:
        name = tool["name"]
        if name not in todo:
            for file in old[name]["files"]:
                shutil.copy2(args.kept / file["name"], args.out / file["name"])
                if facts(args.out / file["name"]) != file:
                    raise SystemExit(f"{file['name']} is not what was released")
            kept = {k: old[name][k] for k in ("version", "commit", "changes", "files")}
            tools.append({**tool, **kept})
            continue
        build(tool, versions[name], args.out)
        tools.append(
            {
                **tool,
                "version": versions[name],
                "commit": commit,
                "changes": told[name],
                "files": [facts(args.out / file) for file in tool["files"]],
            }
        )
    listing = {
        "schema": SCHEMA,
        "release": args.release,
        "published": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "tools": tools,
    }
    text = json.dumps(listing, indent=2, ensure_ascii=False)
    (args.out / "tools.json").write_text(text, encoding="utf-8")
    (args.out / "notes.md").write_text(notes(listing, todo), encoding="utf-8")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
