//! Pipelines: the JSON that `run` executes.
//!
//! ```json
//! {
//!   "inputs":  {"addresses": "addresses.csv", "zones": {"path": "zones.geojson", "crs": 4326}},
//!   "steps": [
//!     {"op": "reproject", "input": "addresses", "crs": 3059, "as": "addr"},
//!     {"op": "spatial_join", "input": "addr", "join": "zones", "predicate": "within", "as": "addr_zone"}
//!   ],
//!   "outputs": {"addr_zone": "addr_zone.geojson"}
//! }
//! ```
//!
//! Steps run in order on the layers of a [`Session`]; each adds one layer. `inputs` and
//! `outputs` read and write files, and only when [`RunOptions::files`] allows it (the CLI).
//! Nothing is written unless every step succeeded, and outputs are written together: all are
//! encoded and written under temporary names, then moved into place, so one failing output
//! leaves none of the others behind. (With `overwrite`, a move that fails after others were
//! made cannot restore the files they replaced; moves within a directory rarely fail.)

use crate::ops::{self, Layers, Limits};
use agis_core::{Error, FieldInfo, Layer, Result, Session};
use agis_io::{CsvColumns, ExportOptions, Format, OpenOptions, ReadLimits, WritePolicy};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Most steps in one pipeline.
pub const MAX_STEPS: usize = 100;
/// `show` gives every row of a layer with at most this many, and otherwise the first
/// [`SHOW_FIRST`].
const SHOW_ALL: usize = 50;
const SHOW_FIRST: usize = 20;
/// A step's summary names the fields that came unchanged from `input` only up to this many.
const MAX_REPEATED_FIELDS: usize = 12;
/// Longest layer name.
const MAX_NAME: usize = 64;

/// Access to files for `inputs` and `outputs`.
#[derive(Debug, Clone, Default)]
pub struct FileAccess {
    /// Relative paths start here (the CLI: the folder of the pipeline file).
    pub base_dir: PathBuf,
    pub read: ReadLimits,
    pub write: WritePolicy,
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// `None` refuses pipelines with `inputs` or `outputs`.
    pub files: Option<FileAccess>,
    pub limits: Limits,
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

fn check_name(name: &str, what: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(invalid(format!(
            "{what} `{name}` is not a valid layer name: use 1-{MAX_NAME} lowercase letters, \
             digits and _, for example `{}`",
            agis_core::sanitize_id(name)
        )))
    }
}

/// Layers by pipeline name, then by session id.
struct Resolver<'a> {
    session: &'a Session,
    names: &'a HashMap<String, String>,
}

impl Layers for Resolver<'_> {
    fn layer(&self, name: &str) -> Result<&Layer> {
        let id = self.names.get(name).map_or(name, String::as_str);
        self.session.get(id).map_err(|_| {
            let mut known: Vec<&str> = self.names.keys().map(String::as_str).collect();
            known.extend(
                self.session
                    .ids()
                    .filter(|id| !self.names.values().any(|v| v == id)),
            );
            known.sort_unstable();
            invalid(format!(
                "no layer `{name}`; name an input, the `as` of an earlier step, or a layer of \
                 the session: {}",
                if known.is_empty() {
                    "(none yet)".into()
                } else {
                    known.join(", ")
                }
            ))
        })
    }
}

fn resolve(base: &Path, p: &str) -> PathBuf {
    let p = Path::new(p);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn string(v: &Value, what: &str) -> Result<String> {
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| invalid(format!("{what} must be text, got {v}")))
}

fn take_object(v: &Value, what: &str) -> Result<Map<String, Value>> {
    v.as_object()
        .cloned()
        .ok_or_else(|| invalid(format!("{what} must be a JSON object, got {v}")))
}

fn check_keys(obj: &Map<String, Value>, allowed: &[&str], what: &str) -> Result<()> {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(invalid(format!(
                "{what}: unknown key `{k}`; allowed: {}",
                allowed.join(", ")
            )));
        }
    }
    Ok(())
}

fn opt_u32(obj: &Map<String, Value>, key: &str, what: &str) -> Result<Option<u32>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| invalid(format!("{what}: `{key}` must be a whole number, got {v}"))),
    }
}

