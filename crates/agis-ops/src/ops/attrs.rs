//! Attribute operations: filter, join_table, aggregate.

use super::{Ctx, OneOrMany};
use crate::expr::Expr;
use crate::index::{Index, Pos, PreparedArea, envelope};
use crate::par;
use crate::util::{FieldMerge, align, check_fields, field_names, invalid, layer_like};
use agis_core::geo_types::Geometry;
use agis_core::{Feature, Layer, Result};
use geo::{Intersects, Within};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::collections::hash_map::Entry;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FilterParams {
    input: String,
    #[serde(rename = "where")]
    condition: String,
}

pub(crate) fn filter(p: FilterParams, ctx: &mut Ctx) -> Result<Layer> {
    let layer = ctx.layer(&p.input)?;
    // An empty layer has no fields to check names against; its result is empty anyway.
    let fields = field_names(layer);
    let checked = (!layer.features.is_empty()).then_some(fields.as_slice());
    let expr = Expr::parse_checked(&p.condition, checked)?;
    let keep = par::map(&layer.features, |_, f| {
        (
            expr.matches(&f.properties),
            !expr.non_boolean_flags(&f.properties).is_empty(),
        )
    });
    let unclear = keep.iter().filter(|(_, bad)| *bad).count();
    if unclear > 0 {
        let names: Vec<String> = layer
            .features
            .iter()
            .flat_map(|f| expr.non_boolean_flags(&f.properties))
            .map(|n| format!("`{n}`"))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        ctx.warn(format!(
            "{unclear} feature(s) were left out because {} holds a number or text, not true or \
             false, where a condition belongs; compare it instead, e.g. `n != 0` or \
             `flag = 'true'`",
            names.join(", ")
        ));
    }
    let features: Vec<Feature> = layer
        .features
        .iter()
        .zip(keep)
        .filter(|(_, (k, _))| *k)
        .map(|(f, _)| f.clone())
        .collect();
    if features.is_empty() && !layer.features.is_empty() {
        ctx.warn(format!(
            "no feature of `{}` matches; the result is empty",
            layer.id
        ));
    }
    Ok(layer_like(layer, features))
}

