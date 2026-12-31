//! Overlays between layers: intersect, difference, union, dissolve, clip.
//!
//! Booleans come from `geo` (`i_overlay`). Each feature is only compared with the overlay
//! features whose envelopes meet its own, found through an R-tree.

use super::{Ctx, OneOrMany};
use crate::mask::{Cover, Mask};
use crate::par;
use crate::util::{
    FieldMerge, align, as_multi_polygon, check_fields, from_multi_polygon, invalid, is_polygonal,
    layer_like, polygons_of, repaired, require_finite,
};
use agis_core::geo_types::{Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon};
use agis_core::{Feature, Layer, Result};
use geo::bool_ops::FillRule;
use geo::orient::{Direction, Orient};
use geo::{Area, BooleanOps, Euclidean, Intersects, Length, unary_union};
use serde::Deserialize;
use serde_json::{Map, Value};

/// The union of some polygons, wound either way.
///
/// `unary_union` takes the winding order of the first ring for all of them and silently drops
/// polygons wound the other way. Layers do mix them: Shapefile exteriors are clockwise, results
/// of `i_overlay` are not, and `difference` passes on untouched features as they came.
pub(crate) fn union_all(parts: &[MultiPolygon<f64>]) -> MultiPolygon<f64> {
    let parts: Vec<MultiPolygon<f64>> =
        parts.iter().map(|p| p.orient(Direction::Default)).collect();
    unary_union(parts.iter())
}

fn lines_of(g: &Geometry<f64>) -> Option<MultiLineString<f64>> {
    match g {
        Geometry::Line(l) => Some(MultiLineString(vec![LineString(vec![l.start, l.end])])),
        Geometry::LineString(l) => Some(MultiLineString(vec![l.clone()])),
        Geometry::MultiLineString(m) => Some(m.clone()),
        _ => None,
    }
}

fn from_lines(mut m: MultiLineString<f64>) -> Option<Geometry<f64>> {
    m.0.retain(|l| l.0.len() >= 2);
    match m.0.len() {
        0 => None,
        1 => Some(Geometry::LineString(m.0.pop().expect("one line"))),
        _ => Some(Geometry::MultiLineString(m)),
    }
}

fn nonzero(g: Option<Geometry<f64>>) -> Option<Geometry<f64>> {
    g.filter(|g| !is_polygonal(g) || g.unsigned_area() > 0.0)
}

/// The part of `g` inside `mask` (or outside it, with `invert`); `None` when nothing is left.
pub(crate) fn clip_geom(
    g: &Geometry<f64>,
    mask: &MultiPolygon<f64>,
    invert: bool,
) -> Option<Geometry<f64>> {
    if let Some(mp) = as_multi_polygon(g) {
        let r = if invert {
            mp.difference(mask)
        } else {
            mp.intersection(mask)
        };
        return nonzero(from_multi_polygon(r));
    }
    if let Some(ls) = lines_of(g) {
        return from_lines(mask.clip(&ls, invert));
    }
    match g {
        Geometry::Point(p) => (mask.intersects(p) != invert).then(|| g.clone()),
        Geometry::MultiPoint(m) => {
            let kept: Vec<_> =
                m.0.iter()
                    .filter(|p| mask.intersects(*p) != invert)
                    .copied()
                    .collect();
            match kept.len() {
                0 => None,
                1 => Some(Geometry::Point(kept[0])),
                _ => Some(Geometry::MultiPoint(MultiPoint(kept))),
            }
        }
        Geometry::GeometryCollection(c) => {
            let parts: Vec<_> =
                c.0.iter()
                    .filter_map(|g| clip_geom(g, mask, invert))
                    .collect();
            (!parts.is_empty()).then(|| Geometry::GeometryCollection(parts.into()))
        }
        _ => None,
    }
}

/// A geometry that lies wholly inside a mask, in the form that cutting would give it: one part of
/// a multi-geometry stands alone.
fn whole(g: &Geometry<f64>) -> Option<Geometry<f64>> {
    nonzero(match g {
        Geometry::MultiPolygon(m) => from_multi_polygon(m.clone()),
        Geometry::LineString(_) | Geometry::MultiLineString(_) => {
            // The overlay drops lines without length too.
            let mut m = lines_of(g)?;
            m.0.retain(|l| Euclidean.length(l) > 0.0);
            from_lines(m)
        }
        Geometry::MultiPoint(m) if m.0.len() == 1 => Some(Geometry::Point(m.0[0])),
        g => Some(g.clone()),
    })
}

