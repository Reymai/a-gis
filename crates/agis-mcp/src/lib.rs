//! A-GIS MCP server: six tools, the same commands as the CLI.
//!
//! The server keeps one [`Session`] of layers for the connection. `open` reads files into it,
//! `run` adds layers made by operations, `render` draws layers into a PNG the agent sees, and
//! `export` writes a layer to a file. Every answer is a compact JSON summary of at most about
//! 2,000 tokens ([`MAX_ANSWER_BYTES`]); a whole layer is never returned.
//!
//! Files are read and written only inside the server's root directory ([`Config::root`]).
//! Each call runs on a blocking thread and inside `catch_unwind` (issue #5): a panic in one
//! call becomes an error that names the tool and its input, and the server keeps answering.

use agis_core::{Crs, Error, Session};
use base64::Engine as _;
use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

mod fit;
pub use fit::{MAX_ANSWER_BYTES, fit};

/// The six MCP tools of the MVP.
pub const TOOLS: [&str; 6] = ["open", "inspect", "run", "render", "export", "ops"];

/// What the agent reads when it connects.
pub const INSTRUCTIONS: &str = "A-GIS: a GIS engine for vector data (GeoJSON, CSV with \
coordinates or WKT, Shapefile, zipped Shapefile). Work in this order: `open` each file (it \
becomes a layer in the session; you get its id, CRS, bounds and what each field \
holds), `inspect` a layer for more statistics or to read rows, `ops` to list operations and `ops` with a name for \
its parameters, `run` to apply operations (buffer, intersect, spatial_join, join_table, \
aggregate, filter, sort, ...) as a list of steps, checks included, with `show` on the steps whose \
values you need, `render` to draw a map you can look at, and \
`export` to save a layer. Distances, buffers and areas of layers in degrees (EPSG:4326) are \
measured on the ellipsoid, in metres; reproject for planar work, e.g. to 3059 for Latvia or the \
local UTM zone. Answers are summaries; \
look at the map and the counts to check your result.";

/// How the server is set up.
#[derive(Debug, Clone)]
pub struct Config {
    /// Files are read and written only inside this directory. Relative paths start here.
    pub root: PathBuf,
    /// Largest input, in bytes (file and sidecars, or unzipped archive).
    pub max_bytes: u64,
}

impl Config {
    /// The current directory as the root, with the default size limit.
    pub fn current_dir() -> std::io::Result<Config> {
        Ok(Config {
            root: std::env::current_dir()?,
            max_bytes: agis_io::DEFAULT_MAX_BYTES,
        })
    }
}

#[derive(Debug, Default)]
struct State {
    session: Session,
    /// Files opened in this session, resolved: `export` never overwrites them.
    opened: Vec<PathBuf>,
}

/// Longest side of the map image shown to the model; the saved files keep the full size.
pub const PREVIEW_SIDE: u32 = 1568;

