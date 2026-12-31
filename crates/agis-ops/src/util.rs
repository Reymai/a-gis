//! Shared helpers: CRS checks, polygon conversions, merging attributes.

use agis_core::geo_types::{Geometry, MultiPolygon, Polygon};
use agis_core::{Crs, Error, Feature, Layer, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;

pub(crate) fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// The layer's CRS, or an error saying how to set it.
pub(crate) fn crs_of(layer: &Layer) -> Result<Crs> {
    layer.crs.ok_or_else(|| Error::MissingCrs {
        layer: layer.id.clone(),
    })
}

pub(crate) fn is_geographic(layer: &Layer) -> Result<bool> {
    match layer.crs {
        Some(c) => agis_io::crs::is_geographic(c),
        None => Ok(agis_core::geom::looks_geographic(layer.bbox())),
    }
}

/// The UTM zone (WGS84) around the middle of a layer in degrees, as a suggestion.
fn utm_for(layer: &Layer) -> Option<u32> {
    let [x0, y0, x1, y1] = layer.bbox()?;
    let (lon, lat) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    if !(-180.0..=180.0).contains(&lon) || !(-80.0..=84.0).contains(&lat) {
        return None;
    }
    let zone = (((lon + 180.0) / 6.0).floor() as u32).clamp(0, 59) + 1;
    Some(if lat >= 0.0 {
        32600 + zone
    } else {
        32700 + zone
    })
}

/// Whether an operation with a distance works in metres on the ellipsoid (the layer has a CRS in
/// degrees), and notes that in the answer; otherwise the layer must be [`require_projected`].
pub(crate) fn on_ellipsoid(layer: &Layer, param: &str, ctx: &mut crate::ops::Ctx) -> Result<bool> {
    if layer.crs.is_none() || !is_geographic(layer)? {
        require_projected(layer, param)?;
        return Ok(false);
    }
    check_degrees(layer)?;
    ctx.info.insert(
        "measure".into(),
        serde_json::json!({
            "method": "geodesic, in metres on the WGS84 ellipsoid",
            "accuracy": MEASURE_ACCURACY,
        }),
    );
    warn_long_edges(layer, ctx);
    Ok(true)
}

/// Refuses what cannot be measured as degrees. `open` only warns when some features are out of
/// range; one edge to a longitude of 241052 would be cut into millions of pieces.
fn check_degrees(layer: &Layer) -> Result<()> {
    if let Some(crs) = layer
        .crs
        .filter(|c| agis_io::crs::is_in_grads(*c).unwrap_or(false))
    {
        return Err(invalid(format!(
            "the coordinates of {crs} are in grads, not degrees; A-GIS cannot measure distances \
             in it yet"
        )));
    }
    let slack = 1e-5;
    for (i, f) in layer.features.iter().enumerate() {
        let mut bad = None;
        if let Some(g) = &f.geometry {
            agis_core::geom::for_each_coord(g, &mut |c| {
                // Written so that NaN is out of range as well.
                if !(c.x.abs() <= 360.0 + slack && c.y.abs() <= 90.0 + slack) {
                    bad.get_or_insert(c);
                }
            });
        }
        if let Some(c) = bad {
            return Err(invalid(format!(
                "feature {i} of `{}` (counting from 0) has a vertex at {}, {}, which is not a \
                 longitude and latitude in degrees; fix the data or leave the feature out with \
                 `filter`",
                layer.id, c.x, c.y
            )));
        }
    }
    Ok(())
}

/// Warns about edges that run over 180° of longitude.
fn warn_long_edges(layer: &Layer, ctx: &mut crate::ops::Ctx) {
    let bad = layer
        .features
        .iter()
        .filter_map(|f| f.geometry.as_ref())
        .filter(|g| crate::geodesic::spans_half_the_world(g))
        .count();
    if bad > 0 {
        ctx.warnings.push(format!(
            "{bad} feature(s) of `{}` have an edge of over 180° of longitude: it is taken as it \
             is, round the world, but it was probably meant to cross the antimeridian (±180°); \
             split such features there",
            layer.id
        ));
    }
}

/// [`on_ellipsoid`] for an operation that measures between `layer` and `other`, which is in the
/// same CRS.
pub(crate) fn between_on_ellipsoid(
    layer: &Layer,
    other: &Layer,
    param: &str,
    ctx: &mut crate::ops::Ctx,
) -> Result<bool> {
    let geodesic = on_ellipsoid(layer, param, ctx)?;
    if geodesic {
        check_degrees(other)?;
        if other.id != layer.id {
            warn_long_edges(other, ctx);
        }
        crate::geodesic::check_searched(layer)?;
        crate::geodesic::check_searched(other)?;
    }
    Ok(geodesic)
}

/// Mercator metres are stretched by 1/cos(latitude) (×1.8 at Riga), and degrees without a known
/// CRS cannot be measured, so operations with a distance refuse such layers and say what to
/// reproject to.
pub(crate) fn require_projected(layer: &Layer, param: &str) -> Result<()> {
    let mercator = match layer.crs {
        Some(c) => agis_io::crs::is_mercator(c)?,
        None => false,
    };
    if !mercator && !is_geographic(layer)? {
        return Ok(());
    }
    let crs = layer
        .crs
        .map(|c| c.to_string())
        .unwrap_or_else(|| "degrees".into());
    // The UTM suggestion needs the layer in degrees.
    let in_degrees = if mercator {
        agis_io::reproject(layer, Crs::WGS84).ok().map(Cow::Owned)
    } else {
        Some(Cow::Borrowed(layer))
    };
    let suggestion = match in_degrees.as_deref().and_then(|l| Some((l, utm_for(l)?))) {
        Some((l, utm)) if l.bbox().is_some_and(|b| in_latvia(&b)) => {
            "3059 (LKS-92 / Latvia TM)".to_string() + &format!(" or {utm} (its UTM zone)")
        }
        Some((_, utm)) => format!("{utm} (the UTM zone of its middle)"),
        None => "a projected CRS in metres".into(),
    };
    let why = if mercator {
        format!(
            "a Mercator projection whose metres are stretched by 1/cos(latitude) (×1.8 at \
             Riga), so `{param}` would not be ground metres"
        )
    } else {
        format!("where `{param}` would be in degrees")
    };
    Err(invalid(format!(
        "layer `{}` is in {crs}, {why}; reproject it first to a CRS in metres, for example \
         {{\"op\": \"reproject\", \"input\": \"{}\", \"crs\": ...}} with {suggestion}",
        layer.id, layer.id
    )))
}

/// A warning that `value` of `param` is in Mercator units when `crs` is a Mercator
/// projection: on the ground it is shorter by cos(latitude) at the middle of `bbox`.
pub(crate) fn mercator_units_warning(
    crs: Option<Crs>,
    bbox: Option<[f64; 4]>,
    param: &str,
    value: f64,
) -> Result<Option<String>> {
    let Some(c) = crs else { return Ok(None) };
    if !agis_io::crs::is_mercator(c)? {
        return Ok(None);
    }
    let ground = bbox.map(|[_, y0, _, y1]| {
        // Latitude of the middle on the Web Mercator sphere.
        let lat = ((y0 + y1) / 2.0 / 6_378_137.0).sinh().atan();
        format!(
            ", about {:.0} on the ground at {:.0}°",
            value * lat.cos(),
            lat.to_degrees()
        )
    });
    Ok(Some(format!(
        "{c} is a Mercator projection whose metres are stretched by 1/cos(latitude), so \
         `{param}` {value} is {value} Mercator metres{}; reproject to a CRS in metres (3059 \
         for Latvia) for ground units",
        ground.unwrap_or_default()
    )))
}

fn in_latvia(b: &[f64; 4]) -> bool {
    b[0] >= 20.0 && b[2] <= 29.0 && b[1] >= 55.0 && b[3] <= 58.5
}

/// `other` in the CRS of `base`: reprojected, with a warning, when they differ.
pub(crate) fn align<'a>(
    base: &Layer,
    other: &'a Layer,
    ctx: &mut crate::ops::Ctx,
) -> Result<Cow<'a, Layer>> {
    let to = crs_of(base)?;
    let from = crs_of(other)?;
    if from == to {
        return Ok(Cow::Borrowed(other));
    }
    ctx.warnings.push(format!(
        "layer `{}` is in {from} and was reprojected to {to}, the CRS of `{}`, for this step",
        other.id, base.id
    ));
    for c in [from, to] {
        ctx.warnings.extend(agis_io::crs::datum_warning(c));
    }
    let t = agis_io::crs::transformation(from, to)?;
    ctx.warnings.extend(agis_io::crs::shift_warning(&t));
    let (out, shift) = agis_io::reproject_edges(other, to, true)?;
    let mut entry = serde_json::json!({ "layer": other.id, "transformation": t });
    if let Some(v) = edges_info(&shift, &mut ctx.warnings) {
        entry["edges"] = v;
    }
    match ctx.info.get_mut("aligned") {
        Some(Value::Array(a)) => a.push(entry),
        _ => {
            ctx.info.insert("aligned".into(), Value::Array(vec![entry]));
        }
    }
    Ok(Cow::Owned(out))
}