fn opt_string(obj: &Map<String, Value>, key: &str, what: &str) -> Result<Option<String>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => string(v, &format!("{what}: `{key}`")).map(Some),
    }
}

fn open_input(name: &str, spec: &Value, files: &FileAccess) -> Result<agis_io::Opened> {
    let what = format!("input `{name}`");
    let (path, obj) = match spec {
        Value::String(p) => (p.clone(), Map::new()),
        Value::Object(o) => {
            check_keys(o, &["path", "crs", "x", "y", "wkt", "encoding"], &what)?;
            let p = opt_string(o, "path", &what)?
                .ok_or_else(|| invalid(format!("{what} needs a `path`")))?;
            (p, o.clone())
        }
        other => {
            return Err(invalid(format!(
                "{what} must be a path or {{\"path\": ...}}, got {other}"
            )));
        }
    };
    let opts = OpenOptions {
        crs: opt_u32(&obj, "crs", &what)?.map(agis_core::Crs::epsg),
        layer_id: Some(name.to_string()),
        csv: CsvColumns {
            x: opt_string(&obj, "x", &what)?,
            y: opt_string(&obj, "y", &what)?,
            wkt: opt_string(&obj, "wkt", &what)?,
        },
        encoding: opt_string(&obj, "encoding", &what)?,
        limits: files.read,
        allowed_dir: None,
    };
    if opts.csv.x.is_some() != opts.csv.y.is_some() {
        return Err(invalid(format!(
            "{what}: give both `x` and `y`, or neither"
        )));
    }
    agis_io::open_with(&resolve(&files.base_dir, &path), &opts)
}

struct OutputPlan {
    name: String,
    path: PathBuf,
    opts: ExportOptions,
}

fn plan_output(name: &str, spec: &Value, files: &FileAccess) -> Result<OutputPlan> {
    let what = format!("output `{name}`");
    let (path, obj) = match spec {
        Value::String(p) => (p.clone(), Map::new()),
        Value::Object(o) => {
            check_keys(o, &["path", "crs", "format", "precision"], &what)?;
            let p = opt_string(o, "path", &what)?
                .ok_or_else(|| invalid(format!("{what} needs a `path`")))?;
            (p, o.clone())
        }
        other => {
            return Err(invalid(format!(
                "{what} must be a path or {{\"path\": ...}}, got {other}"
            )));
        }
    };
    let format = opt_string(&obj, "format", &what)?
        .as_deref()
        .map(Format::from_name)
        .transpose()?;
    let path = resolve(&files.base_dir, &path);
    if format.is_none() {
        // Fail now, before any step runs, rather than after.
        Format::from_name(path.extension().and_then(|e| e.to_str()).unwrap_or(""))?;
    }
    if !files.write.overwrite && path.exists() {
        return Err(Error::Refused(format!(
            "{what}: `{}` already exists; pass overwrite (CLI: --overwrite) or choose another path",
            path.display()
        )));
    }
    Ok(OutputPlan {
        name: name.to_string(),
        path,
        opts: ExportOptions {
            format,
            crs: opt_u32(&obj, "crs", &what)?.map(agis_core::Crs::epsg),
            precision: opt_u32(&obj, "precision", &what)?,
            policy: files.write.clone(),
        },
    })
}

/// The fields of a step's `show`: a name or a list of names.
fn show_fields(v: Value, n: usize) -> Result<Vec<String>> {
    match serde_json::from_value::<ops::OneOrMany>(v.clone()).map(ops::OneOrMany::into_vec) {
        Ok(fields) if !fields.is_empty() => Ok(fields),
        _ => Err(invalid(format!(
            "step {n}: `show` must be a field name or a list of them, whose values the answer \
             then gives, e.g. [\"name\", \"area_m2\"]; got {v}"
        ))),
    }
}

