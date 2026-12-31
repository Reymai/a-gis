//! The operations of `run`. Each takes its parameters as JSON (checked strictly: an unknown
//! or misspelt parameter is an error) and the layers it names, and returns a new layer.

use agis_core::{Error, Layer, Result};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

mod attrs;
mod create;
mod geometry;
pub(crate) mod overlay;
mod relate;

/// Limits that keep one step from exhausting memory.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Most features a step may produce.
    pub max_features: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_features: 5_000_000,
        }
    }
}

/// Where operations find the layers they name.
pub trait Layers {
    fn layer(&self, name: &str) -> Result<&Layer>;
}

/// What one operation gives back.
pub struct Output {
    pub layer: Layer,
    pub warnings: Vec<String>,
    /// Extra fields for the answer about the step, such as `transformation`.
    pub info: Map<String, Value>,
}

pub(crate) struct Ctx<'a> {
    pub layers: &'a dyn Layers,
    pub limits: Limits,
    pub warnings: Vec<String>,
    pub info: Map<String, Value>,
    /// Names of empty layers the step used: field names given for them cannot be checked.
    empty: std::cell::RefCell<Vec<String>>,
}

impl<'a> Ctx<'a> {
    pub fn layer(&self, name: &str) -> Result<&'a Layer> {
        let layer = self.layers.layer(name)?;
        if layer.features.is_empty() {
            let mut empty = self.empty.borrow_mut();
            if !empty.iter().any(|n| n == name) {
                empty.push(name.to_string());
            }
        }
        Ok(layer)
    }

    pub fn warn(&mut self, w: impl Into<String>) {
        self.warnings.push(w.into());
    }

    /// Fails when a step would produce more features than allowed.
    pub fn check_count(&self, n: usize, what: &str) -> Result<()> {
        if n > self.limits.max_features {
            return Err(Error::Refused(format!(
                "{what} would give {n} features, more than the limit of {}; filter the input \
                 or split the work",
                self.limits.max_features
            )));
        }
        Ok(())
    }

    /// Counts result rows while they are produced by parallel work, so a step that would
    /// exceed the feature limit stops early instead of first filling memory.
    pub fn row_budget(&self) -> RowBudget {
        RowBudget {
            produced: std::sync::atomic::AtomicUsize::new(0),
            limit: self.limits.max_features,
        }
    }
}

pub(crate) struct RowBudget {
    produced: std::sync::atomic::AtomicUsize,
    limit: usize,
}

impl RowBudget {
    /// Adds `n` rows; past the limit, `exhausted` tells the workers to stop.
    pub fn take(&self, n: usize) {
        self.produced
            .fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn exhausted(&self) -> bool {
        self.produced.load(std::sync::atomic::Ordering::Relaxed) > self.limit
    }

    /// The refusal for a step that passed the limit.
    pub fn check(&self, what: &str) -> Result<()> {
        if self.exhausted() {
            return Err(Error::Refused(format!(
                "{what} would give more than the limit of {} features; filter the input or \
                 split the work",
                self.limit
            )));
        }
        Ok(())
    }
}

pub(crate) fn params<T: DeserializeOwned>(op: &str, p: Map<String, Value>) -> Result<T> {
    serde_json::from_value(Value::Object(p)).map_err(|e| {
        Error::Invalid(format!(
            "{e}; `ops {op}` lists the parameters of `{op}` (CLI: agis ops {op})"
        ))
    })
}

/// Runs one operation. `p` holds its parameters, without `op` and `as`.
pub fn execute(
    op: &str,
    p: Map<String, Value>,
    layers: &dyn Layers,
    limits: Limits,
) -> Result<Output> {
    let mut ctx = Ctx {
        layers,
        limits,
        warnings: vec![],
        info: Map::new(),
        empty: Default::default(),
    };
    // The layers an overlay reads, to tell the slivers it made from those it was given.
    let sliver_inputs: Vec<String> = ["input", "overlay", "mask"]
        .iter()
        .filter_map(|k| p.get(*k).and_then(Value::as_str).map(str::to_owned))
        .collect();
    let layer = match op {
        "reproject" => geometry::reproject(params(op, p)?, &mut ctx),
        "buffer" => geometry::buffer(params(op, p)?, &mut ctx),
        "centroid" => geometry::centroid(params(op, p)?, &mut ctx),
        "simplify" => geometry::simplify(params(op, p)?, &mut ctx),
        "convex_hull" => geometry::convex_hull(params(op, p)?, &mut ctx),
        "area" => geometry::area(params(op, p)?, &mut ctx),
        "length" => geometry::length(params(op, p)?, &mut ctx),
        "intersect" => overlay::intersect(params(op, p)?, &mut ctx),
        "difference" => overlay::difference(params(op, p)?, &mut ctx),
        "union" => overlay::union(params(op, p)?, &mut ctx),
        "dissolve" => overlay::dissolve(params(op, p)?, &mut ctx),
        "clip" => overlay::clip(params(op, p)?, &mut ctx),
        "spatial_join" => relate::spatial_join(params(op, p)?, &mut ctx),
        "nearest" => relate::nearest(params(op, p)?, &mut ctx),
        "distance" => relate::distance(params(op, p)?, &mut ctx),
        "filter" => attrs::filter(params(op, p)?, &mut ctx),
        "sort" => attrs::sort(params(op, p)?, &mut ctx),
        "join_table" => attrs::join_table(params(op, p)?, &mut ctx),
        "aggregate" => attrs::aggregate(params(op, p)?, &mut ctx),
        "points_from_table" => create::points_from_table(params(op, p)?, &mut ctx),
        "bbox" => create::bbox(params(op, p)?, &mut ctx),
        "grid" => create::grid(params(op, p)?, &mut ctx),
        other => Err(unknown_op(other)),
    }?;
    ctx.check_count(layer.features.len(), &format!("`{op}`"))?;
    if matches!(
        op,
        "intersect" | "difference" | "union" | "clip" | "dissolve"
    ) {
        let inputs: Vec<&Layer> = sliver_inputs
            .iter()
            .filter_map(|n| ctx.layers.layer(n).ok())
            .collect();
        overlay::report_slivers(&layer, &inputs, &mut ctx);
    }
    // An empty layer has no features to name its fields, so a misspelt field passes here and
    // only fails on data that has features.
    for name in ctx.empty.take() {
        ctx.warnings.push(format!(
            "layer `{name}` has no features; any field names given for it were not checked"
        ));
    }
    Ok(Output {
        layer,
        warnings: ctx.warnings,
        info: ctx.info,
    })
}

fn unknown_op(op: &str) -> Error {
    let close: Vec<&str> = crate::OPS
        .iter()
        .copied()
        .filter(|o| o.contains(op) || op.contains(o) || edit_distance(o, op) <= 2)
        .collect();
    let hint = if close.is_empty() {
        format!("operations: {}", crate::OPS.join(", "))
    } else {
        format!("did you mean {}?", close.join(" or "))
    };
    Error::Invalid(format!("unknown operation `{op}`; {hint}"))
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != *cb);
            cur.push(sub.min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// A field name or a list of them, as `"by": "a"` or `"by": ["a", "b"]`.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    pub fn into_vec(self) -> Vec<String> {
        match self {
            OneOrMany::One(s) => vec![s],
            OneOrMany::Many(v) => v,
        }
    }
}
