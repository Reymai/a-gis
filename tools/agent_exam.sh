#!/usr/bin/env bash
# The agent exam of the spec: the five MVP scenarios through Claude Code with the A-GIS MCP
# server connected, and nothing else. Each scenario runs in a fresh copy of testdata/riga
# (without the references), with only the six `agis` tools and read-only file tools allowed,
# so the agent has to solve it with the engine; the grader fails a scenario whose Read, Glob
# or Grep calls leave its folder (the references are in the repository). The prompts give no hints about the tools.
#
#   tools/agent_exam.sh OUT_DIR [MODEL] [SCENARIO...]
#
# With AGIS_PLUGIN=DIR the server and the gis-method skill come from the installed plugin in DIR
# (its node_modules in place) instead of --mcp-config. Your own MCP servers are then visible to the
# agent too, though not allowed.
#
# Needs `claude` (Claude Code) logged in, and a release build: cargo build --release -p agis-cli.
# Writes OUT_DIR/sN/ (the folder the agent worked in, with its files and maps) and
# OUT_DIR/sN.jsonl (the transcript), then runs tools/grade_exam.py on them.
set -euo pipefail

out=${1:?usage: tools/agent_exam.sh OUT_DIR [MODEL] [SCENARIO...]}
model=${2:-sonnet}
shift $(( $# >= 2 ? 2 : $# ))
scenarios=("$@")
[[ ${#scenarios[@]} -eq 0 ]] && scenarios=(1 2 3 4 5)

repo=$(cd "$(dirname "$0")/.." && pwd)
agis="$repo/target/release/agis"
[[ -n "${AGIS_PLUGIN:-}" || -x "$agis" ]] || { echo "build first: cargo build --release -p agis-cli" >&2; exit 1; }
[[ -z "${AGIS_PLUGIN:-}" ]] || AGIS_PLUGIN=$(cd "$AGIS_PLUGIN" && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)

prompt() {
  case $1 in
    1) echo "In this folder, addresses_vzd.csv has 3,000 delivery addresses in Riga and delivery_zones_synthetic.geojson has the delivery zones of our three depots. Work out which zone each address falls in and how many addresses each depot has to serve. Save the address-to-depot assignment as address_zone.csv, and make a map of the zones that I can put in a report." ;;
    2) echo "We are looking for a place to open a new supermarket in Riga. supermarkets_osm.csv lists the existing Rimi, Maxima and Lidl stores, and apkaimes_lks92.shp the city's neighbourhoods. Find the parts of the city that are more than 1 km from every existing supermarket, tell me which five neighbourhoods have the most such area (with the area), and make a map of these candidate areas." ;;
    3) echo "parcels_vzd.geojson has land parcels in central Riga and daugava_ne10m.geojson the Daugava river. Which parcels are closer than 200 m to the river? Tell me how many there are, save their list as parcels_near_river.csv, and show them on a map." ;;
    4) echo "Make a map of Riga's neighbourhoods (apkaimes_lks92.shp) coloured by population, using the figures in apkaimes_population.csv, with a legend. Which three neighbourhoods have the most people?" ;;
    5) echo "Convert the neighbourhood Shapefile apkaimes_lks92.shp to GeoJSON in WGS84 for a web map, saved as apkaimes_wgs84.geojson." ;;
  esac
}

for n in "${scenarios[@]}"; do
  dir="$out/s$n"
  rm -rf "$dir"
  mkdir -p "$dir"
  cp "$repo"/testdata/riga/* "$dir/"
  cat > "$out/s$n.mcp.json" <<JSON
{"mcpServers": {"agis": {"command": "$agis", "args": ["mcp", "--root", "$dir"]}}}
JSON
  if [[ -n "${AGIS_PLUGIN:-}" ]]; then
    source=(--plugin-dir "$AGIS_PLUGIN")
    allowed=("mcp__plugin_a-gis_agis" "Skill(a-gis:gis-method)")
  else
    source=(--mcp-config "$out/s$n.mcp.json" --strict-mcp-config)
    allowed=("mcp__agis")
  fi
  echo "scenario $n ($model)..." >&2
  (cd "$dir" && claude -p "$(prompt "$n")" \
      --model "$model" \
      "${source[@]}" \
      --allowedTools "${allowed[@]}" "Read" "Glob" "Grep" \
      --disallowedTools "Bash" "Write" "Edit" "NotebookEdit" "WebFetch" "WebSearch" "Task" "Agent" \
      --output-format stream-json --verbose \
      > "$out/s$n.jsonl" 2> "$out/s$n.stderr") || echo "scenario $n: claude exited with $?" >&2
done

python3 "$repo/tools/grade_exam.py" "$out" "${scenarios[@]}"
