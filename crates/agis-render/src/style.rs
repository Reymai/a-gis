//! Colours, palettes and the classification of `color_by` values.

use crate::spec::{LayerStyle, Method};
use agis_core::{Error, Layer, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// An sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    fn mix(self, other: Rgb, t: f64) -> Rgb {
        let m = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }

    /// A darker shade, for outlines.
    pub fn darker(self) -> Rgb {
        self.mix(Rgb(0, 0, 0), 0.35)
    }
}

const fn rgb(hex: u32) -> Rgb {
    Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// `#rgb`, `#rrggbb` or `none` (returned as `None`).
pub fn parse_color(s: &str, what: &str) -> Result<Option<Rgb>> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let bad = || {
        Error::Invalid(format!(
            "render: {what} `{s}` is not a colour; use #rrggbb (e.g. #4477aa), #rgb, or none"
        ))
    };
    let h = t.strip_prefix('#').ok_or_else(bad)?;
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let v = u32::from_str_radix(h, 16).map_err(|_| bad())?;
    match h.len() {
        6 => Ok(Some(rgb(v))),
        3 => {
            let d = |n: u32| ((n & 0xf) * 17) as u8;
            Ok(Some(Rgb(d(v >> 8), d(v >> 4), d(v))))
        }
        _ => Err(bad()),
    }
}

/// Colours given to layers without a style, in order, and to categories (Okabe-Ito, which
/// colour-blind readers can tell apart, plus two more).
pub const CATEGORY: [Rgb; 10] = [
    rgb(0x0072b2),
    rgb(0xe69f00),
    rgb(0x009e73),
    rgb(0xcc79a7),
    rgb(0xd55e00),
    rgb(0x56b4e9),
    rgb(0xf0e442),
    rgb(0x7f3c8d),
    rgb(0x11a579),
    rgb(0x999999),
];
/// Features whose `color_by` value is missing.
pub const NO_DATA: Rgb = rgb(0xd9d9d9);
/// Categories past the ones with their own colour.
pub const OTHER: Rgb = rgb(0xbdbdbd);

/// Sequential palettes as light-to-dark stops; classes are interpolated between them.
const SEQUENTIAL: &[(&str, &[Rgb])] = &[
    (
        "heat",
        &[rgb(0xfff4c2), rgb(0xf7a541), rgb(0xd9442b), rgb(0x7a0f1c)],
    ),
    (
        "blues",
        &[rgb(0xeef4fb), rgb(0x7fb0da), rgb(0x1f5fa8), rgb(0x0b2e5e)],
    ),
    (
        "greens",
        &[rgb(0xeff8ea), rgb(0x8cca86), rgb(0x2b8a46), rgb(0x0b4a24)],
    ),
    (
        "reds",
        &[rgb(0xfdeee8), rgb(0xf3907a), rgb(0xc72b2b), rgb(0x690a12)],
    ),
    (
        "purples",
        &[rgb(0xf4f1f9), rgb(0xa9a2d0), rgb(0x6a4ca3), rgb(0x3a1166)],
    ),
    (
        "greys",
        &[rgb(0xf5f5f5), rgb(0xa8a8a8), rgb(0x5c5c5c), rgb(0x1e1e1e)],
    ),
    // Samples of viridis (CC0, from matplotlib), dark to light.
    (
        "viridis",
        &[
            rgb(0x440154),
            rgb(0x3b528b),
            rgb(0x21918c),
            rgb(0x5ec962),
            rgb(0xfde725),
        ],
    ),
];

/// A palette by name, `_r` reversing it.
pub enum Palette {
    Sequential(Vec<Rgb>),
    Category(bool),
}

pub fn palette(name: &str) -> Option<Palette> {
    let lower = name.to_ascii_lowercase();
    let (base, rev) = match lower.strip_suffix("_r") {
        Some(b) => (b, true),
        None => (lower.as_str(), false),
    };
    if base == "category" {
        return Some(Palette::Category(rev));
    }
    let stops = SEQUENTIAL.iter().find(|(n, _)| *n == base)?.1;
    let mut v = stops.to_vec();
    if rev {
        v.reverse();
    }
    Some(Palette::Sequential(v))
}