/// Adds the values of `show` in the first rows of `layer` to the step's summary.
fn add_rows(summary: &mut Map<String, Value>, layer: &Layer, show: &[String]) -> Result<()> {
    crate::util::check_fields(layer, show, "show")?;
    let total = layer.features.len();
    let most = if total <= SHOW_ALL { total } else { SHOW_FIRST };
    summary.insert("rows".into(), json!(layer.rows(show, 0, most)));
    if total > most {
        summary.insert("rows_not_shown".into(), Value::from(total - most));
    }
    Ok(())
}

/// The fields of a wide layer; `None` when a summary lists them all anyway.
fn wide_fields(layer: &Layer) -> Option<Vec<FieldInfo>> {
    let wide = |n: usize| n > MAX_REPEATED_FIELDS;
    let first = layer.features.first()?;
    // Counting the first feature is enough to leave narrow layers alone without reading them.
    wide(first.properties.len()).then(|| layer.fields())
}

/// Leaves out of a step's summary the fields it took over from its wide `input`, whose names
/// were given before: `fields` keeps the new ones, and `unchanged_fields` says so.
fn leave_out_repeated_fields(summary: &mut Map<String, Value>, input: &str, had: &[FieldInfo]) {
    let Some(Value::Array(fields)) = summary.get_mut("fields") else {
        return;
    };
    let had: HashMap<&str, &str> = had.iter().map(|f| (f.name.as_str(), f.kind)).collect();
    let input_kind = |f: &Value| f["name"].as_str().and_then(|n| had.get(n));
    let kept = fields.iter().filter(|f| input_kind(f).is_some()).count();
    if kept < had.len() {
        return;
    }
    // A field that has another type now, such as only nulls after a filter, is still listed.
    let same = |f: &Value| input_kind(f).is_some_and(|k| f["type"] == **k);
    let all = fields.len();
    fields.retain(|f| !same(f));
    let left_out = all - fields.len();
    if left_out > 0 {
        summary.insert(
            "unchanged_fields".into(),
            Value::from(format!(
                "{left_out} of the {} fields of `{input}`, not listed again",
                had.len()
            )),
        );
    }
}

/// Text of a panic payload.
fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

/// Runs a pipeline on `session` and returns the answer of `run`: the new layers with a
/// summary of each, the files written, and warnings. When it fails, the layers it added (its
/// inputs and the results of earlier steps) are removed again, so the session is as before.
pub fn run(pipeline: &Value, session: &mut Session, opts: &RunOptions) -> Result<Value> {
    let before: std::collections::HashSet<String> = session.ids().map(String::from).collect();
    let result = run_steps(pipeline, session, opts);
    if result.is_err() {
        let added: Vec<String> = session
            .ids()
            .filter(|id| !before.contains(*id))
            .map(String::from)
            .collect();
        for id in added {
            let _ = session.remove(&id);
        }
    }
    result
}

