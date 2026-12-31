//! A-GIS spatial operations and the pipelines of `run`.
//!
//! Every operation of the MVP is listed in [`OPS`] and described in [`catalog`], which
//! `agis ops` and the MCP `ops` tool print. [`pipeline::run`] executes a chain of operations
//! on the layers of a session.

mod coverage;
pub mod expr;
mod geodesic;
mod index;
mod mask;
pub mod ops;
mod par;
pub mod pipeline;
mod simplify;
mod util;

pub use ops::{Layers, Limits, Output, execute};
pub use pipeline::FileAccess;
pub use pipeline::{RunOptions, run};

use serde_json::{Value, json};

/// Operations of the MVP, as named in the spec.
pub const OPS: &[&str] = &[
    "reproject",
    "buffer",
    "centroid",
    "simplify",
    "convex_hull",
    "area",
    "length",
    "intersect",
    "difference",
    "union",
    "dissolve",
    "clip",
    "spatial_join",
    "nearest",
    "distance",
    "filter",
    "sort",
    "join_table",
    "aggregate",
    "points_from_table",
    "bbox",
    "grid",
];

/// What an operation does, its parameters and an example step.
pub struct OpDoc {
    pub name: &'static str,
    pub does: &'static str,
    /// (parameter, description); `input` and `as` are common to all but `grid`.
    pub params: &'static [(&'static str, &'static str)],
    /// A step using the layers of the example pipeline (see `catalog_inputs`).
    pub example: &'static str,
}

const INPUT: (&str, &str) = ("input", "layer to work on (required)");

/// What the overlays say about the slivers they make (see `ops::overlay::report_slivers`).
macro_rules! sliver_note {
    () => {
        " Thin, narrow pieces and holes it makes (slivers, usually from borders that almost match) are reported in `slivers`, not removed; in a geographic CRS the test works in degrees and is only rough."
    };
}

const SLIVERS: &str = sliver_note!();

