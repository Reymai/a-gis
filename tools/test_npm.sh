#!/usr/bin/env bash
# Installs the npm packages of tools/build_npm.py the way Claude Code installs the plugin (from the
# lockfile, without scripts), then runs the binary through both launchers. Publishes nothing.
# Usage: tools/test_npm.sh NPM_DIR     (NPM_DIR: the OUT of tools/build_npm.py)
set -euo pipefail

packages=$(cd "$1" && pwd)
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cp -r "$root/plugin/." "$work"
cp "$packages"/*.tgz "$work"
# The files are not on the registry yet: take them from this folder. Their hashes stay checked.
# @a-gis/linux-x64/-/linux-x64-1.2.3.tgz is a-gis-linux-x64-1.2.3.tgz here.
sed -e 's#https://registry.npmjs.org/@a-gis/[^/]*/-/#file:a-gis-#' \
    "$packages/plugin-package-lock.json" > "$work/local-lock.json"
"$(command -v python3 || command -v python)" "$root/tools/pin_plugin.py" "$work/local-lock.json" "$work"
if grep -q 'registry.npmjs.org' "$work/package-lock.json"; then echo "a package is left out"; exit 1; fi
(cd "$work" && npm ci --ignore-scripts --no-audit --no-fund --cache "$work/cache")

installed=$(ls "$work/node_modules/@a-gis" | grep -vx cli)
[ "$(echo "$installed" | wc -l | tr -d ' ')" = 1 ] || { echo "expected one platform, got: $installed"; exit 1; }

"$root/tools/smoke_test.sh" "$work/node_modules/.bin/agis"

# The plugin's own launcher, on the project folder.
{
  echo '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}'
  echo '{"jsonrpc":"2.0","method":"notifications/initialized"}'
  echo '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open","arguments":{"path":"riga/apkaimes_lks92.zip"}}}'
  sleep 3
} | CLAUDE_PROJECT_DIR="$root/testdata" node "$work/server.js" > "$work/mcp.jsonl"
grep '"id":2' "$work/mcp.jsonl" | grep -v '"isError":true' | grep -q '3059' || { echo "the plugin's server did not open a file"; cat "$work/mcp.jsonl"; exit 1; }

echo "ok: @a-gis/$installed"
