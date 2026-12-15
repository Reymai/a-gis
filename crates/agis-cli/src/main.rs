//! `agis`: the command line. Same commands as the MCP server.
//!
//! Every command prints one JSON document on stdout. Errors go to stderr with exit code 1;
//! `render`, which comes in stage 3, exits with code 2. The CLI keeps no state between runs,
//! so a "layer" here is a file path, and `run` opens and writes the files its pipeline names.

use agis_core::Crs;
use agis_io::{CsvColumns, ExportOptions, Format, OpenOptions, ReadLimits, WritePolicy};
use clap::{Args, Parser, Subcommand};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
    /// Schema, sample features and field statistics of a layer
    Inspect {
        #[command(flatten)]
        input: Input,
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
    /// Draw a map to PNG and SVG
    Render {
        layers: Vec<String>,
        #[arg(short, long)]
        output: String,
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
        Command::Inspect { input } => {
            let o = open(&input).map_err(e)?;
            Ok(with_warnings(agis_io::inspect(&o.layer), o.warnings))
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
        Command::Render { .. } => Err("not implemented yet: `render` comes in stage 3".into()),
    }
}

fn main() -> ExitCode {
    let command = Cli::parse().command;
    let later = matches!(command, Command::Render { .. });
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
            ExitCode::from(if later { 2 } else { 1 })
        }
    }
}