fn run_steps(pipeline: &Value, session: &mut Session, opts: &RunOptions) -> Result<Value> {
    let top = take_object(pipeline, "the pipeline")?;
    check_keys(
        &top,
        &["inputs", "steps", "outputs", "description"],
        "the pipeline",
    )?;
    let empty = Value::Object(Map::new());
    let inputs = take_object(top.get("inputs").unwrap_or(&empty), "`inputs`")?;
    let outputs = take_object(top.get("outputs").unwrap_or(&empty), "`outputs`")?;
    let steps = top.get("steps").and_then(Value::as_array).ok_or_else(|| {
        invalid(
            "the pipeline needs `steps`: a list such as [{\"op\": \"buffer\", \"input\": \
                 \"shops\", \"distance\": 500, \"as\": \"shop_areas\"}]",
        )
    })?;
    if steps.is_empty() && outputs.is_empty() {
        return Err(invalid("`steps` is empty: nothing to do"));
    }
    if steps.len() > MAX_STEPS {
        return Err(invalid(format!(
            "{} steps is more than {MAX_STEPS}; split the pipeline",
            steps.len()
        )));
    }
    let files = match (&opts.files, inputs.is_empty() && outputs.is_empty()) {
        (Some(f), _) => Some(f),
        (None, true) => None,
        (None, false) => {
            return Err(invalid(
                "`inputs` and `outputs` are not available here: open files with `open` and \
                 save layers with `export`",
            ));
        }
    };

    // Check every name and output before doing any work.
    let mut planned: Vec<String> = vec![];
    for name in inputs.keys() {
        check_name(name, "input")?;
        planned.push(name.clone());
    }
    let mut parsed = vec![];
    for (i, step) in steps.iter().enumerate() {
        let n = i + 1;
        let mut obj = take_object(step, &format!("step {n}"))?;
        let op = match obj.remove("op") {
            Some(Value::String(op)) => op,
            Some(other) => {
                return Err(invalid(format!("step {n}: `op` must be text, got {other}")));
            }
            None => {
                return Err(invalid(format!(
                    "step {n} has no `op`; operations: {}",
                    crate::OPS.join(", ")
                )));
            }
        };
        let name = match obj.remove("as") {
            Some(v) => string(&v, &format!("step {n}: `as`"))?,
            None => {
                let base = obj
                    .get("input")
                    .and_then(Value::as_str)
                    .map(|s| format!("{s}_{op}"))
                    .unwrap_or_else(|| op.clone());
                agis_core::sanitize_id(&base)
            }
        };
        check_name(&name, &format!("step {n}: `as`"))?;
        let show = match obj.remove("show") {
            None | Some(Value::Null) => None,
            Some(v) => Some(show_fields(v, n)?),
        };
        if planned.contains(&name) {
            return Err(invalid(format!(
                "step {n}: the name `{name}` is already used in this pipeline; give the step \
                 another `as`"
            )));
        }
        planned.push(name.clone());
        parsed.push((n, op, name, show, obj));
    }
    let mut out_plans = vec![];
    for (name, spec) in &outputs {
        let f = files.expect("checked above");
        if !planned.contains(name) && session.get(name).is_err() {
            return Err(invalid(format!(
                "output `{name}` is not an input, a step's `as` or a layer of the session"
            )));
        }
        out_plans.push(plan_output(name, spec, f)?);
    }
    // Two outputs to one file would fail (or overwrite) after the first was written. Compare
    // case-insensitively (macOS and Windows) and by stem for Shapefiles, whose sidecar files
    // share it.
    let mut targets: HashMap<String, &str> = HashMap::new();
    for plan in &out_plans {
        let key = plan
            .path
            .with_extension("")
            .to_string_lossy()
            .to_lowercase();
        let ext = plan
            .path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let shp = matches!(plan.opts.format, Some(Format::Shapefile))
            || (plan.opts.format.is_none() && matches!(ext.as_str(), "shp" | "dbf" | "shx"));
        let csv = matches!(plan.opts.format, Some(Format::Csv))
            || (plan.opts.format.is_none() && matches!(ext.as_str(), "csv" | "tsv"));
        // A Shapefile and a CSV both write `stem.prj`.
        let prj = format!("{key}.prj");
        let keys = if shp {
            vec![key, prj]
        } else if csv {
            vec![format!("{key}.{ext}"), prj]
        } else {
            vec![format!("{key}.{ext}")]
        };
        for key in keys {
            if let Some(other) = targets.insert(key.clone(), &plan.name)
                && other != plan.name
            {
                return Err(invalid(format!(
                    "outputs `{other}` and `{}` write the same file `{}`; give each its own \
                     path (a Shapefile and a CSV both write a `.prj` beside them)",
                    plan.name,
                    if key.ends_with(".prj") {
                        plan.path.with_extension("prj")
                    } else {
                        plan.path.clone()
                    }
                    .display()
                )));
            }
        }
    }

    let mut names: HashMap<String, String> = HashMap::new();
    let mut warnings: Vec<String> = vec![];
    let mut layers: Vec<Value> = vec![];
    for (name, spec) in &inputs {
        let opened = open_input(name, spec, files.expect("checked above"))
            .map_err(|e| invalid(format!("input `{name}`: {e}")))?;
        warnings.extend(
            opened
                .warnings
                .iter()
                .map(|w| format!("input `{name}`: {w}")),
        );
        let check = agis_io::geometry_check(&opened.layer);
        if let Some(n) = check["invalid"]["count"].as_u64().filter(|n| *n > 0) {
            warnings.push(format!(
                "input `{name}`: {n} invalid geometries (the first is feature {}: {})",
                check["invalid"]["first"],
                check["invalid"]["reason"].as_str().unwrap_or("")
            ));
        }
        for (kind, what) in [
            ("null", "without geometry"),
            ("empty", "with empty geometry"),
        ] {
            if let Some(n) = check[kind]["count"].as_u64().filter(|n| *n > 0) {
                warnings.push(format!(
                    "input `{name}`: {n} feature(s) {what} (the first is feature {}); geometry \
                     operations leave them out or keep them empty",
                    check[kind]["first"]
                ));
            }
        }
        let id = session.insert(opened.layer);
        names.insert(name.clone(), id);
    }
    for (n, op, name, show, params) in parsed {
        let failed = |e: Error| Error::Step {
            step: n,
            op: op.clone(),
            source: Box::new(e),
        };
        let input = params
            .get("input")
            .and_then(Value::as_str)
            .map(String::from);
        let (result, had) = {
            let resolver = Resolver {
                session,
                names: &names,
            };
            let had = input
                .as_deref()
                .and_then(|i| resolver.layer(i).ok())
                .and_then(wide_fields);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ops::execute(&op, params, &resolver, opts.limits)
            }))
            .unwrap_or_else(|p| {
                Err(invalid(format!(
                    "internal error ({}); please report it with the pipeline",
                    panic_message(p.as_ref())
                )))
            });
            (result, had)
        };
        let out = result.map_err(failed)?;
        let mut layer = out.layer;
        layer.id = name.clone();
        let mut summary = agis_io::summary(&layer);
        let obj = summary.as_object_mut().expect("summary is an object");
        if let Some(show) = &show {
            add_rows(obj, &layer, show).map_err(failed)?;
        }
        if let (Some(input), Some(had)) = (&input, &had) {
            leave_out_repeated_fields(obj, input, had);
        }
        let id = session.insert(layer);
        names.insert(name.clone(), id.clone());
        // The step's own fields first, so that they cannot replace `id`, `step` or `op`.
        obj.extend(out.info);
        obj.insert("id".into(), Value::from(id));
        obj.insert("step".into(), Value::from(n));
        obj.insert("op".into(), Value::from(op));
        if !out.warnings.is_empty() {
            let mut all: Vec<Value> = out.warnings.into_iter().map(Value::from).collect();
            if let Some(Value::Array(w)) = obj.remove("warnings") {
                all.extend(w);
            }
            obj.insert("warnings".into(), Value::Array(all));
        }
        layers.push(summary);
    }

    // All outputs are encoded and written under temporary names first, and moved into place
    // only when every one succeeded, so a failing output leaves no other file behind.
    let mut items = Vec::with_capacity(out_plans.len());
    for plan in &out_plans {
        let id = names
            .get(&plan.name)
            .map_or(plan.name.as_str(), String::as_str);
        items.push((session.get(id)?, plan.path.as_path(), &plan.opts));
    }
    let written: Vec<Value> = agis_io::export_all(&items)
        .map_err(|e| invalid(format!("outputs: {e}")))?
        .into_iter()
        .map(|done| serde_json::to_value(done).expect("serialisable"))
        .collect();

    let mut answer = json!({ "layers": layers });
    if !written.is_empty() {
        answer["outputs"] = Value::Array(written);
    }
    if layers_reprojected_or_measured(&answer) {
        answer["engine"] = json!({
            "agis": env!("CARGO_PKG_VERSION"),
            "crs": agis_io::crs::ENGINE,
        });
    }
    if !warnings.is_empty() {
        answer["warnings"] = Value::from(warnings);
    }
    Ok(answer)
}

/// Whether a step reprojected or measured: the answers whose numbers depend on the versions
/// of the CRS libraries (research 05 §7).
fn layers_reprojected_or_measured(answer: &Value) -> bool {
    ["layers", "outputs"].iter().any(|k| {
        answer[k].as_array().is_some_and(|l| {
            l.iter()
                .any(|l| l.get("transformation").is_some() || l.get("measure").is_some())
        })
    })
}
