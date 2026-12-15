//! A-GIS rendering: one SVG generator, rasterised to PNG with resvg.
//!
//! [`render`] draws layers into an SVG document (polygons, lines and points, a choropleth or
//! categories by a field, labels, a legend, a scale bar and a title) and rasterises the same
//! document to PNG with the font embedded in the binary, so the PNG never depends on the fonts
//! of the machine. Same input, same bytes: features are drawn in order, coordinates are written
//! with one decimal, and nothing depends on hash order or time.

use agis_core::{Crs, Error, Layer, Result, geom};
use serde::Serialize;
use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

mod draw;
pub mod spec;
pub mod style;

pub use spec::{Extent, LayerRef, LayerStyle, MapSpec, Method};
pub use style::Class;

/// Noto Sans Regular, subset to Latin, Greek and Cyrillic (SIL Open Font License 1.1; see
/// `fonts/OFL.txt` and `tools/subset_font.sh`).
pub static FONT: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");
/// The family name written in the SVG.
pub const FONT_FAMILY: &str = "Noto Sans";

/// Most features drawn in one map, over all layers.
pub const MAX_FEATURES: usize = 500_000;
/// Most layers in one map.
pub const MAX_LAYERS: usize = 20;
/// Most labels written on one map.
pub const MAX_LABELS: usize = 400;

/// A drawn map.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub svg: String,
    pub png: Vec<u8>,
    pub info: MapInfo,
}

/// What the agent is told about a map: enough to check it without looking at it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MapInfo {
    pub width: u32,
    pub height: u32,
    pub crs: Option<u32>,
    /// The area shown, in the map CRS.
    pub extent: [f64; 4],
    pub layers: Vec<LayerInfo>,
    /// Length of the scale bar, e.g. "500 m".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_bar: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LayerInfo {
    pub layer: String,
    /// Features with a geometry inside the extent.
    pub drawn: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_by: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<Class>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<LabelCount>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LabelCount {
    pub field: String,
    pub placed: usize,
    /// Labels left out because they would overlap others or the edge.
    pub skipped: usize,
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// Draws `layers` (one per entry of `spec.layers`, in the same order) as SVG and PNG.
pub fn render(spec: &MapSpec, layers: &[&Layer]) -> Result<Rendered> {
    spec.check()?;
    if layers.len() != spec.layers.len() {
        return Err(invalid(format!(
            "render: {} layers given for {} entries of `layers`",
            layers.len(),
            spec.layers.len()
        )));
    }
    if layers.len() > MAX_LAYERS {
        return Err(invalid(format!(
            "render: {} layers is more than {MAX_LAYERS}; draw fewer, or merge them first",
            layers.len()
        )));
    }
    let total: usize = layers.iter().map(|l| l.features.len()).sum();
    if total > MAX_FEATURES {
        return Err(Error::Refused(format!(
            "render: {total} features is more than {MAX_FEATURES}; filter, dissolve or simplify \
             the layers first, or set an `extent`"
        )));
    }

    let mut warnings = vec![];
    let map_crs = spec
        .crs
        .map(Crs::epsg)
        .or_else(|| layers.iter().find_map(|l| l.crs));
    let mut drawn: Vec<Cow<Layer>> = Vec::with_capacity(layers.len());
    for layer in layers {
        drawn.push(match (map_crs, layer.crs) {
            (Some(to), Some(from)) if to != from => Cow::Owned(
                agis_io::reproject(layer, to)
                    .map_err(|e| invalid(format!("render: layer `{}`: {e}", layer.id)))?,
            ),
            (Some(_), None) => {
                return Err(Error::MissingCrs {
                    layer: layer.id.clone(),
                });
            }
            (None, None) => {
                warnings.push(format!(
                    "layer `{}` has no CRS: drawn in its file coordinates, without a scale bar",
                    layer.id
                ));
                Cow::Borrowed(*layer)
            }
            _ => Cow::Borrowed(*layer),
        });
    }
    let refs: Vec<&Layer> = drawn.iter().map(|c| c.as_ref()).collect();
    let svg_and_info = draw::draw(spec, &refs, map_crs, warnings)?;
    let png = rasterize(&svg_and_info.0, svg_and_info.1.width, svg_and_info.1.height)?;
    Ok(Rendered {
        svg: svg_and_info.0,
        png,
        info: svg_and_info.1,
    })
}

/// Always the embedded font: the PNG must not depend on the fonts of the machine.
struct EmbeddedFont;

impl resvg::usvg::FontResolver for EmbeddedFont {
    fn select_font(&self, _: &resvg::usvg::Font) -> Option<resvg::usvg::FontKey> {
        Some(resvg::usvg::FontKey(0))
    }

    fn select_fallback(
        &self,
        _: char,
        _: &resvg::usvg::Font,
        _: &[resvg::usvg::FontKey],
    ) -> Option<resvg::usvg::FontKey> {
        None
    }

    fn load(&self, key: resvg::usvg::FontKey) -> Option<resvg::usvg::FontData> {
        (key.0 == 0).then(|| resvg::usvg::FontData::new(FONT, 0))
    }
}

/// Rasterises an SVG made by this crate.
pub fn rasterize(svg: &str, width: u32, height: u32) -> Result<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let internal = |m: String| invalid(format!("render: internal error ({m}); please report it"));
    let opt = usvg::Options {
        font_family: FONT_FAMILY.into(),
        ..Default::default()
    };
    let resolvers = usvg::Resolvers {
        font: &EmbeddedFont,
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt, &resolvers).map_err(|e| internal(e.to_string()))?;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| internal(format!("no {width}×{height} canvas")))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().map_err(|e| internal(e.to_string()))
}

/// The files a map was saved to.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Saved {
    pub png: String,
    pub svg: String,
    pub bytes: u64,
}

/// The PNG and SVG paths for an output path: `map.png` gives `map.png` and `map.svg`.
pub fn output_paths(path: &Path) -> Result<(PathBuf, PathBuf)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") | Some("svg") => Ok((path.with_extension("png"), path.with_extension("svg"))),
        _ => Err(invalid(format!(
            "render: output `{}` must end in .png (the SVG is written next to it)",
            path.display()
        ))),
    }
}

/// Writes the PNG and the SVG of a map next to each other, both or neither.
pub fn save(map: &Rendered, path: &Path, policy: &agis_io::WritePolicy) -> Result<Saved> {
    let (png, svg) = output_paths(path)?;
    let bytes = agis_io::write_files(
        &[
            (png.clone(), map.png.clone()),
            (svg.clone(), map.svg.clone().into_bytes()),
        ],
        policy,
    )?;
    Ok(Saved {
        png: png.display().to_string(),
        svg: svg.display().to_string(),
        bytes,
    })
}

/// Escapes text for SVG.
pub(crate) fn xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Control characters are not allowed in XML 1.0.
            c if (c as u32) < 0x20 && c != '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// A pixel coordinate with one decimal; `-0.0` is written as `0.0`.
pub(crate) fn px(v: f64) -> String {
    let mut s = String::new();
    let _ = write!(s, "{:.1}", v);
    if s == "-0.0" { "0.0".into() } else { s }
}

pub(crate) fn bbox_of(layers: &[&Layer]) -> Option<[f64; 4]> {
    geom::bbox(
        layers
            .iter()
            .flat_map(|l| l.features.iter().filter_map(|f| f.geometry.as_ref())),
    )
}