/// What the answer says about the vertices a reprojection added to long edges; `None` when it
/// added none.
pub(crate) fn edges_info(shift: &agis_io::EdgeShift, warnings: &mut Vec<String>) -> Option<Value> {
    if shift.left_m > agis_io::crs::EDGE_TOLERANCE_M {
        warnings.push(format!(
            "vertices were added to long edges, but some are still up to {:.1} m off: keeping all \
             within {} m would take too many vertices",
            shift.left_m,
            agis_io::crs::EDGE_TOLERANCE_M
        ));
    }
    if shift.unchecked_edges > 0 {
        warnings.push(format!(
            "{} long edge(s) span over 180° of longitude, cross the antimeridian or cross places \
             this CRS cannot show; they were left straight and can be far off",
            shift.unchecked_edges
        ));
    }
    (shift.added_vertices > 0).then(|| {
        serde_json::json!({
            "added_vertices": shift.added_vertices,
            "max_shift_m": (shift.max_shift_m * 100.0).round() / 100.0,
        })
    })
}

/// Polygonal geometries as a multipolygon; `None` for anything else.
pub(crate) fn as_multi_polygon(g: &Geometry<f64>) -> Option<MultiPolygon<f64>> {
    match g {
        Geometry::Polygon(p) => Some(MultiPolygon(vec![p.clone()])),
        Geometry::MultiPolygon(m) => Some(m.clone()),
        Geometry::Rect(r) => Some(MultiPolygon(vec![r.to_polygon()])),
        Geometry::Triangle(t) => Some(MultiPolygon(vec![t.to_polygon()])),
        _ => None,
    }
}

