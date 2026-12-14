//! `agis`: the command line. Same commands as the MCP server.

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "agis", version, about = "Headless GIS engine for AI agents")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Load a file into the session as a layer
    Open { path: String },
    /// Schema, sample features and field statistics of a layer
    Inspect { layer: String },
    /// Run a pipeline of operations
    Run { pipeline: String },
    /// Draw a map to PNG and SVG
    Render {
        layers: Vec<String>,
        #[arg(short, long)]
        output: String,
    },
    /// Save a layer in a format and CRS
    Export {
        layer: String,
        #[arg(short, long)]
        format: String,
    },
    /// List operations and their parameters
    Ops,
}

fn main() {
    match Cli::parse().command {
        Command::Ops => {
            for op in agis_ops::OPS {
                println!("{op}");
            }
        }
        _ => {
            eprintln!("not implemented yet (stage 0)");
            std::process::exit(2);
        }
    }
}
