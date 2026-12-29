//! Operations that make geometry: points_from_table, bbox, grid.

use super::Ctx;
use crate::index::{Index, envelope};
use crate::par;
use crate::util::{check_fields, check_number, invalid, layer_like};
use agis_core::geo_types::{Coord, Geometry, LineString, Point, Polygon, Rect};
use agis_core::{Crs, Error, Feature, Layer, Result, geom};
use geo::Intersects;
use serde::Deserialize;
use serde_json::{Map, Value};
use wkt::TryFromWkt;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PointsParams {
    input: String,
    x: Option<String>,
    y: Option<String>,
    wkt: Option<String>,
    crs: Option<u32>,
}

fn coordinate(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|x| x.is_finite())
}

pub(crate) fn points_from_table(p: PointsParams, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    enum Source {
        Xy(String, String),
        Wkt(String),
    }
    let source = match (p.x, p.y, p.wkt) {
        (Some(x), Some(y), None) => {
            check_fields(layer, &[x.clone(), y.clone()], "x/y")?;
            Source::Xy(x, y)
        }
        (None, None, Some(w)) => {
            check_fields(layer, std::slice::from_ref(&w), "wkt")?;
            Source::Wkt(w)
        }
        _ => {
            return Err(invalid(
                "give either `x` and `y` (columns with x/longitude and y/latitude) or `wkt` (a \
                 column with WKT geometry)",
            ));
        }
    };
    let replaced = layer
        .features
        .iter()
        .filter(|f| f.geometry.is_some())
        .count();
    if replaced > 0 {
        ctx.warn(format!(
            "{replaced} feature(s) of `{}` already had a geometry; it is replaced",
            layer.id
        ));
    }
    let geoms: Vec<Option<Geometry<f64>>> = par::map(&layer.features, |_, f| match &source {
        Source::Xy(x, y) => {
            let (x, y) = (
                coordinate(f.properties.get(x))?,
                coordinate(f.properties.get(y))?,
            );
            Some(Geometry::Point(Point::new(x, y)))
        }
        Source::Wkt(w) => match f.properties.get(w)? {
            Value::String(s) => Geometry::<f64>::try_from_wkt_str(s).ok(),
            _ => None,
        },
    });
    let bad: Vec<usize> = geoms
        .iter()
        .enumerate()
        .filter(|(_, g)| g.is_none())
        .map(|(i, _)| i + 1)
        .collect();
    if !bad.is_empty() {
        let first: Vec<String> = bad.iter().take(5).map(usize::to_string).collect();
        ctx.warn(format!(
            "{} row(s) have no readable coordinates and get no geometry (rows {}{})",
            bad.len(),
            first.join(", "),
            if bad.len() > 5 { ", …" } else { "" }
        ));
    }
    let bbox = geom::bbox(geoms.iter().flatten());
    let crs = match p.crs {
        Some(c) => {
            let crs = Crs::epsg(c);
            agis_io::crs::info(crs)?;
            let boxes: Vec<_> = geoms
                .iter()
                .map(|g| g.as_ref().and_then(|g| geom::bbox([g])))
                .collect();
            for w in agis_io::crs::check_features(crs, &boxes, "row", 1)? {
                ctx.warn(w);
            }
            Some(crs)
        }
        None if bbox.is_none() => None,
        None if geom::looks_geographic(bbox) => {
            ctx.warn(
                "no `crs` given; the coordinates look like degrees, so EPSG:4326 (WGS84) is \
                 assumed",
            );
            Some(Crs::WGS84)
        }
        None => {
            return Err(invalid(
                "the coordinates are not degrees, so give `crs`, for example \"crs\": 3059 for \
                 LKS-92 / Latvia TM",
            ));
        }
    };
    let features = layer
        .features
        .iter()
        .zip(geoms)
        .map(|(f, g)| Feature {
            geometry: g,
            properties: f.properties.clone(),
        })
        .collect();
    Ok(Layer {
        id: layer.id.clone(),
        crs,
        features,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BboxParams {
    input: String,
    #[serde(default)]
    per_feature: bool,
}

fn rect_polygon(b: [f64; 4]) -> Geometry<f64> {
    Geometry::Polygon(
        Rect::new(Coord { x: b[0], y: b[1] }, Coord { x: b[2], y: b[3] }).to_polygon(),
    )
}

pub(crate) fn bbox(p: BboxParams, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    if p.per_feature {
        let features = layer
            .features
            .iter()
            .map(|f| Feature {
                geometry: f
                    .geometry
                    .as_ref()
                    .and_then(|g| geom::bbox([g]))
                    .map(rect_polygon),
                properties: f.properties.clone(),
            })
            .collect();
        return Ok(layer_like(layer, features));
    }
    let features = layer
        .bbox()
        .map(|b| {
            let mut properties = Map::new();
            properties.insert("features".into(), Value::from(layer.features.len()));
            Feature {
                geometry: Some(rect_polygon(b)),
                properties,
            }
        })
        .into_iter()
        .collect();
    Ok(layer_like(layer, features))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Extent {
    Layer(String),
    Box([f64; 4]),
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
enum Shape {
    #[default]
    Square,
    Hexagon,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GridParams {
    extent: Extent,
    size: f64,
    #[serde(default)]
    shape: Shape,
    crs: Option<u32>,
    #[serde(default)]
    clip: bool,
}

/// Most cells in one grid.
pub(crate) const MAX_CELLS: usize = 1_000_000;

pub(crate) fn grid(p: GridParams, ctx: &mut Ctx) -> Result<Layer> {
    let size = check_number("size", p.size, f64::MIN_POSITIVE, 1e9)?;
    let (extent, crs, id, clip_to) = match &p.extent {
        Extent::Layer(name) => {
            if p.crs.is_some() {
                return Err(invalid(
                    "`crs` is only for an `extent` given as [min_x, min_y, max_x, max_y]; a \
                     grid over a layer is in the layer's CRS (reproject the layer first to \
                     change it)",
                ));
            }
            let layer = ctx.layer(name)?;
            let b = layer.bbox().ok_or_else(|| {
                invalid(format!(
                    "layer `{name}` has no geometry to cover with a grid"
                ))
            })?;
            (
                b,
                layer.crs,
                format!("{name}_grid"),
                p.clip.then_some(layer),
            )
        }
        Extent::Box(b) => {
            if p.clip {
                return Err(invalid("`clip` needs a layer as `extent`"));
            }
            if b.iter().any(|v| !v.is_finite()) || b[0] > b[2] || b[1] > b[3] {
                return Err(invalid(
                    "`extent` must be [min_x, min_y, max_x, max_y] with min ≤ max",
                ));
            }
            let crs = p.crs.ok_or_else(|| {
                invalid("give `crs` with an `extent` box, for example \"crs\": 3059")
            })?;
            agis_io::crs::info(Crs::epsg(crs))?;
            if let Some(w) = agis_io::crs::check_coordinates(Crs::epsg(crs), *b)? {
                ctx.warn(w);
            }
            (*b, Some(Crs::epsg(crs)), "grid".to_string(), None)
        }
    };
    if let Some(c) = crs
        && agis_io::crs::is_geographic(c)?
    {
        ctx.warn(format!(
            "the grid is in {c}, so `size` {size} is in degrees"
        ));
    }
    if let Some(w) = crate::util::mercator_units_warning(crs, Some(extent), "size", size)? {
        ctx.warn(w);
    }
    let [x0, y0, x1, y1] = extent;
    let (w, h) = ((x1 - x0).max(0.0), (y1 - y0).max(0.0));
    let hex_h = 2.0 * size / 3f64.sqrt();
    let (cols, rows) = match p.shape {
        Shape::Square => ((w / size).ceil().max(1.0), (h / size).ceil().max(1.0)),
        Shape::Hexagon => ((w / size).ceil() + 1.0, (h / (0.75 * hex_h)).ceil() + 1.0),
    };
    let cells = cols * rows;
    if cells > MAX_CELLS as f64 {
        let per_cell = (w * h / MAX_CELLS as f64).sqrt();
        return Err(Error::Refused(format!(
            "a grid of {size} over this extent has about {cells:.0} cells, more than {MAX_CELLS}; \
             use a `size` of at least {:.0}",
            per_cell.max(size) * 1.1
        )));
    }
    let (cols, rows) = (cols as usize, rows as usize);
    let mut cells: Vec<(usize, usize, Polygon<f64>)> = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let poly = match p.shape {
                Shape::Square => {
                    let (left, top) = (x0 + c as f64 * size, y1 - r as f64 * size);
                    Rect::new(
                        Coord {
                            x: left,
                            y: top - size,
                        },
                        Coord {
                            x: left + size,
                            y: top,
                        },
                    )
                    .to_polygon()
                }
                Shape::Hexagon => {
                    // Pointy-top hexagons; every other row shifted by half a cell.
                    let shift = if r % 2 == 1 { size / 2.0 } else { 0.0 };
                    let cx = x0 + c as f64 * size + shift;
                    let cy = y1 - r as f64 * 0.75 * hex_h;
                    let ring: Vec<Coord<f64>> = (0..=6)
                        .map(|k| {
                            let a = std::f64::consts::PI / 180.0 * (90.0 - 60.0 * (k % 6) as f64);
                            Coord {
                                x: cx + hex_h / 2.0 * a.cos(),
                                y: cy + hex_h / 2.0 * a.sin(),
                            }
                        })
                        .collect();
                    Polygon::new(LineString(ring), vec![])
                }
            };
            cells.push((r, c, poly));
        }
    }
    let keep: Vec<bool> = match clip_to {
        None => vec![true; cells.len()],
        Some(layer) => {
            let index = Index::new(&layer.features);
            par::map(&cells, |_, (_, _, poly)| {
                let g = Geometry::Polygon(poly.clone());
                envelope(&g).is_some_and(|env| {
                    index
                        .candidates(&env)
                        .iter()
                        .any(|e| poly.intersects(e.geom))
                })
            })
        }
    };
    let features = cells
        .into_iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .enumerate()
        .map(|(i, ((r, c, poly), _))| {
            let mut properties = Map::new();
            properties.insert("cell_id".into(), Value::from(i + 1));
            properties.insert("row".into(), Value::from(r));
            properties.insert("col".into(), Value::from(c));
            Feature {
                geometry: Some(Geometry::Polygon(poly)),
                properties,
            }
        })
        .collect();
    Ok(Layer { id, crs, features })
}
