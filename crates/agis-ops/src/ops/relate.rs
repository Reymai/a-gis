//! Relations between layers: spatial_join, nearest, distance.

use super::Ctx;
use crate::geodesic::GeodesicIndex;
use crate::index::{Index, Pos, PreparedArea, envelope, expand, overlap_warning};
use crate::par;
use crate::util::{
    FieldMerge, align, between_on_ellipsoid, check_number, crs_of, invalid, layer_like,
};
use agis_core::geo_types::Geometry;
use agis_core::{Feature, Layer, Result};
use geo::{Distance, Euclidean, Intersects, Within};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Predicate {
    Intersects,
    Within,
    Contains,
    WithinDistance,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum How {
    /// One row per input feature, with the first match (in the join layer's order).
    #[default]
    First,
    /// One row per match.
    All,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JoinParams {
    input: String,
    join: String,
    #[serde(default = "intersects")]
    predicate: Predicate,
    distance: Option<f64>,
    #[serde(default)]
    how: How,
    #[serde(default = "yes")]
    keep_unmatched: bool,
    fields: Option<Vec<String>>,
    #[serde(default)]
    prefix: String,
}

fn intersects() -> Predicate {
    Predicate::Intersects
}

fn yes() -> bool {
    true
}

fn test(pred: Predicate, g: &Geometry<f64>, other: &Geometry<f64>, d: f64) -> bool {
    match pred {
        Predicate::Intersects => g.intersects(other),
        Predicate::Within => g.is_within(other),
        Predicate::Contains => other.is_within(g),
        Predicate::WithinDistance => Euclidean.distance(g, other) <= d,
    }
}

/// The features of the join layer that `f` matches: at most two with `first` (enough to know
/// whether there were several).
fn join_one(
    f: &Feature,
    pred: Predicate,
    d: f64,
    first: bool,
    index: &Index,
    prepared: &[Option<PreparedArea>],
) -> Vec<usize> {
    let Some(g) = &f.geometry else { return vec![] };
    let mut out = vec![];
    if let (Geometry::Point(pt), Predicate::Intersects | Predicate::Within) = (g, pred) {
        for e in index.at_point(pt.0) {
            let hit = match &prepared[e.idx] {
                Some(area) => match area.locate(pt.0) {
                    Pos::Inside => true,
                    Pos::Boundary => pred == Predicate::Intersects,
                    Pos::Outside => false,
                },
                None => test(pred, g, e.geom, d),
            };
            if hit {
                out.push(e.idx);
                // One more is enough to know whether the point matched several.
                if first && out.len() > 1 {
                    break;
                }
            }
        }
        return out;
    }
    let Some(env) = envelope(g) else {
        return vec![];
    };
    for e in index.candidates(&expand(&env, d)) {
        if test(pred, g, e.geom, d) {
            out.push(e.idx);
            if first && out.len() > 1 {
                break;
            }
        }
    }
    out
}

pub(crate) fn spatial_join(p: JoinParams, ctx: &mut Ctx) -> Result<Layer> {
    let a = ctx.layer(&p.input)?;
    let b = align(a, ctx.layer(&p.join)?, ctx)?;
    let mut geodesic = false;
    let d = match (p.predicate, p.distance) {
        (Predicate::WithinDistance, Some(d)) => {
            geodesic = between_on_ellipsoid(a, &b, "distance", ctx)?;
            check_number("distance", d, 0.0, 1e8)?
        }
        (Predicate::WithinDistance, None) => {
            return Err(invalid(
                "`predicate`: \"within_distance\" needs `distance`, in the units of the CRS, or in metres \
                 for a layer in degrees",
            ));
        }
        (_, Some(_)) => {
            return Err(invalid(
                "`distance` is only used with \"predicate\": \"within_distance\"",
            ));
        }
        (_, None) => 0.0,
    };
    let merge = FieldMerge::plan(
        a,
        &b,
        p.fields.as_deref(),
        &[],
        &p.prefix,
        &mut ctx.warnings,
    )?;
    let index = Index::new(&b.features);
    let prepared: Vec<Option<PreparedArea>> = par::map(&b.features, |_, f| {
        f.geometry.as_ref().and_then(PreparedArea::new)
    });
    let geodesic = geodesic.then(|| GeodesicIndex::new(&b.features));
    let first = p.how == How::First;
    let pred = p.predicate;
    let budget = ctx.row_budget();
    let keep_unmatched = p.keep_unmatched;
    let search = |f: &Feature| {
        if budget.exhausted() {
            return vec![];
        }
        let out = match (&geodesic, &f.geometry) {
            (Some(index), Some(g)) => index.within(g, d),
            (Some(_), None) => vec![],
            (None, _) => join_one(f, pred, d, first, &index, &prepared),
        };
        budget.take(match (out.len(), first) {
            (0, _) => usize::from(keep_unmatched),
            (_, true) => 1,
            (n, false) => n,
        });
        out
    };
    let matches: Vec<Vec<usize>> = search_all(&a.features, geodesic.is_some(), search);
    // Past the budget the workers returned empty lists, so the counts below would be wrong;
    // this check fails first.
    budget.check("`spatial_join`")?;
    ctx.warnings.extend(overlap_warning(&prepared, &b.id));
    let several = matches.iter().filter(|m| m.len() > 1).count();
    let unmatched = matches.iter().filter(|m| m.is_empty()).count();
    let pairs: Vec<(usize, &Vec<usize>)> = matches.iter().enumerate().collect();
    let features: Vec<Vec<Feature>> = par::map(&pairs, |_, (i, m)| {
        let f = &a.features[*i];
        let row = |src: Option<usize>| {
            let mut properties = f.properties.clone();
            merge.apply(&mut properties, src.map(|j| &b.features[j].properties));
            Feature {
                geometry: f.geometry.clone(),
                properties,
            }
        };
        match (m.len(), first) {
            (0, _) if p.keep_unmatched => vec![row(None)],
            (0, _) => vec![],
            (_, true) => vec![row(Some(m[0]))],
            (_, false) => m.iter().map(|j| row(Some(*j))).collect(),
        }
    });
    if first && several > 0 {
        ctx.warn(format!(
            "{several} feature(s) of `{}` match more than one feature of `{}`; each got the \
             first match only. Use \"how\": \"all\" for one row per match",
            a.id, b.id
        ));
    }
    if unmatched > 0 {
        ctx.warn(format!(
            "{unmatched} feature(s) of `{}` match nothing in `{}`; {}",
            a.id,
            b.id,
            if p.keep_unmatched {
                "they are kept with empty join fields (\"keep_unmatched\": false drops them)"
            } else {
                "they are not in the result"
            }
        ));
    }
    Ok(layer_like(a, features.into_iter().flatten().collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NearestParams {
    input: String,
    target: String,
    #[serde(default = "one")]
    k: usize,
    max_distance: Option<f64>,
    fields: Option<Vec<String>>,
    #[serde(default)]
    prefix: String,
    #[serde(default = "yes")]
    keep_unmatched: bool,
}

/// Runs a search for every feature; geodesic searches between large polygons take long each.
fn search_all<R: Send>(
    features: &[Feature],
    geodesic: bool,
    search: impl Fn(&Feature) -> R + Sync,
) -> Vec<R> {
    if geodesic {
        par::map_slow(features, search)
    } else {
        par::map(features, |_, f| search(f))
    }
}

/// Nearest-neighbour search in the plane of the CRS, or in metres on the ellipsoid.
enum Search<'a> {
    Planar(Index<'a>),
    Geodesic(GeodesicIndex<'a>),
}

impl<'a> Search<'a> {
    fn new(features: &'a [Feature], geodesic: bool) -> Self {
        if geodesic {
            Search::Geodesic(GeodesicIndex::new(features))
        } else {
            Search::Planar(Index::new(features))
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Search::Planar(i) => i.is_empty(),
            Search::Geodesic(i) => i.is_empty(),
        }
    }

    fn nearest(&self, g: &Geometry<f64>, k: usize, max: Option<f64>) -> Vec<(usize, f64)> {
        match self {
            Search::Planar(i) => i.nearest(g, k, max),
            Search::Geodesic(i) => i.nearest(g, k, max),
        }
    }
}

fn one() -> usize {
    1
}

/// Most neighbours per feature.
const MAX_K: usize = 100;

/// Adds a numeric field, replacing (with a warning) a field of the same name.
fn set_number(f: &mut Feature, name: &str, v: Option<f64>) {
    f.properties
        .insert(name.to_string(), crate::util::measure_value(v));
}

fn warn_replaced(layer: &Layer, names: &[&str], ctx: &mut Ctx) {
    let fields = crate::util::field_names(layer);
    for n in names {
        if fields.iter().any(|f| f == n) {
            ctx.warn(format!("field `{n}` of `{}` is replaced", layer.id));
        }
    }
}

pub(crate) fn nearest(p: NearestParams, ctx: &mut Ctx) -> Result<Layer> {
    let a = ctx.layer(&p.input)?;
    let b = align(a, ctx.layer(&p.target)?, ctx)?;
    let geodesic = between_on_ellipsoid(a, &b, "max_distance", ctx)?;
    if !(1..=MAX_K).contains(&p.k) {
        return Err(invalid(format!(
            "`k` must be from 1 to {MAX_K}, got {}",
            p.k
        )));
    }
    let max = p
        .max_distance
        .map(|m| check_number("max_distance", m, 0.0, 1e8))
        .transpose()?;
    let merge = FieldMerge::plan(
        a,
        &b,
        p.fields.as_deref(),
        &[],
        &p.prefix,
        &mut ctx.warnings,
    )?;
    let (dist_field, rank_field) = ("nearest_distance", "nearest_rank");
    warn_replaced(a, &[dist_field, rank_field], ctx);
    let index = Search::new(&b.features, geodesic);
    let budget = ctx.row_budget();
    let search = |f: &Feature| {
        if budget.exhausted() {
            return vec![];
        }
        let near = match &f.geometry {
            Some(g) => index.nearest(g, p.k, max),
            None => vec![],
        };
        budget.take(if near.is_empty() {
            usize::from(p.keep_unmatched)
        } else {
            near.len()
        });
        near
    };
    let found: Vec<Vec<(usize, f64)>> = search_all(&a.features, geodesic, search);
    budget.check("`nearest`")?;
    let rows = found
        .iter()
        .map(|n| match n.len() {
            0 => usize::from(p.keep_unmatched),
            k => k,
        })
        .sum();
    let unmatched = found.iter().filter(|n| n.is_empty()).count();
    let mut features = Vec::with_capacity(rows);
    for (f, near) in a.features.iter().zip(&found) {
        if near.is_empty() {
            if p.keep_unmatched {
                let mut row = f.clone();
                merge.apply(&mut row.properties, None);
                set_number(&mut row, dist_field, None);
                set_number(&mut row, rank_field, None);
                features.push(row);
            }
            continue;
        }
        for (rank, (j, d)) in near.iter().enumerate() {
            let mut row = f.clone();
            merge.apply(&mut row.properties, Some(&b.features[*j].properties));
            set_number(&mut row, dist_field, Some(*d));
            row.properties
                .insert(rank_field.into(), Value::from(rank + 1));
            features.push(row);
        }
    }
    if unmatched > 0 {
        ctx.warn(format!(
            "{unmatched} feature(s) of `{}` have no neighbour in `{}`{}",
            a.id,
            b.id,
            max.map(|m| format!(" within {m}")).unwrap_or_default()
        ));
    }
    Ok(layer_like(a, features))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DistanceParams {
    input: String,
    target: String,
    field: Option<String>,
}

pub(crate) fn distance(p: DistanceParams, ctx: &mut Ctx) -> Result<Layer> {
    let a = ctx.layer(&p.input)?;
    let b = align(a, ctx.layer(&p.target)?, ctx)?;
    let geodesic = between_on_ellipsoid(a, &b, "distance", ctx)?;
    let units = if geodesic {
        "metre".into()
    } else {
        ctx.info.insert(
            "measure".into(),
            serde_json::json!({
                "method": format!(
                    "planar, in {}: grid distance, which differs from the ellipsoidal one by \
                     the scale of the projection",
                    crs_of(a)?
                ),
                "accuracy": crate::util::MEASURE_ACCURACY,
            }),
        );
        agis_io::crs::info(crs_of(a)?)?.units
    };
    let field = match p.field {
        Some(f) => f,
        None if units == "metre" => "distance_m".into(),
        None => {
            ctx.warn(format!(
                "the CRS of `{}` is in {units}, so distances are too",
                a.id
            ));
            "distance".into()
        }
    };
    warn_replaced(a, &[field.as_str()], ctx);
    let index = Search::new(&b.features, geodesic);
    if index.is_empty() {
        ctx.warn(format!(
            "`{}` has no geometries, so every distance is empty",
            b.id
        ));
    }
    let search = |f: &Feature| {
        let g = f.geometry.as_ref()?;
        index.nearest(g, 1, None).first().map(|(_, d)| *d)
    };
    let dists: Vec<Option<f64>> = search_all(&a.features, geodesic, search);
    let features = a
        .features
        .iter()
        .zip(dists)
        .map(|(f, d)| {
            let mut row = f.clone();
            set_number(&mut row, &field, d);
            row
        })
        .collect();
    Ok(layer_like(a, features))
}
