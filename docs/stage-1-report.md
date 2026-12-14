# Stage 1 report

14 December 2026. Stage 1: the layer and session model, reading and writing GeoJSON, CSV and
Shapefile, reprojection, and the `open`, `inspect` and `export` commands of the CLI.

## Summary

Done when (from the spec): a Shapefile in a local projection converts to GeoJSON in WGS84 and
matches the `ogr2ogr` reference. It does: the 58 Riga neighbourhoods (LKS-92 → WGS84) match
`reference/s5_apkaimes_wgs84.geojson` vertex for vertex within **5 × 10⁻¹⁰ degrees** (the reference
is rounded to 9 decimals, so this is the rounding of the reference itself, about 0.05 mm). The
attributes, Latvian letters included, match too. All six reference tests of
`crates/agis-io/tests/reference.rs` pass and are no longer ignored.

| | |
|---|---|
| Release binary | 3.3 MB (was 0.5 MB empty; 6.9 MB before the CRS table was compressed, see below) |
| `agis open` on the zipped Shapefile | about 3 ms per run, cold process included |
| `agis export` of 3 000 CSV points to a Shapefile | 13 ms |
| Tests | 65 pass; the 16 tests of stages 2 and 3 stay ignored |

## What is in it

- **Layer model** (`agis-core`). `Layer` and `Feature` as in stage 0, plus a `Session` that holds
  layers by unique id, `Layer::summary` (the answer of `open`) and `Layer::inspect` (5 sample
  features and statistics per field: nulls, distinct values, min/max/mean or the most frequent
  values). Samples describe geometries (type, vertex count, bounds) instead of printing them, and
  long text is cut, so `inspect` stays under 8 KB (about 2 000 tokens) on every test layer.
- **Formats** (`agis-io`).
  - GeoJSON: reads the legacy `crs` member as GDAL writes it, otherwise WGS84. Writes rings in
    RFC 7946 orientation, one feature per line, and the legacy `crs` member for other CRSs so the
    file opens in the right place again.
  - CSV: `lon`/`lat` (and the usual variants), `x`/`y`, or a WKT column, or columns named by the
    caller; a CSV without geometry opens as a table for `join_table`. Column types are inferred per
    column; values with leading zeros (`007`) stay text. Unreadable coordinates keep the row
    without geometry and are reported with their row numbers.
  - Shapefile: from disk or from a zip, always through memory. The CRS comes from the `.prj` (root
    `AUTHORITY`, a table of ESRI names, UTM zones, or the EPSG name), the text encoding from the
    `.cpg` or the `.dbf` header. Single-part polygons and lines open as `Polygon` and `LineString`,
    as in GDAL. Writing checks that the layer has one kind of geometry and shortens field names to
    the 10 characters of dBase, and says so.
- **Reprojection** between any two codes of the built-in EPSG set with `proj4rs`; random points
  over Latvia go LKS-92 → WGS84 → LKS-92 within 1 mm, and points over Europe through Web Mercator,
  LAEA Europe and UTM zones and back within 10⁻⁸ degrees (property tests).
- **CLI**: `agis open`, `agis inspect`, `agis export`. Each prints one JSON document; errors go to
  stderr with exit code 1, the commands of later stages exit with 2. The CLI keeps no state, so a
  "layer" is a file path here; the `Session` is for the MCP server of stage 3.

## Issues closed

- **#3, zip-slip and zip bombs.** Nothing from an archive is written to disk. Entry names with
  `..`, an absolute path or a drive letter refuse the archive. Entry count, total uncompressed
  size and the compression ratio of each entry are checked from the headers before reading, and
  the sizes again while reading, since headers can lie. Plain files and their sidecars have the
  same size limit (`ReadLimits::max_bytes`, 256 MiB by default, CLI `--max-mb`), and devices or
  pipes are not opened. `export` refuses to overwrite unless asked, checks every file of a
  Shapefile before writing any, writes each file under a temporary name created exclusively, moves
  it into place with a hard link when not overwriting (so a file that appears in between is not
  replaced), removes what it created if a later file fails, refuses symbolic links, and with
  `WritePolicy::allowed_dir` (for the MCP server) stays inside one directory after resolving `..`
  and links. Each case has a test with a crafted zip or path. Files replaced with `--overwrite`
  cannot be restored if a later file of the same dataset fails.
- **#4, datum-shift warnings.** `inspect`, `open` and `export` warn when a CRS uses a
  seven-parameter shift (by `+towgs84` or by a proj4 datum name such as `potsdam` or `OSGB36`), a
  grid shift, or is one of the codes the stage 0 check measured against PROJ (DHDN 3.1 m, Krovak
  16.3 m, OSGB36 4 mm). Codes above 65 535 give an error that names the limit. The optional C PROJ
  build stays undecided, as the issue says.

## Decisions to review

- **`--source-crs` and `--crs`.** In the CLI, `--source-crs` says what CRS the data is in and
  `--crs` (on `export`) what to write it in, like `-s_srs` and `-t_srs` in `ogr2ogr`. The MCP
  tools will take `crs` for the same thing. Error messages name both.
- **Assumed CRS.** A file that does not state its CRS (a WKT column, `x`/`y` columns) gets
  EPSG:4326 when every coordinate is within ±180/±90, with a warning; otherwise no CRS, with a
  warning that says how to set it. GeoJSON without a `crs` member and CSV with `lon`/`lat` columns
  are WGS84 without a warning.
- **Rounding.** GeoJSON and CSV coordinates are rounded to 0.1 mm (9 decimals in degrees, 4 in
  metres), as the stage 0 report planned for determinism; `--precision` changes it, up to 15
  (larger values are capped with a warning). Shapefiles keep full precision.
- **CSV cells are written as they are.** Values starting with `=`, `+`, `-` or `@` are not
  escaped against spreadsheet formulas: they are data (negative numbers among them), and the output
  is meant for GIS tools. Worth knowing before opening an exported CSV in Excel.
- **`export -f shp` with another extension** writes `<name>.shp` and its sidecars, and says so in
  a warning.
- **Integers above 2^53 in a Shapefile** are stored as text with a warning: dBase numbers go
  through f64, which would change the last digits.
- **Overwriting a Shapefile** removes the sidecars the new dataset does not have (`.prj`, `.cpg`,
  spatial indexes), so the new data is not read with an old CRS.
- **`.tsv` output** is tab-separated, like `.tsv` input.
- **Shapefile export of features without geometry** is refused with a hint to filter them or use
  GeoJSON, rather than dropped silently: the `shapefile` crate cannot mix null shapes with typed
  ones.

## Binary size

`crs-definitions` carries the WKT of all 6 184 codes, 4 MB of text that was linked into the binary
as soon as `agis-io` used it. Only the names (for `inspect`) and the WKT of one code at a time (for
`.prj` files) are needed. `crates/agis-io/build.rs` now writes the names as a table and the WKT
deflated (0.2 MB), inflated on the first `.prj` written. The binary went from 6.9 MB to 3.3 MB.
Rendering and the MCP server (stage 3) still have to fit in the remaining 6.7 MB of the 10 MB
budget.

## Not done here

- GeoPackage, FlatGeobuf, GeoParquet and KML (stage 4). The error for these formats says so.
- Writing zipped Shapefiles; reading works.
- Invalid input geometries (self-intersections) are read as they are; repairing them belongs to
  stage 2 with the operations that would fail on them.
- No GDAL in this environment to time `ogr2ogr` against `agis` on the same conversion; the
  benchmark against `qgis_process` is planned for the v0.1 README.