pub fn palette_hint(name: &str) -> String {
    let names: Vec<&str> = SEQUENTIAL
        .iter()
        .map(|(n, _)| *n)
        .chain(["category"])
        .collect();
    format!(
        "unknown palette `{name}`; use one of {} (add _r to reverse)",
        names.join(", ")
    )
}

/// `n` colours spread over the stops.
fn ramp(stops: &[Rgb], n: usize) -> Vec<Rgb> {
    if n == 1 {
        return vec![stops[stops.len() / 2]];
    }
    (0..n)
        .map(|i| {
            let t = i as f64 / (n - 1) as f64 * (stops.len() - 1) as f64;
            let k = (t.floor() as usize).min(stops.len() - 2);
            stops[k].mix(stops[k + 1], t - k as f64)
        })
        .collect()
}

/// One entry of a legend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Class {
    pub label: String,
    pub color: String,
    /// Features in this class.
    pub count: usize,
    #[serde(skip)]
    pub rgb: Rgb,
}

/// How the features of a layer get their colours.
pub enum Coloring {
    Single,
    /// Numeric classes: upper bounds (inclusive), ascending.
    Numeric {
        field: String,
        uppers: Vec<f64>,
        classes: Vec<Class>,
        no_data: Option<Class>,
    },
    Categories {
        field: String,
        index: BTreeMap<String, usize>,
        classes: Vec<Class>,
        other: Option<usize>,
        no_data: Option<Class>,
    },
}

/// A number from a field: JSON numbers, and text that reads as one (CSV columns).
pub fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|x| x.is_finite())
}

/// Text of a field value as a category: the exact value, so two different numbers are never
/// merged into one class; `None` for null.
pub fn text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// Text of a field value as a map label: like [`text`], with fractional numbers rounded to two
/// decimals so labels stay short.
pub fn label_text(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) if n.is_f64() => n.as_f64().map(|f| format_number(f, 2)),
        other => text(other),
    }
}

