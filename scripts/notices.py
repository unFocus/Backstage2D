#!/usr/bin/env python3
"""Prints the licence notices of the Rust crates in the editor's programs.

usage: scripts/notices.py <target triple> > notices.txt

Covers what `backstage_tools`, `backstage_stage`, and `backstage_player` link
for that target (not build or test dependencies): each crate's name, version,
licence, and source, then the licence files it ships, each text once.
"""
import json
import pathlib
import subprocess
import sys

PROGRAMS = ("backstage_tools", "backstage_stage", "backstage_player")
NAMES = ("license", "licence", "copying", "copyright", "notice", "unlicense")


def main(target):
    command = ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", target]
    metadata = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    linked = set()
    ahead = [p["id"] for p in metadata["packages"] if p["name"] in PROGRAMS and p["source"] is None]
    assert len(ahead) == len(PROGRAMS), "a program is missing from the workspace"
    while ahead:
        package = ahead.pop()
        if package in linked:
            continue
        linked.add(package)
        for dep in nodes[package]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                ahead.append(dep["pkg"])

    texts, without = {}, []
    crates = sorted((packages[i] for i in linked), key=lambda p: (p["name"], p["version"]))
    for p in (p for p in crates if p["source"]):
        name = f"{p['name']} {p['version']}"
        print(f"{name}: {p['license'] or 'see its licence file'}, {p['repository'] or 'crates.io'}")
        folder = pathlib.Path(p["manifest_path"]).parent
        files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(NAMES))
        if not files:
            without.append(name)
        for file in files:
            text = file.read_text(encoding="utf-8", errors="replace").strip()
            texts.setdefault(text, []).append(name)
    for text, names in texts.items():
        print(f"\n{'=' * 78}\n{', '.join(dict.fromkeys(names))}\n{'-' * 78}\n{text}")
    if without:
        print(f"\n{'=' * 78}\nThese ship no licence file; their licences are in the list above:")
        print(", ".join(without))


if len(sys.argv) != 2:
    sys.exit(__doc__)
main(sys.argv[1])