/// How long a call waits for an earlier one that still holds the session.
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The MCP server.
#[derive(Clone)]
pub struct AgisServer {
    state: Arc<Mutex<State>>,
    root: Arc<PathBuf>,
    max_bytes: u64,
    /// Test hook: panic inside this tool (issue #5).
    panic_in: Option<&'static str>,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpenParams {
    /// File to open, relative to the server's folder: .geojson, .json, .csv, .tsv, .shp, or a
    /// zipped Shapefile (.zip, or data.zip/name.shp for one of several inside).
    pub path: String,
    /// EPSG code of the data when the file does not say it or says it wrong, e.g. 4326 or 3059.
    pub crs: Option<u32>,
    /// CSV: column with x or longitude (found automatically when named lon, lng, x, ...).
    pub x: Option<String>,
    /// CSV: column with y or latitude.
    pub y: Option<String>,
    /// CSV: column with WKT geometry.
    pub wkt: Option<String>,
    /// Shapefile: text encoding of the .dbf when there is no .cpg, e.g. windows-1257.
    pub encoding: Option<String>,
    /// Layer id to use (default: the file name without extension).
    pub id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectParams {
    /// Layer id, as `open` or `run` returned it.
    pub layer: String,
    /// Only these fields (default all).
    pub fields: Option<Vec<String>>,
    /// Read this many rows (1 to 200) instead of the statistics: the values of `fields`, or
    /// whole features without it. Order them first with the operation `sort`.
    pub rows: Option<usize>,
    /// With rows: skip this many first.
    pub offset: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RunParams {
    /// Operations in order, each {"op": ..., "input": layer, "as": new_layer, ...parameters},
    /// e.g. [{"op": "buffer", "input": "shops", "distance": 1000, "as": "shop_areas"}]. Steps
    /// use layers of the session and the `as` of earlier steps. `ops` lists the operations. Any
    /// step can have "show": ["name", "area_m2"] to get the values of those fields in the answer.
    pub steps: Vec<Value>,
    /// What the pipeline does, for the record.
    pub description: Option<String>,
    /// Anything else is passed on, so that a misplaced key is reported by name.
    #[serde(flatten)]
    #[schemars(skip)]
    pub rest: Map<String, Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportParams {
    /// Layer id.
    pub layer: String,
    /// Output file, relative to the server's folder: .geojson, .csv or .shp (a Shapefile also
    /// writes .shx, .dbf, .prj and .cpg next to it).
    pub path: String,
    /// geojson, csv or shp (default: from the extension).
    pub format: Option<String>,
    /// EPSG code to reproject into, e.g. 4326 for web maps.
    pub crs: Option<u32>,
    /// Decimals of coordinates in GeoJSON and CSV (default 9 for degrees, 4 for metres).
    pub precision: Option<u32>,
    /// Replace an existing file (default false).
    pub overwrite: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpsParams {
    /// Operation to describe in full, e.g. "spatial_join"; leave out for the list.
    pub name: Option<String>,
}

/// What a tool gives back before it becomes MCP content.
enum Answer {
    Json(Value),
    Map { png: Vec<u8>, info: Value },
}

type ToolResult = std::result::Result<Answer, String>;

fn err(e: Error) -> String {
    e.to_string()
}

/// Text of a panic payload.
fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

/// The input of a call, short enough to quote in an error.
fn short_input(input: &Value) -> String {
    let s = input.to_string();
    if s.chars().count() > 300 {
        s.chars().take(300).collect::<String>() + "…"
    } else {
        s
    }
}

impl AgisServer {
    pub fn new(config: Config) -> std::io::Result<AgisServer> {
        let root = config.root.canonicalize()?;
        if !root.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotADirectory,
                format!("`{}` is not a directory", root.display()),
            ));
        }
        Ok(AgisServer {
            state: Arc::default(),
            root: Arc::new(root),
            max_bytes: config.max_bytes,
            panic_in: None,
            tool_router: Self::tool_router(),
        })
    }

    /// Makes `tool` panic, to test that the server survives it (issue #5).
    #[doc(hidden)]
    pub fn with_panic_in(mut self, tool: &'static str) -> Self {
        self.panic_in = Some(tool);
        self
    }

    /// Serves on standard input and output until the client disconnects.
    pub async fn serve_stdio(self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let running = self.serve(rmcp::transport::stdio()).await?;
        running.waiting().await?;
        Ok(())
    }

    /// Runs `f` on a blocking thread with the session, catching panics (issue #5), and turns
    /// its answer into MCP content.
    async fn call(
        &self,
        tool: &'static str,
        input: Value,
        f: impl FnOnce(&mut State, &Path) -> ToolResult + Send + 'static,
    ) -> CallToolResult {
        let state = self.state.clone();
        let root = self.root.clone();
        let panic_in = self.panic_in;
        let quoted = short_input(&input);
        let joined = tokio::task::spawn_blocking(move || {
            // The lock is held outside the closure that may panic, so a panic never poisons
            // it; `into_inner` is there for safety all the same. A call that the client gave up
            // on still runs to its end; the next call waits for it, but not for ever.
            let started = std::time::Instant::now();
            let mut guard = loop {
                match state.try_lock() {
                    Ok(g) => break g,
                    Err(std::sync::TryLockError::Poisoned(p)) => break p.into_inner(),
                    Err(std::sync::TryLockError::WouldBlock) if started.elapsed() < BUSY_WAIT => {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        return Err(format!(
                            "busy: an earlier call is still running after {} s; try again \
                             later, or ask for less (a smaller layer, fewer steps)",
                            BUSY_WAIT.as_secs()
                        ));
                    }
                }
            };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if panic_in == Some(tool) {
                    panic!("test panic in `{tool}`");
                }
                f(&mut guard, &root)
            }))
            .unwrap_or_else(|p| {
                Err(format!(
                    "internal error in `{tool}` ({}) on input {quoted}; the other layers of the \
                     session are kept. Please report it with this message",
                    panic_message(p.as_ref())
                ))
            })
        })
        .await;
        let result = joined.unwrap_or_else(|e| Err(format!("internal error in `{tool}`: {e}")));
        match result {
            Ok(Answer::Json(v)) => CallToolResult::success(vec![ContentBlock::text(
                fit(v, MAX_ANSWER_BYTES).to_string(),
            )]),
            Ok(Answer::Map { png, info }) => CallToolResult::success(vec![
                ContentBlock::image(
                    base64::engine::general_purpose::STANDARD.encode(png),
                    "image/png",
                ),
                ContentBlock::text(fit(info, MAX_ANSWER_BYTES).to_string()),
            ]),
            Err(msg) => CallToolResult::error(vec![ContentBlock::text(cap_error(
                format!("error: {msg}"),
                MAX_ANSWER_BYTES,
            ))]),
        }
    }
}

