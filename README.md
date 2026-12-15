# A-GIS

A lightweight headless GIS engine in Rust for AI agents: one small binary with an MCP server and a
CLI. The agent reads geodata, runs spatial analysis and draws a map image, without QGIS running.

**Status: stage 1** (data). The CLI opens, inspects and converts GeoJSON, CSV and Shapefiles
(also zipped) and reprojects between EPSG codes. Spatial operations (stage 2), maps and the MCP
server (stage 3) are not there yet; their tests are in place and fail on purpose.

## Usage

```sh
agis open testdata/riga/apkaimes_lks92.zip          # id, features, geometry types, CRS, bounds, fields
agis inspect testdata/riga/addresses_vzd.csv        # plus 5 sample features and field statistics
agis export testdata/riga/apkaimes_lks92.shp -o apkaimes.geojson --crs 4326
agis export points.csv --x E --y N --source-crs 3059 -o points.shp
```

Every command prints one JSON document. `open` and `inspect` never print the layer itself, only a
summary that stays under about 2 000 tokens. Warnings say when a CRS was assumed, when a datum shift
is approximate, when coordinates look swapped or are 0,0 placeholders, or when field names were
shortened for a Shapefile. Every reprojection (`reproject`, `export` with a CRS, and steps that
bring a second layer into the CRS of the first, under `aligned`) reports its `transformation`:
the method and its accuracy in metres, or null when unknown. Errors say how to fix them.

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
the same input gives the same bytes. `export` never overwrites a file unless given `--overwrite`.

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
cargo test                          # what works now
cargo test -- --ignored             # reference tests of later stages (fail until done)
python3 tools/risk_check.py  # geo vs GEOS, proj4rs vs PROJ (needs GDAL Python bindings)
tools/make_references.sh            # regenerate references (needs GDAL and QGIS)
```

Test data and its sources: [testdata/README.md](testdata/README.md). Stack versions and licences:
[docs/stack.md](docs/stack.md). Stage reports: [stage 0](docs/stage-0-report.md),
[stage 1](docs/stage-1-report.md).

## Licence

MIT, see [LICENSE](LICENSE). The test data under `testdata/` keeps the licences of its sources (CC BY 4.0, ODbL 1.0, public domain), listed in [testdata/README.md](testdata/README.md).

## Authorship

A-GIS is written by Raimonds Makars together with Claude (Anthropic): most code, tests and
documents are drafted by Claude and reviewed by a human. Commits say so with a `Co-Authored-By`
line.
