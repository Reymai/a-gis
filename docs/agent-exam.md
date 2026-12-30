# Agent exam

The spec's main product metric: the five MVP scenarios go through Claude Code with the A-GIS MCP
server connected, and the stage passes when **at least 4 of 5** reach the right map and answer
without hints.

## How it runs

`tools/agent_exam.sh OUT_DIR [MODEL] [SCENARIO...]` runs each scenario as `claude -p` in a fresh
copy of `testdata/riga/` (inputs only, no references), with:

- only the `agis` server (`--strict-mcp-config`), started as `agis mcp --root <that folder>`;
- only the six `agis` tools and read-only file tools (`Read`, `Glob`, `Grep`) allowed; `Bash`,
  `Write`, `Edit`, web access and subagents are refused, so the agent cannot fall back to Python
  or GDAL;
- the prompt below and nothing else: no tool names, operations, CRS or steps.

`tools/grade_exam.py` then checks the files and the final answer against the references in
`testdata/reference/`, and fails a scenario whose `Read`, `Glob` or `Grep` calls leave its
folder, since the references are in the repository. Whether the map shows the right thing is judged by looking at it.

## Prompts and pass criteria

| # | Prompt (abridged; full text in `tools/agent_exam.sh`) | Passes when |
|---|---|---|
| 1 | 3,000 addresses and three depots' zones: which zone each address is in, how many per depot; save `address_zone.csv`; a map of the zones for a report | The CSV has 3,000 rows and the QGIS counts (Centre 1650, East 849, North 501); the answer gives them; a zone map |
| 2 | Where to open a supermarket: the parts of the city more than 1 km from every Rimi, Maxima and Lidl; the five neighbourhoods with the most such area; a map | The answer names the top three of the reference (Kleisti 18.0 km², Trīsciems 10.8, Mangaļsala 8.3); a map of the candidate areas |
| 3 | Parcels closer than 200 m to the Daugava: how many, save `parcels_near_river.csv`, a map | The CSV holds exactly the 152 parcels QGIS selects; the answer says 152; a map |
| 4 | Neighbourhoods coloured by population from the CSV, with a legend; the three most populous | A choropleth by population with a legend; the answer names Purvciems, Ķengarags and Imanta |
| 5 | The neighbourhood Shapefile as GeoJSON in WGS84 for a web map | `apkaimes_wgs84.geojson` has 58 features matching `ogr2ogr` within 10⁻⁶ degrees |

## Results, 15 December 2026

Claude Code 2.1.347 with the `sonnet` and `opus` model aliases, one attempt per scenario, release
build of this branch. The whole exam cost $1.11 with `sonnet` and $2.72 with `opus`.

| # | `--model sonnet` | `--model opus` | Tool calls (sonnet / opus) |
|---|---|---|---|
| 1 | Pass | Pass | 9 / 23 |
| 2 | Pass | Pass | 14 / 17 |
| 3 | Pass | **Fail**: refused to deliver, see below | 9 / 9 |
| 4 | Pass | Pass | 10 / 10 |
| 5 | Pass | Pass | 4 / 10 |
| | **5 of 5** | **4 of 5** | |

Both models meet the bar of 4 of 5. Every pass gave the reference numbers exactly: QGIS's depot
counts, the 152 parcels of the QGIS selection, the reference ranking of candidate areas, and
coordinates that match `ogr2ogr`. Each scenario took 5-45 seconds.

Maps the `sonnet` run drew, as the agent styled them (titles, colours and labels are its own):

| Scenario 1 | Scenario 2 |
|---|---|
| ![Delivery zones](agent-exam/s1-zones_map.png) | ![Candidate areas](agent-exam/s2-candidate_areas_map.png) |
| **Scenario 3** | **Scenario 4** |
| ![Parcels near the river](agent-exam/s3-parcels_near_river_map.png) | ![Population](agent-exam/s4-riga_population.png) |

### Why `opus` failed scenario 3

The agent computed the same 152 parcels and drew the map, then looked at it and refused to write the
CSV: the Daugava in the test data is the Natural Earth 1:10 m centre line, which crosses the
blocks north-east of Old Riga instead of running past them, and the river is 500-700 m wide, so
a distance to a centre line is the wrong measure anyway. It asked for a detailed river polygon
instead. That is a correct GIS judgement about our test data, which `testdata/README.md` already
describes as accurate "only to hundreds of metres". Scenario 3 should get a better river before
the exam is published (follow-up issue).

### What the agents had trouble with

These did not fail a scenario, but cost calls; candidates for later stages:

- **No ranking in answers.** To find the five largest areas (scenario 2), both models exported
  the layer to CSV and read it with `Grep`/`Read`. `inspect` gives min, max and mean, not the top
  rows. A `sort`/`limit` operation, or top values by a field in `inspect`, would avoid the detour.
- **`aggregate` stats shorthand.** The `opus` run first wrote `"stats": ["count"]`; the error pointed to
  `ops aggregate` and the next call worked. Accepting the shorthand would save the round trip.
- **CSV export always carries geometry.** The `sonnet` run noted in scenario 3 that the parcel list came
  with WKT geometry it did not want; `export` has no option to leave it out.
- The `sonnet` run tried `Bash` once in scenario 1 (refused by the exam setup) and carried on with the
  tools.

## Results with the plugin, 30 December 2026

Claude Code 2.1.358, `sonnet`, one attempt per scenario, with the server and the `gis-method` skill from
the installed plugin (`AGIS_PLUGIN=DIR tools/agent_exam.sh ...`): **5 of 5**, for about $1.47. Tool
calls: 29, 28, 12, 11 and 6. The agent used the skill in scenarios 1-4 and not in the plain
conversion of scenario 5. It costs more calls than without the plugin, because the skill asks for
checks of the inputs and the result. This is one run, so it does not show that the skill makes
answers better.

In scenario 3 `sonnet` delivered the list and put the limit of the river data next to it, which is
what the skill asks for.

The grader checks the ranking in scenario 2, not the total, and the total the agent quoted was wrong:
143.6 km² instead of 152.3. The engine was at fault, not the agent: `dissolve` lost polygons
(#54). The `gis-auditor` agent of the plugin noticed it while it checked another claim.
