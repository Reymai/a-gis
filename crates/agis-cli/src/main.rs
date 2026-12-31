//! `agis`: the command line. Same commands as the MCP server.
//!
//! Every command prints one JSON document on stdout; errors go to stderr with exit code 1. The
//! CLI keeps no state between runs, so a "layer" here is a file path, and `run` opens and
//! writes the files its pipeline names. `agis mcp` starts the MCP server with the same commands
//! as tools, on standard input and output.

use agis_core::Crs;
use agis_io::{CsvColumns, ExportOptions, Format, OpenOptions, ReadLimits, WritePolicy};
use clap::{Args, Parser, Subcommand};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// musl's allocator is slow when several threads allocate; see docs/stack.md.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(name = "agis", version, about = "Headless GIS engine for AI agents")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// How to read the input file.
#[derive(Args)]
struct Input {
    /// GeoJSON, CSV, Shapefile, or a zipped Shapefile (`data.zip` or `data.zip/name.shp`)
    path: PathBuf,
    /// EPSG code of the data, when the file does not say it or says it wrong
    #[arg(long = "source-crs", alias = "s-crs", value_name = "EPSG")]
    source_crs: Option<u32>,
    /// CSV: column with x or longitude
    #[arg(long, value_name = "COLUMN", requires = "y")]
    x: Option<String>,
    /// CSV: column with y or latitude
    #[arg(long, value_name = "COLUMN", requires = "x")]
    y: Option<String>,
    /// CSV: column with WKT geometry
    #[arg(long, value_name = "COLUMN", conflicts_with = "x")]
    wkt: Option<String>,
    /// Shapefile: text encoding of the .dbf when there is no .cpg, e.g. windows-1257
    #[arg(long)]
    encoding: Option<String>,
    /// Layer id (default: the file name without extension)
    #[arg(long)]
    id: Option<String>,
    /// Refuse input larger than this many megabytes (file and sidecars, or unzipped archive)
    #[arg(long, value_name = "MB", default_value_t = agis_io::DEFAULT_MAX_BYTES >> 20)]
    max_mb: u64,
}

