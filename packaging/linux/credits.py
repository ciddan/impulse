#!/usr/bin/env python3
"""Prints the licenses of every library that is part of the Linux app.

Most of them ask for their license text to come along with the program.
"""

import json
import pathlib
import subprocess
import sys

APP = "impulse-linux"
TARGET = "x86_64-unknown-linux-gnu"
NAMES = ("license", "licence", "copying", "copyright", "notice", "unlicense")

command = ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", TARGET]
metadata = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
packages = {p["id"]: p for p in metadata["packages"]}
nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}

# What the app is made of, without what only helps to build or test it.
used = set()
waiting = [i for i, p in packages.items() if p["name"] == APP]
while waiting:
    package = waiting.pop()
    if package not in used:
        used.add(package)
        for dep in nodes[package]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                waiting.append(dep["pkg"])

# Many share the very same text, which then needs to be there only once.
texts, without = {}, []
for package in sorted((packages[i] for i in used), key=lambda p: (p["name"], p["version"])):
    if package["source"] is None:
        continue  # Impulse itself
    name = f"{package['name']} {package['version']} ({package['license'] or 'see its license file'})"
    folder = pathlib.Path(package["manifest_path"]).parent
    files = {f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(NAMES)}
    if package["license_file"]:
        files.add(folder / package["license_file"])
    for file in sorted(files):
        text = file.read_text(encoding="utf-8", errors="replace").strip()
        texts.setdefault(text, {})[name] = True
    if not files:
        without.append(f"{name}: {', '.join(package['authors'])} {package['repository'] or ''}".rstrip())

print("Impulse for Linux includes these libraries. Thank you to everyone who made them.")
for text, names in texts.items():
    print("\n" + "=" * 80 + "\n")
    print("\n".join(names) + "\n\n" + "-" * 80 + "\n")
    print(text)
if without:
    print("\n" + "=" * 80 + "\n")
    print("These name their license, but don't come with its text:\n")
    print("\n".join(without))
print(f"{len(used)} packages, {len(texts)} texts, {len(without)} without one", file=sys.stderr)
