//! Overlays between layers: intersect, difference, union, dissolve, clip.
//!
//! Booleans come from `geo` (`i_overlay`). Each feature is only compared with the overlay
//! features whose envelopes meet its own, found through an R-tree.

use super::{Ctx, OneOrMany};
use crate::index::{Index, envelope};
use crate::par;
use crate::util::{
    FieldMerge, align, as_multi_polygon, check_fields, from_multi_polygon, invalid, is_polygonal,
    layer_like, polygons_of, repaired,
};
use agis_core::geo_types::{Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon};
use agis_core::{Feature, Layer, Result};
use geo::{Area, BooleanOps, Intersects, unary_union};
use serde::Deserialize;
use serde_json::{Map, Value};

/// The union of some polygons.
pub(crate) fn union_all(parts: &[MultiPolygon<f64>]) -> MultiPolygon<f64> {
    match parts {
        [] => MultiPolygon(vec![]),
        [one] => unary_union([one]),
        _ => unary_union(parts.iter()),
    }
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

/// The polygons of `overlay` whose envelopes meet `g`'s, as one multipolygon.
fn overlapping(
    g: &Geometry<f64>,
    index: &Index,
    polys: &[Option<MultiPolygon<f64>>],
) -> Option<MultiPolygon<f64>> {
    let env = envelope(g)?;
    let hits: Vec<MultiPolygon<f64>> = index
        .candidates(&env)
        .into_iter()
        .filter_map(|e| polys[e.idx].clone())
        .collect();
    match hits.len() {
        0 => None,
        1 => hits.into_iter().next(),
        _ => Some(union_all(&hits)),
    }
}

/// Polygons by feature index, `None` where a feature has no geometry.
fn polygon_table(layer: &Layer, role: &str) -> Result<Vec<Option<MultiPolygon<f64>>>> {
    let mut table = vec![None; layer.features.len()];
    for (i, mp) in polygons_of(layer, role)? {
        table[i] = Some(mp);
    }
    Ok(table)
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
    let polys = polygon_table(b, "overlay")?;
    let index = Index::new(&b.features);
    let pieces: Vec<Vec<Feature>> = par::map(&a.features, |_, f| {
        let Some(g) = &f.geometry else { return vec![] };
        let Some(env) = envelope(g) else {
            return vec![];
        };
        index
            .candidates(&env)
            .into_iter()
            .filter_map(|e| {
                let mask = polys[e.idx].as_ref()?;
                let piece = clip_geom(g, mask, false)?;
                let mut properties = f.properties.clone();
                merge.apply(&mut properties, Some(&b.features[e.idx].properties));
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
    let polys = polygon_table(b, "overlay")?;
    let index = Index::new(&b.features);
    let parts: Vec<Option<Feature>> = par::map(&a.features, |_, f| {
        let Some(g) = &f.geometry else {
            return Some(f.clone());
        };
        let geometry = match overlapping(g, &index, &polys) {
            None => Some(g.clone()),
            Some(mask) => clip_geom(g, &mask, true),
        };
        geometry.map(|g| Feature {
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
    let mask = repaired(&mask, &mut ctx.warnings).into_owned();
    let a = repaired(a, &mut ctx.warnings);
    let a = a.as_ref();
    let polys = polygon_table(&mask, "mask")?;
    let index = Index::new(&mask.features);
    let clipped: Vec<Option<Feature>> = par::map(&a.features, |_, f| {
        let g = f.geometry.as_ref()?;
        let m = overlapping(g, &index, &polys)?;
        clip_geom(g, &m, false).map(|g| Feature {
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

/// Pieces thinner than this (4πA/P², 1 for a circle) are reported as slivers.
const SLIVER_THINNESS: f64 = 0.05;
/// Pieces smaller than this, in m², are reported as slivers in a CRS in metres.
const SLIVER_AREA_M2: f64 = 1.0;

/// Counts the thin or tiny polygon pieces an overlay left (research 02 §7). They are kept, not
/// removed: whether a sliver is noise or a real narrow area is for the user to decide.
pub(crate) fn report_slivers(layer: &Layer, ctx: &mut Ctx) -> Result<()> {
    use geo::{Area, Euclidean, Length};
    let metres = match layer.crs {
        Some(c) => {
            let info = agis_io::crs::info(c)?;
            !info.geographic && info.units == "metre" && !agis_io::crs::is_mercator(c)?
        }
        None => false,
    };
    let (mut count, mut area, mut features) = (0usize, 0.0f64, vec![]);
    for (i, f) in layer.features.iter().enumerate() {
        let Some(mp) = f.geometry.as_ref().and_then(as_multi_polygon) else {
            continue;
        };
        let mut here = false;
        for p in &mp.0 {
            let a = p.unsigned_area();
            let perimeter: f64 = std::iter::once(p.exterior())
                .chain(p.interiors())
                .map(|r| Euclidean.length(r))
                .sum();
            if perimeter <= 0.0 {
                continue;
            }
            let thin = 4.0 * std::f64::consts::PI * a / (perimeter * perimeter);
            if thin < SLIVER_THINNESS || (metres && a < SLIVER_AREA_M2) {
                count += 1;
                area += a;
                here = true;
            }
        }
        if here {
            features.push(i);
        }
    }
    if count == 0 {
        return Ok(());
    }
    let first: Vec<String> = features.iter().take(5).map(usize::to_string).collect();
    let more = if features.len() > 5 { ", …" } else { "" };
    let size = if metres {
        format!(", {:.1} m² in all", area)
    } else {
        String::new()
    };
    ctx.warn(format!(
        "{count} sliver piece(s) (thinness 4πA/P² below {SLIVER_THINNESS}{}) in features {}{more}{size}: \
         often the result of borders that almost but not quite match. They are kept; drop them \
         with `area` and `filter` if they are noise",
        if metres { " or under 1 m²" } else { "" },
        first.join(", ")
    ));
    ctx.info.insert(
        "slivers".into(),
        serde_json::json!({
            "pieces": count,
            "features": features.len(),
            "area": if metres { serde_json::json!((area * 10.0).round() / 10.0) } else { Value::Null },
        }),
    );
    Ok(())
}