#[derive(Subcommand)]
enum Command {
    /// Load a file as a layer: id, feature count, geometry types, CRS, bounds, fields
    Open {
        #[command(flatten)]
        input: Input,
    },
    /// Schema and field statistics of a layer, or its first rows
    Inspect {
        #[command(flatten)]
        input: Input,
        /// Only these fields, separated by commas
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        fields: Option<Vec<String>>,
        /// Print this many rows (up to 200) instead of the statistics
        #[arg(long, value_name = "N")]
        rows: Option<usize>,
        /// Skip this many rows first
        #[arg(long, value_name = "N", default_value_t = 0)]
        offset: usize,
    },
    /// Run a pipeline of operations (a JSON file, or - for standard input)
    Run {
        /// Pipeline file: {"inputs": {...}, "steps": [...], "outputs": {...}}; see `agis ops`
        pipeline: PathBuf,
        /// Replace existing output files
        #[arg(long)]
        overwrite: bool,
        /// Refuse an input larger than this many megabytes (file and sidecars, or unzipped archive)
        #[arg(long, value_name = "MB", default_value_t = agis_io::DEFAULT_MAX_BYTES >> 20)]
        max_mb: u64,
    },
    /// Draw a map to PNG and SVG (the SVG next to the PNG)
    Render {
        /// Files to draw, bottom first
        #[arg(required = true)]
        layers: Vec<PathBuf>,
        /// Output PNG; the SVG is written next to it
        #[arg(short, long)]
        output: PathBuf,
        /// Style of the layer in the same position, as JSON, e.g.
        /// '{"color_by": "population", "label": "apkaime"}'; repeat for each layer
        #[arg(long, value_name = "JSON")]
        style: Vec<String>,
        /// Title above the map
        #[arg(long)]
        title: Option<String>,
        /// Image width in pixels (default 1200)
        #[arg(long)]
        width: Option<u32>,
        /// Image height in pixels (default: from the shape of the data)
        #[arg(long)]
        height: Option<u32>,
        /// EPSG code to draw in (default: the CRS of the first layer)
        #[arg(long, value_name = "EPSG")]
        crs: Option<u32>,
        /// Area to show: min_x,min_y,max_x,max_y in the map CRS, or the number of the layer to
        /// fit, e.g. 1 for the first file (default: all layers)
        #[arg(long, value_name = "BOX|N", allow_hyphen_values = true)]
        extent: Option<String>,
        /// EPSG code of every input file, when the files do not say it
        #[arg(long = "source-crs", value_name = "EPSG")]
        source_crs: Option<u32>,
        /// Leave out the legend
        #[arg(long)]
        no_legend: bool,
        /// Replace existing files
        #[arg(long)]
        overwrite: bool,
        /// Refuse input larger than this many megabytes
        #[arg(long, value_name = "MB", default_value_t = agis_io::DEFAULT_MAX_BYTES >> 20)]
        max_mb: u64,
    },
    /// Start the MCP server on standard input and output (for Claude Code and other agents)
    Mcp {
        /// Folder the server may read and write; relative paths start here. Required, so the
        /// server never gets the folder it happens to start in (often the home folder)
        #[arg(long, value_name = "DIR")]
        root: PathBuf,
        /// Refuse input larger than this many megabytes
        #[arg(long, value_name = "MB", default_value_t = agis_io::DEFAULT_MAX_BYTES >> 20)]
        max_mb: u64,
    },
    /// Save a layer in a format and CRS
    Export {
        #[command(flatten)]
        input: Input,
        /// Output file; with .shp, the .shx, .dbf, .prj and .cpg are written next to it
        #[arg(short, long)]
        output: PathBuf,
        /// geojson, csv or shp (default: from the output extension)
        #[arg(short, long)]
        format: Option<String>,
        /// EPSG code to reproject into
        #[arg(long, value_name = "EPSG")]
        crs: Option<u32>,
        /// Decimals of coordinates in GeoJSON and CSV (default: 9 for degrees, 4 for metres)
        #[arg(long)]
        precision: Option<u32>,
        /// Replace existing files
        #[arg(long)]
        overwrite: bool,
    },
    /// List operations, or describe one with its parameters and an example
    Ops {
        /// Operation to describe, such as buffer
        name: Option<String>,
    },
}

fn open(input: &Input) -> agis_core::Result<agis_io::Opened> {
    let opts = OpenOptions {
        crs: input.source_crs.map(Crs::epsg),
        layer_id: input.id.clone(),
        csv: CsvColumns {
            x: input.x.clone(),
            y: input.y.clone(),
            wkt: input.wkt.clone(),
        },
        encoding: input.encoding.clone(),
        limits: ReadLimits {
            max_bytes: input.max_mb.saturating_mul(1 << 20),
            ..Default::default()
        },
        allowed_dir: None,
    };
    agis_io::open_with(&input.path, &opts)
}

/// Puts the warnings of reading the file first in the answer's `warnings`.
fn with_warnings(mut answer: Value, first: Vec<String>) -> Value {
    if first.is_empty() {
        return answer;
    }
    let obj = answer.as_object_mut().expect("answers are objects");
    let mut all: Vec<Value> = first.into_iter().map(Value::from).collect();
    if let Some(Value::Array(rest)) = obj.remove("warnings") {
        all.extend(rest);
    }
    obj.insert("warnings".into(), Value::Array(all));
    answer
}

/// Largest pipeline file read: pipelines are short, so anything bigger is a mistake.
const MAX_PIPELINE_BYTES: u64 = 1 << 20;

