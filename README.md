<div align="center">

<img src="docs/assets/icon.svg" width="112" height="112" alt="">

# A-GIS

**A GIS engine for AI agents.** One small binary that reads geodata, runs spatial analysis and draws maps,<br>
as an MCP server and a command line. No QGIS, GDAL or Python needed.

[![CI](https://github.com/Reymai/a-gis/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Reymai/a-gis/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Reymai/a-gis)](https://github.com/Reymai/a-gis/releases)
[![License: MIT](https://img.shields.io/github/license/Reymai/a-gis)](LICENSE)

[Install](#install) · [Command line](#command-line) · [Operations](#what-it-can-do) · [Usage guide](docs/usage.md) · [Contributing](CONTRIBUTING.md)

</div>

## Ask a question, get a map

> We are looking for a place to open a new supermarket in Riga. Find the parts of the city that are more
> than 1 km from every existing supermarket, tell me which five neighbourhoods have the most such area,
> and make a map.

<img src="docs/assets/riga-supermarkets.png" width="760" alt="Map of Riga: the areas more than 1 km from a supermarket in orange, the five neighbourhoods with the most such area in dark orange">

> About 152 km² of Riga, half of the 304 km² covered by the neighbourhood layer, is more than 1 km in a
> straight line from every Rimi, Maxima and Lidl in your list.
>
> | Neighbourhood | Area beyond 1 km | Share of neighbourhood |
> |---|---|---|
> | Kleisti | 18.0 km² | 96% |
> | Trīsciems | 10.8 km² | 96% |
> | Mangaļsala | 8.3 km² | 100% |
> | Spilve | 8.2 km² | 85% |
> | Buļļi | 7.3 km² | 100% |
>
> **These five are not necessarily good places for a supermarket.** Ranking by area favours large, thinly
> populated neighbourhoods.

Claude Code answered this with A-GIS as its only GIS tool. The question and the answer are shortened; the map
is as the agent drew it. The areas match QGIS on the same data.

<sub>Map data: © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright) (ODbL), © Rīgas dome
([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)). Details in [testdata/README.md](testdata/README.md).</sub>

## Why A-GIS

- **Made for agents.** Six tools, short JSON answers (about 2,000 tokens at most) and errors that say how
  to fix them. The agent gets the map as an image, so it can look at its own result.
- **Says what it assumed.** A guessed coordinate system, swapped coordinates or invalid polygons come back
  as warnings, not as silently wrong numbers. Every reprojection states its method, and its accuracy when known.
- **Checked against QGIS and GDAL.** The test suite compares results with
  [references](testdata/README.md#references) made by both.
- **Repeatable.** An analysis is a JSON pipeline that you can save, review and run again.
- **Small and local.** Under 10 MB, with nothing else to install. It makes no network connections, and the
  MCP server reads and writes files only inside the folder you give it.

## Install

### 1. Get the binary

**macOS and Linux**

```sh
version=0.1.0
case "$(uname -s)" in Darwin) os=apple-darwin ;; *) os=unknown-linux-musl ;; esac
arch=$(uname -m | sed 's/arm64/aarch64/')
curl -fsSL "https://github.com/Reymai/a-gis/releases/download/v$version/agis-$version-$arch-$os.tar.gz" | tar -xz
"./agis-$version-$arch-$os/agis" --version
```

Move `agis` to a folder on your `PATH`, such as `/usr/local/bin`.

**Windows (x64)**: download the `.zip` from the [releases](https://github.com/Reymai/a-gis/releases) and
unpack it.

The binaries are not signed yet. macOS blocks the program if you download the archive with a browser, so
use `curl` as above. On Windows, SmartScreen may show a warning. To check where an archive was built:
`gh attestation verify FILE --repo Reymai/a-gis`.

**From source**, with Rust 1.90 or later:

```sh
cargo install --locked --git https://github.com/Reymai/a-gis agis-cli
```

> [!NOTE]
> **Not yet:** the npm package `@a-gis/cli` and the [Claude Code plugin](plugin/README.md) are not
> published. They will make this step unnecessary.

### 2. Connect your agent

**Claude Code**

```sh
claude mcp add agis -- /path/to/agis mcp --root /path/to/your/data
```

**Other MCP clients** start the same command over stdio. Many take this form:

```json
{
  "mcpServers": {
    "agis": {
      "command": "/path/to/agis",
      "args": ["mcp", "--root", "/path/to/your/data"]
    }
  }
}
```

A-GIS is tested with Claude Code. Point `--root` at a data folder, never at your home folder.

Then ask, for example: *"Which of these addresses are in each delivery zone? Make a map."*

## Command line

Every tool is also a command that prints JSON. This is the question from above as a pipeline. Clone the
repository for the data, and save this in its root as `gaps.json`:

```json
{
  "inputs": {
    "shops": "testdata/riga/supermarkets_osm.csv",
    "districts": "testdata/riga/apkaimes_lks92.zip"
  },
  "steps": [
    { "op": "reproject", "input": "shops", "crs": 3059, "as": "shops_m" },
    { "op": "buffer", "input": "shops_m", "distance": 1000, "dissolve": true, "as": "served" },
    { "op": "difference", "input": "districts", "overlay": "served", "as": "gaps" },
    { "op": "area", "input": "gaps", "field": "m2", "as": "gaps_m2" },
    { "op": "sort", "input": "gaps_m2", "by": "m2", "descending": true, "limit": 5, "as": "top5" }
  ],
  "outputs": { "top5": "top5.geojson" }
}
```

```sh
agis run gaps.json
agis inspect top5.geojson --fields apkaime,m2 --rows 5
agis render testdata/riga/apkaimes_lks92.zip top5.geojson -o map.png \
  --style '{"fill": "#f4f4f2"}' --style '{"fill": "#dd6127", "label": "apkaime"}' \
  --title "More than 1 km from a supermarket"
```

Add `--overwrite` to run them again. `agis ops` lists the operations, and `agis ops buffer` explains one with an example. The
[usage guide](docs/usage.md) covers the other commands, coordinate systems, distances and formats.

## What it can do

| | |
|---|---|
| **Read and write** | GeoJSON, CSV (coordinates or WKT), Shapefile; also reads zipped Shapefiles |
| **Coordinate systems** | Reprojection between EPSG codes, with the method, and the accuracy when known, in every answer |
| **Overlay** | `intersect`, `difference`, `union`, `dissolve`, `clip` |
| **Relate** | `spatial_join`, `nearest`, `distance`, `aggregate` |
| **Geometry** | `buffer`, `centroid`, `simplify`, `convex_hull`, `area`, `length`, `reproject` |
| **Tables** | `filter`, `sort`, `join_table` |
| **Create** | `points_from_table`, `bbox`, `grid` |
| **Maps** | PNG and SVG with colours by value or category, labels, a legend and a scale bar |

The MCP server offers all this as six tools: `open`, `inspect`, `run`, `render`, `export` and `ops`.

| Neighbourhoods by population | Addresses by delivery zone |
|---|---|
| ![Choropleth map of Riga by population](docs/agent-exam/s4-riga_population.png) | ![Map of 3,000 addresses in three delivery zones](docs/agent-exam/s1-zones_map.png) |

An agent drew these maps too. See the [agent exam](docs/agent-exam.md) for the prompts, the checks and
what went wrong.

<sub>Data: © Centrālā statistikas pārvalde (population), © Valsts zemes dienests (addresses), © Rīgas dome
(boundaries), all [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The delivery zones are made up.</sub>

## Limits

- No rasters, GeoPackage or PostGIS yet, and no basemap under the maps.
- Grid-based datum shifts are not included. Where one is needed, A-GIS uses a rougher shift and names it, or refuses
  (NAD27).
- The whole layer is held in memory.

What comes next is in the [roadmap](https://github.com/Reymai/a-gis/issues/16).

## Contributing

Bug reports with a small file that shows the problem help most.
[Open an issue](https://github.com/Reymai/a-gis/issues/new/choose), or read [CONTRIBUTING.md](CONTRIBUTING.md)
to build and test A-GIS. Report security problems [in private](SECURITY.md). Everyone here follows the
[code of conduct](CODE_OF_CONDUCT.md).

A-GIS is written by Raimonds Makars together with Claude (Anthropic): Claude drafts most code, tests and
documents, and a human decides what is merged. Commits say so with a `Co-Authored-By` line.

## Licence

[MIT](LICENSE). The binary also includes the Noto Sans font (OFL 1.1) and Rust crates under permissive
licences: see [NOTICE.md](NOTICE.md). The files in `testdata/` keep the licences of their sources, listed in
[testdata/README.md](testdata/README.md).
