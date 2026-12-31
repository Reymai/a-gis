#!/usr/bin/env python3
"""Makes the npm packages from the release archives, and the lockfile of the plugin.

Usage: tools/build_npm.py DIST OUT

DIST holds the five archives of tools/package_release.sh. OUT gets one .tgz per platform
(@a-gis/linux-x64, ...), a-gis-cli-VERSION.tgz with the launcher, and plugin-package-lock.json, which
pins exactly these files: publish them as they are (`npm publish FILE.tgz`), never packed again.
"""

import base64
import hashlib
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
REGISTRY = "https://registry.npmjs.org"
# Not `a-gis`: npm refuses new names that differ from an existing one (`agis`) only in punctuation.
MAIN = "@a-gis/cli"
# npm name -> (Rust target, os, cpu)
PLATFORMS = {
    "darwin-arm64": ("aarch64-apple-darwin", "darwin", "arm64"),
    "darwin-x64": ("x86_64-apple-darwin", "darwin", "x64"),
    "linux-arm64": ("aarch64-unknown-linux-musl", "linux", "arm64"),
    "linux-x64": ("x86_64-unknown-linux-musl", "linux", "x64"),
    "win32-x64": ("x86_64-pc-windows-msvc", "win32", "x64"),
}


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def pack(folder, out):
    """`npm pack`; returns the .tgz."""
    npm = shutil.which("npm") or sys.exit("npm is not on the PATH")
    answer = subprocess.run([npm, "pack", "--json", "--ignore-scripts", "--pack-destination", out],
                            cwd=folder, check=True, capture_output=True, encoding="utf-8").stdout
    return out / json.loads(answer)[0]["filename"].replace("@", "").replace("/", "-")


def locked(name, tgz, manifest):
    digest = base64.b64encode(hashlib.sha512(tgz.read_bytes()).digest()).decode()
    entry = {
        "version": manifest["version"],
        "resolved": f"{REGISTRY}/{name}/-/{name.split('/')[-1]}-{manifest['version']}.tgz",
        "integrity": f"sha512-{digest}",
        "license": manifest["license"],
    }
    for key in ("cpu", "os", "bin", "engines", "optionalDependencies"):
        if key in manifest:
            entry[key] = manifest[key]
    if "os" in manifest:
        entry["optional"] = True
    return entry


def main():
    dist, out = (pathlib.Path(a).resolve() for a in sys.argv[1:3])
    out.mkdir(parents=True, exist_ok=True)
    version = re.search(r'^version = "(.*)"', (ROOT / "Cargo.toml").read_text(), re.M).group(1)

    plugin = json.loads((ROOT / "plugin/package.json").read_text())

    common = {
        "version": version,
        "license": "MIT",
        "homepage": "https://github.com/Reymai/a-gis",
        "repository": {"type": "git", "url": "git+https://github.com/Reymai/a-gis.git"},
    }
    packages = {}
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        for platform, (target, system, cpu) in PLATFORMS.items():
            stem = f"agis-{version}-{target}"
            if system == "win32":
                with zipfile.ZipFile(dist / f"{stem}.zip") as archive:
                    archive.extractall(tmp)
            else:
                with tarfile.open(dist / f"{stem}.tar.gz") as archive:
                    archive.extractall(tmp, filter="data")
            folder = tmp / stem
            binary = folder / ("agis.exe" if system == "win32" else "agis")
            binary.chmod(0o755)
            name = f"@a-gis/{platform}"
            (folder / "README.md").write_text(
                f"# {name}\n\nThe native binary of [@a-gis/cli](https://www.npmjs.com/package/@a-gis/cli) for "
                f"{system} {cpu}. Install `@a-gis/cli`, not this package.\n", encoding="utf-8")
            package = {"name": name, "description": f"A-GIS binary for {system} {cpu}", **common,
                       "os": [system], "cpu": [cpu], "preferUnplugged": True,
                       "publishConfig": {"access": "public"}}
            write_json(folder / "package.json", package)
            packages[name] = locked(name, pack(folder, out), package)

        main_folder = tmp / "cli"
        shutil.copytree(ROOT / "npm", main_folder)
        shutil.copy(ROOT / "LICENSE", main_folder)
        package = {
            "name": MAIN,
            "description": "Headless GIS engine for AI agents: MCP server and CLI",
            **common,
            "keywords": ["gis", "mcp", "geojson", "shapefile", "map", "agent"],
            "main": "index.js",
            "bin": {"agis": "cli.js"},
            "publishConfig": {"access": "public"},
            "engines": {"node": ">=18"},
            "optionalDependencies": {name: version for name in sorted(packages)},
        }
        write_json(main_folder / "package.json", package)
        packages[MAIN] = locked(MAIN, pack(main_folder, out), package)

    # plugin/ itself still names the last published version: tools/pin_plugin.py moves it.
    root = {"name": plugin["name"], "version": version, "license": plugin["license"],
            "dependencies": {MAIN: version}}
    write_json(out / "plugin-package-lock.json", {
        "name": plugin["name"],
        "version": version,
        "lockfileVersion": 3,
        "requires": True,
        "packages": {"": root, **{f"node_modules/{n}": packages[n] for n in sorted(packages)}},
    })
    print("\n".join(sorted(p.name for p in out.iterdir())))


main()
