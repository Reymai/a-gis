//! Compact descriptions of a layer for the agent: [`Summary`] (what `open` returns) and
//! [`Inspection`] (what `inspect` returns). Both stay small whatever the size of the layer:
//! the agent never gets the layer itself.

use crate::{Layer, geom};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Features shown by `inspect`.
pub const SAMPLE_FEATURES: usize = 5;
/// Fields described by `inspect`; the rest are only named in the summary.
pub const MAX_FIELD_STATS: usize = 50;
/// Most frequent values listed per text field.
pub const TOP_VALUES: usize = 5;
/// Longer text values are cut in samples and top values.
pub const MAX_TEXT_CHARS: usize = 80;
/// Distinct values are counted exactly up to this number.
pub const MAX_DISTINCT: usize = 10_000;

/// What `open` returns: the shape of a layer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub id: String,
    pub features: usize,
    /// Count of features per geometry type; features without geometry count as `"None"`.
    pub geometry_types: BTreeMap<String, usize>,
    /// EPSG code, or `None` when the CRS is unknown.
    pub crs: Option<u32>,
    /// `[min_x, min_y, max_x, max_y]` in the layer's CRS.
    pub bbox: Option<[f64; 4]>,
    pub fields: Vec<FieldInfo>,
}

/// A field and its type over all features: `integer`, `number`, `string`, `boolean`,
/// `json` (objects or arrays), `null` (always empty) or `mixed`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldInfo {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
}

/// What `inspect` returns: the summary, a few features and statistics per field.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Inspection {
    #[serde(flatten)]
    pub summary: Summary,
    pub samples: Vec<Sample>,
    pub field_stats: Vec<FieldStats>,
    /// Set when the layer has more than [`MAX_FIELD_STATS`] fields.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields_not_described: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sample {
    pub properties: serde_json::Map<String, Value>,
    pub geometry: Option<SampleGeometry>,
}

/// A geometry described, not given: its type and size, or the coordinates of a point.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SampleGeometry {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub vertices: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[f64; 4]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldStats {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// Features where the field is missing or null.
    pub nulls: usize,
    /// Distinct non-null values; capped at [`MAX_DISTINCT`].
    pub distinct: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    /// Most frequent values of text fields, ties broken by value.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<TopValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopValue {
    pub value: String,
    pub count: usize,
}

fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) | Value::Object(_) => "json",
    }
}

fn merge_kind(a: &'static str, b: &'static str) -> &'static str {
    match (a, b) {
        (a, b) if a == b => a,
        ("null", x) | (x, "null") => x,
        ("integer", "number") | ("number", "integer") => "number",
        _ => "mixed",
    }
}

fn truncate(s: &str) -> String {
    if s.chars().count() <= MAX_TEXT_CHARS {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(MAX_TEXT_CHARS).collect();
        t.push('…');
        t
    }
}

fn short_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(truncate(s)),
        Value::Array(_) | Value::Object(_) => Value::String(truncate(&v.to_string())),
        v => v.clone(),
    }
}

impl Layer {
    /// Field names in the order they first appear, with their types over all features.
    pub fn fields(&self) -> Vec<FieldInfo> {
        let mut order: Vec<String> = Vec::new();
        let mut kinds: HashMap<&str, &'static str> = HashMap::new();
        for f in &self.features {
            for (k, v) in &f.properties {
                match kinds.get_mut(k.as_str()) {
                    Some(kind) => *kind = merge_kind(kind, json_kind(v)),
                    None => {
                        order.push(k.clone());
                        kinds.insert(k, json_kind(v));
                    }
                }
            }
        }
        order
            .into_iter()
            .map(|name| FieldInfo {
                kind: kinds[name.as_str()],
                name,
            })
            .collect()
    }

    /// `[min_x, min_y, max_x, max_y]` of all geometries.
    pub fn bbox(&self) -> Option<[f64; 4]> {
        geom::bbox(self.features.iter().filter_map(|f| f.geometry.as_ref()))
    }

    pub fn summary(&self) -> Summary {
        let mut geometry_types = BTreeMap::new();
        for f in &self.features {
            let t = f.geometry.as_ref().map_or("None", geom::type_name);
            *geometry_types.entry(t.to_string()).or_insert(0) += 1;
        }
        Summary {
            id: self.id.clone(),
            features: self.features.len(),
            geometry_types,
            crs: self.crs.map(|c| c.epsg),
            bbox: self.bbox(),
            fields: self.fields(),
        }
    }

