# A-GIS

A lightweight headless GIS engine in Rust for AI agents: one small binary with an MCP server and a
CLI. The agent reads geodata, runs spatial analysis and draws a map image, without QGIS running.

**Status: stage 0** (setup). Nothing works yet besides `agis ops`; the tests of later stages are in
place and fail on purpose.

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
[docs/stack.md](docs/stack.md). Stage 0 findings: [docs/stage-0-report.md](docs/stage-0-report.md).

## Licence

MIT, see [LICENSE](LICENSE).

## Authorship

A-GIS is written by Raimonds Makars together with Claude (Anthropic): most code, tests and
documents are drafted by Claude and reviewed by a human. Commits say so with a `Co-Authored-By`
line.