/// Descriptions of every operation, in the order of [`OPS`].
pub const CATALOG: &[OpDoc] = &[
    OpDoc {
        name: "reproject",
        does: "Moves a layer into another CRS. The answer's `transformation` gives the method (projection only, null datum shift, Helmert, unsupported grid) and its accuracy in metres (null when unknown). A straight edge becomes a curve in another CRS, so vertices are added to long edges that would move by over 0.1 m; `edges` gives their number and the largest shift this avoided.",
        params: &[
            INPUT,
            ("crs", "EPSG code to reproject into (required)"),
            (
                "densify",
                "add those vertices (default true); false moves only the existing vertices, for a layer whose edges are straight in the new CRS, such as a file `export` wrote in another CRS",
            ),
        ],
        example: r#"{"op": "reproject", "input": "addresses_wgs84", "crs": 3059, "as": "addresses_m"}"#,
    },
    OpDoc {
        name: "buffer",
        does: "Area within a distance of each feature. In a layer in degrees the distance is in metres on the ground, anywhere on Earth. Not for Web Mercator (EPSG:3857).",
        params: &[
            INPUT,
            (
                "distance",
                "in CRS units, or metres for degrees; negative shrinks polygons (required)",
            ),
            ("segments", "segments per quarter circle, 1-90 (default 16)"),
            (
                "dissolve",
                "merge all buffers into one feature (default false)",
            ),
        ],
        example: r#"{"op": "buffer", "input": "shops", "distance": 1000, "dissolve": true, "as": "shop_areas"}"#,
    },
    OpDoc {
        name: "centroid",
        does: "Centre point of each feature.",
        params: &[
            INPUT,
            (
                "inside",
                "a point guaranteed inside the polygon instead of the centroid (default false)",
            ),
        ],
        example: r#"{"op": "centroid", "input": "apkaimes", "as": "centres"}"#,
    },
    OpDoc {
        name: "simplify",
        does: "Fewer vertices (Douglas-Peucker); by default without making rings cross, like ST_SimplifyPreserveTopology. Polygons that share borders (a coverage, such as neighbourhoods) are simplified together, so the borders stay shared without gaps or overlaps.",
        params: &[
            INPUT,
            (
                "tolerance",
                "largest allowed shift, in CRS units (required)",
            ),
            (
                "preserve_topology",
                "keep rings from crossing (default true; coverage simplification always does)",
            ),
            (
                "coverage",
                "keep borders shared by neighbouring polygons shared (default: true when two features share an edge; neighbours digitised without common vertices need `coverage: true`)",
            ),
        ],
        example: r#"{"op": "simplify", "input": "apkaimes", "tolerance": 50, "as": "apkaimes_simple"}"#,
    },
    OpDoc {
        name: "convex_hull",
        does: "Smallest convex polygon around each feature, or around all of them.",
        params: &[
            INPUT,
            ("all", "one hull around every feature (default false)"),
        ],
        example: r#"{"op": "convex_hull", "input": "shops", "all": true, "as": "shops_hull"}"#,
    },
    OpDoc {
        name: "area",
        does: "Adds the area of each feature as a field: m² in a metric CRS (grid area), on the WGS84 ellipsoid for degrees and for Web Mercator (EPSG:3857), whose metres are stretched. The answer's `measure` says how; the accuracy is that of the input geometries, not of the decimals.",
        params: &[
            INPUT,
            ("field", "name of the new field (default area_m2)"),
            (
                "geodesic",
                "true to measure on the WGS84 ellipsoid, between the vertices, in a projected CRS too (ellipsoidal rather than grid area; default false)",
            ),
        ],
        example: r#"{"op": "area", "input": "apkaimes", "as": "apkaimes_area"}"#,
    },
    OpDoc {
        name: "length",
        does: "Adds the length of lines, or the perimeter of polygons, as a field: metres in a metric CRS (grid length), on the WGS84 ellipsoid for degrees and for Web Mercator (EPSG:3857). The accuracy is that of the input geometries, not of the decimals.",
        params: &[
            INPUT,
            ("field", "name of the new field (default length_m)"),
            (
                "geodesic",
                "true to measure on the WGS84 ellipsoid, between the vertices, in a projected CRS too (default false)",
            ),
        ],
        example: r#"{"op": "length", "input": "river", "as": "river_length"}"#,
    },
    OpDoc {
        name: "intersect",
        does: concat!(
            "Pieces of each feature inside each overlapping polygon of `overlay`, with the fields of both.",
            sliver_note!()
        ),
        params: &[
            INPUT,
            ("overlay", "polygon layer (required)"),
            ("fields", "overlay fields to copy (default all)"),
            ("prefix", "put before copied field names (default none)"),
        ],
        example: r#"{"op": "intersect", "input": "apkaimes", "overlay": "zones", "prefix": "z_", "as": "apkaimes_by_zone"}"#,
    },
    OpDoc {
        name: "difference",
        does: concat!(
            "Each feature minus the polygons of `overlay`; features erased entirely are left out.",
            sliver_note!()
        ),
        params: &[INPUT, ("overlay", "polygon layer to cut away (required)")],
        example: r#"{"op": "difference", "input": "apkaimes", "overlay": "shop_areas", "as": "far_from_shops"}"#,
    },
    OpDoc {
        name: "union",
        does: concat!(
            "With `overlay`: every piece of both polygon layers, split where they overlap, with the fields of both. Without: one polygon of everything.",
            sliver_note!()
        ),
        params: &[
            INPUT,
            ("overlay", "polygon layer (optional)"),
            ("prefix", "put before overlay field names (default none)"),
        ],
        example: r#"{"op": "union", "input": "zones", "overlay": "shop_areas", "as": "zones_and_shops"}"#,
    },
    OpDoc {
        name: "dissolve",
        does: concat!(
            "Merges features with the same values of `by` (all features without it) into one; adds `count`.",
            sliver_note!()
        ),
        params: &[
            INPUT,
            ("by", "field or list of fields to group by (optional)"),
        ],
        example: r#"{"op": "dissolve", "input": "apkaimes", "as": "riga"}"#,
    },
    OpDoc {
        name: "clip",
        does: concat!(
            "Keeps the parts of features inside the polygons of `mask`.",
            sliver_note!()
        ),
        params: &[INPUT, ("mask", "polygon layer (required)")],
        example: r#"{"op": "clip", "input": "river", "mask": "apkaimes", "as": "river_in_riga"}"#,
    },
    OpDoc {
        name: "spatial_join",
        does: "Copies fields from the features of `join` that each feature touches.",
        params: &[
            INPUT,
            ("join", "layer to take fields from (required)"),
            (
                "predicate",
                "intersects (default), within, contains or within_distance",
            ),
            (
                "distance",
                "for within_distance, in CRS units, or metres for degrees",
            ),
            (
                "how",
                "first: one row per feature (default); all: one row per match",
            ),
            (
                "keep_unmatched",
                "keep features without a match, with empty fields (default true)",
            ),
            ("fields", "fields of `join` to copy (default all)"),
            ("prefix", "put before copied field names (default none)"),
        ],
        example: r#"{"op": "spatial_join", "input": "addresses", "join": "zones", "predicate": "within", "fields": ["depot"], "as": "address_zone"}"#,
    },
    OpDoc {
        name: "nearest",
        does: "The k nearest features of `target` for each feature, with their fields, `nearest_distance` (CRS units, or metres for degrees) and `nearest_rank`.",
        params: &[
            INPUT,
            ("target", "layer to search (required)"),
            ("k", "neighbours per feature, 1-100 (default 1)"),
            (
                "max_distance",
                "ignore features farther than this (CRS units, or metres for degrees)",
            ),
            ("fields", "fields of `target` to copy (default all)"),
            ("prefix", "put before copied field names (default none)"),
            (
                "keep_unmatched",
                "keep features without a neighbour (default true)",
            ),
        ],
        example: r#"{"op": "nearest", "input": "addresses", "target": "shops", "k": 2, "fields": ["brand"], "as": "nearest_shops"}"#,
    },
    OpDoc {
        name: "distance",
        does: "Adds the distance from each feature to the nearest feature of `target` (0 when they touch), planar in the CRS of `input`, or in metres on the ellipsoid when that is in degrees; the accuracy is that of the input geometries.",
        params: &[
            INPUT,
            ("target", "layer to measure to (required)"),
            ("field", "name of the new field (default distance_m)"),
        ],
        example: r#"{"op": "distance", "input": "shops", "target": "river", "as": "shops_to_river"}"#,
    },
    OpDoc {
        name: "filter",
        does: "Keeps features matching a SQL-like condition.",
        params: &[
            INPUT,
            (
                "where",
                "e.g. \"population > 1000 AND apkaime LIKE 'A%'\"; = != < > <= >= AND OR NOT IN LIKE ILIKE BETWEEN IS NULL, + - * /, lower upper length abs round (required)",
            ),
        ],
        example: r#"{"op": "filter", "input": "shops", "where": "brand IN ('Rimi', 'Lidl')", "as": "rimi_lidl"}"#,
    },
    OpDoc {
        name: "sort",
        does: "Orders features by one or more fields and can keep the first ones, e.g. the five largest. Nulls go last in either order; equal features keep their order. Numbers go by value, text by character code (so Ā comes after Z), false before true.",
        params: &[
            INPUT,
            (
                "by",
                "field, or list of fields from the most important; for an order of its own, {\"field\": ..., \"descending\": true} (required)",
            ),
            (
                "descending",
                "largest first, for the fields of `by` without an order of their own (default false)",
            ),
            ("limit", "keep only the first N features (default all)"),
        ],
        example: r#"{"op": "sort", "input": "apkaimes_area", "by": "area_m2", "descending": true, "limit": 5, "show": ["apkaime", "area_m2"], "as": "largest"}"#,
    },
    OpDoc {
        name: "join_table",
        does: "Copies fields from a table (e.g. a CSV) by a shared key.",
        params: &[
            INPUT,
            ("table", "layer whose rows are joined (required)"),
            (
                "on",
                "key field both have; or left_on and right_on. Keys match as text: 15 matches \"15\" but not \"15.0\" or \"015\"",
            ),
            ("fields", "table fields to copy (default all but the key)"),
            ("prefix", "put before copied field names (default none)"),
            (
                "keep_unmatched",
                "keep features without a row (default true)",
            ),
        ],
        example: r#"{"op": "join_table", "input": "apkaimes", "table": "indicator", "on": "apkaime", "as": "apkaimes_value"}"#,
    },
    OpDoc {
        name: "aggregate",
        does: "Statistics per zone of `input` over the features of `source` inside it, or per group of `by` values.",
        params: &[
            INPUT,
            ("source", "layer counted into the zones of `input`"),
            (
                "by",
                "instead of source: field(s) of `input` to group by; gives a table",
            ),
            (
                "stats",
                "list of {\"fn\": count|sum|mean|min|max, \"field\": ..., \"as\": ...} or just \"count\" (the default)",
            ),
            ("predicate", "with source: intersects (default) or within"),
        ],
        example: r#"{"op": "aggregate", "input": "zones", "source": "addresses", "stats": [{"fn": "count", "as": "n"}], "as": "zone_counts"}"#,
    },
    OpDoc {
        name: "points_from_table",
        does: "Makes points from x/y (or lon/lat) columns, or geometry from a WKT column.",
        params: &[
            INPUT,
            ("x", "column with x or longitude"),
            ("y", "column with y or latitude"),
            ("wkt", "instead of x and y: column with WKT"),
            (
                "crs",
                "EPSG code of the coordinates (default 4326 when they look like degrees)",
            ),
        ],
        example: r#"{"op": "points_from_table", "input": "addresses_table", "x": "lon", "y": "lat", "crs": 4326, "as": "addresses_points"}"#,
    },
    OpDoc {
        name: "bbox",
        does: "The bounding box of the layer as a polygon, or of each feature.",
        params: &[
            INPUT,
            ("per_feature", "one box per feature (default false)"),
        ],
        example: r#"{"op": "bbox", "input": "apkaimes", "as": "riga_box"}"#,
    },
    OpDoc {
        name: "grid",
        does: "A grid of square or hexagonal cells over a layer or a box, with cell_id, row and col.",
        params: &[
            (
                "extent",
                "layer name, or [min_x, min_y, max_x, max_y] (required)",
            ),
            ("size", "cell width in CRS units (required)"),
            ("shape", "square (default) or hexagon"),
            ("crs", "EPSG code, with an extent box"),
            (
                "clip",
                "with a layer extent: only cells touching its features (default false)",
            ),
        ],
        example: r#"{"op": "grid", "extent": "apkaimes", "size": 1000, "shape": "hexagon", "clip": true, "as": "hexes"}"#,
    },
];

