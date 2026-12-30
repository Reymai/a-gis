#!/usr/bin/env python3
"""Licence texts of every crate linked into `agis` for one target, for the release archives.

Usage: tools/third_party_licenses.py TARGET > THIRD-PARTY-LICENSES.txt

MIT, BSD and most other permissive licences ask for their text and copyright line to travel with
the binary. The texts come from the crate sources that Cargo downloaded; the few crates that ship
no licence file are listed with their SPDX expression and repository.
"""

import json
import pathlib
import subprocess
import sys

NAMES = ("license", "licence", "copying", "copyright", "notice", "unlicense")


def cargo(*args):
    return subprocess.run(["cargo", *args], check=True, capture_output=True, encoding="utf-8").stdout


def main():
    target = sys.argv[1]
    tree = cargo("tree", "--locked", "-p", "agis-cli", "--target", target, "-e", "normal",
                 "--prefix", "none", "--format", "{p}")
    linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                "--filter-platform", target))
    packages = [p for p in metadata["packages"]
                if p["source"] and (p["name"], "v" + p["version"]) in linked]
    if not packages:
        sys.exit("no third-party crates found: is the target name right?")

    texts = {}  # licence text -> crates that ship it
    missing = []
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        label = f"{package['name']} {package['version']} ({package['license']})"
        folder = pathlib.Path(package["manifest_path"]).parent
        files = sorted(f for f in folder.rglob("*")
                       if f.is_file() and f.suffix not in (".rs", ".c", ".h")
                       and f.name.lower().startswith(NAMES))
        if not files:
            missing.append(f"{label} {package['repository'] or ''}".rstrip())
        for file in files:
            text = file.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
            texts.setdefault(text, []).append(label)

    out = [f"Third-party crates in the agis binary for {target}", ""]
    if missing:
        out += ["Crates that ship no licence file of their own:", *(f"  {m}" for m in missing), ""]
    for text, labels in texts.items():
        out += ["=" * 80, *dict.fromkeys(labels), "-" * 80, text, ""]
    sys.stdout.buffer.write("\n".join(out).encode("utf-8"))


main()
