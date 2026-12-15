# Stage 3 report

15 December 2026. Stage 3: maps in SVG and PNG, the MCP server, and the agent exam.

## Summary

Done when (from the spec): at least 4 of the 5 scenarios pass the agent exam without hints. They
do: with only the six A-GIS tools, Claude Code solved **5 of 5** with `--model sonnet` and **4 of
5** with `--model opus`, which declined scenario 3 because the test data's river line is too
coarse for a 200 m question (it is). Details, prompts and maps: [agent-exam.md](agent-exam.md).

| | |
|---|---|
| MCP tools | 6: `open`, `inspect`, `run`, `render`, `export`, `ops`; stdio |
| Largest answer | 8 000 bytes of JSON (about 2 000 tokens), enforced on every answer |
| Release binary | 8.8 MB on Linux x86_64 (4.8 MB after stage 2; limit 10 MB) |
| MCP start | `initialize` answered 4 ms after launch |
| Map of 58 polygons, 3 000 points, labels | 0.4 s for PNG and SVG |
| Tests | 131 pass, none ignored (106 after stage 2) |

## What is in it

- **Maps** (`agis-render`). One SVG generator, rasterised to PNG by `resvg`, so both files
  always show the same map. Polygons, lines and points in layer order; a choropleth by a numeric
  field (quantile or equal classes, 2-9, seven palettes) or one colour per category (Okabe-Ito,
  colour-blind safe); labels placed greedily without overlaps (largest polygons and longest lines
  first) with a white halo; a legend with the count of each class; a scale bar measured on the
  ellipsoid at the middle of the map, so it is right in Web Mercator too; title and CRS footer.
  Layers in other CRSs are reprojected into the map's; maps in degrees are stretched by
  cos(latitude) so they do not look squashed. `extent` takes a box or a layer to fit.
- **Font.** Noto Sans Regular, subset to Latin, Greek and Cyrillic (185 KB), is embedded, and
  the rasteriser gets only that font: a PNG never depends on the fonts of the machine.
- **MCP server** (`agis-mcp`, `rmcp` 3.13). One session of layers per connection. `render`
  answers with the PNG as an image the agent sees, plus a JSON summary (features drawn, classes
  and counts, labels placed and skipped, scale, paths of the PNG and SVG). Every answer passes
  through `fit`, which halves the longest list until the JSON is under 8 000 bytes and says what
  it cut. Tool descriptions and the server instructions tell the agent the order of work and to
  reproject before measuring.
- **Files stay in one folder.** The server reads and writes only inside `--root` (required), after resolving `..` and symbolic links; this also covers the read side
  that stage 2 left open. `run` takes steps only: a pipeline's `inputs` and `outputs` are refused
  over MCP with a pointer to `open` and `export`. Maps are written as `map.png`, `map-2.png` and
  so on unless `output` is given; nothing is overwritten without `overwrite`.
