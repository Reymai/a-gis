//! What a map looks like: the JSON the `render` tool and `agis render --style` take.
//!
//! Every field is optional except the layers. Unknown fields are errors, so a misspelt style
//! key is reported instead of silently ignored.

use agis_core::{Error, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Widest and tallest map, in pixels.
pub const MAX_SIDE: u32 = 4000;
/// Narrowest and shortest map, in pixels.
pub const MIN_SIDE: u32 = 200;
/// Default width, in pixels.
pub const DEFAULT_WIDTH: u32 = 1200;
/// Most classes of a choropleth or categories with their own colour.
pub const MAX_CLASSES: u32 = 9;

/// A map: layers drawn in order, the first at the bottom.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MapSpec {
    /// Layers to draw, bottom first. Each is a layer id, or an object with `layer` and style
    /// keys, e.g. {"layer": "apkaimes", "color_by": "population", "label": "apkaime"}.
    pub layers: Vec<LayerRef>,
    /// Title above the map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Image width in pixels, 200-4000 (default 1200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Image height in pixels, 200-4000 (default: from the shape of the extent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// EPSG code to draw in (default: the CRS of the first layer that has one). Other layers
    /// are reprojected into it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crs: Option<u32>,
    /// Area to show: [min_x, min_y, max_x, max_y] in the map CRS, or the id of one of the
    /// map's layers to fit (default: all layers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent: Option<Extent>,
    /// Draw a legend (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<bool>,
    /// Draw a scale bar (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_bar: Option<bool>,
    /// Where to save the map: a .png path, with the .svg written next to it (default map.png,
    /// or map-2.png and so on when taken). Read by the caller (MCP `render`); the CLI takes -o.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Replace existing map files (default false). Read by the caller, like `output`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite: Option<bool>,
    /// Background colour, e.g. "#ffffff" (default white).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

/// The area a map shows.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum Extent {
    /// [min_x, min_y, max_x, max_y] in the map CRS.
    Box([f64; 4]),
    /// The bounds of this layer of the map.
    Layer(String),
}

/// A layer to draw: its id alone, or its id with a style.
#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum LayerRef {
    Id(String),
    Styled(Box<LayerStyle>),
}

impl LayerRef {
    pub fn style(&self) -> LayerStyle {
        match self {
            LayerRef::Id(id) => LayerStyle {
                layer: id.clone(),
                ..Default::default()
            },
            LayerRef::Styled(s) => (**s).clone(),
        }
    }
}

// By hand rather than `untagged`, whose only error is "did not match any variant": an agent
// needs to hear which style key is wrong.
impl<'de> Deserialize<'de> for LayerRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error as _;
        match Value::deserialize(d)? {
            Value::String(s) => Ok(LayerRef::Id(s)),
            v @ Value::Object(_) => serde_json::from_value(v)
                .map(|s| LayerRef::Styled(Box::new(s)))
                .map_err(D::Error::custom),
            other => Err(D::Error::custom(format!(
                "a layer is an id such as \"apkaimes\" or an object such as {{\"layer\": \
                 \"apkaimes\", \"fill\": \"#88aadd\"}}, not {other}"
            ))),
        }
    }
}

/// How to classify the values of `color_by`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// Classes with about the same number of features each (default for numbers).
    Quantile,
    /// Classes of equal width between the smallest and largest value.
    Equal,
    /// One colour per distinct value (default for text).
    Categories,
}

/// The style of one layer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayerStyle {
    /// Layer id.
    pub layer: String,
    /// Name in the legend (default: the layer id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Fill of polygons and points, e.g. "#4477aa", or "none".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// Outline of polygons and points, and colour of lines, or "none".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    /// Width of lines and outlines in pixels, 0-20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<f64>,
    /// Opacity of fills, 0-1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    /// Radius of points in pixels, 0.5-30 (default 3.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point_size: Option<f64>,
    /// Field whose value sets the colour: a choropleth for numbers, categories for text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_by: Option<String>,
    /// quantile (default for numbers), equal, or categories (default for text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<Method>,
    /// Number of classes for numbers, 2-9 (default 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classes: Option<u32>,
    /// Colours of `color_by`: blues, greens, reds, purples, greys, heat (default for numbers),
    /// viridis, or category (default for text); add _r to reverse, e.g. blues_r.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<String>,
    /// Field to write on the map next to each feature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Font size of labels in pixels, 6-40 (default 11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_size: Option<f64>,
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

