//! CSV with point coordinates in two columns or any geometry as WKT in one column.
//! A CSV without geometry columns opens as a table (a layer without geometries),
//! which is what `join_table` needs.

use crate::format_geojson::{check_finite, round};
use agis_core::geo_types::{Geometry, Point};
use agis_core::{Error, Feature, Layer, Result};
use serde_json::{Map, Number, Value};
use std::path::Path;
use wkt::{ToWkt, TryFromWkt};

/// Which columns hold the geometry. Unset columns are found by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CsvColumns {
    pub x: Option<String>,
    pub y: Option<String>,
    pub wkt: Option<String>,
}

const WKT_NAMES: &[&str] = &["wkt", "geometry", "geom", "the_geom", "wkt_geom", "shape"];
const LON_NAMES: &[&str] = &["lon", "lng", "long", "longitude"];
const LAT_NAMES: &[&str] = &["lat", "latitude"];

pub(crate) struct Read {
    pub layer: Layer,
    /// True when the geometry came from columns named like longitude/latitude.
    pub lon_lat: bool,
    pub has_geometry: bool,
    pub warnings: Vec<String>,
}

fn find(headers: &[String], names: &[&str]) -> Option<usize> {
    names
        .iter()
        .find_map(|n| headers.iter().position(|h| h.eq_ignore_ascii_case(n)))
}

fn column(headers: &[String], name: &str, path: &Path) -> Result<usize> {
    headers
        .iter()
        .position(|h| h == name)
        .or_else(|| headers.iter().position(|h| h.eq_ignore_ascii_case(name)))
        .ok_or_else(|| Error::Read {
            path: path.display().to_string(),
            message: format!(
                "no column `{name}`; the columns are: {}",
                headers.join(", ")
            ),
        })
}

enum Geom {
    None,
    Xy(usize, usize),
    Wkt(usize),
}

/// Column type: every non-empty value is an integer, every one a number, or else text.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Integer,
    Number,
    Text,
}

fn integer(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    // "007" stays text: leading zeros are identifiers, not numbers.
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    s.parse().ok()
}

fn number(s: &str) -> Option<f64> {
    let t = s.strip_prefix('-').unwrap_or(s);
    let plain = t.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && t.bytes().filter(|b| *b == b'.').count() <= 1
        && t.bytes().any(|b| b.is_ascii_digit());
    let int_part = t.split('.').next().unwrap_or("");
    if !plain || (int_part.len() > 1 && int_part.starts_with('0')) {
        return None;
    }
    s.parse().ok().filter(|v: &f64| v.is_finite())
}