pub(crate) fn is_polygonal(g: &Geometry<f64>) -> bool {
    matches!(
        g,
        Geometry::Polygon(_)
            | Geometry::MultiPolygon(_)
            | Geometry::Rect(_)
            | Geometry::Triangle(_)
    )
}

/// A multipolygon result as a geometry: `None` when empty, a `Polygon` when it has one part.
pub(crate) fn from_multi_polygon(mut m: MultiPolygon<f64>) -> Option<Geometry<f64>> {
    m.0.retain(|p: &Polygon<f64>| p.exterior().0.len() >= 4);
    match m.0.len() {
        0 => None,
        1 => Some(Geometry::Polygon(m.0.pop().expect("one part"))),
        _ => Some(Geometry::MultiPolygon(m)),
    }
}

/// Every polygon of a layer as one multipolygon, for use as an overlay or mask. Errors when
/// the layer has other geometries.
pub(crate) fn polygons_of(layer: &Layer, role: &str) -> Result<Vec<(usize, MultiPolygon<f64>)>> {
    let mut out = vec![];
    for (i, f) in layer.features.iter().enumerate() {
        let Some(g) = &f.geometry else { continue };
        match as_multi_polygon(g) {
            Some(m) => out.push((i, m)),
            None => {
                return Err(invalid(format!(
                    "the {role} layer `{}` must have polygons, but feature {i} is a {}; use \
                     `buffer` to turn points or lines into areas",
                    layer.id,
                    agis_core::geom::type_name(g)
                )));
            }
        }
    }
    Ok(out)
}

