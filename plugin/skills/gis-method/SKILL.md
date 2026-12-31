---
name: gis-method
description: Method for spatial analysis and maps with the A-GIS tools (open, inspect, run, render, export). Use for any task with geodata or places - GeoJSON, Shapefile, CSV with coordinates, distances, buffers, areas, zones, spatial joins, nearest, reprojection, choropleths and other maps.
---

# GIS method

Mistakes in spatial work are silent: nothing fails, the answer is just wrong. Work through these
steps; keep it short for a simple conversion, and do not skip step 1.

## 1. Know the data before you compute

`open` every file and read the whole answer, warnings included. For each layer, settle:

- **CRS.** Where does it come from: the file, or an assumption? A wrong CRS is fixed by opening the
  file again with the right `crs`. `reproject` is for moving correct data into another CRS; using it
  to repair a wrong label makes things worse.
- **Place.** Do the bounds fall where the data should be? Latitude and longitude swapped, points at
  0,0 and metres labelled as degrees all show here.
- **Geometry and counts.** Points, lines or polygons? How many features, and how many are null or
  invalid?
- **Fields.** `inspect` the layers you will join or map: key values, units, nulls. Keys such as codes
  may differ in type, padding or spelling between files.

If something decisive is unknown, such as the CRS of a CSV with bare x and y, ask. Do not guess.

## 2. Choose a CRS for measuring

- For a place such as a city or a country, use a projected CRS in metres that fits it: the national
  grid, or the UTM zone. For data across zones or the world, stay in degrees: `buffer`, `distance`,
  `nearest` and `within_distance` then work in metres on the ellipsoid and say so under `measure`.
- Give distances in metres. Never pass degrees, and never convert metres to degrees by a factor.
- Never measure in Web Mercator (EPSG:3857). Away from the equator its metres are stretched: 1.8
  times in length at 57° N.
- Bring all layers of an analysis into the same CRS.
- Read `transformation` in the answers. A datum shift with an accuracy of 1 m is fine for a city map
  and not for cadastral work: say so when it matters.

## 3. Check that the data can answer the question

Compare the scale of the layers with the distance asked about. A river from a 1:10,000,000 map is off
by hundreds of metres, so "within 200 m of the river" means little with it. The same goes for a centre
line standing for something wide, points standing for large areas, and old data beside new.

Do the work anyway if it is useful, save what was asked for, and put the limit next to the result. Do
not refuse, and do not hide it.

## 4. Compute in small steps

- `ops NAME` gives the parameters and an example. Look there instead of guessing.
- Decide what happens at the edges: does touching count, can a feature fall in two zones, what about
  features that match nothing? Choose `predicate` and `keep_unmatched` on purpose.
- Any step takes `show`: the fields whose values you want in the answer. Put steps that follow from
  each other in one `run`, with `show` on the results and on the checks of section 5.
- For "the five largest", use `sort` with `limit` and `show`; for more rows, `inspect` with `rows`.
- To count or sum over overlapping zones or buffers, dissolve them first, or things count twice.
- Rates and densities, not raw totals, belong in a choropleth of areas of different size.

## 5. Check the result

- Do counts add up? Matched plus unmatched equals the input; the parts of an area sum to the whole.
- Is the size plausible? Compare with something known, such as the area of the city.
- Read warnings about slivers, invalid geometries and dropped features.
- `render` the result over its context and look at the image: right place, right shape, nothing
  missing, legend and labels readable.

If a check fails, find the cause. Do not adjust numbers.

## 6. Answer so that it can be repeated

Lead with the answer in the user's terms, rounded to what the data supports: "18.0 km²", not
"17996423.8 m²". Then, briefly:

- what limits it: CRS, scale, assumptions, features left out;
- the files you saved;
- for an analysis (not for a plain conversion), the pipeline: one JSON with the `inputs`, all the
  `steps` you kept and the `outputs`. The user can save it in the data folder as `pipeline.json` and
  run it again with `npx @a-gis/cli@VERSION run pipeline.json --overwrite`, where VERSION is
  `engine.agis` from an answer of `run` (leave `@VERSION` out if no answer had it).
  Without `--overwrite` it stops when the output files exist.

```json
{
  "inputs": {"shops": "shops.csv", "districts": "districts.shp"},
  "steps": [
    {"op": "reproject", "input": "shops", "crs": 3059, "as": "shops_m"},
    {"op": "buffer", "input": "shops_m", "distance": 1000, "dissolve": true, "as": "near"},
    {"op": "difference", "input": "districts", "overlay": "near", "as": "far"}
  ],
  "outputs": {"far": "far.geojson"}
}
```

An input that needed a CRS or columns is an object: `{"path": "points.csv", "crs": 3059, "x": "E",
"y": "N"}`. Put in only steps that you ran.

For work that decisions depend on, offer a review by the `gis-auditor` agent.