    pub fn inspect(&self) -> Inspection {
        let summary = self.summary();
        let samples = self
            .features
            .iter()
            .take(SAMPLE_FEATURES)
            .map(|f| Sample {
                properties: f
                    .properties
                    .iter()
                    .map(|(k, v)| (k.clone(), short_value(v)))
                    .collect(),
                geometry: f.geometry.as_ref().map(|g| {
                    let point = match g {
                        geo_types::Geometry::Point(p) => Some([p.x(), p.y()]),
                        _ => None,
                    };
                    SampleGeometry {
                        kind: geom::type_name(g),
                        vertices: geom::vertex_count(g),
                        bbox: if point.is_none() {
                            geom::bbox([g])
                        } else {
                            None
                        },
                        coordinates: point,
                    }
                }),
            })
            .collect();
        let described: Vec<&FieldInfo> = summary.fields.iter().take(MAX_FIELD_STATS).collect();
        let field_stats = described
            .iter()
            .map(|fi| self.field_stats(&fi.name, fi.kind))
            .collect();
        let fields_not_described = summary
            .fields
            .len()
            .checked_sub(MAX_FIELD_STATS)
            .filter(|n| *n > 0);
        Inspection {
            summary,
            samples,
            field_stats,
            fields_not_described,
        }
    }

    fn field_stats(&self, name: &str, kind: &'static str) -> FieldStats {
        let mut nulls = 0;
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut distinct_capped = false;
        let (mut min, mut max, mut sum, mut n) = (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0usize);
        for f in &self.features {
            let v = match f.properties.get(name) {
                None | Some(Value::Null) => {
                    nulls += 1;
                    continue;
                }
                Some(v) => v,
            };
            if let Some(x) = v.as_f64() {
                min = min.min(x);
                max = max.max(x);
                sum += x;
                n += 1;
            }
            let key = match v {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            };
            if let Some(c) = counts.get_mut(&key) {
                *c += 1;
            } else if counts.len() < MAX_DISTINCT {
                counts.insert(key, 1);
            } else {
                distinct_capped = true;
            }
        }
        let numeric = matches!(kind, "integer" | "number") && n > 0;
        let top = if kind == "string" || kind == "mixed" {
            let mut top: Vec<(&String, &usize)> = counts.iter().collect();
            top.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            top.into_iter()
                .take(TOP_VALUES)
                .map(|(v, c)| TopValue {
                    value: truncate(v),
                    count: *c,
                })
                .collect()
        } else {
            vec![]
        };
        FieldStats {
            name: name.to_string(),
            kind,
            nulls,
            distinct: if distinct_capped {
                MAX_DISTINCT
            } else {
                counts.len()
            },
            min: numeric.then_some(min),
            max: numeric.then_some(max),
            mean: numeric.then(|| sum / n as f64),
            top,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Feature, Layer};
    use geo_types::{Geometry, point};
    use serde_json::json;

    fn layer() -> Layer {
        let f = |props: serde_json::Value, x: f64| Feature {
            geometry: Some(Geometry::Point(point!(x: x, y: 1.0))),
            properties: props.as_object().unwrap().clone(),
        };
        Layer {
            id: "t".into(),
            crs: None,
            features: vec![
                f(json!({"name": "a", "n": 1, "x": null}), 0.0),
                f(json!({"name": "b", "n": 2.5}), 2.0),
                f(json!({"name": "a", "n": 3, "flag": true}), 4.0),
                Feature {
                    geometry: None,
                    properties: json!({"name": 5}).as_object().unwrap().clone(),
                },
            ],
        }
    }

    #[test]
    fn summary_counts_types_and_fields() {
        let s = layer().summary();
        assert_eq!(s.features, 4);
        assert_eq!(s.geometry_types["Point"], 3);
        assert_eq!(s.geometry_types["None"], 1);
        assert_eq!(s.bbox, Some([0.0, 1.0, 4.0, 1.0]));
        let kinds: Vec<_> = s.fields.iter().map(|f| (f.name.as_str(), f.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("name", "mixed"),
                ("n", "number"),
                ("x", "null"),
                ("flag", "boolean")
            ]
        );
    }

    #[test]
    fn inspect_describes_fields() {
        let i = layer().inspect();
        assert_eq!(i.samples.len(), 4);
        let n = &i.field_stats[1];
        assert_eq!((n.min, n.max, n.nulls), (Some(1.0), Some(3.0), 1));
        let name = &i.field_stats[0];
        assert_eq!(name.top[0].value, "a");
        assert_eq!(name.top[0].count, 2);
        assert_eq!(name.distinct, 3);
        let v = serde_json::to_value(&i).unwrap();
        assert_eq!(
            v["samples"][0]["geometry"]["coordinates"],
            json!([0.0, 1.0])
        );
        assert_eq!(v["features"], 4);
    }
}