/// The layers the examples of [`CATALOG`] use, and where the test data has them.
pub const CATALOG_INPUTS: &str = "apkaimes, zones, shops, river and addresses are in LKS-92 \
    (EPSG:3059); addresses_wgs84 is in WGS84; indicator and addresses_table are tables";

/// Values of parameters that the compact list of `ops` spells out, because their names alone
/// lead to wrong guesses.
const FORMS: &[(&str, &str, &str)] = &[
    (
        "spatial_join",
        "predicate",
        "intersects|within|contains|within_distance",
    ),
    ("spatial_join", "how", "first|all"),
    (
        "sort",
        "by",
        "field, or list of fields and {\"field\", \"descending\"}",
    ),
    (
        "aggregate",
        "stats",
        "[{\"fn\": \"count\"|\"sum\"|\"mean\"|\"min\"|\"max\", \"field\": ..., \"as\": ...}]",
    ),
    ("aggregate", "predicate", "intersects|within"),
    ("grid", "shape", "square|hexagon"),
];

/// The parameters every operation has.
const COMMON: (&str, &str) = (
    "name of the new layer (default: <input>_<op>)",
    "field(s) whose values the answer gives as `rows`: all rows up to 50, otherwise the first 20",
);

/// How to write a pipeline, for `ops`.
pub const PIPELINE_HELP: &str = "A pipeline is JSON: {\"inputs\": {\"name\": \"file.csv\" or \
    {\"path\": ..., \"crs\": ..., \"x\": ..., \"y\": ..., \"wkt\": ...}}, \"steps\": [{\"op\": \
    ..., \"input\": \"name\", \"as\": \"new_name\", ...}], \"outputs\": {\"name\": \"out.geojson\" \
    or {\"path\": ..., \"crs\": ..., \"format\": ..., \"precision\": ...}}}. Steps refer to inputs \
    and to the `as` of earlier steps; names are lowercase letters, digits and _. Relative paths \
    start from the pipeline file's folder. `inputs` and `outputs` are for the CLI; the MCP server \
    works on the layers of its session.";

