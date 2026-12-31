//! Shapefile: `.shp` + `.shx` + `.dbf`, the CRS from `.prj` and the text encoding from `.cpg`.
//! Read from disk or from a zip archive, always through memory.

use crate::archive::{ReadLimits, ShapefileParts, read_capped};
use agis_core::geo_types::{
    Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Polygon,
};
use agis_core::{Crs, Error, Feature, Layer, Result};
use dbase::encoding::EncodingRs;
use dbase::{FieldValue, TableWriterBuilder};
use serde_json::{Map, Value};
use std::io::Cursor;
use std::path::Path;

pub(crate) struct Read {
    pub layer: Layer,
    pub declared_crs: Option<Crs>,
    pub warnings: Vec<String>,
}

/// Reads the parts of a Shapefile that sit next to `shp` on disk.
pub(crate) fn parts_from_disk(
    shp: &Path,
    limits: ReadLimits,
    allowed_dir: Option<&Path>,
) -> Result<ShapefileParts> {
    // One budget for the .shp and its sidecars together.
    let mut budget = limits.max_bytes;
    let shp_bytes = read_capped(shp, &mut budget, limits, allowed_dir)?;
    let mut read = |ext: &str| -> Result<Option<Vec<u8>>> {
        // Sidecar extensions may be lower or upper case.
        for e in [ext.to_string(), ext.to_ascii_uppercase()] {
            let p = shp.with_extension(&e);
            if p.is_file() {
                return read_capped(&p, &mut budget, limits, allowed_dir).map(Some);
            }
        }
        Ok(None)
    };
    Ok(ShapefileParts {
        stem: shp
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("layer")
            .to_string(),
        shp: shp_bytes,
        shx: read("shx")?,
        dbf: read("dbf")?,
        prj: read("prj")?,
        cpg: read("cpg")?,
    })
}

/// The `.dbf` text encoding: from the `.cpg` file, else the code page byte of the header,
/// else UTF-8. `encoding` (a label such as `windows-1257`) overrides both.
fn text_encoding(
    parts: &ShapefileParts,
    encoding: Option<&str>,
) -> Result<&'static dbase::encoding_rs::Encoding> {
    use dbase::encoding_rs::Encoding;
    let label = |s: &str| -> Option<&'static Encoding> {
        let s = s.trim().trim_start_matches('\u{feff}');
        let digits: String = s.chars().filter(char::is_ascii_digit).collect();
        Encoding::for_label(s.as_bytes()).or_else(|| match digits.as_str() {
            "65001" => Some(dbase::encoding_rs::UTF_8),
            d if d.len() == 4 && d.starts_with("125") => {
                Encoding::for_label(format!("windows-{d}").as_bytes())
            }
            "866" => Some(dbase::encoding_rs::IBM866),
            _ => None,
        })
    };
    if let Some(e) = encoding {
        return label(e).ok_or_else(|| Error::Read {
            path: e.to_string(),
            message: "unknown text encoding; use a label such as utf-8, windows-1257 or \
                      iso-8859-13"
                .into(),
        });
    }
    if let Some(e) = parts
        .cpg
        .as_deref()
        .and_then(|c| std::str::from_utf8(c).ok())
        .and_then(label)
    {
        return Ok(e);
    }
    // Language driver id, byte 29 of the .dbf header.
    let ldid = parts.dbf.as_ref().and_then(|d| d.get(29)).copied();
    let cp = match ldid {
        Some(0x03 | 0x57) => "windows-1252",
        Some(0xC8) => "windows-1250",
        Some(0xC9) => "windows-1251",
        Some(0xCA) => "windows-1254",
        Some(0xCB) => "windows-1253",
        Some(0xCC) => "windows-1257",
        Some(0x26 | 0x65) => "ibm866",
        _ => "utf-8",
    };
    Ok(Encoding::for_label(cp.as_bytes()).expect("known labels"))
}

fn single_or_multi_poly(m: MultiPolygon<f64>) -> Geometry<f64> {
    if m.0.len() == 1 {
        Geometry::Polygon(m.0.into_iter().next().expect("one"))
    } else {
        Geometry::MultiPolygon(m)
    }
}

