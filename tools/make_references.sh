#!/usr/bin/env bash
# Builds reference results in testdata/reference with GDAL (ogr2ogr) and QGIS (qgis_process).
# Recorded with GDAL 3.8.4 / PROJ 9.4.0 / GEOS 3.12.1 and QGIS 3.34.4 on Ubuntu 24.04.
# The engine must match these within the tolerances in testdata/README.md.
set -euo pipefail
cd "$(dirname "$0")/../testdata"
export QT_QPA_PLATFORM=offscreen
R=reference; T=$(mktemp -d); trap 'rm -rf "$T"' EXIT; mkdir -p "$R"; rm -f "$R"/*
q() { qgis_process run "$@" > /dev/null 2>"$T/qgis.log" || { cat "$T/qgis.log"; exit 1; }; }
gj() { ogr2ogr -f GeoJSON -lco RFC7946=NO -lco COORDINATE_PRECISION=4 -lco WRITE_NAME=NO "$@"; }  # metric, 0.1 mm
gj84() { ogr2ogr -f GeoJSON -lco RFC7946=YES -lco COORDINATE_PRECISION=9 -lco WRITE_NAME=NO "$@"; } # ~0.1 mm

# Shared intermediate inputs (not committed)
ogr2ogr -f GPKG "$T/addr.gpkg" riga/addresses_synthetic.csv -oo X_POSSIBLE_NAMES=lon -oo Y_POSSIBLE_NAMES=lat -oo KEEP_GEOM_COLUMNS=NO -a_srs EPSG:4326 -nln addr
ogr2ogr -f GPKG "$T/comp.gpkg" riga/competitors_synthetic.csv -oo GEOM_POSSIBLE_NAMES=wkt -oo KEEP_GEOM_COLUMNS=NO -s_srs EPSG:4326 -t_srs EPSG:3059 -nln comp
ogr2ogr -f GPKG "$T/river.gpkg" riga/daugava_ne10m.geojson -t_srs EPSG:3059 -nln river
ogr2ogr -f GPKG "$T/zones.gpkg" riga/delivery_zones_synthetic.geojson -nln zones

# Scenario 5: Shapefile in LKS-92 -> GeoJSON WGS84 (ogr2ogr)
gj84 "$R/s5_apkaimes_wgs84.geojson" riga/apkaimes_lks92.shp -t_srs EPSG:4326

# Scenario 1: which delivery zone each address falls in, and counts per zone (QGIS)
q native:joinattributesbylocation --INPUT="$T/addr.gpkg" --JOIN="$T/zones.gpkg" --PREDICATE=5 --METHOD=1 --JOIN_FIELDS=depot --DISCARD_NONMATCHING=false --OUTPUT="$T/s1.gpkg"
ogr2ogr -f CSV "$R/s1_address_zone.csv" "$T/s1.gpkg" -sql "SELECT id, depot FROM s1 ORDER BY id"
q native:countpointsinpolygon --POLYGONS="$T/zones.gpkg" --POINTS="$T/addr.gpkg" --FIELD=n --OUTPUT="$T/s1c.gpkg"
ogr2ogr -f CSV "$R/s1_zone_counts.csv" "$T/s1c.gpkg" -sql "SELECT depot, n FROM s1c ORDER BY depot"

# Scenario 2: parts of Riga more than 1 km from any competitor (QGIS, 32 segments per quarter circle)
q native:buffer --INPUT="$T/comp.gpkg" --DISTANCE=1000 --SEGMENTS=32 --DISSOLVE=true --OUTPUT="$T/s2b.gpkg"
gj "$R/s2_competitor_buffers_1km_lks92.geojson" "$T/s2b.gpkg"
q native:difference --INPUT=riga/apkaimes_lks92.shp --OVERLAY="$T/s2b.gpkg" --OUTPUT="$T/s2.gpkg"
gj "$R/s2_candidates_lks92.geojson" "$T/s2.gpkg" -sql "SELECT * FROM s2 ORDER BY gid"

# Scenario 3: parcels within 200 m of the river (QGIS)
q native:buffer --INPUT="$T/river.gpkg" --DISTANCE=200 --SEGMENTS=32 --DISSOLVE=true --OUTPUT="$T/s3b.gpkg"
gj "$R/s3_river_buffer_200m_lks92.geojson" "$T/s3b.gpkg"
q native:extractbylocation --INPUT=riga/parcels_synthetic.geojson --PREDICATE=0 --INTERSECT="$T/s3b.gpkg" --OUTPUT="$T/s3.gpkg"
ogr2ogr -f CSV "$R/s3_parcel_ids.csv" "$T/s3.gpkg" -sql "SELECT parcel_id FROM s3 ORDER BY parcel_id"

# Scenario 4: join the CSV indicator to the neighbourhoods by name (QGIS)
q native:joinattributestable --INPUT=riga/apkaimes_lks92.shp --FIELD=apkaime --INPUT_2=riga/apkaimes_indicator_synthetic.csv --FIELD_2=apkaime --FIELDS_TO_COPY=value --METHOD=1 --OUTPUT="$T/s4.gpkg"
ogr2ogr -f CSV "$R/s4_apkaimes_indicator.csv" "$T/s4.gpkg" -sql "SELECT gid, apkaime, CAST(value AS integer) AS value FROM s4 ORDER BY gid"

# Single operations on the neighbourhoods in LKS-92 (GDAL SQLite dialect = GEOS)
A=riga/apkaimes_lks92.shp
ogr2ogr -f CSV "$R/op_area_length.csv" $A -dialect SQLite -sql "SELECT gid, round(ST_Area(geometry),4) AS area_m2, round(ST_Length(ST_Boundary(geometry)),4) AS perimeter_m FROM apkaimes_lks92 ORDER BY gid"
gj "$R/op_centroid.geojson" $A -dialect SQLite -sql "SELECT gid, ST_Centroid(geometry) AS geometry FROM apkaimes_lks92 ORDER BY gid"
gj "$R/op_convex_hull.geojson" $A -dialect SQLite -sql "SELECT gid, ST_ConvexHull(geometry) AS geometry FROM apkaimes_lks92 ORDER BY gid"
gj "$R/op_simplify_50m.geojson" $A -dialect SQLite -sql "SELECT gid, ST_SimplifyPreserveTopology(geometry, 50) AS geometry FROM apkaimes_lks92 ORDER BY gid"
gj "$R/op_dissolve_all.geojson" $A -dialect SQLite -sql "SELECT ST_Union(geometry) AS geometry FROM apkaimes_lks92"
q native:intersection --INPUT=$A --OVERLAY="$T/zones.gpkg" --OVERLAY_FIELDS_PREFIX=z_ --OUTPUT="$T/ix.gpkg"
gj "$R/op_intersect_zones_lks92.geojson" "$T/ix.gpkg" -t_srs EPSG:3059 -sql "SELECT gid, z_depot, geom FROM ix ORDER BY gid, z_depot"

ls -la "$R"
