//! Compact descriptions of a layer for the agent: [`Summary`] (its shape), [`FieldStats`]
//! (what `open` and `inspect` tell about each field) and the first rows. All stay small
//! whatever the size of the layer: the agent never gets the layer itself.

use crate::{Layer, geom};
use serde::Serialize;
use serde_json::{Map, Number, Value};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

/// Bytes of JSON spent on the fields. As many are described as leaves room for the names of the
/// others, so that a wide layer still shows what it has.
pub const FIELDS_BYTES: usize = 6_000;
/// Most frequent values listed per field.
pub const TOP_VALUES: usize = 5;
/// Example values listed per text field.
pub const EXAMPLE_VALUES: usize = 3;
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

/// How much [`Layer::describe_fields`] tells about each field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// Enough to write a filter: type, nulls, distinct values, range or examples.
    Brief,
    /// With means and the most frequent values.
    Full,
}

/// The fields of a layer, described within [`FIELDS_BYTES`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldList {
    pub fields: Vec<FieldStats>,
    /// The fields there was no room for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields_not_described: Option<FieldsLeftOut>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldsLeftOut {
    pub count: usize,
    /// Their names, as many as fit in [`FIELDS_BYTES`].
    pub names: Vec<String>,
    pub note: &'static str,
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
    /// Distinct non-null values, counted up to [`MAX_DISTINCT`].
    pub distinct: usize,
    /// Set when there are more distinct values than were counted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub distinct_is_minimum: bool,
    /// Range of numbers, and of text when every value is an ISO date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    /// Most frequent values, ties in the order of the features. Left out when every value is
    /// different, and beside a range of more than [`TOP_VALUES`] values. With
    /// `distinct_is_minimum`, only among the first [`MAX_DISTINCT`] values.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<TopValue>,
    /// A few values where there is neither a range nor `top`, most frequent first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopValue {
    pub value: Value,
    pub count: usize,
}

/// A value for counting: equal numbers are one value, whether written `1` or `1.0`.
#[derive(PartialEq, Eq, Hash)]
enum Key<'a> {
    Bool(bool),
    Int(i128),
    Float(u64),
    Text(&'a str),
    Json(String),
}

impl<'a> Key<'a> {
    fn new(v: &'a Value) -> Key<'a> {
        match v {
            Value::Bool(b) => Key::Bool(*b),
            Value::String(s) => Key::Text(s),
            Value::Number(n) => match integer(n) {
                Some(i) => Key::Int(i),
                None => {
                    let f = n.as_f64().unwrap_or(f64::NAN);
                    if f.fract() == 0.0 && f.abs() < 1e18 {
                        Key::Int(f as i128)
                    } else {
                        Key::Float(f.to_bits())
                    }
                }
            },
            v => Key::Json(v.to_string()),
        }
    }
}

fn integer(n: &Number) -> Option<i128> {
    n.as_i64()
        .map(i128::from)
        .or_else(|| n.as_u64().map(i128::from))
}

/// Compares two JSON numbers exactly, also a large integer with a float, so that the order is
/// a total one.
pub fn compare_numbers(a: &Number, b: &Number) -> Ordering {
    let float = |n: &Number| n.as_f64().unwrap_or(0.0);
    // The cast cuts the fraction off and saturates outside the range of i128.
    let mixed = |i: i128, f: f64| {
        i.cmp(&(f as i128))
            .then_with(|| 0.0f64.partial_cmp(&f.fract()).unwrap_or(Ordering::Equal))
    };
    match (integer(a), integer(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(a), None) => mixed(a, float(b)),
        (None, Some(b)) => mixed(b, float(a)).reverse(),
        (None, None) => float(a).partial_cmp(&float(b)).unwrap_or(Ordering::Equal),
    }
}

/// Whether `s` is an ISO date (`2026-12-30`), or one with a time without an offset
/// (`2026-12-30T18:28:40`, also with a space, a fraction or `Z`). Such texts of one length
/// sort by time.
fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    let like = |pattern: &[u8], text: &[u8]| {
        pattern.len() == text.len()
            && pattern.iter().zip(text).all(|(p, t)| match p {
                b'0' => t.is_ascii_digit(),
                p => p == t,
            })
    };
    let in_range = |at: usize, max: u8| {
        let n = (b[at] - b'0') * 10 + (b[at + 1] - b'0');
        (1..=max).contains(&n)
    };
    if b.len() < 10 || !like(b"0000-00-00", &b[..10]) || !in_range(5, 12) || !in_range(8, 31) {
        return false;
    }
    if b.len() == 10 {
        return true;
    }
    if !matches!(b[10], b'T' | b' ') {
        return false;
    }
    let time = b[11..].strip_suffix(b"Z").unwrap_or(&b[11..]);
    like(b"00:00", time)
        || like(b"00:00:00", time)
        || (time.len() > 9
            && like(b"00:00:00.", &time[..9])
            && time[9..].iter().all(u8::is_ascii_digit))
}

