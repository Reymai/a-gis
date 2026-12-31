//! A-GIS core: the layer and session model shared by every other crate.
//!
//! A [`Layer`] is a list of [`Feature`]s (one geometry plus attributes) and the CRS they are in.
//! A [`Session`] holds the layers an agent has opened, by id. [`Layer::summary`] and
//! [`Layer::inspect`] are the compact descriptions returned to the agent instead of the layer.

use serde::{Deserialize, Serialize};
use std::fmt;

pub mod geom;
mod session;
mod stats;

pub use geo_types;
pub use session::{Session, sanitize_id};
pub use stats::{
    Detail, FieldInfo, FieldList, FieldStats, FieldsLeftOut, Sample, SampleGeometry, Summary,
    TopValue, compare_numbers,
};

/// Coordinate reference system, identified by an EPSG code.
///
/// Stored as `u32`, the range of EPSG codes. `proj4rs` and `crs-definitions` take `u16`:
/// the reprojection boundary checks the range and returns an error naming the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Crs {
    pub epsg: u32,
}

impl Crs {
    pub const WGS84: Crs = Crs { epsg: 4326 };
    /// LKS-92 / Latvia TM, the national grid used by Riga and Latvian open data.
    pub const LKS92: Crs = Crs { epsg: 3059 };

    pub const fn epsg(epsg: u32) -> Crs {
        Crs { epsg }
    }
}

impl fmt::Display for Crs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EPSG:{}", self.epsg)
    }
}

/// A feature: one geometry plus its attributes.
#[derive(Debug, Clone, PartialEq)]
pub struct Feature {
    pub geometry: Option<geo_types::Geometry<f64>>,
    pub properties: serde_json::Map<String, serde_json::Value>,
}

/// A vector layer held in a session.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: String,
    pub crs: Option<Crs>,
    pub features: Vec<Feature>,
}

/// Every error tells the agent what is wrong and how to fix it.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "layer `{layer}` has no CRS; pass `crs`, for example \"crs\": 3059 (CLI: --source-crs 3059)"
    )]
    MissingCrs { layer: String },
    #[error("no layer `{id}` in the session; open a file first, or use one of: {available}")]
    UnknownLayer { id: String, available: String },
    #[error("cannot read `{path}`: {message}")]
    Read { path: String, message: String },
    #[error("cannot write `{path}`: {message}")]
    Write { path: String, message: String },
    #[error("unsupported format `{format}`; {hint}")]
    UnsupportedFormat { format: String, hint: String },
    #[error("unknown CRS EPSG:{epsg}; {hint}")]
    UnknownCrs { epsg: u32, hint: String },
    #[error("cannot reproject from EPSG:{from} to EPSG:{to}: {message}")]
    Reproject { from: u32, to: u32, message: String },
    /// A safety limit refused the input or the output path (zip-slip, zip bombs, overwrites).
    #[error("refused: {0}")]
    Refused(String),
    /// A parameter or pipeline is wrong; the message says which and how to fix it.
    #[error("{0}")]
    Invalid(String),
    /// An error inside one step of a pipeline.
    #[error("step {step} (`{op}`): {source}")]
    Step {
        step: usize,
        op: String,
        source: Box<Error>,
    },
    #[error("not implemented yet: {0}")]
    NotImplemented(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;