/// An error text cut to `limit` bytes, at a character boundary, saying how much was cut.
fn cap_error(msg: String, limit: usize) -> String {
    if msg.len() <= limit {
        return msg;
    }
    let mut end = limit.saturating_sub(60);
    while !msg.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… ({} more bytes cut)", &msg[..end], msg.len() - end)
}

/// A path inside `root`: relative paths start there, and the result, after resolving `..` and
/// symbolic links, must not leave it.
fn inside(root: &Path, path: &str, what: &str) -> std::result::Result<PathBuf, String> {
    let p = Path::new(path);
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    };
    // The longest part that exists (a zip member such as data.zip/roads.shp does not).
    let mut existing = full.as_path();
    let mut rest = vec![];
    while !existing.exists() {
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                existing = parent;
            }
            _ => break,
        }
    }
    let mut resolved = existing
        .canonicalize()
        .map_err(|e| format!("cannot {what} `{path}`: {e}"))?;
    for name in rest.iter().rev() {
        if name == ".." {
            return Err(format!(
                "refused: `{path}` uses `..` past a folder that does not exist"
            ));
        }
        resolved.push(name);
    }
    if !resolved.starts_with(root) {
        return Err(format!(
            "refused: `{path}` is outside the server's folder `{}`; use a path inside it",
            root.display()
        ));
    }
    Ok(resolved)
}

fn open_tool(s: &mut State, root: &Path, p: OpenParams, max_bytes: u64) -> ToolResult {
    let path = inside(root, &p.path, "open")?;
    if p.x.is_some() != p.y.is_some() {
        return Err("give both `x` and `y`, or neither".into());
    }
    let opts = agis_io::OpenOptions {
        crs: p.crs.map(Crs::epsg),
        layer_id: p.id.clone(),
        csv: agis_io::CsvColumns {
            x: p.x,
            y: p.y,
            wkt: p.wkt,
        },
        encoding: p.encoding,
        limits: agis_io::ReadLimits {
            max_bytes,
            ..Default::default()
        },
        // `inside` checked the named file; this also covers the files next to it.
        allowed_dir: Some(root.to_path_buf()),
    };
    let opened = agis_io::open_with(&path, &opts).map_err(err)?;
    if !s.opened.contains(&path) {
        s.opened.push(path.clone());
    }
    let id = s.session.insert(opened.layer);
    let layer = s.session.get(&id).map_err(err)?;
    let mut answer = agis_io::open_summary(layer);
    answer["format"] = Value::from(opened.format.name());
    prepend_warnings(&mut answer, opened.warnings);
    answer["session"] = Value::from(s.session.ids().collect::<Vec<_>>());
    Ok(Answer::Json(answer))
}

fn prepend_warnings(answer: &mut Value, first: Vec<String>) {
    if first.is_empty() {
        return;
    }
    let obj = answer.as_object_mut().expect("answers are objects");
    let mut all: Vec<Value> = first.into_iter().map(Value::from).collect();
    if let Some(Value::Array(rest)) = obj.remove("warnings") {
        all.extend(rest);
    }
    obj.insert("warnings".into(), Value::Array(all));
}

fn run_tool(s: &mut State, p: RunParams) -> ToolResult {
    let mut pipeline = p.rest;
    pipeline.insert("steps".into(), Value::Array(p.steps));
    if let Some(d) = p.description {
        pipeline.insert("description".into(), Value::from(d));
    }
    let mut answer = agis_ops::run(
        &Value::Object(pipeline),
        &mut s.session,
        &agis_ops::RunOptions::default(),
    )
    .map_err(err)?;
    answer["session"] = Value::from(s.session.ids().collect::<Vec<_>>());
    Ok(Answer::Json(answer))
}

/// `map.png`, or `map-2.png` and so on when a map of that name exists.
fn free_map_name(root: &Path) -> PathBuf {
    (1..)
        .map(|n| {
            root.join(if n == 1 {
                "map.png".to_string()
            } else {
                format!("map-{n}.png")
            })
        })
        .find(|p| !p.exists() && !p.with_extension("svg").exists())
        .expect("some name is free")
}