pub(crate) fn read(bytes: &[u8], path: &Path, id: String, cols: &CsvColumns) -> Result<Read> {
    let err = |message: String| Error::Read {
        path: path.display().to_string(),
        message,
    };
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let first_line = bytes.split(|b| *b == b'\n').next().unwrap_or_default();
    let is_tsv = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"));
    let delimiter = if is_tsv {
        b'\t'
    } else if !first_line.contains(&b',') && first_line.contains(&b';') {
        b';'
    } else {
        b','
    };
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(false)
        .from_reader(bytes);
    let headers: Vec<String> = rdr
        .headers()
        .map_err(|e| err(format!("bad header row ({e})")))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let rows: Vec<csv::StringRecord> = rdr
        .records()
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| err(format!("{e}; every row needs as many fields as the header")))?;

    let mut lon_lat = false;
    let geom = match (&cols.wkt, &cols.x, &cols.y) {
        (Some(w), _, _) => Geom::Wkt(column(&headers, w, path)?),
        (None, Some(x), Some(y)) => {
            Geom::Xy(column(&headers, x, path)?, column(&headers, y, path)?)
        }
        (None, Some(_), None) | (None, None, Some(_)) => {
            return Err(err(
                "give both x and y columns (CLI: --x and --y), or a WKT column".into(),
            ));
        }
        (None, None, None) => {
            if let (Some(x), Some(y)) = (find(&headers, LON_NAMES), find(&headers, LAT_NAMES)) {
                lon_lat = true;
                Geom::Xy(x, y)
            } else if let (Some(x), Some(y)) = (find(&headers, &["x"]), find(&headers, &["y"])) {
                Geom::Xy(x, y)
            } else if let Some(w) = find(&headers, WKT_NAMES) {
                Geom::Wkt(w)
            } else {
                Geom::None
            }
        }
    };
    let geom_cols: Vec<usize> = match geom {
        Geom::None => vec![],
        Geom::Xy(x, y) => vec![x, y],
        Geom::Wkt(w) => vec![w],
    };
    let mut warnings = vec![];
    if matches!(geom, Geom::None) {
        warnings.push(format!(
            "no geometry columns found, so this is a table without geometry; to read points, \
             name the columns (CLI: --x/--y or --wkt). Columns: {}",
            headers.join(", ")
        ));
    }

    let kinds: Vec<Kind> = (0..headers.len())
        .map(|c| {
            let mut kind = Kind::Integer;
            for r in &rows {
                let v = r.get(c).unwrap_or("").trim();
                if v.is_empty() {
                    continue;
                }
                if kind == Kind::Integer && integer(v).is_none() {
                    kind = Kind::Number;
                }
                if kind == Kind::Number && number(v).is_none() {
                    return Kind::Text;
                }
            }
            kind
        })
        .collect();

    let mut bad: Vec<usize> = vec![];
    let mut features = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let geometry = match geom {
            Geom::None => None,
            Geom::Xy(x, y) => {
                let (sx, sy) = (r.get(x).unwrap_or("").trim(), r.get(y).unwrap_or("").trim());
                match (sx.parse::<f64>(), sy.parse::<f64>()) {
                    (Ok(x), Ok(y)) if x.is_finite() && y.is_finite() => {
                        Some(Geometry::Point(Point::new(x, y)))
                    }
                    _ => {
                        if !(sx.is_empty() && sy.is_empty()) {
                            bad.push(i);
                        }
                        None
                    }
                }
            }
            Geom::Wkt(w) => {
                let s = r.get(w).unwrap_or("").trim();
                if s.is_empty() || s.to_ascii_uppercase().ends_with("EMPTY") {
                    None
                } else {
                    match Geometry::<f64>::try_from_wkt_str(s) {
                        Ok(g) => Some(g),
                        Err(_) => {
                            bad.push(i);
                            None
                        }
                    }
                }
            }
        };
        let mut properties = Map::with_capacity(headers.len());
        for (c, h) in headers.iter().enumerate() {
            if geom_cols.contains(&c) {
                continue;
            }
            let raw = r.get(c).unwrap_or("");
            let t = raw.trim();
            let v = if t.is_empty() {
                Value::Null
            } else {
                match kinds[c] {
                    Kind::Integer => integer(t).map_or(Value::Null, Value::from),
                    Kind::Number => number(t)
                        .and_then(Number::from_f64)
                        .map_or(Value::Null, Value::Number),
                    Kind::Text => Value::String(raw.to_string()),
                }
            };
            properties.insert(h.clone(), v);
        }
        features.push(Feature {
            geometry,
            properties,
        });
    }
    if !bad.is_empty() {
        // Row numbers as in a spreadsheet: the header is row 1.
        let first: Vec<String> = bad.iter().take(5).map(|i| (i + 2).to_string()).collect();
        warnings.push(format!(
            "{} rows have coordinates that cannot be read (rows {}{}); they are kept without \
             geometry",
            bad.len(),
            first.join(", "),
            if bad.len() > 5 { ", …" } else { "" }
        ));
    }
    let has_geometry = !matches!(geom, Geom::None);
    Ok(Read {
        layer: Layer {
            id,
            crs: None,
            features,
        },
        lon_lat,
        has_geometry,
        warnings,
    })
}

fn rounded(g: &Geometry<f64>, precision: Option<u32>) -> Geometry<f64> {
    let mut g = g.clone();
    let _ = agis_core::geom::try_map_coords::<()>(&mut g, &mut |c| {
        c.x = round(c.x, precision);
        c.y = round(c.y, precision);
        Ok(())
    });
    g
}

