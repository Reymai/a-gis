# Stack: versions and licences (checked 14.12.2026)

From crates.io. The whole dependency tree of the default build (233 crates) is permissive: MIT,
Apache-2.0, BSD, Zlib, Unicode, CC0. `deny.toml` keeps it that way in CI.

| Task | Crate | Version | Licence | Released | MSRV | Notes |
|---|---|---|---|---|---|---|
| Geometry types | `geo-types` | 0.7.21 | MIT OR Apache-2.0 | 2026-11 | 1.75 | |
| Geometry ops | `geo` | 0.34.0 | MIT OR Apache-2.0 | 2026-11 | **1.90** | Buffers and booleans via `i_overlay` 9.3; sets the workspace MSRV |
| Spatial index | `rstar` | 0.14.0 | MIT OR Apache-2.0 | 2026-11 | 1.90 | |
| Projections | `proj4rs` | 0.3.1 | MIT OR Apache-2.0 | 2026-11 | — | Feature `geo-types` (its `crs-definitions` feature only in the stage 0 probe). Geographic coordinates in **radians**. EPSG codes are `u16` |
| EPSG database | `crs-definitions` | 0.6.0 | CC0-1.0 | 2026-09 | — | proj4 strings from epsg.io. Linked without its WKT strings (4 MB); `agis-io/build.rs` keeps the names and a deflated copy of the WKT (0.2 MB) |
| Projections (option) | `proj` | 0.32.0 | MIT OR Apache-2.0 | 2026-11 | 1.88 | Wraps C PROJ (MIT) |
| GeoJSON | `geojson` | 1.0.0 | MIT OR Apache-2.0 | 2026-03 | — | First 1.0 |
| Shapefile | `shapefile` | 0.9.0 | MIT | 2026-07 | — | Does not read `.prj`: parse it ourselves |
| CSV | `csv` | 1.4.0 | Unlicense OR MIT | 2025-10 | 1.73 | |
| WKT | `wkt` | 0.15.0 | MIT OR Apache-2.0 | 2026-11 | — | |
| dBase text encodings | `dbase` (feature `encoding_rs`) | 0.8.0 | MIT | — | — | Added in stage 1: decodes `.dbf` files in legacy code pages (Latvian files often use windows-1257) |
| Zip | `zip` (only `deflate-flate2-zlib-rs`) | 9.9.0 | MIT | 2026-11 | 1.89 | Added in stage 1 for zipped Shapefiles, read in memory |
| Deflate | `flate2` (`zlib-rs` backend) | 1.1 | MIT OR Apache-2.0 | — | — | Already in the tree through `zip`; also inflates the CRS WKT table |
| Temporary files | `tempfile` | 3.27.0 | MIT OR Apache-2.0 | 2026-03 | 1.63 | dev only |
| GeoPackage etc. (stage 4) | `geozero` | 0.15.1 | MIT OR Apache-2.0 | 2025-12 | 1.85 | |
| FlatGeobuf (stage 4) | `flatgeobuf` | 7.1.1 | BSD-2-Clause AND (MIT OR Apache-2.0) | 2026-12 | 1.88 | |
| GeoParquet (stage 4) | `geoarrow` / `geoparquet` | 0.10.0 | MIT OR Apache-2.0 | 2026-11 | 1.95 | Pulls Arrow and Parquet: measure binary size first |
| Rendering | `resvg` / `usvg` | 0.51.0 | Apache-2.0 OR MIT | 2026-12 | 1.89 | |
| Rasteriser | `tiny-skia` | 0.12.0 | BSD-3-Clause | 2026-02 | — | |
| MCP | `rmcp` | 3.13.0 | Apache-2.0 | 2026-12 | 1.88 | Official SDK. Apache-2.0 only: binaries ship [NOTICE.md](../NOTICE.md) (rmcp has no NOTICE file of its own, so the licence text and copyright line go there). Built without default features: `chrono` (default) has RUSTSEC-2026-0543 |
| Tool schemas | `schemars` | 1.2 | MIT | — | — | The parameter schemas of the MCP tools; the version rmcp uses |
| Async runtime | `tokio` | 1.54 | MIT | — | — | MCP server only (stdio, blocking calls on a thread pool) |
| Base64 | `base64` | 0.23 | MIT OR Apache-2.0 | — | — | The map PNG in MCP answers |
| Map font | Noto Sans Regular | Noto 2.x | SIL OFL 1.1 | — | — | Not a crate: embedded in `agis-render` (`fonts/`), subset by `tools/subset_font.sh` to 185 KB. The OFL allows bundling in software; the licence ships in NOTICE.md |
| CLI | `clap` | 4.6.10 | MIT OR Apache-2.0 | 2026-11 | 1.85 | |
| JSON | `serde` / `serde_json` | 1.0.230 / 1.0.157 | MIT OR Apache-2.0 | 2026-12 | 1.71 | |
| Rare formats (option) | `gdal` | 0.19.0 | MIT | 2025-12 | 1.80 | Last release a year ago; C GDAL is MIT |
| Fallback geometry (option) | `geos` | 11.3.1 | MIT | 2026-09 | 1.65 | **C GEOS is LGPL-2.1**: fine as a dynamically linked option, not in the default binary |
| Allocator (musl only) | `mimalloc` | 3.7.3 | MIT | 2026 | 1.65 | Global allocator of the static Linux build; C code, so that target needs `musl-gcc`. See the table below |
| Snapshots | `insta` | 1.49.0 | Apache-2.0 | 2026-10 | 1.66 | dev only |
| Property tests | `proptest` | 1.12.0 | MIT OR Apache-2.0 | 2026-10 | 1.88 | dev only |

