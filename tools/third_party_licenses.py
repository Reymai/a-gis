#!/usr/bin/env python3
"""Licence texts of every crate linked into `agis` for one target, for the release archives.

Usage: tools/third_party_licenses.py TARGET > THIRD-PARTY-LICENSES.txt

MIT, BSD and most other permissive licences ask for their text and copyright line to travel with
the binary. The texts come from the crate sources that Cargo downloaded. The few crates that ship no
licence file are all offered under MIT: they get its standard text with the authors Cargo names. A
crate without a licence file that is not under MIT stops the script: add its text by hand.
"""

import json
import pathlib
import re
import subprocess
import sys

NAMES = ("license", "licence", "copying", "copyright", "notice", "unlicense")

MIT = """Copyright (c) {holder}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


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
            if "MIT" not in re.split(r"[^A-Za-z0-9.-]+", package["license"] or ""):
                sys.exit(f"{label} ships no licence file and is not under MIT")
            missing.append(f"{label} {package['repository'] or ''}".rstrip())
            holder = ", ".join(package["authors"]) or f"the {package['name']} contributors"
            texts.setdefault(MIT.format(holder=holder), []).append(label)
        for file in files:
            text = file.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
            texts.setdefault(text, []).append(label)

    out = [f"Third-party crates in the agis binary for {target}", ""]
    if missing:
        out += ["Crates that ship no licence file of their own (the standard MIT text is given below):", *(f"  {m}" for m in missing), ""]
    for text, labels in texts.items():
        out += ["=" * 80, *dict.fromkeys(labels), "-" * 80, text, ""]
    sys.stdout.buffer.write("\n".join(out).encode("utf-8"))


main()
