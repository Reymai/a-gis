# Using A-GIS

What the commands print, how A-GIS treats coordinates and distances, and what it writes. For
installation and a first example see the [README](../README.md).

## Commands

Run from the root of this repository, with its test data:

```sh
agis open testdata/riga/apkaimes_lks92.zip          # id, features, CRS, bounds, what each field holds
agis inspect testdata/riga/addresses_vzd.csv        # plus means and most common values of the fields
agis inspect testdata/riga/supermarkets_osm.csv --fields brand --rows 5   # read rows
agis export testdata/riga/apkaimes_lks92.shp -o apkaimes.geojson --crs 4326
agis ops                                            # the operations of `run`
agis ops buffer                                     # one operation: parameters and an example
agis run testdata/pipelines/s2_shop_candidates.json # a pipeline of operations
agis render testdata/riga/apkaimes_lks92.zip testdata/riga/daugava_ne10m.geojson -o riga.png \
  --style '{"label": "apkaime"}' --style '{"stroke": "#3a7bd5"}' \
  --extent 1 --title "Riga"                         # PNG and SVG, legend, scale bar
agis mcp --root testdata/riga                       # the MCP server on stdin/stdout
```

For a CSV with its own column names and CRS:

```sh
agis export points.csv --x E --y N --source-crs 3059 -o points.shp
```

## Answers

Every command prints one JSON document. `open` and `inspect` never print the layer itself, only a
summary; `inspect --rows N` reads the values of up to 200 rows. In a pipeline, `"show": ["name", "area_m2"]`
on a step puts the values of those fields in the answer of `run`. The MCP server also keeps every answer
under about 2 000 tokens.
Warnings say when a CRS was assumed, when some datum
shifts are rough (`transformation` tells for each one), when coordinates look swapped or are 0,0 placeholders, or when field names were
shortened for a Shapefile. Every reprojection (`reproject`, `export` with a CRS, and steps that
bring a second layer into the CRS of the first, under `aligned`) reports its `transformation`:
the method and its accuracy in metres, or null when unknown. Errors say how to fix them.

## Coordinate systems and distances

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

## Formats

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