fn cell(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

/// Writes a layer as CSV. Points become two columns (`lon`/`lat` in a geographic CRS,
/// `x`/`y` otherwise); any other geometry becomes a `wkt` column.
///
/// Values are written as they are: cells starting with `=`, `+`, `-` or `@` are not escaped,
/// since they are data (negative numbers among them). A spreadsheet may read such cells as
/// formulas; the output is meant for GIS tools and scripts.
pub(crate) fn write(
    layer: &Layer,
    precision: Option<u32>,
    geographic: bool,
    delimiter: u8,
) -> Result<Vec<u8>> {
    let fields: Vec<String> = layer.fields().into_iter().map(|f| f.name).collect();
    let has_geom = layer.features.iter().any(|f| f.geometry.is_some());
    let all_points = layer
        .features
        .iter()
        .all(|f| matches!(f.geometry, None | Some(Geometry::Point(_))));
    let free = |n: &str| !fields.iter().any(|f| f.eq_ignore_ascii_case(n));
    let (xn, yn) = if geographic {
        ("lon", "lat")
    } else {
        ("x", "y")
    };
    let geom_cols: Vec<&str> = if !has_geom {
        vec![]
    } else if all_points && free(xn) && free(yn) {
        vec![xn, yn]
    } else if free("wkt") {
        vec!["wkt"]
    } else {
        vec!["geometry_wkt"]
    };
    let mut w = csv::WriterBuilder::new()
        .delimiter(delimiter)
        // For every full buffer `csv` searches all that is left of a field for quotes: with its
        // 8 KB, one multipolygon of a million parts took minutes.
        .buffer_capacity(4 << 20)
        .from_writer(Vec::new());
    let io = |e: csv::Error| Error::Write {
        path: layer.id.clone(),
        message: e.to_string(),
    };
    w.write_record(
        fields
            .iter()
            .map(String::as_str)
            .chain(geom_cols.iter().copied()),
    )
    .map_err(io)?;
    for (i, f) in layer.features.iter().enumerate() {
        let mut row: Vec<String> = fields.iter().map(|n| cell(f.properties.get(n))).collect();
        if let Some(g) = &f.geometry {
            check_finite(g, i)?;
        }
        match (geom_cols.len(), &f.geometry) {
            (0, _) => {}
            (2, Some(Geometry::Point(p))) => {
                row.push(round(p.x(), precision).to_string());
                row.push(round(p.y(), precision).to_string());
            }
            (2, _) => row.extend([String::new(), String::new()]),
            (_, Some(g)) => row.push(rounded(g, precision).wkt_string()),
            (_, None) => row.push(String::new()),
        }
        w.write_record(&row).map_err(io)?;
    }
    w.into_inner().map_err(|e| Error::Write {
        path: layer.id.clone(),
        message: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str, cols: &CsvColumns) -> Read {
        read(text.as_bytes(), Path::new("t.csv"), "t".into(), cols).unwrap()
    }

    #[test]
    fn a_very_long_wkt_is_written_fast() {
        // At least 50 MB of WKT.
        let line = (0..5_000_000).map(|i| (f64::from(i) + 0.5, 0.5)).collect();
        let layer = Layer {
            id: "long".into(),
            crs: None,
            features: vec![Feature {
                geometry: Some(Geometry::LineString(line)),
                properties: Default::default(),
            }],
        };
        let start = std::time::Instant::now();
        let bytes = write(&layer, None, false, b',').unwrap();
        assert!(bytes.len() > 50_000_000, "{}", bytes.len());
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn types_columns() {
        let r = parse(
            "code,n,x2,name\n007,1,1.5,a\n010,2,,b\n",
            &CsvColumns::default(),
        );
        let p = &r.layer.features[0].properties;
        assert_eq!(p["code"], "007");
        assert_eq!(p["n"], 1);
        assert_eq!(p["x2"], 1.5);
        assert_eq!(r.layer.features[1].properties["x2"], Value::Null);
        assert!(!r.has_geometry);
        assert!(r.warnings[0].contains("no geometry columns"));
    }

    #[test]
    fn semicolons_and_bad_rows() {
        let r = parse(
            "name;lat;lon\na;56.9;24.1\nb;x;24\n",
            &CsvColumns::default(),
        );
        assert!(r.lon_lat);
        assert_eq!(r.layer.features.len(), 2);
        assert!(r.layer.features[1].geometry.is_none());
        assert!(r.warnings[0].contains("rows 3"), "{:?}", r.warnings);
    }

    #[test]
    fn named_columns() {
        let cols = CsvColumns {
            x: Some("E".into()),
            y: Some("N".into()),
            wkt: None,
        };
        let r = parse("id,E,N\n1,500000,300000\n", &cols);
        assert!(!r.lon_lat);
        assert_eq!(
            r.layer.features[0].geometry,
            Some(Geometry::Point(Point::new(500000.0, 300000.0)))
        );
        let err = read(b"id\n1\n", Path::new("t.csv"), "t".into(), &cols)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("no column `E`") && err.contains("id"), "{err}");
    }
}