fn render_tool(s: &mut State, root: &Path, spec: agis_render::MapSpec) -> ToolResult {
    spec.check().map_err(err)?;
    let styles: Vec<agis_render::LayerStyle> = spec.layers.iter().map(|l| l.style()).collect();
    let layers = styles
        .iter()
        .map(|st| s.session.get(&st.layer))
        .collect::<agis_core::Result<Vec<_>>>()
        .map_err(err)?;
    let out = match &spec.output {
        Some(o) => inside(root, o, "write")?,
        None => free_map_name(root),
    };
    agis_render::output_paths(&out).map_err(err)?;
    let map = agis_render::render(&spec, &layers).map_err(err)?;
    let policy = agis_io::WritePolicy {
        overwrite: spec.overwrite.unwrap_or(false),
        allowed_dir: Some(root.to_path_buf()),
    };
    let saved = agis_render::save(&map, &out, &policy).map_err(err)?;
    let (png, pw, ph) = agis_render::preview(&map, PREVIEW_SIDE).map_err(err)?;
    let mut info = serde_json::to_value(&map.info).expect("serialisable");
    let obj = info.as_object_mut().expect("an object");
    obj.insert("png".into(), Value::from(relative(root, &saved.png)));
    obj.insert("svg".into(), Value::from(relative(root, &saved.svg)));
    if (pw, ph) != (map.info.width, map.info.height) {
        obj.insert(
            "shown".into(),
            Value::from(format!(
                "image scaled to {pw}×{ph}; the saved PNG is full size"
            )),
        );
    }
    Ok(Answer::Map { png, info })
}

/// A path written under `root`, as the agent can pass it back.
fn relative(root: &Path, p: &str) -> String {
    Path::new(p)
        .strip_prefix(root)
        .map(|r| r.display().to_string())
        .unwrap_or_else(|_| p.to_string())
}

/// Whether writing `out` would replace `source`: the same file, or the same Shapefile set
/// (`roads.shp` with its `.dbf`, `.shx`, `.prj` and `.cpg`).
fn replaces(out: &Path, source: &Path) -> bool {
    if out == source {
        return true;
    }
    let shp = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("shp"));
    (shp(out) || shp(source))
        && out.parent() == source.parent()
        && out.file_stem() == source.file_stem()
}

fn export_tool(s: &mut State, root: &Path, p: ExportParams) -> ToolResult {
    let layer = s.session.get(&p.layer).map_err(err)?;
    let path = inside(root, &p.path, "write")?;
    if let Some(src) = s.opened.iter().find(|src| replaces(&path, src)) {
        return Err(format!(
            "refused: `{}` would replace `{}`, which was opened in this session; export to \
             another path (overwrite does not apply to opened files)",
            p.path,
            relative(root, &src.display().to_string())
        ));
    }
    let opts = agis_io::ExportOptions {
        format: p
            .format
            .as_deref()
            .map(agis_io::Format::from_name)
            .transpose()
            .map_err(err)?,
        crs: p.crs.map(Crs::epsg),
        precision: p.precision,
        policy: agis_io::WritePolicy {
            overwrite: p.overwrite.unwrap_or(false),
            allowed_dir: Some(root.to_path_buf()),
        },
    };
    let mut done = agis_io::export_with(layer, &path, &opts).map_err(err)?;
    done.path = relative(root, &done.path);
    done.files = done.files.iter().map(|f| relative(root, f)).collect();
    Ok(Answer::Json(
        serde_json::to_value(done).expect("serialisable"),
    ))
}

fn ops_tool(p: OpsParams) -> ToolResult {
    match p.name {
        None => Ok(Answer::Json(agis_ops::catalog())),
        Some(op) => agis_ops::describe(&op).map(Answer::Json).ok_or_else(|| {
            format!(
                "unknown operation `{op}`; operations: {}",
                agis_ops::OPS.join(", ")
            )
        }),
    }
}

fn to_value<T: serde::Serialize>(t: &T) -> Value {
    serde_json::to_value(t).unwrap_or(Value::Null)
}