/// Refuses lines and polygons with a coordinate that is NaN or infinite, as a Shapefile may have:
/// an overlay has no right answer for them. A point like that is just nowhere.
pub(crate) fn require_finite(layer: &Layer) -> Result<()> {
    for (i, f) in layer.features.iter().enumerate() {
        let Some(g) = &f.geometry else { continue };
        if matches!(g, Geometry::Point(_) | Geometry::MultiPoint(_)) {
            continue;
        }
        let mut finite = true;
        agis_core::geom::for_each_coord(g, &mut |c| finite &= c.x.is_finite() && c.y.is_finite());
        if !finite {
            return Err(invalid(format!(
                "feature {i} of `{}` (counting from 0) has a coordinate that is NaN or infinite; \
                 fix the data or leave the feature out with `filter`",
                layer.id
            )));
        }
    }
    Ok(())
}

/// The layer with its invalid polygons (self-intersections, bow-ties, rings that touch)
/// repaired, as `ST_MakeValid` would: overlays on invalid input can silently lose parts, so
/// they are fixed first, with a warning. Borrowed as it is when everything is valid.
pub(crate) fn repaired<'a>(layer: &'a Layer, warnings: &mut Vec<String>) -> Cow<'a, Layer> {
    use geo::MakeValid;
    let bad: Vec<usize> = crate::par::map_slow(&layer.features, |f| {
        f.geometry
            .as_ref()
            .is_some_and(|g| is_polygonal(g) && !agis_io::valid::is_valid(g))
    })
    .into_iter()
    .enumerate()
    .filter(|(_, b)| *b)
    .map(|(i, _)| i)
    .collect();
    if bad.is_empty() {
        return Cow::Borrowed(layer);
    }
    let mut fixed = layer.clone();
    let mut failed = vec![];
    for &i in &bad {
        let g = fixed.features[i].geometry.as_mut().expect("has a geometry");
        let mp = as_multi_polygon(g).expect("polygonal");
        match mp.make_valid() {
            Ok(m) => {
                *g = from_multi_polygon(m).unwrap_or(Geometry::MultiPolygon(MultiPolygon(vec![])))
            }
            Err(_) => failed.push(i),
        }
    }
    warnings.push(format!(
        "{} feature(s) of `{}` have invalid polygons (self-intersections or similar; first: \
         feature {}) and were repaired for this step with the even-odd rule, like ST_MakeValid",
        bad.len(),
        layer.id,
        bad[0]
    ));
    if !failed.is_empty() {
        warnings.push(format!(
            "{} of them could not be repaired (first: feature {}) and are used as they are",
            failed.len(),
            failed[0]
        ));
    }
    Cow::Owned(fixed)
}

/// Field names of a layer, in order of first appearance.
pub(crate) fn field_names(layer: &Layer) -> Vec<String> {
    layer.fields().into_iter().map(|f| f.name).collect()
}

/// Checks that every named field exists in the layer.
/// An empty layer passes: it has no features to name its fields, and nothing to process.
pub(crate) fn check_fields(layer: &Layer, names: &[String], param: &str) -> Result<()> {
    if layer.features.is_empty() {
        return Ok(());
    }
    let have = field_names(layer);
    for n in names {
        if !have.contains(n) {
            return Err(invalid(format!(
                "`{param}`: layer `{}` has no field `{n}`; its fields are: {}",
                layer.id,
                if have.is_empty() {
                    "(none)".into()
                } else {
                    have.join(", ")
                }
            )));
        }
    }
    Ok(())
}

/// How fields of a second layer are added to features of the first.
pub(crate) struct FieldMerge {
    /// (name in the source, name in the output)
    pub columns: Vec<(String, String)>,
}