/// `name`, or `name: values` for the parameters in [`FORMS`].
fn form(op: &str, param: &str) -> String {
    FORMS
        .iter()
        .find(|(o, p, _)| *o == op && *p == param)
        .map_or(param.to_string(), |(_, p, f)| format!("{p}: {f}"))
}

/// The compact list `ops` prints: each operation with what it does and an example.
pub fn catalog() -> Value {
    let ops: Vec<Value> = CATALOG
        .iter()
        .map(|d| {
            json!({
                "op": d.name,
                "does": d.does.strip_suffix(SLIVERS).unwrap_or(d.does),
                "params": d.params.iter().map(|(p, _)| form(d.name, p)).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "operations": ops,
        "common": {"as": COMMON.0, "show": COMMON.1},
        "slivers": format!("intersect, difference, union, dissolve and clip:{SLIVERS}"),
        "pipeline": PIPELINE_HELP,
        "details": "`ops <name>` (CLI: agis ops <name>) describes the parameters of one operation, with an example",
    })
}

/// Everything about one operation; `None` for an unknown name.
pub fn describe(op: &str) -> Option<Value> {
    let d = CATALOG.iter().find(|d| d.name == op)?;
    let params: serde_json::Map<String, Value> = d
        .params
        .iter()
        .map(|(p, desc)| ((*p).to_string(), Value::from(*desc)))
        .collect();
    let example: Value = serde_json::from_str(d.example).expect("examples are JSON");
    Some(json!({
        "op": d.name,
        "does": d.does,
        "params": params,
        "common": {"as": COMMON.0, "show": COMMON.1},
        "example": example,
        "example_layers": CATALOG_INPUTS,
    }))
}