#[tool_router]
impl AgisServer {
    #[tool(
        description = "Load a vector file into the session as a layer. Returns the layer id, \
        feature count, geometry types, CRS, bounds and, for each field, its type, nulls and range or example values \
        (not the features). Paths are \
        relative to the server's folder. CSV points: lat/lon or x/y columns are found \
        automatically; otherwise pass x and y, or wkt. Pass crs when the file has none."
    )]
    async fn open(&self, Parameters(p): Parameters<OpenParams>) -> CallToolResult {
        let max = self.max_bytes;
        let input = json!({"path": p.path});
        self.call("open", input, move |s, root| open_tool(s, root, p, max))
            .await
    }

    #[tool(
        description = "Describe a layer of the session: CRS, bounds and statistics of each \
        field (nulls, distinct values, min/max/mean or the most common values). With rows, \
        read values instead: {\"layer\": \"shops\", \"fields\": [\"brand\", \"area\"], \"rows\": 10}."
    )]
    async fn inspect(&self, Parameters(p): Parameters<InspectParams>) -> CallToolResult {
        let input =
            json!({"layer": p.layer, "fields": p.fields, "rows": p.rows, "offset": p.offset});
        self.call("inspect", input, move |s, _| {
            let layer = s.session.get(&p.layer).map_err(err)?;
            let opts = agis_io::InspectOptions {
                fields: p.fields,
                rows: p.rows,
                offset: p.offset.unwrap_or(0),
            };
            agis_io::inspect_with(layer, &opts)
                .map(Answer::Json)
                .map_err(err)
        })
        .await
    }

    #[tool(
        description = "Run spatial operations on layers of the session, as a list of steps \
        that each add a layer: {\"steps\": [{\"op\": \"reproject\", \"input\": \"shops\", \
        \"crs\": 3059, \"as\": \"shops_m\"}, {\"op\": \"buffer\", \"input\": \"shops_m\", \
        \"distance\": 1000, \"as\": \"shop_areas\"}, {\"op\": \"area\", \"input\": \"shop_areas\", \
        \"as\": \"sizes\", \"show\": [\"brand\", \"area_m2\"]}]}. Returns a summary of each new layer \
        (count, fields, bounds) and, for a step with `show`, the values of those fields, so that \
        no `inspect` is needed after it. Put steps that follow from each other in one call. Call `ops` for the operations and their parameters. If a step \
        fails, none of the layers of this call are kept."
    )]
    async fn run(&self, Parameters(p): Parameters<RunParams>) -> CallToolResult {
        let input = json!({"steps": p.steps});
        self.call("run", input, move |s, _| run_tool(s, p)).await
    }

    #[tool(
        description = "Draw layers of the session as a map and show it: returns the PNG image \
        and a summary (features drawn, legend classes with counts, labels placed), and saves \
        map.png and map.svg in the server's folder (or `output`). Layers are drawn in order, \
        the first at the bottom; each is an id or {\"layer\": id, \"color_by\": field, \
        \"label\": field, \"fill\": \"#rrggbb\", ...}. color_by on a number field makes a \
        choropleth (classes by quantile; method \"equal\" for equal steps), on a text field \
        one colour per value."
    )]
    async fn render(&self, Parameters(spec): Parameters<agis_render::MapSpec>) -> CallToolResult {
        let input = to_value(&spec);
        self.call("render", input, move |s, root| render_tool(s, root, spec))
            .await
    }

    #[tool(
        description = "Save a layer of the session to a file (GeoJSON, CSV with WKT, or \
        Shapefile), optionally reprojected with crs (e.g. 4326 for web maps). Paths are \
        relative to the server's folder; existing files are kept unless overwrite is true."
    )]
    async fn export(&self, Parameters(p): Parameters<ExportParams>) -> CallToolResult {
        let input = json!({"layer": p.layer, "path": p.path});
        self.call("export", input, move |s, root| export_tool(s, root, p))
            .await
    }

    #[tool(
        description = "List the operations of `run` with what they do; with a name, the \
        parameters of one operation and an example step."
    )]
    async fn ops(&self, Parameters(p): Parameters<OpsParams>) -> CallToolResult {
        let input = json!({"name": p.name});
        self.call("ops", input, move |_, _| ops_tool(p)).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for AgisServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("a-gis", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// Starts the server on standard input and output with `config`, on a new Tokio runtime.
pub fn serve_stdio(config: Config) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let server = AgisServer::new(config)?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(server.serve_stdio())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_errors_are_capped() {
        let e = cap_error(format!("error: {}", "ā".repeat(10_000)), MAX_ANSWER_BYTES);
        assert!(e.len() <= MAX_ANSWER_BYTES, "{}", e.len());
        assert!(e.ends_with("more bytes cut)"));
        assert_eq!(cap_error("short".into(), 100), "short");
    }

    #[test]
    fn shapefile_sets_count_as_one_file() {
        let src = Path::new("/d/roads.shp");
        assert!(replaces(Path::new("/d/roads.shp"), src));
        assert!(replaces(Path::new("/d/roads.dbf"), src));
        assert!(!replaces(
            Path::new("/d/roads.geojson"),
            Path::new("/d/roads.csv")
        ));
        assert!(!replaces(Path::new("/e/roads.shp"), src));
    }
}
