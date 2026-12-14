//! A-GIS I/O: GeoJSON, CSV with coordinates or WKT, Shapefile (also zipped), reprojection.

use agis_core::{Crs, Error, Layer, Result};
use std::path::Path;

/// Reads a file into a layer. The format is chosen from the extension.
pub fn open(_path: &Path) -> Result<Layer> {
    Err(Error::NotImplemented("io::open"))
}

/// Writes a layer to `path` in the format given by the extension, in `crs`.
pub fn export(_layer: &Layer, _path: &Path, _crs: Option<Crs>) -> Result<u64> {
    Err(Error::NotImplemented("io::export"))
}

/// Reprojects every geometry of a layer into `to`.
pub fn reproject(_layer: &Layer, _to: Crs) -> Result<Layer> {
    Err(Error::NotImplemented("io::reproject"))
}