## Distribution (after stage 3)

Plan and reasoning: [distribution.md](distribution.md). The release binaries are built by `.github/workflows/release.yml`; the rest is not built yet.

| Channel | Tool or service | Cost | Notes |
|---|---|---|---|
| Claude Code plugin | `.claude-plugin/plugin.json`, `.mcp.json`, skill, optional subagent | Free | No top-level `bin/` (claude.ai and Cowork refuse it). Target: the Claude plugin directory, which no longer accepts standalone MCPB |
| npm | One package per platform as `optionalDependencies` (esbuild / Biome pattern) | Free | No `postinstall`: Claude Code installs plugin dependencies with `--ignore-scripts` |
| Linux | `x86_64` / `aarch64-unknown-linux-musl`, static | Free | GitHub Releases, npm, cargo. With `mimalloc`, see below |
| macOS | Homebrew formula in our own tap | Free | Unsigned; Apple Developer Program ($99/year) only later |
| Windows | SignPath Foundation | Free for OSI-licensed projects | Needs an existing release, manual approval per release, a code signing policy page; publisher on the certificate is SignPath Foundation |
| crates.io | `cargo install a-gis` | Free | Workspace is `publish = false` today |
| WASM | not planned | | Fallback only: about 1.2-2× slower, tens of ms cold start |

### Release profile and allocator (measured 30.12.2026)

Linux x86_64, 4 cores, Rust 1.97. Join: `bench_spatial_join` (1M points × 1,000 polygons), median of
5 runs. Pipeline: `agis run testdata/pipelines/s2_shop_candidates.json`, process start included.

| Build | Binary | Join | Pipeline |
|---|---|---|---|
| glibc, `z` | 9.14 MB | 0.64 s | 37 ms |
| glibc, `3` | 12.16 MB | 0.55 s | 27 ms |
| musl, `s`, musl's allocator | 9.87 MB | 4.08 s | 40 ms |
| musl, `3`, musl's allocator | 12.30 MB | 4.02 s | 39 ms |
| **musl, `z`, `mimalloc` (ships)** | **9.41 MB** | **0.55 s** | **43 ms** |
| musl, `z`, `mimalloc`, geometry crates at `3` | 10.38 MB | 0.42 s | 36 ms |

The allocator decides the join, not the optimisation level. `opt-level = 3` breaks the 10 MB limit,
and optimising only the geometry crates leaves 1% of headroom, so `z` stays.