- **Panics (#5).** Every tool call runs on a blocking thread inside `catch_unwind`. A panic
  becomes an error that names the tool and quotes its input, the session lock is never poisoned,
  and the next call is answered. A test forces a panic and checks exactly that.
- **CLI.** `agis render FILES -o map.png [--style JSON]... [--title] [--extent BOX|N]` and
  `agis mcp --root DIR`, so one binary serves the CLI, the plugin, Homebrew and npm
  (a prerequisite of the distribution stage, #25).
- **Agent exam** (`tools/agent_exam.sh`, `tools/grade_exam.py`). Runs each scenario through
  `claude -p` with only the `agis` server and read-only file tools, then checks files and
  answers against the QGIS and GDAL references.

## Decisions

- **The map spec is one JSON shape** for MCP and CLI: `layers` (an id or `{"layer": id,
  ...style}`), `title`, `width`, `height`, `crs`, `extent`, `legend`, `scale_bar`, `background`,
  plus `output` and `overwrite` for the MCP tool. Unknown keys are errors that name the key, so
  `colour_by` is caught. The CLI builds the same spec from files and `--style`.
- **The PNG is part of the answer.** The spec wants the agent to see its map. The image in the
  answer is scaled so its longer side is at most 1,568 px (`shown` says so); the saved PNG and
  SVG keep the full size. A `width` of 600-800 is enough when the map is only a check.
- **Coordinates in the SVG have one decimal** and vertices closer than 0.5 px are dropped. The
  SVG stays small (170 KB for the 3 000 addresses and 58 polygons) and rounding hides last-bit
  differences between platforms.
- **PNG snapshots are compared on x86_64 only.** tiny-skia rasterises with SIMD code that
  differs between x86_64 and ARM in the last bit of anti-aliased pixels. On every platform the
  tests check that the same input gives the same bytes twice; on x86_64 (Linux and Windows CI)
  the PNG must also match the committed snapshot. The JSON answers are snapshotted everywhere.
- **`rmcp` without default features**: its default `chrono` feature has RUSTSEC-2026-0543 and we
  do not need it.
- **Licences.** `rmcp` is Apache-2.0 and ships no NOTICE file; [NOTICE.md](../NOTICE.md) and
  `licenses/` carry its licence text and the font's OFL, and must ship with every binary
  (packaging, #21).

## Fixes after review

Two reviews (security and code) found no way out of `--root` and no injection. Everything they
did find is fixed in this PR:

- `fit` measures the answer with its `truncated` note, so an answer just under the limit keeps
  its content instead of falling back to the "too large" note.
- A choropleth field with a few values that are not numbers ("n/a") stays a choropleth: those
  features are "no data" and `warnings` says how many. Text that reads as a number (codes such
  as "1001") is a category unless a numeric `method` is asked for.
- Categories of fractional numbers use the exact value; only map labels are rounded.
- Labels of the layer drawn on top are placed first (points over the polygons under them).
- `export` refuses to replace a file opened in the session (a Shapefile set included), even with
  `overwrite`.
- `agis mcp` requires `--root`, so a server started from the home folder never gets all of it.
- Error texts are capped like answers; a call waits at most 60 s for an earlier call that still
  holds the session, then says it is busy. A call the client gave up on still runs to its end;
  real cancellation is left for the cloud stage (#14).
- Legend lines are cut with "…" to fit the legend; characters the font lacks are named in
  `warnings`; NaN or infinite coordinates get an error naming the feature.
- `tools/subset_font.sh` pins both downloads to a commit and checks their sha256.
- `tools/grade_exam.py`: fails a scenario whose `Read`, `Glob` or `Grep` leaves its folder (the
  references are in the repository), matches whole numbers ("152" no longer matches "1520"),
  checks the 3,000 rows of s1, a legend of population classes in s4 and every vertex in s5. Both
  earlier runs grade the same under the stricter checks, and neither read outside its folder.

## Acceptance criteria of #11

| Criterion | Status |
|---|---|
| Own SVG generator, PNG through `resvg` / `tiny-skia`; one pipeline gives both | Done |
| Styles, labels and a legend; choropleth by a field | Done |
| Font embedded in the binary | Done (Noto Sans, OFL) |
| `agis render <layers> -o map.png` | Done |
| Exactly six tools matching the CLI | Done; `agis mcp` starts them |
| stdio transport (HTTP optional) | stdio done; HTTP left for the cloud stage (#14) |
| `render` returns the PNG as an image plus the SVG path | Done |
| Every answer at most ~2,000 tokens, never a whole layer | Done, enforced by `fit` and tested per tool |
| Catch panics at the tool boundary (#5) | Done, with a test |
| Ship the `rmcp` NOTICE with binaries | NOTICE.md and `licenses/` added; packaging them is #21 |
| Agent exam: at least 4 of 5 | 5 of 5 (`sonnet`), 4 of 5 (`opus`) |
| Snapshot tests (`insta`) for JSON answers and PNG maps; byte-identical PNG | Done (PNG snapshot on x86_64, see above) |
| Test on the size of every tool response | Done |
| Binary without GDAL under 10 MB | 8.8 MB |
| Release v0.1 is tagged | After this PR is merged, with the owner's go-ahead |

## Not done, and follow-ups

- **Tag v0.1** after the merge. The launch itself (README with a benchmark, posts) is #12.
- **Binary size headroom is 1.2 MB.** The distribution plan wants to try `opt-level = 3` for
  speed (#21), which will grow the binary; measure both before choosing. The biggest new parts
  are text shaping (`harfrust`, `skrifa`, about 0.6 MB), the MCP server with `tokio` and `serde`
  schemas, and unwind tables for `catch_unwind`.
- **Scenario 3 needs a better river** (a Daugava water polygon, e.g. from OpenStreetMap) before
  the exam is published; the current Natural Earth line runs through the wrong blocks.
- From the exam: a way to rank features (top N by a field) without exporting, `"stats":
  ["count"]` as shorthand in `aggregate`, and an `export` without geometry for plain tables.
- HTTP transport and a remote server belong to the cloud stage (#14).
