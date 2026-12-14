# Test data

Inputs for the five MVP scenarios and the reference results the engine must match.

## Sources

| File | What | Source | Licence |
|---|---|---|---|
| `source/riga_apkaimes_wgs84.geojson` | 58 Riga neighbourhoods (apkaimes), real boundaries | Riga City open data, `Apkaimes_shp_05_03_15.zip` on opendata.riga.lv, converted to WGS84 by [art-licis/riga-geojson-neighbourhoods](https://github.com/art-licis/riga-geojson-neighbourhoods) | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), © Rīgas dome (Riga City Council), [data.gov.lv dataset `rigas_apkaimes`](https://data.gov.lv/dati/eng/dataset/rigas_apkaimes). See *Attribution* below |
| `riga/daugava_ne10m.geojson` | Daugava centre line, clipped to Latvia | [Natural Earth](https://www.naturalearthdata.com) 10m rivers | Public domain |
| `stress/ne10m_countries_nordic_baltic.geojson` | 9 countries with complex coasts (Norway's fjords, archipelagos) | Natural Earth 10m admin 0 | Public domain |
| `stress/ne10m_places_baltic.geojson` | 33 populated places around the Baltic | Natural Earth 10m populated places | Public domain |

Everything in `riga/` except the river is **derived** from the sources by `tools/make_testdata.py` (fixed seed; the .dbf date and zip timestamps are fixed too, so a re-run gives the same bytes):

| File | Scenario | Notes |
|---|---|---|
| `apkaimes_lks92.shp` (+ `.zip`) | 5 | The neighbourhoods as a Shapefile in LKS-92 / Latvia TM (EPSG:3059) |
| `addresses_synthetic.csv` | 1 | **Synthetic**: 3 000 random points inside Riga, `lat`/`lon` columns |
| `depots_synthetic.csv`, `delivery_zones_synthetic.geojson` | 1 | **Synthetic**: 3 depots and their Voronoi zones clipped to Riga |
| `competitors_synthetic.csv` | 2 | **Synthetic**: 60 shops, geometry in a `wkt` column |
| `parcels_synthetic.geojson` | 3 | **Synthetic**: 576 parcels, a 250 m grid in LKS-92 across the Daugava in central Riga |
| `apkaimes_indicator_synthetic.csv` | 4 | **Synthetic** indicator per neighbourhood, joined by name |

Why synthetic points: the cloud environment of stage 0 could not reach data.gov.lv, Geofabrik or
opendata.riga.lv, so real addresses (VZD address register), shops (OpenStreetMap) and cadastral
parcels (VZD) are not here yet. The geometry they are tested against is real. Replace them with
real extracts when a machine with access re-runs the scripts; the references then need regenerating.

## Attribution

The Riga neighbourhood boundaries are published by Rīgas dome (Riga City Council) under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) on the Latvian open data portal
([rigas_apkaimes](https://data.gov.lv/dati/eng/dataset/rigas_apkaimes)). Changes made here:
the 2015 release, converted to WGS84 by a third party, was reprojected to LKS-92 / Latvia TM,
saved as a Shapefile and GeoJSON, and used to derive the synthetic layers and the references
listed in this file. The neighbourhood boundaries have no administrative status. Natural Earth data
is in the public domain.

## References

`tools/make_references.sh` writes `reference/`. Recorded with GDAL 3.8.4, PROJ 9.4.0, GEOS 3.12.1
and QGIS 3.34.4 (`qgis_process`, headless) on Ubuntu 24.04.

| Reference | Made with | Test |
|---|---|---|
| `s1_address_zone.csv`, `s1_zone_counts.csv` | QGIS `native:joinattributesbylocation`, `native:countpointsinpolygon` | addresses in delivery zones |
| `s2_competitor_buffers_1km_lks92.geojson`, `s2_candidates_lks92.geojson` | QGIS `native:buffer` (32 segments), `native:difference` | areas more than 1 km from competitors |
| `s3_river_buffer_200m_lks92.geojson`, `s3_parcel_ids.csv` | QGIS `native:buffer`, `native:extractbylocation` | parcels within 200 m of the river |
| `s4_apkaimes_indicator.csv` | QGIS `native:joinattributestable` | CSV joined to boundaries |
| `s5_apkaimes_wgs84.geojson` | `ogr2ogr -t_srs EPSG:4326` | Shapefile LKS-92 → GeoJSON WGS84 |
| `op_*.csv`, `op_*.geojson` | GDAL SQLite dialect (GEOS), QGIS `native:intersection` | area, length, centroid, convex hull, simplify, dissolve, intersect |

The intersect reference keeps its geometry since stage 2: `make_references.sh` used to select
from the GeoPackage with plain SQLite SQL, which dropped the geometry column. Re-running the whole
script with the versions above changes no other file.

## Pipelines and reproducibility

`pipelines/` holds the five scenarios as `agis run` pipelines (inputs relative to the pipeline
file). `determinism.json` holds digests of the GeoJSON that the CLI test
`outputs_are_byte_for_byte_reproducible` writes; CI checks them on Linux, macOS and Windows.

## Tolerances

- Coordinates: 1 mm in a metric CRS, 1e-8° in WGS84.
- Areas after overlays (intersect, difference, union, dissolve): 1e-6 relative.
- Buffers: 0.2 % of area and the same topology. Curves are approximated by segments and every
  library segments them differently; the stage 0 check measured 0.05–0.12 % between geo and GEOS.
