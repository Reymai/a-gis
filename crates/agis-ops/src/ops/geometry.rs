//! Operations on each geometry alone: reproject, buffer, centroid, simplify, convex_hull,
//! area, length.

use super::Ctx;
use crate::util::{
    as_multi_polygon, check_number, from_multi_polygon, invalid, is_geographic, is_polygonal,
    layer_like, on_ellipsoid,
};
use crate::{par, simplify as tps};
use agis_core::geo_types::{Coord, Geometry, LineString, MultiPolygon, Point};
use agis_core::{Crs, Feature, Layer, Result, geom};
use geo::algorithm::buffer::{BufferStyle, LineCap, LineJoin};
use geo::{Buffer, Centroid, ConvexHull, Distance, Geodesic, GeodesicArea, InteriorPoint};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reproject {
    input: String,
    crs: u32,
    #[serde(default = "yes")]
    densify: bool,
}

fn yes() -> bool {
    true
}

pub(crate) fn reproject(p: Reproject, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    let to = Crs::epsg(p.crs);
    let from = crate::util::crs_of(layer)?;
    if from != to {
        for c in [from, to] {
            if let Some(w) = agis_io::crs::datum_warning(c) {
                ctx.warn(w);
            }
        }
        let t = agis_io::crs::transformation(from, to)?;
        if let Some(w) = agis_io::crs::shift_warning(&t) {
            ctx.warn(w);
        }
        ctx.info.insert(
            "transformation".into(),
            serde_json::to_value(t).expect("serialisable"),
        );
    }
    let (out, shift) = agis_io::reproject_edges(layer, to, p.densify)?;
    if p.densify {
        if let Some(v) = crate::util::edges_info(&shift, &mut ctx.warnings) {
            ctx.info.insert("edges".into(), v);
        }
    } else if let Some(w) = agis_io::crs::edge_warning(&shift) {
        ctx.warn(format!("{w}; leave `densify` on to keep them in place"));
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BufferParams {
    input: String,
    distance: f64,
    #[serde(default = "default_segments")]
    segments: u32,
    #[serde(default)]
    dissolve: bool,
}

fn default_segments() -> u32 {
    16
}

/// Most segments per quarter circle: more only costs time.
const MAX_SEGMENTS: u32 = 90;

pub(crate) fn buffer(p: BufferParams, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    let geodesic = on_ellipsoid(layer, "distance", ctx)?;
    let layer = crate::util::repaired(layer, &mut ctx.warnings);
    let layer = layer.as_ref();
    let d = check_number("distance", p.distance, -1e8, 1e8)?;
    if !(1..=MAX_SEGMENTS).contains(&p.segments) {
        return Err(invalid(format!(
            "`segments` (per quarter circle) must be from 1 to {MAX_SEGMENTS}, got {}",
            p.segments
        )));
    }
    if geodesic && d.abs() > crate::geodesic::MAX_BUFFER_M {
        return Err(invalid(format!(
            "`distance` can be at most {} m for a layer in degrees, got {d}",
            crate::geodesic::MAX_BUFFER_M
        )));
    }
    if geodesic {
        crate::geodesic::check_buffered(&layer.features)?;
    }
    let angle = std::f64::consts::FRAC_PI_2 / f64::from(p.segments);
    // Built per feature: the style holds an `Rc` and cannot be shared between threads.
    let style = || {
        BufferStyle::new(d)
            .line_join(LineJoin::Round(angle))
            .line_cap(LineCap::Round(angle))
    };
    let one = |f: &Feature| {
        let g = f.geometry.as_ref()?;
        if d == 0.0 {
            // A zero buffer keeps areas as they are and has no area for points and lines.
            return as_multi_polygon(g);
        }
        Some(if geodesic {
            crate::geodesic::buffer(g, d, angle)
        } else {
            g.buffer_with_style(style())
        })
    };
    let buffered: Vec<Option<MultiPolygon<f64>>> = if geodesic {
        par::map_slow(&layer.features, one)
    } else {
        par::map(&layer.features, |_, f| one(f))
    };
    let emptied = layer
        .features
        .iter()
        .zip(&buffered)
        .filter(|(f, b)| f.geometry.is_some() && b.as_ref().is_none_or(|m| m.0.is_empty()))
        .count();
    if emptied > 0 {
        ctx.warn(format!(
            "{emptied} feature(s) have no area after a buffer of {d} (points and lines need a \
             positive distance; a negative one can erase small polygons)"
        ));
    }
    if p.dissolve {
        let parts: Vec<MultiPolygon<f64>> = buffered.into_iter().flatten().collect();
        let mut union = crate::ops::overlay::union_all(&parts);
        if geodesic {
            union = crate::geodesic::snapped(union);
        }
        let features = from_multi_polygon(union)
            .map(|g| Feature {
                geometry: Some(g),
                properties: Default::default(),
            })
            .into_iter()
            .collect();
        return Ok(layer_like(layer, features));
    }
    let features = layer
        .features
        .iter()
        .zip(buffered)
        .map(|(f, b)| Feature {
            geometry: b.and_then(from_multi_polygon),
            properties: f.properties.clone(),
        })
        .collect();
    Ok(layer_like(layer, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CentroidParams {
    input: String,
    #[serde(default)]
    inside: bool,
}

pub(crate) fn centroid(p: CentroidParams, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    let features = layer
        .features
        .iter()
        .map(|f| Feature {
            geometry: f
                .geometry
                .as_ref()
                .and_then(|g| {
                    if p.inside {
                        g.interior_point()
                    } else {
                        g.centroid()
                    }
                })
                .map(Geometry::Point),
            properties: f.properties.clone(),
        })
        .collect();
    Ok(layer_like(layer, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SimplifyParams {
    input: String,
    tolerance: f64,
    preserve_topology: Option<bool>,
    /// Keep borders shared by neighbouring polygons shared; by default when they share any.
    coverage: Option<bool>,
}

pub(crate) fn simplify(p: SimplifyParams, ctx: &mut Ctx) -> Result<Layer> {
    use geo::Simplify;
    let layer = ctx.layer(&p.input)?;
    let tol = check_number("tolerance", p.tolerance, 0.0, 1e8)?;
    if is_geographic(layer)? {
        ctx.warn(format!(
            "layer `{}` is in degrees, so the tolerance {tol} is in degrees too",
            layer.id
        ));
    }
    if let Some(w) = crate::util::mercator_units_warning(layer.crs, layer.bbox(), "tolerance", tol)?
    {
        ctx.warn(w);
    }
    let geoms: Vec<Option<&Geometry<f64>>> =
        layer.features.iter().map(|f| f.geometry.as_ref()).collect();
    let shared = crate::coverage::shares_borders(&geoms);
    if p.coverage.unwrap_or(shared) {
        match crate::coverage::simplify(&geoms, tol) {
            Some((out, collapsed)) => {
                if collapsed > 0 {
                    ctx.warn(format!(
                        "{collapsed} ring(s) would collapse at tolerance {tol}; they were kept as \
                         they were, and so were the borders they share with neighbours"
                    ));
                }
                if p.preserve_topology == Some(false) {
                    ctx.warn(
                        "`preserve_topology: false` does not apply with `coverage`, which always \
                         keeps topology; pass `coverage: false` for the plain simplification",
                    );
                }
                ctx.info
                    .insert("coverage".into(), serde_json::Value::Bool(true));
                let features = layer
                    .features
                    .iter()
                    .zip(out)
                    .map(|(f, g)| Feature {
                        geometry: g,
                        properties: f.properties.clone(),
                    })
                    .collect();
                return Ok(layer_like(layer, features));
            }
            None if p.coverage == Some(true) => {
                return Err(invalid(
                    "`coverage` simplification needs a layer of polygons only",
                ));
            }
            None => {}
        }
    } else if shared {
        ctx.warn(format!(
            "the polygons of `{}` share borders, and `coverage` is false: each is simplified on \
             its own, so neighbours can drift apart, leaving gaps and overlaps",
            layer.id
        ));
    }
    let simplified = par::map(&layer.features, |_, f| {
        f.geometry.as_ref().map(|g| {
            if p.preserve_topology.unwrap_or(true) {
                tps::preserve_topology(g, tol)
            } else {
                match g {
                    Geometry::LineString(l) => Geometry::LineString(l.simplify(tol)),
                    Geometry::MultiLineString(l) => Geometry::MultiLineString(l.simplify(tol)),
                    Geometry::Polygon(l) => Geometry::Polygon(l.simplify(tol)),
                    Geometry::MultiPolygon(l) => Geometry::MultiPolygon(l.simplify(tol)),
                    other => other.clone(),
                }
            }
        })
    });
    let features = layer
        .features
        .iter()
        .zip(simplified)
        .map(|(f, g)| Feature {
            geometry: g,
            properties: f.properties.clone(),
        })
        .collect();
    Ok(layer_like(layer, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HullParams {
    input: String,
    /// One hull around every feature, instead of one per feature.
    #[serde(default)]
    all: bool,
}

/// The convex hull as GEOS gives it: a polygon, or a point or line when it has no area.
fn hull(coords: Vec<Coord<f64>>) -> Option<Geometry<f64>> {
    let mut uniq = coords.clone();
    uniq.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    uniq.dedup();
    match uniq.len() {
        0 => return None,
        1 => return Some(Geometry::Point(Point(uniq[0]))),
        _ => {}
    }
    let poly = geo::MultiPoint(coords.into_iter().map(Point).collect()).convex_hull();
    let mut distinct = poly.exterior().0.clone();
    distinct.dedup();
    if distinct.len() < 4 {
        // Collinear: the segment between the extreme points.
        return Some(Geometry::LineString(LineString(vec![
            uniq[0],
            *uniq.last().expect("two or more"),
        ])));
    }
    Some(Geometry::Polygon(poly))
}

fn coords(g: &Geometry<f64>) -> Vec<Coord<f64>> {
    let mut v = vec![];
    geom::for_each_coord(g, &mut |c| v.push(c));
    v
}

pub(crate) fn convex_hull(p: HullParams, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    if p.all {
        let all: Vec<Coord<f64>> = layer
            .features
            .iter()
            .filter_map(|f| f.geometry.as_ref())
            .flat_map(coords)
            .collect();
        let features = hull(all)
            .map(|g| Feature {
                geometry: Some(g),
                properties: Default::default(),
            })
            .into_iter()
            .collect();
        return Ok(layer_like(layer, features));
    }
    let features = layer
        .features
        .iter()
        .map(|f| Feature {
            geometry: f.geometry.as_ref().and_then(|g| hull(coords(g))),
            properties: f.properties.clone(),
        })
        .collect();
    Ok(layer_like(layer, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MeasureParams {
    input: String,
    field: Option<String>,
    /// Measure on the WGS84 ellipsoid even in a projected CRS (ellipsoidal rather than grid values).
    #[serde(default)]
    geodesic: bool,
}

/// How lengths and areas are measured in a layer's CRS.
enum Metric {
    /// Planar, in the CRS unit (its name).
    Planar(String),
    /// On the WGS84 ellipsoid, in metres, for coordinates in degrees.
    Geodesic,
    /// A Mercator projection, whose planar measures are inflated by 1/cos(latitude): the
    /// geometries are taken to WGS84 degrees and measured on the ellipsoid.
    Mercator,
}

impl Metric {
    /// Measured on the ellipsoid rather than in the plane of the CRS.
    fn on_ellipsoid(&self) -> bool {
        matches!(self, Metric::Geodesic | Metric::Mercator)
    }
}

fn metric(layer: &Layer) -> Result<Metric> {
    let crs = crate::util::crs_of(layer)?;
    let info = agis_io::crs::info(crs)?;
    Ok(if info.geographic {
        Metric::Geodesic
    } else if agis_io::crs::is_mercator(crs)? {
        Metric::Mercator
    } else {
        Metric::Planar(info.units)
    })
}

fn ring_length(l: &LineString<f64>, m: &Metric) -> f64 {
    l.0.windows(2)
        .map(|w| match m {
            _ if m.on_ellipsoid() => Geodesic.distance(Point(w[0]), Point(w[1])),
            _ => (w[1].x - w[0].x).hypot(w[1].y - w[0].y),
        })
        .sum()
}

/// Length of lines, perimeter of polygons (holes included, like GEOS `ST_Length(ST_Boundary)`).
fn length_of(g: &Geometry<f64>, m: &Metric) -> f64 {
    match g {
        Geometry::Line(l) => ring_length(&LineString(vec![l.start, l.end]), m),
        Geometry::LineString(l) => ring_length(l, m),
        Geometry::MultiLineString(ls) => ls.0.iter().map(|l| ring_length(l, m)).sum(),
        Geometry::GeometryCollection(c) => c.0.iter().map(|g| length_of(g, m)).sum(),
        g if is_polygonal(g) => as_multi_polygon(g)
            .map(|mp| {
                mp.0.iter()
                    .map(|p| {
                        ring_length(p.exterior(), m)
                            + p.interiors().iter().map(|r| ring_length(r, m)).sum::<f64>()
                    })
                    .sum()
            })
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Half the area of the WGS84 ellipsoid, in m².
const HALF_EARTH_M2: f64 = 2.55e14;

fn area_of(g: &Geometry<f64>, m: &Metric) -> f64 {
    use geo::Area;
    use geo::orient::{Direction, Orient};
    match g {
        Geometry::GeometryCollection(c) => c.0.iter().map(|g| area_of(g, m)).sum(),
        g => match as_multi_polygon(g) {
            // The geodesic area assumes counter-clockwise exteriors and clockwise holes: a
            // clockwise exterior (as in Shapefiles) would be measured as the rest of the Earth.
            Some(mp) if m.on_ellipsoid() => mp.orient(Direction::Default).geodesic_area_unsigned(),
            Some(mp) => mp.unsigned_area(),
            None => 0.0,
        },
    }
}

fn measure(
    p: MeasureParams,
    ctx: &mut Ctx,
    what: &str,
    f: fn(&Geometry<f64>, &Metric) -> f64,
) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    let mut m = metric(layer)?;
    // Ellipsoidal values asked for in a projected CRS: measured like Mercator, through WGS84.
    let ground = p.geodesic && matches!(m, Metric::Planar(_));
    if ground {
        m = Metric::Mercator;
    }
    let suffix = if what == "area" { "2" } else { "" };
    let field = match (&p.field, &m) {
        (Some(f), _) => f.clone(),
        (None, Metric::Geodesic | Metric::Mercator) => format!("{what}_m{suffix}"),
        (None, Metric::Planar(u)) if u == "metre" => format!("{what}_m{suffix}"),
        (None, Metric::Planar(u)) => {
            ctx.warn(format!(
                "the CRS of `{}` is in {u}, so `{what}` is in {u}{}",
                layer.id,
                if suffix.is_empty() { "" } else { " squared" }
            ));
            what.to_string()
        }
    };
    if matches!(m, Metric::Geodesic) {
        ctx.warn(format!(
            "`{}` is in degrees: the {what} is computed on the WGS84 ellipsoid, in metres",
            layer.id
        ));
    }
    // In Mercator the planar figures are inflated (×3.4 for areas at Riga), so the geometries
    // are measured in WGS84 degrees on the ellipsoid; the output keeps the input geometries.
    let in_degrees;
    let crs = crate::util::crs_of(layer)?;
    let method = if m.on_ellipsoid() {
        format!(
            "geodesic: on the WGS84 ellipsoid, between the vertices (the geometries in {crs} \
             taken to WGS84)"
        )
    } else {
        crate::util::planar_method(crs, what)
    };
    let mut info =
        serde_json::json!({ "method": method, "accuracy": crate::util::MEASURE_ACCURACY });
    if matches!(m, Metric::Mercator) {
        // Measured through WGS84: how the vertices got there.
        info["transformation"] =
            serde_json::to_value(agis_io::crs::transformation(crs, agis_core::Crs::WGS84)?)
                .expect("serialisable");
    }
    ctx.info.insert("measure".into(), info);
    let measured = if ground {
        in_degrees = agis_io::reproject(layer, agis_core::Crs::WGS84)?;
        &in_degrees
    } else if matches!(m, Metric::Mercator) {
        ctx.warn(format!(
            "`{}` is in {}, a Mercator projection whose metres are stretched by \
             1/cos(latitude) (×1.8 for lengths, ×3.4 for areas at Riga): the {what} is computed \
             on the WGS84 ellipsoid instead, in metres (edges as geodesics: a straight Mercator \
             edge is a rhumb line, which differs only for edges hundreds of km long)",
            layer.id,
            crate::util::crs_of(layer)?
        ));
        in_degrees = agis_io::reproject(layer, agis_core::Crs::WGS84)?;
        &in_degrees
    } else {
        layer
    };
    if layer
        .features
        .iter()
        .any(|f| f.properties.contains_key(&field))
    {
        ctx.warn(format!("field `{field}` of `{}` is replaced", layer.id));
    }
    let values = par::map(&measured.features, |_, feat| {
        feat.geometry.as_ref().map(|g| f(g, &m))
    });
    // No feature can cover more than half the Earth (2.55e14 m²) by accident: such an area
    // comes from a ring that crosses the antimeridian or is broken, whose orientation in
    // longitude/latitude means nothing.
    if what == "area" && m.on_ellipsoid() {
        let huge: Vec<String> = values
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_some_and(|v| v > HALF_EARTH_M2))
            .map(|(i, _)| i.to_string())
            .collect();
        if !huge.is_empty() {
            ctx.warn(format!(
                "{} feature(s) of `{}` measure more than half the Earth (features {}{}): their \
                 rings probably cross the antimeridian (±180°) or are broken, so the area is \
                 wrong; split them at 180° or fix their rings",
                huge.len(),
                layer.id,
                huge.iter().take(5).cloned().collect::<Vec<_>>().join(", "),
                if huge.len() > 5 { ", …" } else { "" }
            ));
        }
    }
    let features = layer
        .features
        .iter()
        .zip(values)
        .map(|(feat, v)| {
            let mut properties = feat.properties.clone();
            properties.insert(field.clone(), crate::util::measure_value(v));
            Feature {
                geometry: feat.geometry.clone(),
                properties,
            }
        })
        .collect();
    Ok(layer_like(layer, features))
}

pub(crate) fn area(p: MeasureParams, ctx: &mut Ctx) -> Result<Layer> {
    measure(p, ctx, "area", area_of)
}

pub(crate) fn length(p: MeasureParams, ctx: &mut Ctx) -> Result<Layer> {
    measure(p, ctx, "length", length_of)
}
