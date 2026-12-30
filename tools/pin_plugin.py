#!/usr/bin/env python3
"""Moves the plugin to a published version of the npm packages, or checks that it is consistent.

Usage: tools/pin_plugin.py plugin-package-lock.json [PLUGIN_DIR]    after `npm publish`
       tools/pin_plugin.py --check [PLUGIN_DIR]

Claude Code serves plugin/ from main, installs its packages only when package.json and
package-lock.json agree, and updates users only when the version changes. So the plugin stays at the
last published version while Cargo.toml moves on, and these files change together.
"""

import json
import pathlib
import re
import shutil
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def replace(path, key, value):
    text, count = re.subn(rf'("{re.escape(key)}": )"\d[^"]*"', rf'\g<1>"{value}"',
                          path.read_text(encoding="utf-8"))
    if count != 1:
        sys.exit(f"{path}: expected one version under {key!r}, found {count}")
    path.write_text(text, encoding="utf-8")


def check(plugin):
    package = json.loads((plugin / "package.json").read_text(encoding="utf-8"))
    manifest = json.loads((plugin / ".claude-plugin/plugin.json").read_text(encoding="utf-8"))
    found = {package["version"], package["dependencies"]["@a-gis/cli"], manifest["version"]}
    lock = plugin / "package-lock.json"
    if lock.exists():
        packages = json.loads(lock.read_text(encoding="utf-8"))["packages"]
        found |= {entry["version"] for entry in packages.values()}
        found.add(packages[""]["dependencies"]["@a-gis/cli"])
    if len(found) != 1:
        sys.exit(f"versions differ inside {plugin}: {sorted(found)}; use tools/pin_plugin.py")
    print(f"ok: {plugin.name} {found.pop()}, {'with' if lock.exists() else 'without'} a lockfile")


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    plugin = pathlib.Path(sys.argv[2]) if len(sys.argv) == 3 else ROOT / "plugin"
    if sys.argv[1] != "--check":
        version = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))["version"]
        replace(plugin / "package.json", "version", version)
        replace(plugin / "package.json", "@a-gis/cli", version)
        replace(plugin / ".claude-plugin/plugin.json", "version", version)
        shutil.copy(sys.argv[1], plugin / "package-lock.json")
    check(plugin)


main()
