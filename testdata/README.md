# Test data

Inputs for the five MVP scenarios and the reference results the engine must match.

## Sources

| File | What | Source | Licence |
|---|---|---|---|
| `source/riga_apkaimes_wgs84.geojson` | 58 Riga neighbourhoods (apkaimes), real boundaries | Riga City open data, `Apkaimes_shp_05_03_15.zip` on opendata.riga.lv, converted to WGS84 by [art-licis/riga-geojson-neighbourhoods](https://github.com/art-licis/riga-geojson-neighbourhoods) | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), © Rīgas dome (Riga City Council), [data.gov.lv dataset `rigas_apkaimes`](https://data.gov.lv/dati/eng/dataset/rigas_apkaimes). See *Attribution* below |
| `riga/addresses_vzd.csv` | 3 000 real building addresses in Riga | State Address Register, file `aw_eka.csv` of [`varis-atvertie-dati`](https://data.gov.lv/dati/eng/dataset/varis-atvertie-dati), downloaded 2026-12-14 | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), © Valsts zemes dienests (State Land Service, VZD) |
| `riga/parcels_vzd.geojson` | 590 real cadastral land parcels in central Riga | Cadastre open spatial data, file `0001000_kk_shp.zip` (Riga) of [`kadastra-informacijas-sistemas-atverti-telpiskie-dati`](https://data.gov.lv/dati/eng/dataset/kadastra-informacijas-sistemas-atverti-telpiskie-dati), export of 2026-12-12 | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), © Valsts zemes dienests (VZD) |
| `riga/apkaimes_population.csv` | Population of each neighbourhood at the start of 2026 | Official Statistics Portal, table RIG010, file `rig010_01.csv` of [`iedzivotaji`](https://data.gov.lv/dati/eng/dataset/iedzivotaji) (experimental statistics) | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), © Centrālā statistikas pārvalde (Central Statistical Bureau, CSP) |
| `riga/supermarkets_osm.csv` | 163 Rimi, Maxima and Lidl supermarkets in Riga | [OpenStreetMap](https://www.openstreetmap.org/copyright), Geofabrik extract [`latvia-latest.osm.pbf`](https://download.geofabrik.de/europe/latvia.html), data as of 2026-12-13T21:20:59Z | [ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/), © OpenStreetMap contributors. **Not** covered by the repository's MIT licence; see *Attribution* |
| `riga/daugava_ne10m.geojson` | Daugava centre line, clipped to Latvia | [Natural Earth](https://www.naturalearthdata.com) 10m rivers | Public domain |
| `stress/ne10m_countries_nordic_baltic.geojson` | 9 countries with complex coasts (Norway's fjords, archipelagos) | Natural Earth 10m admin 0 | Public domain |
| `stress/ne10m_places_baltic.geojson` | 33 populated places around the Baltic | Natural Earth 10m populated places | Public domain |

The raw downloads are large (about 350 MB) and are not committed. `tools/make_testdata.py RAW_DIR`
builds every file in `riga/` except the river and the neighbourhood Shapefile from them and from
`source/`. It is deterministic: fixed seed and sorted inputs, so a re-run on the same downloads
gives the same bytes. The Shapefile and its zip are rebuilt only with `--apkaimes` (fixed .dbf date
and zip timestamps): on another CPU the reprojection can differ in the last bit of a few
coordinates, and the committed files are from stage 0.

| File | Scenario | How it is made |
|---|---|---|
| `apkaimes_lks92.shp` (+ `.zip`) | 5 | The neighbourhoods as a Shapefile in LKS-92 / Latvia TM (EPSG:3059) |
| `addresses_vzd.csv` | 1 | Existing addresses (`STATUSS=EKS`, no end date) with coordinates that fall inside the neighbourhoods: 49 107 of them; 3 000 drawn with a fixed seed. Columns `id`, `kods` (the register's address code), `lat`, `lon` (the register's WGS84 coordinates) |
| `depots_synthetic.csv`, `delivery_zones_synthetic.geojson` | 1 | **Hypothetical**: 3 depot sites and their Voronoi zones clipped to Riga. Where a company puts its depots is a parameter of the scenario, not a fact to extract, so these stay made up |
| `supermarkets_osm.csv` | 2 | `shop=supermarket` with `brand` Rimi, Maxima or Lidl, nodes and buildings (centroid), inside the neighbourhoods. Columns `id`, `osm_id`, `brand`, `wkt` |
| `parcels_vzd.geojson` | 3 | Every parcel (`KKParcel`) that touches the 1 km square 506300–507300 E, 311700–312700 N, across the Daugava between Old Riga and Ķīpsala. `parcel_id` is the cadastral designation. VZD publishes in LKS-2020 / Latvia TM (EPSG:10306). PROJ has only a null transformation to LKS-92 / Latvia TM, so the coordinates are treated as LKS-92 and written unchanged as EPSG:3059. The two frames (ETRF2014 and ETRF89) actually differ by decimetres, which does not matter for test data. Scenario 3 buffers the Natural Earth 10m Daugava line, which is accurate only to hundreds of metres, so its result compares the engine with QGIS on the same input; it is not a real list of parcels within 200 m of the river. A parcel code that appears twice in the export stops the script |
| `apkaimes_population.csv` | 4 | `TOTAL`, both sexes, 2026, for codes LVRIG01–58, named as in the CSP classifier. Three names differ from the 2015 boundaries: ` (Rīga)` is dropped from Centrs, Mežciems and Salas, `Latgales apkaime` (renamed in 2023) is `Maskavas forstate`, and `Vecmīlgrāvis` is spelled `Vecmilgrāvis` as in the boundary file. All 58 join |

## Attribution

The Riga neighbourhood boundaries are published by Rīgas dome (Riga City Council) under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) on the Latvian open data portal
([rigas_apkaimes](https://data.gov.lv/dati/eng/dataset/rigas_apkaimes)). Changes made here:
the 2015 release, converted to WGS84 by a third party, was reprojected to LKS-92 / Latvia TM,
saved as a Shapefile and GeoJSON, and used to derive the delivery zones and the references
listed in this file. The neighbourhood boundaries have no administrative status.

Addresses and land parcels: © Valsts zemes dienests (State Land Service of Latvia), State Address
Register and Cadastre open data, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
Changes made here: a sample of 3 000 addresses with four of the columns; the parcels in one
square kilometre with only the cadastral designation, written as GeoJSON.

Population: © Centrālā statistikas pārvalde (Central Statistical Bureau of Latvia), table RIG010,
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Changes made here: one value per
neighbourhood, renamed to match the 2015 boundaries as described above. RIG010 is experimental
statistics, so CSP may revise the figures.

Supermarkets: © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright), available
under the [Open Database License 1.0](https://opendatacommons.org/licenses/odbl/1-0/).
`supermarkets_osm.csv` is a derived database and is licensed under the ODbL, not under the
repository's MIT licence; `supermarkets_osm.csv.license` next to it says so in
[REUSE](https://reuse.software) form. We treat the references made from it (`reference/s2_*`, buffers
and the areas outside them) as produced works under the ODbL, which carry the same attribution:
© OpenStreetMap contributors.

`testdata/` is outside every crate directory and the workspace sets `publish = false`, so none of
this data goes into a crate package. If the crates are ever published, keep it that way.

The licences above were checked on the data.gov.lv dataset pages on 2026-12-14: `rigas_apkaimes`,
`varis-atvertie-dati`, `kadastra-informacijas-sistemas-atverti-telpiskie-dati` and `iedzivotaji` are
all CC BY 4.0.

Natural Earth data is in the public domain.

## References

`tools/make_references.sh` writes `reference/`. Recorded with GDAL 3.8.4, PROJ 9.4.0, GEOS 3.12.1
and QGIS 3.34.4 (`qgis_process`, headless) on Ubuntu 24.04. The `s1`–`s4` references were
re-recorded on 2026-12-14 for the real inputs, with the same versions: Ubuntu 24.04 packages in a
`linux/amd64` Docker container, emulated on an Apple silicon Mac. The other references came out
byte for byte the same as before.

| Reference | Made with | Test |
|---|---|---|
| `s1_address_zone.csv`, `s1_zone_counts.csv` | QGIS `native:joinattributesbylocation`, `native:countpointsinpolygon` | addresses in delivery zones |
| `s2_competitor_buffers_1km_lks92.geojson`, `s2_candidates_lks92.geojson` | QGIS `native:buffer` (32 segments), `native:difference` | areas more than 1 km from competitors |
| `s3_river_buffer_200m_lks92.geojson`, `s3_parcel_ids.csv` | QGIS `native:buffer`, `native:extractbylocation` | parcels within 200 m of the river |
| `s4_apkaimes_indicator.csv` | QGIS `native:joinattributestable` | population CSV joined to boundaries |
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