/// A join key: text as it is, numbers in their shortest form, so `15` matches `"15"` (but
/// `"015"` stays text and matches only `"015"`). NULL never matches.
fn key(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => Some(i.to_string()),
            (_, Some(u), _) => Some(u.to_string()),
            (_, _, Some(f)) if f.fract() == 0.0 && f.abs() < 1e15 => Some((f as i64).to_string()),
            (_, _, Some(f)) => Some(f.to_string()),
            _ => None,
        },
        other => Some(other.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JoinTableParams {
    input: String,
    table: String,
    on: Option<String>,
    left_on: Option<String>,
    right_on: Option<String>,
    fields: Option<Vec<String>>,
    #[serde(default)]
    prefix: String,
    #[serde(default = "yes")]
    keep_unmatched: bool,
}

fn yes() -> bool {
    true
}

pub(crate) fn join_table(p: JoinTableParams, ctx: &mut Ctx) -> Result<Layer> {
    let a = ctx.layer(&p.input)?;
    let t = ctx.layer(&p.table)?;
    let (left, right) = match (p.on, p.left_on, p.right_on) {
        (Some(on), None, None) => (on.clone(), on),
        (None, Some(l), Some(r)) => (l, r),
        _ => {
            return Err(invalid(
                "give either `on` (a field both have) or both `left_on` (field of `input`) and \
                 `right_on` (field of `table`)",
            ));
        }
    };
    check_fields(a, std::slice::from_ref(&left), "left_on")?;
    check_fields(t, std::slice::from_ref(&right), "right_on")?;
    let merge = FieldMerge::plan(
        a,
        t,
        p.fields.as_deref(),
        &[&right],
        &p.prefix,
        &mut ctx.warnings,
    )?;
    let mut rows: HashMap<String, usize> = HashMap::new();
    let mut duplicates = 0;
    for (i, f) in t.features.iter().enumerate() {
        if let Some(k) = key(f.properties.get(&right)) {
            match rows.entry(k) {
                Entry::Occupied(_) => duplicates += 1,
                Entry::Vacant(v) => {
                    v.insert(i);
                }
            }
        }
    }
    if duplicates > 0 {
        ctx.warn(format!(
            "{duplicates} row(s) of `{}` repeat a `{right}` value already seen; the first row \
             with each value is used",
            t.id
        ));
    }
    let mut unmatched = vec![];
    let mut features = vec![];
    for (i, f) in a.features.iter().enumerate() {
        let hit = key(f.properties.get(&left)).and_then(|k| rows.get(&k).copied());
        if hit.is_none() {
            unmatched.push(i);
            if !p.keep_unmatched {
                continue;
            }
        }
        let mut row = f.clone();
        merge.apply(&mut row.properties, hit.map(|j| &t.features[j].properties));
        features.push(row);
    }
    if !unmatched.is_empty() {
        let examples: Vec<String> = unmatched
            .iter()
            .take(3)
            .map(|&i| {
                a.features[i]
                    .properties
                    .get(&left)
                    .map_or("null".into(), Value::to_string)
            })
            .collect();
        ctx.warn(format!(
            "{} feature(s) of `{}` have no row in `{}` (for example `{left}` = {}); {}",
            unmatched.len(),
            a.id,
            t.id,
            examples.join(", "),
            if p.keep_unmatched {
                "they are kept with empty fields"
            } else {
                "they are not in the result"
            }
        ));
    }
    Ok(layer_like(a, features))
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum StatFn {
    Count,
    Sum,
    Mean,
    Min,
    Max,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Stat {
    #[serde(rename = "fn")]
    func: StatFn,
    field: Option<String>,
    #[serde(rename = "as")]
    name: Option<String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum ZonePredicate {
    Intersects,
    Within,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AggregateParams {
    input: String,
    source: Option<String>,
    by: Option<OneOrMany>,
    stats: Option<Vec<Stat>>,
    predicate: Option<ZonePredicate>,
}

#[derive(Default, Clone)]
struct Acc {
    n: usize,
    values: usize,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
}

fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

impl Acc {
    fn add(&mut self, v: Option<&Value>, numeric: bool) {
        self.n += 1;
        let present = v.is_some_and(|v| !v.is_null());
        if !numeric {
            self.values += usize::from(present);
            return;
        }
        if let Some(x) = number(v) {
            self.values += 1;
            self.sum += x;
            self.min = Some(self.min.map_or(x, |m| m.min(x)));
            self.max = Some(self.max.map_or(x, |m| m.max(x)));
        }
    }

    fn result(&self, f: StatFn, has_field: bool) -> Value {
        let num = |x: Option<f64>| {
            x.and_then(serde_json::Number::from_f64)
                .map_or(Value::Null, Value::Number)
        };
        match f {
            StatFn::Count if has_field => Value::from(self.values),
            StatFn::Count => Value::from(self.n),
            StatFn::Sum => num((self.values > 0).then_some(self.sum)),
            StatFn::Mean => num((self.values > 0).then(|| self.sum / self.values as f64)),
            StatFn::Min => num(self.min),
            StatFn::Max => num(self.max),
        }
    }
}

/// Output names of the statistics, checked against the source fields.
fn plan_stats(stats: &[Stat], source: &Layer) -> Result<Vec<(Stat, String)>> {
    let mut out: Vec<(Stat, String)> = vec![];
    for s in stats {
        if let Some(f) = &s.field {
            check_fields(source, std::slice::from_ref(f), "stats.field")?;
        } else if s.func != StatFn::Count {
            return Err(invalid(
                format!(
                    "`stats`: {:?} needs a `field` to work on, for example {{\"fn\": \"sum\", \
                 \"field\": \"population\"}}",
                    s.func
                )
                .to_lowercase(),
            ));
        }
        let fname = format!("{:?}", s.func).to_lowercase();
        let name = s.name.clone().unwrap_or_else(|| match &s.field {
            Some(f) if s.func == StatFn::Count => format!("count_{f}"),
            Some(f) => format!("{fname}_{f}"),
            None => "count".into(),
        });
        if out.iter().any(|(_, n)| *n == name) {
            return Err(invalid(format!(
                "`stats`: two statistics are both named `{name}`; give one an `as`"
            )));
        }
        out.push((s.clone(), name));
    }
    Ok(out)
}

pub(crate) fn aggregate(p: AggregateParams, ctx: &mut Ctx) -> Result<Layer> {
    let input = ctx.layer(&p.input)?;
    let stats = p.stats.clone().unwrap_or_else(|| {
        vec![Stat {
            func: StatFn::Count,
            field: None,
            name: None,
        }]
    });
    if stats.is_empty() {
        return Err(invalid(
            "`stats` is empty; for example [{\"fn\": \"count\"}]",
        ));
    }
    match (&p.source, p.by.clone()) {
        (Some(source), None) => {
            let source = align(input, ctx.layer(source)?, &mut ctx.warnings)?;
            let plan = plan_stats(&stats, &source)?;
            aggregate_zones(input, &source, &plan, p.predicate, ctx)
        }
        (None, Some(by)) => {
            if p.predicate.is_some() {
                return Err(invalid("`predicate` is only used with `source`"));
            }
            let plan = plan_stats(&stats, input)?;
            aggregate_groups(input, &by.into_vec(), &plan)
        }
        _ => Err(invalid(
            "give either `source` (a layer whose features are counted and summed into the \
             zones of `input`) or `by` (fields of `input` to group by)",
        )),
    }
}

fn finish(props: &mut Map<String, Value>, accs: &[Acc], plan: &[(Stat, String)]) {
    for ((s, name), acc) in plan.iter().zip(accs) {
        props.insert(name.clone(), acc.result(s.func, s.field.is_some()));
    }
}

fn accumulate(accs: &mut [Acc], plan: &[(Stat, String)], props: &Map<String, Value>) {
    for ((s, _), acc) in plan.iter().zip(accs.iter_mut()) {
        let numeric = s.func != StatFn::Count;
        acc.add(s.field.as_ref().and_then(|f| props.get(f)), numeric);
    }
}

fn aggregate_zones(
    zones: &Layer,
    source: &Layer,
    plan: &[(Stat, String)],
    predicate: Option<ZonePredicate>,
    ctx: &mut Ctx,
) -> Result<Layer> {
    let pred = predicate.unwrap_or(ZonePredicate::Intersects);
    let existing = field_names(zones);
    for (_, name) in plan {
        if existing.contains(name) {
            ctx.warn(format!("field `{name}` of `{}` is replaced", zones.id));
        }
    }
    let index = Index::new(&zones.features);
    let prepared: Vec<Option<PreparedArea>> = par::map(&zones.features, |_, f| {
        f.geometry.as_ref().and_then(PreparedArea::new)
    });
    let hits: Vec<Vec<usize>> = par::map(&source.features, |_, f| {
        let Some(g) = &f.geometry else { return vec![] };
        if let Geometry::Point(pt) = g {
            return index
                .at_point(pt.0)
                .into_iter()
                .filter(|e| match &prepared[e.idx] {
                    Some(area) => match area.locate(pt.0) {
                        Pos::Inside => true,
                        Pos::Boundary => pred == ZonePredicate::Intersects,
                        Pos::Outside => false,
                    },
                    None => g.intersects(e.geom),
                })
                .map(|e| e.idx)
                .collect();
        }
        let Some(env) = envelope(g) else {
            return vec![];
        };
        index
            .candidates(&env)
            .into_iter()
            .filter(|e| match pred {
                ZonePredicate::Intersects => g.intersects(e.geom),
                ZonePredicate::Within => g.is_within(e.geom),
            })
            .map(|e| e.idx)
            .collect()
    });
    let mut accs = vec![vec![Acc::default(); plan.len()]; zones.features.len()];
    let mut outside = 0;
    for (f, zs) in source.features.iter().zip(&hits) {
        if zs.is_empty() && f.geometry.is_some() {
            outside += 1;
        }
        for &z in zs {
            accumulate(&mut accs[z], plan, &f.properties);
        }
    }
    if outside > 0 {
        ctx.warn(format!(
            "{outside} feature(s) of `{}` are in no zone of `{}` and are not counted",
            source.id, zones.id
        ));
    }
    let features = zones
        .features
        .iter()
        .zip(&accs)
        .map(|(f, acc)| {
            let mut row = f.clone();
            finish(&mut row.properties, acc, plan);
            row
        })
        .collect();
    Ok(layer_like(zones, features))
}

fn aggregate_groups(input: &Layer, by: &[String], plan: &[(Stat, String)]) -> Result<Layer> {
    check_fields(input, by, "by")?;
    let mut order: Vec<String> = vec![];
    let mut groups: HashMap<String, (Map<String, Value>, Vec<Acc>)> = HashMap::new();
    for f in &input.features {
        let values: Map<String, Value> = by
            .iter()
            .map(|k| {
                (
                    k.clone(),
                    f.properties.get(k).cloned().unwrap_or(Value::Null),
                )
            })
            .collect();
        let k = serde_json::to_string(&values).expect("serialisable");
        let entry = groups.entry(k.clone()).or_insert_with(|| {
            order.push(k);
            (values, vec![Acc::default(); plan.len()])
        });
        accumulate(&mut entry.1, plan, &f.properties);
    }
    let features = order
        .iter()
        .map(|k| {
            let (mut properties, accs) = groups.remove(k).expect("group");
            finish(&mut properties, &accs, plan);
            Feature {
                geometry: None,
                properties,
            }
        })
        .collect();
    Ok(Layer {
        id: input.id.clone(),
        crs: None,
        features,
    })
}
