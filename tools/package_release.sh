#!/usr/bin/env bash
# Packs a built binary for a GitHub release: dist/agis-VERSION-TARGET.tar.gz (.zip on Windows)
# with the binary, a README, LICENSE, NOTICE.md and all third-party licence texts.
# Usage: tools/package_release.sh TARGET   (after `cargo build --release --target TARGET`)
set -euo pipefail

target=$1
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="agis-$version-$target"
exe=agis
case "$target" in *windows*) exe=agis.exe ;; esac
python=$(command -v python3 || command -v python)

rm -rf "dist/$name"
mkdir -p "dist/$name"
cp "target/$target/release/$exe" LICENSE NOTICE.md "dist/$name/"
cp tools/archive_readme.md "dist/$name/README.md"
cp -R licenses "dist/$name/"
"$python" tools/third_party_licenses.py "$target" > "dist/$name/THIRD-PARTY-LICENSES.txt"
# cargo does not list the standard library, but it is linked in too.
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "dist/$name/RUST-STD-COPYRIGHT.html"

cd dist
case "$target" in
  *windows*) 7z a -bso0 "$name.zip" "$name" ;;
  *) tar -czf "$name.tar.gz" "$name" ;;
esac
rm -rf "$name"
ls -l