/// The part of `g` inside the polygons of all features of `mask` together (or outside them,
/// with `invert`).
fn clip_by_all(g: &Geometry<f64>, mask: &Mask, invert: bool) -> Option<Geometry<f64>> {
    let mut near = vec![];
    for (_, cover) in mask.covers(g) {
        match cover {
            Cover::Whole => return if invert { None } else { whole(g) },
            Cover::Partly(m) => near.push(m),
        }
    }
    match near.as_slice() {
        [] => invert.then(|| g.clone()),
        [m] => clip_geom(g, m, invert),
        // A point is asked about each polygon, so it needs no union. That is exact as well: a
        // union rounds, and a point on a border could fall outside.
        _ if matches!(g, Geometry::Point(_) | Geometry::MultiPoint(_)) => {
            clip_geom(g, &near.into_iter().flatten().collect(), invert)
        }
        // The lines within a collection still go through the union.
        _ => match lines_of(g) {
            // A line is cut by all of them at once, wound alike so that they add up. A union
            // first would round their borders away from a line that runs along them.
            Some(line) => {
                let all: MultiPolygon<f64> = near.into_iter().flatten().collect();
                let all = all.orient(Direction::Default);
                from_lines(all.clip_with_fill_rule(&line, invert, FillRule::NonZero))
            }
            None => clip_geom(g, &union_all(&near), invert),
        },
    }
}