fn single_or_multi_line(m: MultiLineString<f64>) -> Geometry<f64> {
    if m.0.len() == 1 {
        Geometry::LineString(m.0.into_iter().next().expect("one"))
    } else {
        Geometry::MultiLineString(m)
    }
}

fn field_value(v: &FieldValue) -> Value {
    match v {
        FieldValue::Character(Some(s)) | FieldValue::Memo(s) => Value::String(s.clone()),
        FieldValue::Numeric(Some(x)) | FieldValue::Double(x) | FieldValue::Currency(x) => {
            serde_json::Number::from_f64(*x).map_or(Value::Null, Value::Number)
        }
        FieldValue::Float(Some(x)) => {
            serde_json::Number::from_f64(f64::from(*x)).map_or(Value::Null, Value::Number)
        }
        FieldValue::Integer(i) => Value::from(*i),
        FieldValue::Logical(Some(b)) => Value::Bool(*b),
        FieldValue::Date(Some(d)) => {
            Value::String(format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()))
        }
        FieldValue::DateTime(dt) => {
            let (d, t) = (dt.date(), dt.time());
            Value::String(format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                d.year(),
                d.month(),
                d.day(),
                t.hours(),
                t.minutes(),
                t.seconds()
            ))
        }
        _ => Value::Null,
    }
}

pub(crate) fn read(parts: ShapefileParts, path: &Path, encoding: Option<&str>) -> Result<Read> {
    let err = |message: String| Error::Read {
        path: path.display().to_string(),
        message,
    };
    let mut warnings = vec![];
    let enc = text_encoding(&parts, encoding)?;
    let shape_reader = match &parts.shx {
        Some(shx) => shapefile::ShapeReader::with_shx(Cursor::new(&parts.shp), Cursor::new(shx)),
        None => shapefile::ShapeReader::new(Cursor::new(&parts.shp)),
    }
    .map_err(|e| err(format!("not a valid .shp ({e})")))?;
    let shapes = shape_reader
        .read()
        .map_err(|e| err(format!("bad shape record ({e})")))?;

    let mut records: Vec<Map<String, Value>> = vec![];
    match &parts.dbf {
        None => warnings
            .push("no .dbf next to the .shp, so the features have no attributes".to_string()),
        Some(dbf) => {
            let mut reader = dbase::ReaderBuilder::new()
                .with_encoding(EncodingRs::from(enc))
                .build(Cursor::new(dbf))
                .map_err(|e| err(format!("not a valid .dbf ({e})")))?;
            let names: Vec<String> = reader
                .fields()
                .iter()
                .map(|f| f.name().to_string())
                .collect();
            for (i, rec) in reader.iter_records().enumerate() {
                let rec = rec.map_err(|e| err(format!(".dbf record {i}: {e}")))?;
                let mut map: std::collections::HashMap<String, FieldValue> = rec.into();
                let props = names
                    .iter()
                    .map(|n| {
                        let v = map.remove(n).map_or(Value::Null, |v| field_value(&v));
                        (n.clone(), v)
                    })
                    .collect();
                records.push(props);
            }
            if records.len() != shapes.len() {
                return Err(err(format!(
                    "the .shp has {} shapes but the .dbf has {} records; the files do not belong \
                     together",
                    shapes.len(),
                    records.len()
                )));
            }
            // Numeric columns whose values are all whole numbers are integers.
            for name in &names {
                let whole = records.iter().all(|r| match &r[name] {
                    Value::Number(n) => n
                        .as_f64()
                        .is_some_and(|x| x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_992.0),
                    Value::Null => true,
                    _ => false,
                });
                let any = records.iter().any(|r| r[name].is_f64());
                if whole && any {
                    for r in &mut records {
                        if let Some(x) = r[name].as_f64() {
                            r[name] = Value::from(x as i64);
                        }
                    }
                }
            }
            let undecoded = records
                .iter()
                .flat_map(|r| r.values())
                .any(|v| v.as_str().is_some_and(|s| s.contains('\u{FFFD}')));
            if undecoded {
                warnings.push(format!(
                    "some text in the .dbf is not valid {}; pass the encoding (for example \
                     windows-1257 for Latvian files without a .cpg)",
                    enc.name()
                ));
            }
        }
    }

    let mut zm = false;
    let mut features = Vec::with_capacity(shapes.len());
    for (i, shape) in shapes.into_iter().enumerate() {
        use shapefile::Shape;
        zm |= matches!(
            shape,
            Shape::PointM(_)
                | Shape::PointZ(_)
                | Shape::PolylineM(_)
                | Shape::PolylineZ(_)
                | Shape::PolygonM(_)
                | Shape::PolygonZ(_)
                | Shape::MultipointM(_)
                | Shape::MultipointZ(_)
                | Shape::Multipatch(_)
        );
        let geometry = match shape {
            Shape::NullShape => None,
            other => match Geometry::<f64>::try_from(other)
                .map_err(|e| err(format!("shape {i}: {e}")))?
            {
                Geometry::MultiPolygon(m) => Some(single_or_multi_poly(m)),
                Geometry::MultiLineString(m) => Some(single_or_multi_line(m)),
                g => Some(g),
            },
        };
        features.push(Feature {
            geometry,
            properties: records.get(i).cloned().unwrap_or_default(),
        });
    }
    if zm {
        warnings.push("Z and M values were dropped: A-GIS works in 2D".to_string());
    }
    let declared_crs = match parts.prj.as_deref().map(String::from_utf8_lossy) {
        None => None,
        Some(wkt) => {
            let crs = crate::crs::from_prj(&wkt);
            if crs.is_none() {
                warnings.push(format!(
                    "the .prj does not match a CRS in the built-in EPSG set ({}); pass `crs` (CLI: --source-crs)",
                    wkt.chars().take(80).collect::<String>()
                ));
            }
            crs
        }
    };
    Ok(Read {
        layer: Layer {
            id: parts.stem.clone(),
            crs: None,
            features,
        },
        declared_crs,
        warnings,
    })
}

