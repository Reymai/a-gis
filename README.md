# A-GIS

A lightweight headless GIS engine in Rust for AI agents: one small binary with an MCP server and a
CLI. The agent reads geodata, runs spatial analysis and draws a map image, without QGIS running.

**Status: stage 3** (maps and MCP). The engine opens, inspects and converts GeoJSON, CSV and
Shapefiles (also zipped), reprojects between EPSG codes, runs 22 spatial operations in pipelines,
and draws maps to PNG and SVG. `agis mcp` serves the same commands to agents as six MCP tools.
In the agent exam, Claude Code solved all five scenarios of the spec with only these tools
([docs/agent-exam.md](docs/agent-exam.md)).

## With Claude Code

```sh
cargo build --release -p agis-cli
claude mcp add agis -- "$PWD/target/release/agis" mcp --root /path/to/your/data
```

A plugin with this server, a GIS method skill and an auditor agent is in [plugin/](plugin/README.md).
It can be installed once the npm packages are published
([docs/distribution.md](docs/distribution.md)).

The server reads and writes files only inside `--root`, which is required: point it at a data
folder, never your home folder. The agent gets six tools: `open`, `inspect`, `run`, `render`, `export` and `ops`. Answers are short
JSON summaries (at most about 2 000 tokens); `render` also returns the map as an image, so the
agent can look at its result.

## Usage

```sh
agis open testdata/riga/apkaimes_lks92.zip          # id, features, CRS, bounds, what each field holds
agis inspect testdata/riga/addresses_vzd.csv        # plus means and most common values of the fields
agis inspect testdata/riga/supermarkets_osm.csv --fields brand,wkt --rows 5   # read rows
agis export testdata/riga/apkaimes_lks92.shp -o apkaimes.geojson --crs 4326
agis export points.csv --x E --y N --source-crs 3059 -o points.shp
agis ops                                            # the operations of `run`
agis run testdata/pipelines/s2_shop_candidates.json # a pipeline of operations
agis render joined.geojson river.geojson -o map.png \
  --style '{"color_by": "population", "label": "apkaime"}' --style '{"stroke": "#3a7bd5"}' \
  --extent 1 --title "Population"                   # PNG and SVG, legend, scale bar
agis mcp --root data/                               # the MCP server on stdin/stdout
```

Every command prints one JSON document. `open` and `inspect` never print the layer itself, only a
summary that stays under about 2 000 tokens; `inspect --rows N` reads the values of up to 200 rows.
Warnings say when a CRS was assumed, when a datum shift
is approximate, when coordinates look swapped or are 0,0 placeholders, or when field names were
shortened for a Shapefile. Every reprojection (`reproject`, `export` with a CRS, and steps that
bring a second layer into the CRS of the first, under `aligned`) reports its `transformation`:
the method and its accuracy in metres, or null when unknown. Errors say how to fix them.

A straight edge between two vertices is a curve in another CRS, so operations add vertices to long
edges that would otherwise move by over 0.1 m, and report them under `edges`. `export` and maps move
only the vertices, as GDAL and QGIS do; `export` warns when an edge moves by a metre or more.
To compare such a file with its source, `reproject` it back with `"densify": false` first.

Distances are in metres for layers in degrees too: `buffer`, `distance`, `nearest` and
`within_distance` work on the WGS84 ellipsoid, across the antimeridian and around the poles. In a
projected CRS they are planar, in its units.

The built-in EPSG set includes LKS-2020 (EPSG:10305/10306, in force in Latvia since 1 October 2026).
Between LKS-92 and LKS-2020 A-GIS applies a null shift and says so: the two differ by about
0.07–0.15 m, and the NTv2 grid that corrects this is not shipped.

| | Read | Write |
|---|---|---|
| GeoJSON | `crs` member (legacy) or WGS84 | RFC 7946 rings; legacy `crs` member, with a warning, when not WGS84 |
| CSV | `lon`/`lat`, `x`/`y` or a WKT column; or a table without geometry; the CRS from a `.prj` beside it | points as two columns, other geometry as WKT; a `.prj` beside it |
| Shapefile | `.prj` (OGC or ESRI WKT), `.cpg` encoding, `.zip` | `.shp .shx .dbf .prj .cpg`, UTF-8 |

Coordinates are always written x, y (easting, northing or longitude, latitude), as GDAL and QGIS
do, even where the EPSG axis order of the CRS is the other way round (3059 is northing, easting).

Coordinates in GeoJSON and CSV are rounded to 0.1 mm (9 decimals in degrees, 4 in metres), so
the same input gives the same bytes. Where that would make a valid polygon invalid, the layer gets
more decimals and a warning. `export` never overwrites a file unless given `--overwrite`.

## Layout

| Crate | Role |
|---|---|
| `agis-core` | Layer, session and CRS model, errors |
| `agis-io` | GeoJSON, CSV (lat/lon or WKT), Shapefile; reprojection |
| `agis-ops` | Spatial operations (`buffer`, `intersect`, `spatial_join`, …) |
| `agis-render` | Maps to SVG and PNG |
| `agis-mcp` | MCP server: `open`, `inspect`, `run`, `render`, `export`, `ops` |
| `agis-cli` | The `agis` binary, same commands as the MCP server |

## Development

```sh
cargo test                          # everything, including insta snapshots of answers and maps
tools/agent_exam.sh /tmp/exam       # the agent exam through Claude Code (needs `claude`)
python3 tools/risk_check.py  # geo vs GEOS, proj4rs vs PROJ (needs GDAL Python bindings)
tools/make_references.sh            # regenerate references (needs GDAL and QGIS)
```

Test data and its sources: [testdata/README.md](testdata/README.md). Stack versions and licences:
[docs/stack.md](docs/stack.md). Stage reports: [stage 0](docs/stage-0-report.md),
[stage 1](docs/stage-1-report.md), [stage 2](docs/stage-2-report.md),
[stage 3](docs/stage-3-report.md).

## Licence

MIT, see [LICENSE](LICENSE). The binary embeds the Noto Sans font (SIL Open Font License) and
links `rmcp` (Apache-2.0): see [NOTICE.md](NOTICE.md), which ships with every binary. The test data under `testdata/` keeps the licences of its sources (CC BY 4.0, ODbL 1.0, public domain), listed in [testdata/README.md](testdata/README.md).

## Authorship

A-GIS is written by Raimonds Makars together with Claude (Anthropic): most code, tests and
documents are drafted by Claude and reviewed by a human. Commits say so with a `Co-Authored-By`
line.