impl FieldMerge {
    /// Plans the copy of `fields` (all of `from`'s fields when `None`) into `into`, with an
    /// optional prefix. A name already taken gets `_2`, `_3`, … and a warning.
    pub fn plan(
        into: &Layer,
        from: &Layer,
        fields: Option<&[String]>,
        skip: &[&str],
        prefix: &str,
        warnings: &mut Vec<String>,
    ) -> Result<FieldMerge> {
        let names = match fields {
            Some(f) => {
                check_fields(from, f, "fields")?;
                f.to_vec()
            }
            None => field_names(from)
                .into_iter()
                .filter(|n| !skip.contains(&n.as_str()))
                .collect(),
        };
        let mut taken: Vec<String> = field_names(into);
        let mut renamed = vec![];
        let mut columns = vec![];
        for n in names {
            let wanted = format!("{prefix}{n}");
            let mut out = wanted.clone();
            let mut k = 2;
            while taken.contains(&out) {
                out = format!("{wanted}_{k}");
                k += 1;
            }
            if out != wanted {
                renamed.push(format!("`{wanted}` → `{out}`"));
            }
            taken.push(out.clone());
            columns.push((n, out));
        }
        if !renamed.is_empty() {
            warnings.push(format!(
                "fields of `{}` renamed because `{}` already has them: {} (set `prefix` to \
                 choose names)",
                from.id,
                into.id,
                renamed.join(", ")
            ));
        }
        Ok(FieldMerge { columns })
    }

    /// Adds the planned fields of `src` (or nulls, when there is no match) to `props`.
    pub fn apply(&self, props: &mut Map<String, Value>, src: Option<&Map<String, Value>>) {
        for (from, to) in &self.columns {
            let v = src
                .and_then(|s| s.get(from))
                .cloned()
                .unwrap_or(Value::Null);
            props.insert(to.clone(), v);
        }
    }
}

/// A new layer with the id and CRS of `like`.
pub(crate) fn layer_like(like: &Layer, features: Vec<Feature>) -> Layer {
    Layer {
        id: like.id.clone(),
        crs: like.crs,
        features,
    }
}

/// Checks a distance-like parameter: finite and within bounds.
pub(crate) fn check_number(name: &str, v: f64, min: f64, max: f64) -> Result<f64> {
    if !v.is_finite() || v < min || v > max {
        return Err(invalid(format!(
            "`{name}` must be a number from {min} to {max}, got {v}"
        )));
    }
    Ok(v)
}

/// What the decimals of a measure mean, told with every measure (research 03 §5.1).
pub(crate) const MEASURE_ACCURACY: &str = "values keep 4 decimals so that every platform gives \
    the same numbers, not because they are that exact: their accuracy is that of the input \
    geometries (typically centimetres to metres for positions; for an area, about perimeter × \
    position error). Round them when reporting";

/// A measured length, distance or area as a JSON number, rounded to 4
/// decimals (0.1 mm, like coordinates on write). The rounding also hides
/// last-bit differences between the maths libraries of different systems
/// (`hypot`, trigonometry), so the same input gives the same output
/// everywhere.
pub(crate) fn measure_value(v: Option<f64>) -> Value {
    v.map(|x| (x * 1e4).round() / 1e4)
        .and_then(serde_json::Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

/// How a planar measure was made, with the scale error of the projection where A-GIS knows it.
pub(crate) fn planar_method(crs: Crs, what: &str) -> String {
    let scale = if [3059, 10306].contains(&crs.epsg) {
        "in Latvia TM within about ±0.1 % (−0.04 % for lengths and −0.08 % for areas at Riga)"
            .to_string()
    } else if crs.epsg == 3035 {
        "none for areas: EPSG:3035 is equal-area".to_string()
    } else {
        "up to about 0.04 % in a UTM zone, more far from the central meridian".to_string()
    };
    format!(
        "planar, in {crs}: grid {what}, which differs from the ellipsoidal value by the scale \
         of the projection ({scale}); pass \"geodesic\": true to measure on the ellipsoid"
    )
}