/// The shape family a Shapefile can hold; every feature must belong to the same one.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Family {
    Point,
    MultiPoint,
    Line,
    Polygon,
}

fn family(g: &Geometry<f64>) -> Option<Family> {
    match g {
        Geometry::Point(_) => Some(Family::Point),
        Geometry::MultiPoint(_) => Some(Family::MultiPoint),
        Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => {
            Some(Family::Line)
        }
        Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => Some(Family::Polygon),
        Geometry::GeometryCollection(_) => None,
    }
}

/// dBase field names: at most 10 bytes, unique. Returns the names and a note of renames.
fn dbf_names(fields: &[String]) -> (Vec<String>, Vec<String>) {
    let mut out: Vec<String> = vec![];
    let mut renamed = vec![];
    for f in fields {
        let clean: String = f
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let mut name: String = clean.chars().take(10).collect();
        let mut n = 1;
        while out.iter().any(|o| o.eq_ignore_ascii_case(&name)) {
            let suffix = format!("_{n}");
            name = clean.chars().take(10 - suffix.len()).collect::<String>() + &suffix;
            n += 1;
        }
        if name != *f {
            renamed.push(format!("{f} → {name}"));
        }
        out.push(name);
    }
    (out, renamed)
}

/// Writes a layer as a Shapefile. Returns `(extension, bytes)` for `shp`, `shx`, `dbf`,
/// `cpg` and, when the layer has a CRS, `prj`, plus warnings.
/// The files of a Shapefile as `(extension, bytes)`.
pub(crate) type Files = Vec<(&'static str, Vec<u8>)>;

pub(crate) fn write(layer: &Layer) -> Result<(Files, Vec<String>)> {
    let err = |message: String| Error::Write {
        path: layer.id.clone(),
        message,
    };
    let mut warnings = vec![];
    let missing = layer
        .features
        .iter()
        .filter(|f| f.geometry.is_none())
        .count();
    if missing > 0 {
        return Err(err(format!(
            "{missing} features have no geometry, which this Shapefile writer cannot store; \
             filter them out or export to GeoJSON or CSV"
        )));
    }
    let mut fam: Option<Family> = None;
    for (i, f) in layer.features.iter().enumerate() {
        let g = f.geometry.as_ref().expect("checked above");
        let this = family(g).ok_or_else(|| {
            err(format!(
                "feature {i} is a GeometryCollection, which a Shapefile cannot hold; export to \
                 GeoJSON"
            ))
        })?;
        fam = Some(match (fam, this) {
            (None, t) => t,
            (Some(a), b) if a == b => a,
            (Some(Family::Point), Family::MultiPoint)
            | (Some(Family::MultiPoint), Family::Point) => Family::MultiPoint,
            (Some(a), b) => {
                return Err(err(format!(
                    "a Shapefile holds one kind of geometry, but this layer mixes {a:?} and \
                     {b:?} (feature {i}); filter by geometry type or export to GeoJSON"
                )));
            }
        });
    }

    let fields = layer.fields();
    let names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
    let (dbf_names, renamed) = dbf_names(&names);
    if !renamed.is_empty() {
        warnings.push(format!(
            "dBase field names are at most 10 characters: renamed {}",
            renamed.join(", ")
        ));
    }
    // dBase numbers are read and written through f64, which holds integers exactly only up to
    // 2^53; larger integers are stored as text so that no digit is lost.
    const MAX_EXACT: i128 = 1 << 53;
    let kinds: Vec<&str> = fields
        .iter()
        .map(|fi| {
            let exact = |v: &Value| match v {
                Value::Number(n) => n
                    .as_i64()
                    .map(i128::from)
                    .or_else(|| n.as_u64().map(i128::from))
                    .is_some_and(|i| i.abs() <= MAX_EXACT),
                _ => true,
            };
            if fi.kind == "integer"
                && !layer
                    .features
                    .iter()
                    .filter_map(|f| f.properties.get(&fi.name))
                    .all(exact)
            {
                "text"
            } else {
                fi.kind
            }
        })
        .collect();
    let as_text: Vec<&str> = fields
        .iter()
        .zip(&kinds)
        .filter(|(fi, k)| fi.kind != **k)
        .map(|(fi, _)| fi.name.as_str())
        .collect();
    if !as_text.is_empty() {
        warnings.push(format!(
            "dBase numbers hold integers exactly only up to 2^53 (9007199254740992): stored as \
             text {}",
            as_text.join(", ")
        ));
    }
    let mut builder = TableWriterBuilder::new();
    let mut truncated = vec![];
    for ((fi, name), kind) in fields.iter().zip(&dbf_names).zip(&kinds) {
        let fname = dbase::FieldName::try_from(name.as_str())
            .map_err(|e| err(format!("field `{}`: {e:?}", fi.name)))?;
        builder = match *kind {
            "integer" => builder.add_numeric_field(fname, 18, 0),
            "number" => builder.add_numeric_field(fname, 24, 15),
            "boolean" => builder.add_logical_field(fname),
            _ => {
                let longest = layer
                    .features
                    .iter()
                    .map(|f| text(f.properties.get(&fi.name)).len())
                    .max()
                    .unwrap_or(0);
                if longest > 254 {
                    truncated.push(fi.name.clone());
                }
                builder.add_character_field(fname, longest.clamp(1, 254) as u8)
            }
        };
    }
    if !truncated.is_empty() {
        warnings.push(format!(
            "dBase text is at most 254 bytes: values cut in {}",
            truncated.join(", ")
        ));
    }

    let (mut dropped, mut emptied): (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    let mut shp = Cursor::new(Vec::new());
    let mut shx = Cursor::new(Vec::new());
    let mut dbf = Cursor::new(Vec::new());
    {
        let shape_writer = shapefile::ShapeWriter::with_shx(&mut shp, &mut shx);
        let table = builder.build_with_dest(&mut dbf);
        let mut w = shapefile::Writer::new(shape_writer, table);
        for (i, f) in layer.features.iter().enumerate() {
            let mut record = dbase::Record::default();
            for ((fi, name), kind) in fields.iter().zip(&dbf_names).zip(&kinds) {
                let v = f.properties.get(&fi.name);
                let value = match *kind {
                    "integer" | "number" => FieldValue::Numeric(v.and_then(Value::as_f64)),
                    "boolean" => FieldValue::Logical(v.and_then(Value::as_bool)),
                    _ => {
                        let t = text(v);
                        FieldValue::Character((!t.is_empty()).then(|| cut(&t, 254)))
                    }
                };
                record.insert(name.clone(), value);
            }
            let g = f.geometry.clone().expect("checked above");
            let res = match fam.expect("at least one feature has geometry") {
                Family::Point => match g {
                    Geometry::Point(p) => {
                        w.write_shape_and_record(&shapefile::Point::from(p), &record)
                    }
                    _ => unreachable!("family checked"),
                },
                Family::MultiPoint => {
                    let m = match g {
                        Geometry::Point(p) => MultiPoint(vec![p]),
                        Geometry::MultiPoint(m) => m,
                        _ => unreachable!("family checked"),
                    };
                    w.write_shape_and_record(&shapefile::Multipoint::from(m), &record)
                }
                Family::Line => {
                    let m = match g {
                        Geometry::Line(l) => {
                            MultiLineString(vec![LineString::from(vec![l.start, l.end])])
                        }
                        Geometry::LineString(l) => MultiLineString(vec![l]),
                        Geometry::MultiLineString(m) => m,
                        _ => unreachable!("family checked"),
                    };
                    w.write_shape_and_record(&shapefile::Polyline::from(m), &record)
                }
                Family::Polygon => {
                    let m = match g {
                        Geometry::Polygon(p) => MultiPolygon(vec![p]),
                        Geometry::MultiPolygon(m) => m,
                        Geometry::Rect(r) => MultiPolygon(vec![r.to_polygon()]),
                        Geometry::Triangle(t) => MultiPolygon(vec![t.to_polygon()]),
                        _ => unreachable!("family checked"),
                    };
                    // Rings with fewer than 3 points have no area and cannot be written.
                    let rings = |m: &MultiPolygon<f64>| {
                        m.0.iter().map(|p| 1 + p.interiors().len()).sum::<usize>()
                    };
                    let before = rings(&m);
                    let m = MultiPolygon(
                        m.0.into_iter()
                            .filter(|p: &Polygon<f64>| p.exterior().0.len() >= 3)
                            .map(|p| {
                                let (ext, holes) = p.into_inner();
                                let holes = holes.into_iter().filter(|h| h.0.len() >= 3).collect();
                                Polygon::new(ext, holes)
                            })
                            .collect(),
                    );
                    if rings(&m) < before {
                        dropped.push(i);
                        if m.0.is_empty() {
                            emptied.push(i);
                        }
                    }
                    w.write_shape_and_record(&shapefile::Polygon::from(m), &record)
                }
            };
            res.map_err(|e| err(format!("feature {i}: {e}")))?;
        }
    }
    if !dropped.is_empty() {
        let first: Vec<String> = dropped.iter().take(5).map(usize::to_string).collect();
        warnings.push(format!(
            "{} feature(s) had polygon rings with fewer than 3 points, which were left out \
             (features {}{})",
            dropped.len(),
            first.join(", "),
            if dropped.len() > 5 { ", …" } else { "" }
        ));
    }
    if !emptied.is_empty() {
        let first: Vec<String> = emptied.iter().take(5).map(usize::to_string).collect();
        warnings.push(format!(
            "{} feature(s) had nothing else and are now empty (features {}{})",
            emptied.len(),
            first.join(", "),
            if emptied.len() > 5 { ", …" } else { "" }
        ));
    }
    let mut files = vec![
        ("shp", shp.into_inner()),
        ("shx", shx.into_inner()),
        ("dbf", dbf.into_inner()),
        ("cpg", b"UTF-8".to_vec()),
    ];
    if let Some(crs) = layer.crs {
        files.push(("prj", crate::crs::wkt(crs)?.as_bytes().to_vec()));
    } else {
        warnings.push("the layer has no CRS, so no .prj was written".to_string());
    }
    Ok((files, warnings))
}

fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

/// Cuts a string to at most `max` bytes on a character boundary.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbase_names_are_short_and_unique() {
        let (names, renamed) = dbf_names(&[
            "population_2024".into(),
            "population_2025".into(),
            "name".into(),
            "Iedz. sk.".into(),
        ]);
        assert_eq!(names, ["population", "populati_1", "name", "Iedz__sk_"]);
        assert_eq!(renamed.len(), 3);
    }

    #[test]
    fn cuts_on_char_boundary() {
        assert_eq!(cut("Rīga", 2), "R");
        assert_eq!(cut("Rīga", 3), "Rī");
    }
}
