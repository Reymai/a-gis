#!/usr/bin/env bash
# Rebuilds crates/agis-render/fonts/NotoSans-Regular.ttf, the font embedded in the binary:
# Noto Sans Regular (unhinted TTF, SIL Open Font License 1.1) subset to Latin, Greek, Cyrillic,
# punctuation, currency, arrows and common symbols, about 185 KB instead of 430 KB.
#
#   tools/subset_font.sh   # needs curl and Python 3 (installs fonttools in a temporary venv)
#
# Built on 2026-12-15 with fonttools 4.69.1. Both downloads are pinned to a commit and checked
# against their sha256, since the font ends up in every binary.
set -euo pipefail
font_url=https://raw.githubusercontent.com/notofonts/notofonts.github.io/0e03236297f1d4827976821753e93efc2bce365a/fonts/NotoSans/unhinted/ttf/NotoSans-Regular.ttf
font_sha256=f3961a9cde016d41a4879aecda1474d3a36d6bf54fa0e4643de029cc2248b0e8
ofl_url=https://raw.githubusercontent.com/notofonts/latin-greek-cyrillic/ffaec0a756877220dbf718ce08b8479a0be82479/OFL.txt
ofl_sha256=cee9892f9f0cc8fe882c9e9537ee6a89621d86ee7ceaf70b02e2b2b1c25c061a
repo=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -sSLf -o "$tmp/NotoSans-Regular.ttf" "$font_url"
curl -sSLf -o "$tmp/OFL.txt" "$ofl_url"
echo "$font_sha256  $tmp/NotoSans-Regular.ttf" | sha256sum -c --quiet
echo "$ofl_sha256  $tmp/OFL.txt" | sha256sum -c --quiet
cp "$tmp/OFL.txt" "$repo/crates/agis-render/fonts/OFL.txt"
python3 -m venv "$tmp/venv"
"$tmp/venv/bin/pip" -q install fonttools==4.69.1
"$tmp/venv/bin/pyftsubset" "$tmp/NotoSans-Regular.ttf" \
  --unicodes="U+0020-024F,U+0259,U+02B0-02FF,U+0300-036F,U+0370-03FF,U+0400-052F,U+1E00-1EFF,U+2000-206F,U+20A0-20CF,U+2100-214F,U+2190-21FF,U+2200-22FF,U+25A0-25FF,U+FFFD" \
  --layout-features='kern,liga,ccmp,locl,mark,mkmk' --name-IDs='*' --name-languages='*' \
  --output-file="$repo/crates/agis-render/fonts/NotoSans-Regular.ttf"
sha256sum "$repo/crates/agis-render/fonts/NotoSans-Regular.ttf"
