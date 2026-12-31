# Contributing to A-GIS

Thank you for helping. Bug reports, test data, documentation and code are all welcome.

## Report a problem

[Open an issue](https://github.com/Reymai/a-gis/issues/new/choose). For a wrong result, the most useful
things are the smallest file that shows it, the command or pipeline, and what QGIS, GDAL or PostGIS gives
for the same input. Security problems go [in private](SECURITY.md) instead.

For a new operation or format, open an issue before you write code, so that we can agree on its shape.

## Build and test

You need [Rust](https://rustup.rs). `rust-toolchain.toml` picks the version.

```sh
cargo build --release -p agis-cli    # target/release/agis
cargo test --workspace               # everything, including snapshots of answers and maps
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
```

Some checks need more than Rust:

```sh
tools/smoke_test.sh target/release/agis  # does a built binary work
tools/agent_exam.sh /tmp/exam            # five tasks through Claude Code (needs `claude`, costs money)
python3 tools/risk_check.py              # geo against GEOS, proj4rs against PROJ (needs GDAL for Python)
tools/make_references.sh                 # rebuild testdata/reference (needs GDAL and QGIS)
```

## Where things are

| Crate | Role |
|---|---|
| `agis-core` | Layer, session and CRS model, errors |
| `agis-io` | GeoJSON, CSV, Shapefile; reprojection |
| `agis-ops` | Spatial operations and pipelines |
| `agis-render` | Maps to SVG and PNG |
| `agis-mcp` | The MCP server and its six tools |
| `agis-cli` | The `agis` binary |

Design notes: [stack and licences](docs/stack.md), [distribution and releases](docs/distribution.md),
[agent exam](docs/agent-exam.md), and the reports of [stage 0](docs/stage-0-report.md),
[stage 1](docs/stage-1-report.md), [stage 2](docs/stage-2-report.md) and [stage 3](docs/stage-3-report.md).

## What a change needs

- **A test.** For an operation, compare with a reference from QGIS or GDAL, within the
  [tolerances](testdata/README.md#tolerances).
- **No silent mistakes.** If the engine has to guess, it adds a warning. An error says how to fix the input.
- **The same bytes for the same input**, on Linux, macOS and Windows.
- **Dependencies under a permissive licence.** CI checks this with `cargo deny`. The release binary has to
  stay under 10 MB.
- **Test data you may share**, with its source and licence in [testdata/README.md](testdata/README.md).
- **A line in [CHANGELOG.md](CHANGELOG.md)** if users will notice the change.

Keep a pull request to one topic and fill in the template. You may use AI tools: say so in the pull
request, and check the result yourself.

Contributions are under the [MIT licence](LICENSE) of the project.