/// A number with at most `decimals` decimals, without trailing zeros.
pub fn format_number(x: f64, decimals: usize) -> String {
    let s = format!("{x:.decimals$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    };
    if s == "-0" { "0".into() } else { s }
}

fn decimals_for(lo: f64, hi: f64, classes: usize, integers: bool) -> usize {
    if integers {
        return 0;
    }
    let step = (hi - lo) / classes as f64;
    if step <= 0.0 || !step.is_finite() {
        return 2;
    }
    (2.0 - step.log10().floor()).clamp(0.0, 4.0) as usize
}

fn no_data(count: usize) -> Option<Class> {
    (count > 0).then(|| Class {
        label: "no data".into(),
        color: NO_DATA.hex(),
        count,
        rgb: NO_DATA,
    })
}

/// Classifies the values of `style.color_by` on `layer`. Values that are not numbers in a mostly
/// numeric field are shown as "no data", with a warning pushed to `warnings`.
pub fn coloring(style: &LayerStyle, layer: &Layer, warnings: &mut Vec<String>) -> Result<Coloring> {
    let Some(field) = &style.color_by else {
        return Ok(Coloring::Single);
    };
    let fields = layer.fields();
    if !fields.iter().any(|f| &f.name == field) {
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        return Err(Error::Invalid(format!(
            "render: layer `{}` has no field `{field}` for color_by; fields: {}",
            layer.id,
            if names.is_empty() {
                "(none)".to_string()
            } else {
                names.join(", ")
            }
        )));
    }
    let values: Vec<Option<&Value>> = layer
        .features
        .iter()
        .map(|f| f.properties.get(field).filter(|v| !v.is_null()))
        .collect();
    let present = values.iter().flatten().count();
    let numbers: Vec<f64> = values.iter().flatten().filter_map(|v| number(v)).collect();
    // Mostly numbers: classify them and show the rest as "no data". One stray "n/a" in a
    // column of numbers must not turn a choropleth into hundreds of categories. Only real
    // numbers count here: text that reads as a number ("1001", a postcode) is a category unless
    // a numeric method is asked for.
    let typed = values
        .iter()
        .flatten()
        .filter(|v| v.is_number() && number(v).is_some())
        .count();
    let numeric = typed * 2 > present;
    let method = style.method.unwrap_or(if numeric {
        Method::Quantile
    } else {
        Method::Categories
    });
    if method != Method::Categories && numbers.is_empty() {
        return Err(Error::Invalid(format!(
            "render: layer `{}`: field `{field}` has no numeric values, so it cannot be \
             classified by `{}`; use \"method\": \"categories\"",
            layer.id,
            if method == Method::Equal {
                "equal"
            } else {
                "quantile"
            }
        )));
    }
    let not_numbers = present - numbers.len();
    if method != Method::Categories && not_numbers > 0 {
        let example = values
            .iter()
            .flatten()
            .find(|v| number(v).is_none())
            .map(|v| v.to_string())
            .unwrap_or_default();
        warnings.push(format!(
            "layer `{}`: {not_numbers} of {present} values of `{field}` are not numbers \
             (e.g. {example}); they are shown as \"no data\"",
            layer.id
        ));
    }
    let palette_name = style.palette.clone().unwrap_or_else(|| {
        if method == Method::Categories {
            "category".into()
        } else {
            "heat".into()
        }
    });
    let palette = palette(&palette_name).ok_or_else(|| {
        Error::Invalid(format!(
            "render: layer `{}`: {}",
            layer.id,
            palette_hint(&palette_name)
        ))
    })?;
    let missing = values.len() - present;
    let numeric_missing = values.len() - numbers.len();

    if method == Method::Categories {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for v in values.iter().flatten() {
            *counts.entry(text(v).unwrap_or_default()).or_default() += 1;
        }
        let mut order: Vec<(String, usize)> = counts.into_iter().collect();
        // Most frequent first; ties by value, so the order never depends on the input order.
        order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let max = style.classes.unwrap_or(crate::spec::MAX_CLASSES) as usize;
        let colors: Vec<Rgb> = match palette {
            Palette::Category(rev) => {
                let mut c = CATEGORY.to_vec();
                if rev {
                    c.reverse();
                }
                c
            }
            Palette::Sequential(stops) => ramp(&stops, order.len().clamp(1, max)),
        };
        let keep = if order.len() > max {
            max - 1
        } else {
            order.len()
        };
        let mut index = BTreeMap::new();
        let mut classes = vec![];
        for (i, (value, count)) in order.iter().take(keep).enumerate() {
            let c = colors[i % colors.len()];
            index.insert(value.clone(), i);
            classes.push(Class {
                label: value.clone(),
                color: c.hex(),
                count: *count,
                rgb: c,
            });
        }
        let rest: usize = order.iter().skip(keep).map(|(_, n)| n).sum();
        let other = (rest > 0).then(|| {
            classes.push(Class {
                label: format!("other ({} values)", order.len() - keep),
                color: OTHER.hex(),
                count: rest,
                rgb: OTHER,
            });
            classes.len() - 1
        });
        return Ok(Coloring::Categories {
            field: field.clone(),
            index,
            classes,
            other,
            no_data: no_data(missing),
        });
    }

    let mut sorted = numbers.clone();
    sorted.sort_by(f64::total_cmp);
    let (lo, hi) = (sorted[0], sorted[sorted.len() - 1]);
    let k = style.classes.unwrap_or(5) as usize;
    let mut uppers: Vec<f64> = match method {
        Method::Equal => (1..=k)
            .map(|i| {
                if i == k {
                    hi
                } else {
                    lo + (hi - lo) * i as f64 / k as f64
                }
            })
            .collect(),
        _ => (1..=k)
            .map(|i| {
                // Nearest-rank quantile: the value below which i/k of the features fall.
                let rank = ((i * sorted.len()).div_ceil(k)).clamp(1, sorted.len());
                sorted[rank - 1]
            })
            .collect(),
    };
    uppers.dedup();
    let stops = match palette {
        Palette::Sequential(s) => s,
        Palette::Category(_) => CATEGORY.to_vec(),
    };
    let colors = ramp(&stops, uppers.len());
    let integers = sorted.iter().all(|x| x.fract() == 0.0);
    let dec = decimals_for(lo, hi, uppers.len(), integers);
    let mut classes = vec![];
    let mut from = lo;
    for (i, up) in uppers.iter().enumerate() {
        let count = sorted
            .iter()
            .filter(|x| {
                if i == 0 {
                    **x <= *up
                } else {
                    **x > uppers[i - 1] && **x <= *up
                }
            })
            .count();
        let label = if format_number(from, dec) == format_number(*up, dec) {
            format_number(*up, dec)
        } else {
            format!("{} – {}", format_number(from, dec), format_number(*up, dec))
        };
        classes.push(Class {
            label,
            color: colors[i].hex(),
            count,
            rgb: colors[i],
        });
        from = *up;
    }
    Ok(Coloring::Numeric {
        field: field.clone(),
        uppers,
        classes,
        no_data: no_data(numeric_missing),
    })
}

impl Coloring {
    /// The colour of one feature; `None` means the layer's single colour.
    pub fn color(&self, props: &serde_json::Map<String, Value>) -> Option<Rgb> {
        match self {
            Coloring::Single => None,
            Coloring::Numeric {
                field,
                uppers,
                classes,
                ..
            } => Some(match props.get(field).and_then(number) {
                None => NO_DATA,
                Some(x) => {
                    let i = uppers.partition_point(|u| *u < x).min(classes.len() - 1);
                    classes[i].rgb
                }
            }),
            Coloring::Categories {
                field,
                index,
                classes,
                other,
                ..
            } => Some(match props.get(field).and_then(text) {
                None => NO_DATA,
                Some(t) => match index.get(&t) {
                    Some(i) => classes[*i].rgb,
                    None => other.map_or(OTHER, |i| classes[i].rgb),
                },
            }),
        }
    }

    /// Legend entries, with "no data" last.
    pub fn legend(&self) -> Vec<Class> {
        match self {
            Coloring::Single => vec![],
            Coloring::Numeric {
                classes, no_data, ..
            }
            | Coloring::Categories {
                classes, no_data, ..
            } => classes.iter().chain(no_data.iter()).cloned().collect(),
        }
    }

    pub fn field(&self) -> Option<&str> {
        match self {
            Coloring::Single => None,
            Coloring::Numeric { field, .. } | Coloring::Categories { field, .. } => Some(field),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse() {
        assert_eq!(
            parse_color("#4477AA", "x").unwrap(),
            Some(Rgb(0x44, 0x77, 0xaa))
        );
        assert_eq!(parse_color("#fff", "x").unwrap(), Some(Rgb(255, 255, 255)));
        assert_eq!(parse_color("none", "x").unwrap(), None);
        let e = parse_color("red", "fill").unwrap_err().to_string();
        assert!(e.contains("#rrggbb"), "{e}");
    }

    #[test]
    fn ramps_reach_both_ends() {
        let r = ramp(&[Rgb(0, 0, 0), Rgb(255, 255, 255)], 3);
        assert_eq!(
            r,
            vec![Rgb(0, 0, 0), Rgb(128, 128, 128), Rgb(255, 255, 255)]
        );
    }

    #[test]
    fn numbers_format_short() {
        assert_eq!(format_number(1322.0, 0), "1322");
        assert_eq!(format_number(2.50, 2), "2.5");
        assert_eq!(format_number(-0.0001, 2), "0");
    }
}
