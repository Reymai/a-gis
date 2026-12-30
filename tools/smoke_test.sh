#!/usr/bin/env bash
# Checks that a built `agis` starts and works: version, reading, a pipeline, drawing, the
# MCP server.
# Usage: tools/smoke_test.sh path/to/agis
set -euo pipefail

agis=$1
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

got=$("$agis" --version)
[ "$got" = "agis $version" ] || { echo "expected 'agis $version', got '$got'"; exit 1; }

"$agis" open "$root/testdata/riga/apkaimes_lks92.zip" > "$work/open.json"
grep -q '3059' "$work/open.json"

"$agis" run "$root/testdata/pipelines/s2_shop_candidates.json" > "$work/run.json"
grep -q 'large_candidates' "$work/run.json"

"$agis" render "$root/testdata/riga/apkaimes_lks92.zip" -o "$work/map.png" > /dev/null
test -s "$work/map.png"

# The server answers on standard output and stops when standard input closes.
{
  echo '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}'
  echo '{"jsonrpc":"2.0","method":"notifications/initialized"}'
  echo '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
  sleep 2
} | "$agis" mcp --root "$root/testdata" > "$work/mcp.jsonl"
for tool in open inspect run render export ops; do
  grep -q "\"name\":\"$tool\"" "$work/mcp.jsonl" || { echo "MCP tool $tool is missing"; exit 1; }
done

echo "ok: $got"