/// Bytes `v` takes in an answer, with a comma.
fn json_size(v: &impl Serialize) -> usize {
    serde_json::to_string(v).map_or(0, |s| s.len() + 1)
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
    /// [`crate::geom::drop_negative_zeros`] for every feature.
    pub fn drop_negative_zeros(&mut self) {
        for g in self.features.iter_mut().filter_map(|f| f.geometry.as_mut()) {
            crate::geom::drop_negative_zeros(g);
        }
    }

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

    /// Describes the fields in their order, or only `chosen` ones (which must exist).
    pub fn describe_fields(&self, chosen: Option<&[String]>, detail: Detail) -> FieldList {
        let mut all = self.fields();
        if let Some(chosen) = chosen {
            all = chosen
                .iter()
                .filter_map(|n| all.iter().find(|f| f.name == *n).cloned())
                .collect();
        }
        // A few fields at a time on a large layer, so that a wide one is not read to its end.
        let threads = if self.features.len() < 10_000 {
            1
        } else {
            std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
        };
        let mut fields = vec![];
        let mut used = 0;
        let mut names_left: usize = all.iter().map(|f| json_size(&f.name)).sum();
        'all: for batch in all.chunks(threads) {
            let stats: Vec<FieldStats> = std::thread::scope(|s| {
                let work: Vec<_> = batch
                    .iter()
                    .map(|f| move || self.field_stats(&f.name, f.kind, detail))
                    .collect();
                if threads == 1 {
                    return work.into_iter().map(|w| w()).collect();
                }
                let handles: Vec<_> = work.into_iter().map(|w| s.spawn(w)).collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                    .collect()
            });
            for f in stats {
                used += json_size(&f);
                names_left -= json_size(&f.name);
                if used + names_left > FIELDS_BYTES && !fields.is_empty() {
                    break 'all;
                }
                fields.push(f);
            }
        }
        let left = &all[fields.len()..];
        let mut used: usize = fields.iter().map(json_size).sum();
        let names: Vec<String> = left
            .iter()
            .take_while(|f| {
                used += json_size(&f.name);
                used <= FIELDS_BYTES
            })
            .map(|f| f.name.clone())
            .collect();
        FieldList {
            fields,
            fields_not_described: (!left.is_empty()).then_some(FieldsLeftOut {
                count: left.len(),
                names,
                note: "no room to describe these; name some in `fields` of `inspect`",
            }),
        }
    }

    /// The values of `fields` in `count` features from number `offset` on, one object per
    /// feature. Long texts are cut.
    pub fn rows(&self, fields: &[String], offset: usize, count: usize) -> Vec<Map<String, Value>> {
        let row = |f: &crate::Feature| {
            fields
                .iter()
                .map(|n| {
                    let v = f.properties.get(n).map_or(Value::Null, short_value);
                    (n.clone(), v)
                })
                .collect()
        };
        self.features
            .iter()
            .skip(offset)
            .take(count)
            .map(row)
            .collect()
    }

    /// `count` whole features from number `offset` on, their geometries only described.
    pub fn samples(&self, offset: usize, count: usize) -> Vec<Sample> {
        self.features
            .iter()
            .skip(offset)
            .take(count)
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
            .collect()
    }

    fn field_stats(&self, name: &str, kind: &'static str, detail: Detail) -> FieldStats {
        struct Seen<'a> {
            value: &'a Value,
            count: usize,
            first: usize,
        }
        let mut nulls = 0;
        let mut seen: HashMap<Key, Seen> = HashMap::new();
        let mut capped = false;
        let mut range: Option<(&Value, &Value)> = None;
        let mut sum = 0.0;
        // Texts have a range only when all are dates written the same way.
        let mut dates = kind == "string";
        for (i, f) in self.features.iter().enumerate() {
            let v = match f.properties.get(name) {
                None | Some(Value::Null) => {
                    nulls += 1;
                    continue;
                }
                Some(v) => v,
            };
            let ranged = match v {
                Value::Number(n) => {
                    sum += n.as_f64().unwrap_or(0.0);
                    true
                }
                Value::String(s) if dates => {
                    dates = is_iso_date(s)
                        && range.and_then(|(min, _)| min.as_str()).is_none_or(|m| {
                            m.len() == s.len() && m.as_bytes().get(10) == s.as_bytes().get(10)
                        });
                    dates
                }
                _ => false,
            };
            if ranged {
                let less = |a: &Value, b: &Value| match (a, b) {
                    (Value::Number(a), Value::Number(b)) => compare_numbers(a, b).is_lt(),
                    (Value::String(a), Value::String(b)) => a < b,
                    _ => false,
                };
                range = Some(match range {
                    None => (v, v),
                    Some((min, max)) => (
                        if less(v, min) { v } else { min },
                        if less(max, v) { v } else { max },
                    ),
                });
            }
            let full = seen.len() >= MAX_DISTINCT;
            match seen.entry(Key::new(v)) {
                std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().count += 1,
                std::collections::hash_map::Entry::Vacant(e) if !full => {
                    e.insert(Seen {
                        value: v,
                        count: 1,
                        first: i,
                    });
                }
                _ => capped = true,
            }
        }
        let numeric = matches!(kind, "integer" | "number");
        let range = range.filter(|_| numeric || dates);
        let distinct = seen.len();
        let mut common: Vec<Seen> = seen.into_values().collect();
        common.sort_unstable_by(|a, b| b.count.cmp(&a.count).then(a.first.cmp(&b.first)));
        let repeats = common.first().is_some_and(|s| s.count > 1);
        // Beside a range, the common values are worth a line only when there are few of them.
        let few = range.is_none() || distinct <= TOP_VALUES;
        let top = if detail == Detail::Full && repeats && few {
            common
                .iter()
                .take(TOP_VALUES)
                .map(|s| TopValue {
                    value: short_value(s.value),
                    count: s.count,
                })
                .collect()
        } else {
            vec![]
        };
        let examples = if range.is_none() && top.is_empty() {
            common
                .iter()
                .take(EXAMPLE_VALUES)
                .map(|s| short_value(s.value))
                .collect()
        } else {
            vec![]
        };
        let values = self.features.len() - nulls;
        FieldStats {
            name: name.to_string(),
            kind,
            nulls,
            distinct,
            distinct_is_minimum: capped,
            min: range.map(|r| r.0.clone()),
            max: range.map(|r| r.1.clone()),
            mean: (detail == Detail::Full && numeric && values > 0).then(|| sum / values as f64),
            top,
            examples,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Detail, compare_numbers};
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

    fn field(l: &Layer, name: &str, detail: Detail) -> serde_json::Value {
        let list = l.describe_fields(Some(&[name.to_string()]), detail);
        serde_json::to_value(&list.fields[0]).unwrap()
    }

    fn table(name: &str, values: serde_json::Value) -> Layer {
        Layer {
            id: "t".into(),
            crs: None,
            features: values
                .as_array()
                .unwrap()
                .iter()
                .map(|v| Feature {
                    geometry: None,
                    properties: json!({name: v}).as_object().unwrap().clone(),
                })
                .collect(),
        }
    }

    #[test]
    fn fields_are_described_briefly_and_in_full() {
        let l = layer();
        assert_eq!(
            field(&l, "n", Detail::Brief),
            json!({"name": "n", "type": "number", "nulls": 1, "distinct": 3, "min": 1, "max": 3})
        );
        assert_eq!(field(&l, "n", Detail::Full)["mean"], json!(6.5 / 3.0));
        assert_eq!(
            field(&l, "name", Detail::Brief)["examples"],
            json!(["a", "b", 5])
        );
        assert_eq!(
            field(&l, "name", Detail::Full)["top"][0],
            json!({"value": "a", "count": 2})
        );
        assert_eq!(
            field(&l, "x", Detail::Full),
            json!({"name": "x", "type": "null", "nulls": 4, "distinct": 0})
        );
    }

    #[test]
    fn values_that_all_differ_are_examples_not_a_ranking() {
        let l = table("k", json!(["c", "a", "b", "d"]));
        let f = field(&l, "k", Detail::Full);
        assert_eq!(f["examples"], json!(["c", "a", "b"]));
        assert!(f.get("top").is_none(), "{f}");
        // A number with a few repeated values is a code: its values count.
        let f = field(&table("k", json!([1, 2, 1.0, 1])), "k", Detail::Full);
        assert_eq!(f["distinct"], 2);
        assert_eq!(f["top"][0], json!({"value": 1, "count": 3}));
    }

    #[test]
    fn dates_have_a_range() {
        let range = |v| {
            let f = field(&table("d", v), "d", Detail::Brief);
            (f.get("min").cloned(), f.get("max").cloned())
        };
        assert_eq!(
            range(json!(["2026-03-01", null, "2025-12-31", "2026-02-28"])),
            (Some(json!("2025-12-31")), Some(json!("2026-03-01")))
        );
        assert_eq!(
            range(json!(["2026-03-01T10:00:00Z", "2026-03-01T09:59:59Z"])).0,
            Some(json!("2026-03-01T09:59:59Z"))
        );
        for not_dates in [
            json!(["2026-03-01", "soon"]),
            json!(["2026-03-01", "2026-03-01T10:00"]),
            json!(["2026-13-01"]),
            json!(["2026-03-01T10:00:00+02:00"]),
            json!(["ābcdefghi", "2026-03-0ā"]),
        ] {
            assert_eq!(range(not_dates.clone()), (None, None), "{not_dates}");
        }
    }

    #[test]
    fn numbers_compare_exactly() {
        use std::cmp::Ordering::*;
        let cmp = |a: serde_json::Value, b: serde_json::Value| {
            compare_numbers(a.as_number().unwrap(), b.as_number().unwrap())
        };
        let big = 9_007_199_254_740_993i64; // 2^53 + 1
        assert_eq!(cmp(json!(big), json!(9_007_199_254_740_992.0)), Greater);
        assert_eq!(cmp(json!(big - 1), json!(9_007_199_254_740_992.0)), Equal);
        assert_eq!(cmp(json!(1), json!(1.5)), Less);
        assert_eq!(cmp(json!(-1), json!(-1.5)), Greater);
        assert_eq!(cmp(json!(-1.5), json!(-1)), Less);
        assert_eq!(cmp(json!(u64::MAX), json!(1e300)), Less);
        assert_eq!(cmp(json!(0), json!(-0.0)), Equal);
    }

    #[test]
    fn a_wide_layer_names_what_it_does_not_describe() {
        let wide = |n| {
            let mut l = table("k", json!([1, 2]));
            for f in &mut l.features {
                for i in 0..n {
                    f.properties.insert(format!("field_{i:03}"), json!("text"));
                }
            }
            l
        };
        // Every name is there as long as the names fit.
        let list = wide(150).describe_fields(None, Detail::Full);
        let left = list.fields_not_described.as_ref().unwrap();
        assert!(list.fields.len() > 20, "{}", list.fields.len());
        assert_eq!(list.fields.len() + left.names.len(), 151);

        let l = wide(900);
        let list = l.describe_fields(None, Detail::Full);
        let left = list.fields_not_described.as_ref().unwrap();
        assert_eq!(list.fields.len() + left.count, 901);
        assert!(left.names.len() < left.count);
        assert_eq!(left.names[0], format!("field_{:03}", list.fields.len() - 1));
        let size = serde_json::to_string(&list).unwrap().len();
        assert!((5_800..6_300).contains(&size), "{size}");
        // Asked for by name, a late field is described.
        assert_eq!(field(&l, "field_299", Detail::Full)["distinct"], 1);
    }

    #[test]
    fn rows_and_samples_start_at_the_offset() {
        let l = layer();
        let names = ["n".to_string(), "name".to_string()];
        assert_eq!(
            json!(l.rows(&names, 1, 2)),
            json!([{"n": 2.5, "name": "b"}, {"n": 3, "name": "a"}])
        );
        assert_eq!(json!(l.rows(&names, 3, 9)), json!([{"n": null, "name": 5}]));
        assert!(l.rows(&names, 9, 1).is_empty());
        let s = json!(l.samples(2, 1));
        assert_eq!(s[0]["geometry"]["coordinates"], json!([4.0, 1.0]));
    }
}
