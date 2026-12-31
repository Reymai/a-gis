# Changelog

Changes that users will notice. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and versions follow [Semantic Versioning](https://semver.org). Before 1.0, a minor version may change commands,
tools and output.

## 0.1.0 - 2026-12-31

The first release.

- Reads and writes GeoJSON, CSV and Shapefiles, also reads zipped Shapefiles, and reprojects between EPSG
  codes. Every reprojection states its method, and its accuracy when known.
- 22 spatial operations that run in repeatable JSON pipelines. Distances are in metres for layers in
  degrees too.
- Maps in PNG and SVG, with a legend, labels and a scale bar.
- Checks of the input: invalid polygons, swapped coordinates, a missing or guessed CRS, slivers.
- `agis mcp`, an MCP server with six tools that stays inside the folder you give it.
- Binaries for Linux and macOS (x86_64 and arm64) and Windows (x86_64).