impl MapSpec {
    /// Reads a map from JSON, with errors that name the wrong key.
    pub fn from_json(v: Value) -> Result<MapSpec> {
        serde_json::from_value(v).map_err(|e| invalid(format!("render: {e}")))
    }

    /// Checks ranges, so that drawing never meets a nonsensical value.
    pub fn check(&self) -> Result<()> {
        if self.layers.is_empty() {
            return Err(invalid(
                "render: `layers` is empty; name at least one layer, e.g. [\"apkaimes\"]",
            ));
        }
        for (what, v) in [("width", self.width), ("height", self.height)] {
            if let Some(v) = v
                && !(MIN_SIDE..=MAX_SIDE).contains(&v)
            {
                return Err(invalid(format!(
                    "render: `{what}` is {v}; use {MIN_SIDE}-{MAX_SIDE} pixels"
                )));
            }
        }
        match &self.extent {
            Some(Extent::Box([x0, y0, x1, y1]))
                if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) || x0 >= x1 || y0 >= y1 =>
            {
                return Err(invalid(
                    "render: `extent` must be [min_x, min_y, max_x, max_y] with min < max",
                ));
            }
            Some(Extent::Layer(id)) if !self.layers.iter().any(|l| &l.style().layer == id) => {
                return Err(invalid(format!(
                    "render: `extent` names `{id}`, which is not one of the map's layers; add \
                     it to `layers` or give [min_x, min_y, max_x, max_y]"
                )));
            }
            _ => {}
        }
        if let Some(bg) = &self.background {
            crate::style::parse_color(bg, "background")?;
        }
        for l in &self.layers {
            l.style().check()?;
        }
        Ok(())
    }
}

fn in_range(v: Option<f64>, lo: f64, hi: f64, what: &str, layer: &str) -> Result<()> {
    match v {
        Some(x) if !(x.is_finite() && (lo..=hi).contains(&x)) => Err(invalid(format!(
            "render: layer `{layer}`: `{what}` is {x}; use {lo}-{hi}"
        ))),
        _ => Ok(()),
    }
}

impl LayerStyle {
    fn check(&self) -> Result<()> {
        let id = self.layer.as_str();
        in_range(self.stroke_width, 0.0, 20.0, "stroke_width", id)?;
        in_range(self.opacity, 0.0, 1.0, "opacity", id)?;
        in_range(self.point_size, 0.5, 30.0, "point_size", id)?;
        in_range(self.label_size, 6.0, 40.0, "label_size", id)?;
        if let Some(c) = self.classes
            && !(2..=MAX_CLASSES).contains(&c)
        {
            return Err(invalid(format!(
                "render: layer `{id}`: `classes` is {c}; use 2-{MAX_CLASSES}"
            )));
        }
        for (what, c) in [("fill", &self.fill), ("stroke", &self.stroke)] {
            if let Some(c) = c {
                crate::style::parse_color(c, &format!("layer `{id}`: `{what}`"))?;
            }
        }
        if let Some(p) = &self.palette {
            crate::style::palette(p).ok_or_else(|| {
                invalid(format!(
                    "render: layer `{id}`: {}",
                    crate::style::palette_hint(p)
                ))
            })?;
        }
        if (self.method.is_some() || self.classes.is_some() || self.palette.is_some())
            && self.color_by.is_none()
        {
            return Err(invalid(format!(
                "render: layer `{id}`: `method`, `classes` and `palette` need `color_by`, the \
                 field whose values set the colour"
            )));
        }
        Ok(())
    }
}
