# Stage 0 report

14 December 2026. `tools/risk_check.py` reproduces every number below; the full tables are in
[risk-check-results.md](risk-check-results.md).

## Summary

Neither technical risk from the spec showed up strongly enough to change the stack. `geo` 0.34
ran every buffer and boolean operation without a single invalid geometry or panic and matched GEOS
within 0.1 % of area. `proj4rs` matched PROJ within a micrometre on every projection without a
datum shift and on three-parameter shifts. It only differs on seven-parameter datum shifts: up to
3.1 m for the German DHDN. That does not matter for Latvia: LKS-92 has no datum shift.

## Risk 1: buffers and boolean operations in `geo`

Tested on the 58 real Riga neighbourhoods in LKS-92 and on 9 Natural Earth countries with complex
coasts (Norway's fjords, the Finnish, Swedish, Greek and Croatian archipelagos) in EPSG:3035. Every
operation was repeated in GEOS 3.12, the engine inside QGIS and PostGIS.

| Check | Result |
|---|---|
| Buffers of polygons (±), a line, and points with union | 0 invalid; 0.002–0.12 % of area differs from GEOS, from different segmentation of arcs |
| Difference, intersection, union (neighbourhoods, countries, buffers) | 0 invalid; neighbourhoods match GEOS exactly (≤ 0.0001 %), countries within 0.09 % (their input is a buffer) |
| Near-coincident edges: 167 pairs of touching neighbourhoods, shifted by 1 nm, 1 µm and 1 mm | 0 panics and 0 invalid results in 1,503 operations |
| Speed | Buffers 1.5–3.5× slower than GEOS; boolean operations from 2× slower to 8× faster. Slowest: buffering the 9 countries, 0.23 s. GEOS was timed from Python, overhead included |

Conclusion: the GEOS fallback is not needed for the MVP. Keep `geo` and leave GEOS out (its C
library is also LGPL). Reference tests use a tolerance of 0.2 % of area for buffers and 1e-6 for
other overlays.

Not checked yet: invalid input geometries (self-intersections, bow-ties) that real Shapefiles
contain. That belongs to stage 2, together with the decision whether to repair input automatically.

## Risk 2: `proj4rs` accuracy

A 7×7 grid of points over the area of use of each of 18 coordinate systems, from WGS84. Two
columns: "same definition" (PROJ given the same proj4 string, i.e. implementation error) and "PROJ
best" (PROJ choosing from the EPSG database, i.e. definition error).

| What | Maximum error |
|---|---|
| LKS-92, Web Mercator, World Mercator, LAEA Europe, UTM, Poland, SWEREF99, Lambert-93, polar stereographic, NZTM, Australia, New York in US feet | 1 µm |
| Switzerland CH1903+ (three-parameter shift) | 1 µm |
| Great Britain OSGB36 (seven parameters) | 3.7 mm |
| Germany DHDN zone 3 (seven parameters) | **3.1 m**, both in implementation and against PROJ |
| Czechia/Slovakia S-JTSK, Krovak | 1 µm in implementation, but **16 m** against PROJ: `crs-definitions` carries a different shift than the one PROJ picks |

Conclusion: for Latvia and every system based on ETRS89/WGS84 the accuracy is exact. Old national
datums with seven-parameter shifts do differ, but by the same order of magnitude as the accuracy
of seven-parameter shifts themselves against official grids (a metre or more; no grids were used
in this check). A build option with `proj` is only needed for survey-grade work in such systems.
It is not part of the MVP; `inspect` and `reproject` will warn when a system has a
seven-parameter datum shift.

API details to handle in stage 1: `proj4rs` takes geographic coordinates in radians, and EPSG
codes only up to 65,535.

## Other findings

- **Determinism.** `geo` calls `i_overlay` in `MathMode::Float`; per the `i_overlay` docs, only
  `Integer` mode is byte-identical across platforms. The "byte-identical GeoJSON" requirement may
  therefore fail between Linux, macOS and Windows. Plan: round coordinates on write (0.1 mm) and
  compare the outputs of the three OSes in CI during stage 2.
- **`shapefile` does not read `.prj`.** We parse the CRS from the `.prj` WKT ourselves, by matching
  against the WKT in `crs-definitions` or a table of common systems.
- **MSRV 1.90**, set by `geo` 0.34 and `rstar` 0.14. GeoParquet (`geoarrow` 0.10) needs 1.95.
- **Licences.** All 233 crates in the default build are permissive. `rmcp` is Apache-2.0 only:
  ship its NOTICE with binaries. The GEOS C library is LGPL, so only as a dynamic option.
- **Size.** The empty `agis` binary is 0.5 MB; CI enforces the 10 MB limit.

## Data

The stage 0 cloud environment could not reach data.gov.lv, opendata.riga.lv, Geofabrik or the
Natural Earth site. The real Riga neighbourhood boundaries therefore come from a copy on GitHub and
Natural Earth from its GitHub repository. Addresses, shops, depots, parcels and the choropleth
indicator are synthetic (fixed seed). Details: [testdata/README.md](../testdata/README.md). The Riga
neighbourhood data is CC BY 4.0 (Riga City Council); the attribution is in that README. Replacing
the synthetic data with real extracts (VZD address register, VZD cadastre, OSM) is tracked in #2.

## Next

Stage 1: layer model, reading and writing GeoJSON, CSV and Shapefile, reprojection, and the `open`,
`inspect` and `export` commands. Done when the tests in `crates/agis-io/tests/reference.rs` pass.
