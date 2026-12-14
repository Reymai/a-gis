# Stage 2 report

14 December 2026. Stage 2: the spatial index, every MVP operation, and `run`, which chains
operations into a pipeline.

## Summary

Done when (from the spec): every reference test is green, and a spatial join of 1 000 000 points
with 1 000 polygons takes at most 5 seconds. Both hold:

- The 13 reference tests of `crates/agis-ops/tests/reference.rs` pass and are no longer ignored.
  Against QGIS and GEOS: buffers within 0.0002 % of area (symmetric difference), the candidate
  areas of scenario 2 within 0.0000 %, dissolve within 1.3 × 10⁻¹⁰ relative, simplify vertex for
  vertex, scenario 3 selects the same 42 parcels.
- The benchmark (`cargo run --release -p agis-ops --example bench_spatial_join`; 1 000 jagged
  polygons of 100 vertices, 1 000 000 random points, `within`) takes **1.2 s on 4 threads**
  and 1.7 s on one. CI runs it on every pull request with a 5 s limit.

| | |
|---|---|
| Operations | 21, as listed in the spec |
| Release binary | 4.8 MB (3.3 MB after stage 1) |
| Tests | 106 pass; the 2 tests of stage 3 stay ignored |

## What is in it

- **Index** (`agis-ops/src/index.rs`): an R-tree of feature envelopes (`rstar`), with exact
  nearest-neighbour search, and a prepared polygon (edges in horizontal bands) for fast
  point-in-polygon tests. Points use the fast path in `spatial_join` and `aggregate`. The first
  version took 13.5 s: rstar's point lookup measured exact distances to every candidate; the
  index now checks envelopes only and leaves the exact test to the prepared polygon.
- **Operations** (`agis-ops/src/ops/`): `reproject`, `buffer`, `centroid`, `simplify`,
  `convex_hull`, `area`, `length`; `intersect`, `difference`, `union`, `dissolve`, `clip`;
  `spatial_join`, `nearest`, `distance`; `filter`, `join_table`, `aggregate`;
  `points_from_table`, `bbox`, `grid`. `agis ops` lists them in under 8 KB, `agis ops <name>`
  gives the parameters and an example. Large layers are processed on all cores, keeping order.
- **`filter`** takes a small SQL-like `where`: comparisons, `AND`/`OR`/`NOT`, `IN`, `LIKE`,
  `ILIKE`, `BETWEEN`, `IS NULL`, arithmetic and a few functions. Parsing is linear, nesting and
  length are capped, and unknown fields are named with the fields that exist.
- **`simplify`** reimplements the topology-preserving simplifier of JTS/GEOS (rings never cross
  themselves or each other, holes stay inside), and gives the same vertices as GEOS 3.12.
- **Pipelines** (`agis-ops/src/pipeline.rs`, `agis run file.json`): named inputs, up to 100
  steps, named outputs. Everything is checked before the first step runs (names, duplicate
  results, output formats, existing files, two outputs to one file), outputs are written only
  after every step has succeeded and then together (all under temporary names first, then moved
  into place), an error names the step and the operation, and a failed pipeline removes the
  layers it added to the session. `testdata/pipelines/` has the five
  scenarios. The CLI and the future MCP server call the same `execute` and `run`.

## Decisions

- **Invalid polygons are repaired, not refused.** Overlays and buffers repair self-intersecting
  input with the even-odd rule (like `ST_MakeValid`) for that step and say how many features
  were repaired. A bow-tie used to lose one lobe in a union; now both lobes survive.
- **A second layer in another CRS is reprojected to the first, with a warning.** Operations that
  measure distances (`buffer`, `nearest`, `distance`, `spatial_join` with `within_distance`)
  refuse a geographic CRS and suggest a `reproject` step with a fitting code (3059 in Latvia,
  otherwise the UTM zone); `simplify` in degrees runs but warns. `area` and `length` in degrees are computed on the ellipsoid instead.
- **`spatial_join` keeps the first match by default** (`how: "first"`, as QGIS) and warns how
  many features had more; `how: "all"` gives one row per match. Unmatched features are kept
  unless `keep_unmatched` is false.
- **Field name collisions** get a `_2` suffix and a warning; nothing is overwritten silently.
- **`buffer`** uses 16 segments per quarter circle by default (QGIS defaults to 5, the
  references use 32; at 16 the area differs from a true circle by under 0.2 %).
- **`dissolve`** adds `count`, the number of features merged into each result.
- **Limits**: 5 000 000 features per result, 1 000 000 grid cells, 100 steps, 1 MiB pipelines,
  buffer distances and tolerances under 10⁸ m, `k` up to 100. Each refusal says which limit and
  how to stay under it.

## Tests

- Reference tests against QGIS 3.34 / GEOS 3.12 (above). One reference had lost its geometry
  through a wrong query in `tools/make_references.sh`; it is fixed and re-recorded, and
  re-running the script changes nothing else.
- Property tests (`agis-ops/tests/properties.rs`, random star polygons): an intersection is no
  larger than either input and intersection + difference = input; a zero buffer returns the
  input; LKS-92 → WGS84 → LKS-92 within 1 mm; simplify drops vertices only within the tolerance
  (twice the tolerance next to the ring's start point, which GEOS also allows itself to drop);
  point-in-polygon agrees with `geo`; `filter` never panics on any text.
- Pipeline tests: every catalogue example runs; 28 kinds of mistakes give an error that says
  what is wrong and how to fix it; limits stop runaway steps; dropped, renamed and repaired data
  is reported.
- **Determinism**: a pipeline using every kind of geometry work writes 11 GeoJSON files (rounded
  to 0.1 mm as in stage 1). Two runs must give the same bytes, and the bytes must match
  `testdata/determinism.json`, which the CI test job checks on Linux, macOS and Windows. Debug
  and release builds give the same bytes here. Measured lengths, distances and areas are rounded
  to 4 decimals (0.1 mm, 0.0001 m²): unrounded, `hypot` gave different last bits on the CI
  runner's glibc than on the development machine.

## Not done / open

- Test data is still synthetic for addresses, shops and parcels; PR #17 replaces it with real
  extracts. This branch will be rebased on it once it is merged.
- The MCP tool `run` comes with the server in stage 3; it calls the same `agis_ops::run`.
