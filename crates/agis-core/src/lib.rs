//! A-GIS core: the layer and session model shared by every other crate.
//!
//! Stage 0 only fixes the public shape. Stage 1 fills it in.

use serde::{Deserialize, Serialize};

pub use geo_types;

/// Coordinate reference system, identified by an EPSG code.
///
/// Stored as `u32`, the range of EPSG codes. `proj4rs` and `crs-definitions` take `u16`:
/// the reprojection boundary checks the range and returns an error naming the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crs {
    pub epsg: u32,
}

impl Crs {
    pub const WGS84: Crs = Crs { epsg: 4326 };
    /// LKS-92 / Latvia TM, the national grid used by Riga and Latvian open data.
    pub const LKS92: Crs = Crs { epsg: 3059 };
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
    #[error("layer `{layer}` has no CRS; pass `crs`, for example \"crs\": 3059")]
    MissingCrs { layer: String },
    #[error("not implemented yet: {0}")]
    NotImplemented(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;