fn mask_of(layer: &Layer, role: &str) -> Result<Mask> {
    let mut table = vec![None; layer.features.len()];
    for (i, mp) in polygons_of(layer, role)? {
        table[i] = Some(mp);
    }
    Ok(Mask::new(table))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct IntersectParams {
    input: String,
    overlay: String,
    fields: Option<Vec<String>>,
    #[serde(default)]
    prefix: String,
}

/// Pieces of `a`'s features inside `b`'s polygons, with the attributes of both.
fn intersections(a: &Layer, b: &Layer, merge: &FieldMerge, ctx: &mut Ctx) -> Result<Vec<Feature>> {
    let mask = mask_of(b, "overlay")?;
    let pieces: Vec<Vec<Feature>> = par::map(&a.features, |_, f| {
        let Some(g) = &f.geometry else { return vec![] };
        mask.covers(g)
            .into_iter()
            .filter_map(|(i, cover)| {
                let piece = match cover {
                    Cover::Whole => whole(g),
                    Cover::Partly(m) => clip_geom(g, &m, false),
                }?;
                let mut properties = f.properties.clone();
                merge.apply(&mut properties, Some(&b.features[i].properties));
                Some(Feature {
                    geometry: Some(piece),
                    properties,
                })
            })
            .collect()
    });
    let n: usize = pieces.iter().map(Vec::len).sum();
    ctx.check_count(n, "`intersect`")?;
    Ok(pieces.into_iter().flatten().collect())
}

pub(crate) fn intersect(p: IntersectParams, ctx: &mut Ctx) -> Result<Layer> {
    let a = ctx.layer(&p.input)?;
    let b = align(a, ctx.layer(&p.overlay)?, ctx)?;
    require_finite(a)?;
    require_finite(&b)?;
    let a = repaired(a, &mut ctx.warnings);
    let b = repaired(&b, &mut ctx.warnings).into_owned();
    let a = a.as_ref();
    let merge = FieldMerge::plan(
        a,
        &b,
        p.fields.as_deref(),
        &[],
        &p.prefix,
        &mut ctx.warnings,
    )?;
    let features = intersections(a, &b, &merge, ctx)?;
    Ok(layer_like(a, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DifferenceParams {
    input: String,
    overlay: String,
}

/// Each feature of `a` minus the polygons of `b`; features erased entirely are counted.
fn differences(a: &Layer, b: &Layer) -> Result<(Vec<Feature>, usize)> {
    let mask = mask_of(b, "overlay")?;
    let parts: Vec<Option<Feature>> = par::map(&a.features, |_, f| {
        let Some(g) = &f.geometry else {
            return Some(f.clone());
        };
        clip_by_all(g, &mask, true).map(|g| Feature {
            geometry: Some(g),
            properties: f.properties.clone(),
        })
    });
    let erased = parts.iter().filter(|p| p.is_none()).count();
    Ok((parts.into_iter().flatten().collect(), erased))
}

pub(crate) fn difference(p: DifferenceParams, ctx: &mut Ctx) -> Result<Layer> {
    let a = ctx.layer(&p.input)?;
    let b = align(a, ctx.layer(&p.overlay)?, ctx)?;
    require_finite(a)?;
    require_finite(&b)?;
    let a = repaired(a, &mut ctx.warnings);
    let b = repaired(&b, &mut ctx.warnings).into_owned();
    let a = a.as_ref();
    let (features, erased) = differences(a, &b)?;
    if erased > 0 {
        ctx.warn(format!(
            "{erased} feature(s) of `{}` lie entirely inside `{}` and are not in the result",
            a.id, b.id
        ));
    }
    Ok(layer_like(a, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnionParams {
    input: String,
    overlay: Option<String>,
    #[serde(default)]
    prefix: String,
}

pub(crate) fn union(p: UnionParams, ctx: &mut Ctx) -> Result<Layer> {
    let input = ctx.layer(&p.input)?;
    require_finite(input)?;
    let a = repaired(input, &mut ctx.warnings);
    let a = a.as_ref();
    let Some(overlay) = &p.overlay else {
        // Without an overlay: everything in one polygon, like dissolve without `by`.
        let parts: Vec<MultiPolygon<f64>> = polygons_of(a, "input")?
            .into_iter()
            .map(|(_, m)| m)
            .collect();
        let features = from_multi_polygon(union_all(&parts))
            .map(|g| Feature {
                geometry: Some(g),
                properties: Default::default(),
            })
            .into_iter()
            .collect();
        return Ok(layer_like(a, features));
    };
    let b = align(a, ctx.layer(overlay)?, ctx)?;
    require_finite(&b)?;
    let b = repaired(&b, &mut ctx.warnings).into_owned();
    polygons_of(a, "input")?;
    let merge = FieldMerge::plan(a, &b, None, &[], &p.prefix, &mut ctx.warnings)?;
    let mut features = intersections(a, &b, &merge, ctx)?;
    // A − B keeps A's attributes, with B's fields empty; B − A the other way round.
    let (a_only, _) = differences(a, &b)?;
    for mut f in a_only {
        merge.apply(&mut f.properties, None);
        features.push(f);
    }
    let (b_only, _) = differences(&b, a)?;
    let a_fields = crate::util::field_names(a);
    for f in b_only {
        let mut properties: Map<String, Value> =
            a_fields.iter().map(|n| (n.clone(), Value::Null)).collect();
        merge.apply(&mut properties, Some(&f.properties));
        features.push(Feature {
            geometry: f.geometry,
            properties,
        });
    }
    Ok(layer_like(a, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DissolveParams {
    input: String,
    by: Option<OneOrMany>,
}

/// One geometry from many: polygons are unioned, points and lines collected.
fn merge_geometries(geoms: Vec<&Geometry<f64>>, layer: &str) -> Result<Option<Geometry<f64>>> {
    if geoms.is_empty() {
        return Ok(None);
    }
    if geoms.iter().all(|g| is_polygonal(g)) {
        let parts: Vec<_> = geoms.iter().filter_map(|g| as_multi_polygon(g)).collect();
        return Ok(from_multi_polygon(union_all(&parts)));
    }
    if geoms.iter().all(|g| lines_of(g).is_some()) {
        let lines: Vec<LineString<f64>> = geoms
            .iter()
            .filter_map(|g| lines_of(g))
            .flat_map(|m| m.0)
            .collect();
        return Ok(from_lines(MultiLineString(lines)));
    }
    let points: Option<Vec<_>> = geoms
        .iter()
        .map(|g| match g {
            Geometry::Point(p) => Some(vec![*p]),
            Geometry::MultiPoint(m) => Some(m.0.clone()),
            _ => None,
        })
        .collect();
    match points {
        Some(p) => {
            let p: Vec<_> = p.into_iter().flatten().collect();
            Ok(Some(if p.len() == 1 {
                Geometry::Point(p[0])
            } else {
                Geometry::MultiPoint(MultiPoint(p))
            }))
        }
        None => Err(invalid(format!(
            "layer `{layer}` mixes polygons, lines and points; dissolve one kind at a time \
             (filter first, or buffer points and lines into polygons)"
        ))),
    }
}

pub(crate) fn dissolve(p: DissolveParams, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    let layer = repaired(layer, &mut ctx.warnings);
    let layer = layer.as_ref();
    let by = p.by.map(OneOrMany::into_vec).unwrap_or_default();
    check_fields(layer, &by, "by")?;
    // Groups in order of first appearance, keyed by their values as JSON.
    let mut keys: Vec<String> = vec![];
    let mut groups: std::collections::HashMap<String, (Map<String, Value>, Vec<usize>)> =
        Default::default();
    for (i, f) in layer.features.iter().enumerate() {
        let values: Map<String, Value> = by
            .iter()
            .map(|k| {
                (
                    k.clone(),
                    f.properties.get(k).cloned().unwrap_or(Value::Null),
                )
            })
            .collect();
        let key = serde_json::to_string(&values).expect("serialisable");
        groups
            .entry(key.clone())
            .or_insert_with(|| {
                keys.push(key);
                (values, vec![])
            })
            .1
            .push(i);
    }
    let groups: Vec<(Map<String, Value>, Vec<usize>)> = keys
        .iter()
        .map(|k| groups.remove(k).expect("key"))
        .collect();
    let merged = par::map(&groups, |_, (_, members)| {
        merge_geometries(
            members
                .iter()
                .filter_map(|&i| layer.features[i].geometry.as_ref())
                .collect(),
            &layer.id,
        )
    });
    let mut features = vec![];
    for ((mut properties, members), g) in groups.into_iter().zip(merged) {
        properties.insert("count".into(), Value::from(members.len()));
        features.push(Feature {
            geometry: g?,
            properties,
        });
    }
    Ok(layer_like(layer, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipParams {
    input: String,
    mask: String,
}

pub(crate) fn clip(p: ClipParams, ctx: &mut Ctx) -> Result<Layer> {
    let a = ctx.layer(&p.input)?;
    let mask = align(a, ctx.layer(&p.mask)?, ctx)?;
    require_finite(a)?;
    require_finite(&mask)?;
    let mask = repaired(&mask, &mut ctx.warnings).into_owned();
    let a = repaired(a, &mut ctx.warnings);
    let a = a.as_ref();
    let mask = mask_of(&mask, "mask")?;
    let clipped: Vec<Option<Feature>> = par::map(&a.features, |_, f| {
        let g = f.geometry.as_ref()?;
        clip_by_all(g, &mask, false).map(|g| Feature {
            geometry: Some(g),
            properties: f.properties.clone(),
        })
    });
    let outside = clipped.iter().filter(|c| c.is_none()).count();
    if outside > 0 {
        ctx.warn(format!(
            "{outside} feature(s) of `{}` are outside the mask (or have no geometry) and are \
             not in the result",
            a.id
        ));
    }
    Ok(layer_like(a, clipped.into_iter().flatten().collect()))
}

/// Pieces and holes thinner than this (4πA/P² of the ring, 1 for a circle) may be slivers.
const SLIVER_THINNESS: f64 = 0.05;
/// ... if they are also narrower than this on average (2A/P), in metres: a road corridor is
/// thin but metres wide; a sliver from borders that almost match is centimetres wide.
const SLIVER_WIDTH_M: f64 = 1.0;
/// The same in degrees (about 1 m of latitude).
const SLIVER_WIDTH_DEG: f64 = 1e-5;
/// Pieces smaller than this, in m², are reported as slivers in a CRS in metres.
const SLIVER_AREA_M2: f64 = 1.0;

#[derive(Default)]
struct Slivers {
    pieces: usize,
    holes: usize,
    area: f64,
    features: Vec<usize>,
    /// Whether the CRS is in metres, so that the area test applies and the area is in m².
    metres: bool,
    geographic: bool,
}

/// Whether a ring encloses a sliver: thin (by the ring alone, so holes don't make a polygon
/// look thin) and narrow, or tiny. Returns its area when it does.
fn sliver_ring(r: &geo::LineString<f64>, s: &Slivers) -> Option<f64> {
    use geo::{Area, Euclidean, Length};
    let a = geo::Polygon::new(r.clone(), vec![]).unsigned_area();
    let p = Euclidean.length(r);
    if p <= 0.0 {
        return None;
    }
    let thin = 4.0 * std::f64::consts::PI * a / (p * p) < SLIVER_THINNESS;
    let width = 2.0 * a / p;
    let narrow = if s.metres {
        width < SLIVER_WIDTH_M
    } else if s.geographic {
        width < SLIVER_WIDTH_DEG
    } else {
        true
    };
    ((thin && narrow) || (s.metres && a < SLIVER_AREA_M2)).then_some(a)
}

/// The thin and narrow (or tiny) pieces and holes of a layer. Never fails: with a CRS it
/// cannot look up, the layer is taken as of unknown units and only thinness applies.
fn slivers(layer: &Layer) -> Slivers {
    let info = layer.crs.and_then(|c| {
        let i = agis_io::crs::info(c).ok()?;
        Some((i, agis_io::crs::is_mercator(c).unwrap_or(true)))
    });
    let mut s = Slivers {
        metres: info
            .as_ref()
            .is_some_and(|(i, merc)| !i.geographic && i.units == "metre" && !merc),
        geographic: info.as_ref().is_some_and(|(i, _)| i.geographic),
        ..Default::default()
    };
    for (i, f) in layer.features.iter().enumerate() {
        let Some(mp) = f.geometry.as_ref().and_then(as_multi_polygon) else {
            continue;
        };
        let mut here = false;
        for p in &mp.0 {
            if let Some(a) = sliver_ring(p.exterior(), &s) {
                s.pieces += 1;
                s.area += a;
                here = true;
            }
            for h in p.interiors() {
                if let Some(a) = sliver_ring(h, &s) {
                    s.holes += 1;
                    s.area += a;
                    here = true;
                }
            }
        }
        if here {
            s.features.push(i);
        }
    }
    s
}

/// Reports the slivers an overlay made (research 02 §7): thin, narrow pieces, and thin, narrow
/// holes (the gaps that `dissolve` and `union` leave between borders that almost match), beyond
/// what its inputs already had. They are kept, not removed: whether a sliver is noise or a real
/// narrow area is for the user to decide. A diagnostic: it never fails the operation.
pub(crate) fn report_slivers(layer: &Layer, inputs: &[&Layer], ctx: &mut Ctx) {
    let s = slivers(layer);
    let before = inputs.iter().fold((0, 0), |(p, h), l| {
        let i = slivers(l);
        (p + i.pieces, h + i.holes)
    });
    if s.pieces <= before.0 && s.holes <= before.1 {
        return;
    }
    let first: Vec<String> = s.features.iter().take(5).map(usize::to_string).collect();
    let more = if s.features.len() > 5 { ", …" } else { "" };
    let size = if s.metres {
        format!(", {:.1} m² in all", s.area)
    } else {
        String::new()
    };
    let had = if before != (0, 0) {
        format!(
            " (the inputs had {} piece(s) and {} hole(s) like these)",
            before.0, before.1
        )
    } else {
        String::new()
    };
    let what = match (s.pieces, s.holes) {
        (p, 0) => format!("{p} sliver piece(s)"),
        (0, h) => format!("{h} sliver hole(s)"),
        (p, h) => format!("{p} sliver piece(s) and {h} sliver hole(s)"),
    };
    let rule = if s.metres {
        format!(
            "thinness 4πA/P² below {SLIVER_THINNESS} and under {SLIVER_WIDTH_M} m wide on \
             average, or under {SLIVER_AREA_M2} m²"
        )
    } else if s.geographic {
        format!(
            "thinness 4πA/P² below {SLIVER_THINNESS} and under {SLIVER_WIDTH_DEG}° wide on \
             average; measured in degrees, so only a rough guide"
        )
    } else {
        format!("thinness 4πA/P² below {SLIVER_THINNESS}")
    };
    ctx.warn(format!(
        "{what}{had} ({rule}) in features {}{more}{size}: often the result of borders that \
         almost but not quite match. They are kept; check whether they are noise before \
         removing anything",
        first.join(", ")
    ));
    ctx.info.insert(
        "slivers".into(),
        serde_json::json!({
            "pieces": s.pieces,
            "holes": s.holes,
            "features": s.features.len(),
            "area": if s.metres { serde_json::json!((s.area * 10.0).round() / 10.0) } else { Value::Null },
            "in_inputs": {"pieces": before.0, "holes": before.1},
        }),
    );
}
