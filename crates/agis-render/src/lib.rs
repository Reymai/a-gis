//! A-GIS rendering: one SVG generator, rasterised to PNG with resvg.

use agis_core::{Error, Layer, Result};

/// Renders layers to an SVG string.
pub fn render_svg(_layers: &[Layer]) -> Result<String> {
    Err(Error::NotImplemented("render::render_svg"))
}
