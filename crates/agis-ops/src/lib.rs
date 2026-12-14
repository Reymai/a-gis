//! A-GIS spatial operations. Every operation of the MVP is listed in [`OPS`]
//! so that `agis ops` and the MCP `ops` tool can describe them.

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
    "join_table",
    "aggregate",
    "points_from_table",
    "bbox",
    "grid",
];