fn run_pipeline(path: &Path, overwrite: bool, max_mb: u64) -> agis_core::Result<Value> {
    use std::io::Read;
    let from = path.display().to_string();
    let read_err = |message: String| agis_core::Error::Read {
        path: from.clone(),
        message,
    };
    // Bytes first, so a pipeline cut at the size limit is reported as too large and not as
    // broken UTF-8.
    let mut bytes = Vec::new();
    let base_dir = if path == Path::new("-") {
        std::io::stdin()
            .take(MAX_PIPELINE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| read_err(e.to_string()))?;
        std::env::current_dir().unwrap_or_default()
    } else {
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_PIPELINE_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|e| read_err(e.to_string()))?;
        path.parent().map(Path::to_path_buf).unwrap_or_default()
    };
    if bytes.len() as u64 > MAX_PIPELINE_BYTES {
        return Err(read_err(format!(
            "a pipeline is at most {} KB; put data in input files, not in the pipeline",
            MAX_PIPELINE_BYTES >> 10
        )));
    }
    let text = String::from_utf8(bytes).map_err(|e| read_err(format!("not UTF-8 text: {e}")))?;
    let pipeline: Value =
        serde_json::from_str(&text).map_err(|e| read_err(format!("not valid JSON: {e}")))?;
    let opts = agis_ops::RunOptions {
        files: Some(agis_ops::FileAccess {
            base_dir,
            read: ReadLimits {
                max_bytes: max_mb.saturating_mul(1 << 20),
                ..Default::default()
            },
            write: WritePolicy {
                overwrite,
                allowed_dir: None,
            },
        }),
        ..Default::default()
    };
    agis_ops::run(&pipeline, &mut agis_core::Session::new(), &opts)
}

fn run(command: Command) -> Result<Value, String> {
    let e = |e: agis_core::Error| e.to_string();
    match command {
        Command::Ops { name: None } => Ok(agis_ops::catalog()),
        Command::Ops { name: Some(op) } => agis_ops::describe(&op).ok_or_else(|| {
            format!(
                "unknown operation `{op}`; operations: {}",
                agis_ops::OPS.join(", ")
            )
        }),
        Command::Open { input } => {
            let o = open(&input).map_err(e)?;
            let mut answer = agis_io::open_summary(&o.layer);
            answer["format"] = Value::from(o.format.name());
            Ok(with_warnings(answer, o.warnings))
        }
        Command::Inspect {
            input,
            fields,
            rows,
            offset,
        } => {
            let o = open(&input).map_err(e)?;
            let opts = agis_io::InspectOptions {
                fields,
                rows,
                offset,
            };
            let answer = agis_io::inspect_with(&o.layer, &opts).map_err(e)?;
            Ok(with_warnings(answer, o.warnings))
        }
        Command::Export {
            input,
            output,
            format,
            crs,
            precision,
            overwrite,
        } => {
            let o = open(&input).map_err(e)?;
            let opts = ExportOptions {
                format: format
                    .as_deref()
                    .map(Format::from_name)
                    .transpose()
                    .map_err(e)?,
                crs: crs.map(Crs::epsg),
                precision,
                policy: WritePolicy {
                    overwrite,
                    allowed_dir: None,
                },
            };
            let done = agis_io::export_with(&o.layer, &output, &opts).map_err(e)?;
            Ok(with_warnings(
                serde_json::to_value(done).expect("serialisable"),
                o.warnings,
            ))
        }
        Command::Run {
            pipeline,
            overwrite,
            max_mb,
        } => run_pipeline(&pipeline, overwrite, max_mb).map_err(e),
        Command::Render {
            layers,
            output,
            style,
            title,
            width,
            height,
            crs,
            extent,
            source_crs,
            no_legend,
            overwrite,
            max_mb,
        } => {
            let r = RenderArgs {
                layers,
                output,
                style,
                title,
                width,
                height,
                crs,
                extent,
                source_crs,
                no_legend,
                overwrite,
                max_mb,
            };
            render(r).map_err(e)
        }
        Command::Mcp { .. } => unreachable!("handled in main"),
    }
}

fn specs_len(spec: &Value) -> usize {
    spec["layers"].as_array().map_or(0, Vec::len)
}

