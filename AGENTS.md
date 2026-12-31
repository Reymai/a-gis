# AGENTS.md

Instructions for coding agents working on this repository. To *use* A-GIS for spatial analysis,
read [plugin/skills/gis-method/SKILL.md](plugin/skills/gis-method/SKILL.md) instead.

A-GIS is a headless GIS engine in Rust: one `agis` binary with a CLI and an MCP server. Its user is
an AI agent that cannot see a wrong number, so a clear refusal or a warning beats a plausible answer.

## Commands

```sh
cargo fmt --all
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace                       # what CI runs
cargo test -p agis-ops --test pipeline some_name      # one crate, one test file, one test
cargo run -p agis-cli -- open testdata/riga/apkaimes_lks92.zip
```

Rust is pinned to 1.97 by `rust-toolchain.toml`, but the code must also compile on 1.90 (the `msrv`
job). CI also runs the tests on Linux (glibc and static musl), macOS and Windows, and checks the
speed of the spatial join, the size of the binary and the licences of dependencies.

## Where things are

The crate table is in [CONTRIBUTING.md](CONTRIBUTING.md#where-things-are). Beyond it:

- `agis-io/src/crs.rs`: EPSG codes, reprojection, datum warnings, coordinate range checks.
- `agis-ops/src/util.rs`: the CRS checks every operation shares (`on_ellipsoid`,
  `require_projected`, `align`), repair of invalid polygons, field checks, rounding of measures.
- `agis-ops/src/geodesic.rs`: distances and buffers in metres for layers in degrees.
- `agis-cli` and `agis-mcp` are thin and offer the same commands. Put logic in the crates below them.
- `testdata/reference/`: results made with GDAL and QGIS; sources and tolerances are in
  [testdata/README.md](testdata/README.md).
- `docs/stack.md`: dependencies and why. `docs/distribution.md`: binaries, npm, the plugin, releases.
- `docs/stage-*-report.md`: history. They describe the code as it was; do not update them.

## Rules for spatial code

- Coordinates are always x, y (easting, northing or longitude, latitude), whatever axis order EPSG gives.
- Know the CRS before you measure. For layers in degrees, `buffer`, `distance`, `nearest` and
  `within_distance` work in metres on the WGS84 ellipsoid. In a Mercator projection (EPSG:3857 and
  others) units are not ground metres: these four refuse it, `area` and `length` measure on the
  ellipsoid. `simplify` (`tolerance`) and `grid` (`size`) take CRS units, degrees included, and
  warn; that is on purpose. Use the helpers in `util.rs`, not a new check.
- Input rings can wind either way (Shapefile and GeoJSON differ). `geo`'s geodesic area and polygon
  booleans depend on the winding; two bugs came from that. Test both directions.
- Do not repair, assume or drop anything silently: add a warning to the answer.
- An error message says what to do next, in terms of the parameters the caller has.
- Check a new or changed operation against GDAL or QGIS, not only against our own output.
- Try the awkward inputs: empty layer, null geometry, holes, touching borders, the antimeridian,
  a polygon with a very large number of parts.

## Limits that must hold

- **Same input, same bytes**, on every OS and with any number of threads. No output may depend on
  hash order, time or unrounded results of `hypot`, `sin` and the like. `par.rs` keeps input order.
  One exception: the last bit of some pixels in a PNG differs between x86_64 and ARM.
- **MCP answers stay within 8,000 bytes** of JSON (`MAX_ANSWER_BYTES`); `render` adds the map
  image. Return a summary, never a layer.
- **The release binary stays under 10 MB** (10,485,760 bytes) on every platform. Windows is the
  closest to the limit, so a new dependency needs a good reason.
- **Dependencies are permissive only** (`deny.toml`). Add them to `[workspace.dependencies]` and to
  `docs/stack.md`. No GPL or LGPL, and no C libraries in the default build (musl's `mimalloc` is the
  one exception).
- **`unsafe` is forbidden** in the whole workspace.
- **The MCP server touches files only inside `--root`**, and nothing overwrites a file unless asked.
  Do not open a path in `agis-mcp` without that check.
- **Input is untrusted**: bad files give errors, not panics, and archives are read in memory with limits.

## Adding an operation

1. Implement it in the matching file of `agis-ops/src/ops/`, and add it to the `match` in `ops/mod.rs`.
2. Add it to `OPS` and `CATALOG` in `agis-ops/src/lib.rs`, in the same order. The catalogue is the
   documentation agents read (`agis ops`), and a test runs every example in it.
3. Test it in `tests/pipeline.rs`, and against a GDAL or QGIS result in `tests/reference.rs`.
4. Add it to the table "What it can do" in `README.md`, and update the number of operations
   in three tests: `tests/reference.rs` and `tests/pipeline.rs` of `agis-ops`, and `tests/cli.rs` of
   `agis-cli`.

## Snapshots and references

Update these only when the output is meant to change. Look at the diff, and say why in the pull request.

```sh
INSTA_UPDATE=always cargo test -p agis-mcp -p agis-render                # JSON answers and maps
AGIS_UPDATE_DETERMINISM=1 cargo test -p agis-cli outputs_are             # testdata/determinism.json
tools/make_references.sh                                                 # needs GDAL and QGIS
```

- PNG snapshots are compared on x86_64 only, so update them there. Open the new image and look at it.
- `make_references.sh` empties `testdata/reference/` first. Use the versions it was recorded with (GDAL
  3.8.4, QGIS 3.34.4), and after a failed run `git restore testdata/reference`.
- Never change a reference or a tolerance to make a test pass.
- `tools/agent_exam.sh` runs the engine through Claude Code and costs money: only when asked. Give it
  an output folder outside this repository, or the examined agent reads this file.

## Commits and pull requests

- Everything in the repository is in English: code, documents, commits, pull requests.
- Name the branch after the change (`fix-dissolve-winding`), without an agent's name in it.
- Titles say what changes for the user, in the imperative: "Keep long edges in place when reprojecting".
- The human is the author of the commit. The agent goes in a `Co-Authored-By` trailer.
- Fill in [the template](.github/pull_request_template.md), with the commands you ran and what they
  showed. One pull request does one thing.
- Fix a bug together with a test that fails without the fix.
- Merging, tagging, publishing a release and publishing to npm are for a person to decide.
- Do not bump the versions in `plugin/`: they follow npm, not `Cargo.toml` (see
  [docs/distribution.md](docs/distribution.md)).
- Do not copy or closely port code from other projects without asking: it would bring their licence.