struct RenderArgs {
    layers: Vec<PathBuf>,
    output: PathBuf,
    style: Vec<String>,
    title: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    crs: Option<u32>,
    extent: Option<String>,
    source_crs: Option<u32>,
    no_legend: bool,
    overwrite: bool,
    max_mb: u64,
}

fn render(a: RenderArgs) -> agis_core::Result<Value> {
    let invalid = |m: String| agis_core::Error::Invalid(m);
    if a.style.len() > a.layers.len() {
        return Err(invalid(format!(
            "{} --style for {} layers; give at most one per layer, in the same order",
            a.style.len(),
            a.layers.len()
        )));
    }
    let mut session = agis_core::Session::new();
    let mut warnings = vec![];
    let mut specs = vec![];
    for (i, path) in a.layers.iter().enumerate() {
        let input = Input {
            path: path.clone(),
            source_crs: a.source_crs,
            x: None,
            y: None,
            wkt: None,
            encoding: None,
            id: None,
            max_mb: a.max_mb,
        };
        let o = open(&input)?;
        warnings.extend(
            o.warnings
                .into_iter()
                .map(|w| format!("{}: {w}", path.display())),
        );
        let id = session.insert(o.layer);
        let mut style = match a.style.get(i) {
            None => serde_json::Map::new(),
            Some(text) => match serde_json::from_str(text) {
                Ok(Value::Object(m)) => m,
                _ => {
                    return Err(invalid(format!(
                        "--style {} is not a JSON object such as '{{\"fill\": \"#4477aa\"}}'",
                        i + 1
                    )));
                }
            },
        };
        style.insert("layer".into(), Value::from(id));
        specs.push(Value::Object(style));
    }
    let mut spec = serde_json::json!({"layers": specs});
    let opt = |v: Option<Value>| v.unwrap_or(Value::Null);
    spec["title"] = opt(a.title.map(Value::from));
    spec["width"] = opt(a.width.map(Value::from));
    spec["height"] = opt(a.height.map(Value::from));
    spec["crs"] = opt(a.crs.map(Value::from));
    if a.no_legend {
        spec["legend"] = Value::from(false);
    }
    if let Some(e) = &a.extent {
        let numbers: Vec<f64> = e.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        spec["extent"] = if numbers.len() == 4 && e.split(',').count() == 4 {
            Value::from(numbers)
        } else {
            match e.trim().parse::<usize>() {
                Ok(n) if (1..=specs_len(&spec)).contains(&n) => {
                    spec["layers"][n - 1]["layer"].clone()
                }
                _ => {
                    return Err(invalid(format!(
                        "--extent `{e}`: give min_x,min_y,max_x,max_y or the number of a layer, \
                         1 to {}",
                        specs_len(&spec)
                    )));
                }
            }
        };
    }
    let spec = agis_render::MapSpec::from_json(spec)?;
    let layers = spec
        .layers
        .iter()
        .map(|l| session.get(&l.style().layer))
        .collect::<agis_core::Result<Vec<_>>>()?;
    agis_render::output_paths(&a.output)?;
    let map = agis_render::render(&spec, &layers)?;
    let saved = agis_render::save(
        &map,
        &a.output,
        &WritePolicy {
            overwrite: a.overwrite,
            allowed_dir: None,
        },
    )?;
    let mut answer = serde_json::to_value(&map.info).expect("serialisable");
    answer["png"] = Value::from(saved.png);
    answer["svg"] = Value::from(saved.svg);
    answer["bytes"] = Value::from(saved.bytes);
    Ok(with_warnings(answer, warnings))
}

fn main() -> ExitCode {
    let command = Cli::parse().command;
    if let Command::Mcp { root, max_mb } = command {
        let config = agis_mcp::Config {
            root,
            max_bytes: max_mb.saturating_mul(1 << 20),
        };
        // Standard output carries the protocol, so messages go to standard error.
        return match agis_mcp::serve_stdio(config) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        };
    }
    match run(command) {
        Ok(answer) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&answer).expect("serialisable")
            );
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}
