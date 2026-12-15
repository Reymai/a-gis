//! GeoJSON: read with the `geojson` crate, written by hand so the output is deterministic,
//! rounded and oriented by RFC 7946 (exterior rings counter-clockwise, holes clockwise).

use crate::crs::parse_crs_name;
use agis_core::geo_types::{Coord, Geometry, LineString, Polygon};
use agis_core::{Crs, Error, Feature, Layer, Result};
use serde_json::{Map, Value};
use std::fmt::Write as _;
use std::path::Path;

/// A layer read from GeoJSON and the CRS its legacy `crs` member declares, if any.
pub(crate) struct Read {
    pub layer: Layer,
    pub declared_crs: Option<Crs>,
    pub warnings: Vec<String>,
}

pub(crate) fn read(text: &str, path: &Path, id: String) -> Result<Read> {
    let err = |message: String| Error::Read {
        path: path.display().to_string(),
        message,
    };
    let gj: geojson::GeoJson = text
        .trim_start_matches('\u{feff}')
        .parse()
        .map_err(|e| err(format!("not valid GeoJSON ({e})")))?;
    let mut warnings = vec![];
    let (features, members) = match gj {
        geojson::GeoJson::FeatureCollection(fc) => (fc.features, fc.foreign_members),
        geojson::GeoJson::Feature(f) => {
            let m = f.foreign_members.clone();
            (vec![f], m)
        }
        geojson::GeoJson::Geometry(g) => (
            vec![geojson::Feature {
                geometry: Some(g),
                ..Default::default()
            }],
            None,
        ),
    };
    let declared_crs = match members.as_ref().and_then(|m| m.get("crs")) {
        None | Some(Value::Null) => None,
        Some(c) => {
            let name = c
                .pointer("/properties/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let crs = parse_crs_name(name);
            if crs.is_none() {
                warnings.push(format!(
                    "the file's `crs` member ({c}) is not an EPSG code A-GIS recognises; \
                     pass `crs` (CLI: --source-crs) to set it"
                ));
            }
            crs
        }
    };
    let mut out = Vec::with_capacity(features.len());
    for (i, f) in features.into_iter().enumerate() {
        let geometry = match f.geometry {
            None => None,
            Some(g) => Some(
                Geometry::<f64>::try_from(g)
                    .map_err(|e| err(format!("feature {i}: invalid geometry ({e})")))?,
            ),
        };
        let mut properties = f.properties.unwrap_or_default();
        if let Some(id) = f.id
            && !properties.contains_key("id")
        {
            let v = match id {
                geojson::feature::Id::String(s) => Value::String(s),
                geojson::feature::Id::Number(n) => Value::Number(n),
            };
            let mut with_id = Map::with_capacity(properties.len() + 1);
            with_id.insert("id".into(), v);
            with_id.extend(properties);
            properties = with_id;
        }
        out.push(Feature {
            geometry,
            properties,
        });
    }
    Ok(Read {
        layer: Layer {
            id,
            crs: None,
            features: out,
        },
        declared_crs,
        warnings,
    })
}

/// The most decimals coordinates are rounded to; f64 holds about 15–17 significant digits.
pub(crate) const MAX_PRECISION: u32 = 15;

/// Rounds to `precision` decimals (when given) and never gives `-0`.
pub(crate) fn round(v: f64, precision: Option<u32>) -> f64 {
    let r = match precision {
        Some(p) => {
            // 10^15 times a coordinate still fits in f64; beyond that rounding is meaningless
            // and 10^309 is infinite.
            let k = 10f64.powi(p.min(MAX_PRECISION) as i32);
            (v * k).round() / k
        }
        None => v,
    };
    if r == 0.0 { 0.0 } else { r }
}

/// Twice the signed area of a ring: positive when counter-clockwise.
pub(crate) fn signed_area2(ring: &LineString<f64>) -> f64 {
    ring.0
        .windows(2)
        .map(|w| w[0].x * w[1].y - w[1].x * w[0].y)
        .sum()
}

struct Writer {
    out: String,
    precision: Option<u32>,
}

impl Writer {
    fn coord(&mut self, c: Coord<f64>) {
        let _ = write!(
            self.out,
            "[{}, {}]",
            round(c.x, self.precision),
            round(c.y, self.precision)
        );
    }

    fn coords<'a>(&mut self, cs: impl Iterator<Item = &'a Coord<f64>>) {
        self.out.push('[');
        for (i, c) in cs.enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.coord(*c);
        }
        self.out.push(']');
    }

    /// A ring, reversed when needed so that it turns counter-clockwise (`ccw`) or not.
    fn ring(&mut self, r: &LineString<f64>, ccw: bool) {
        if (signed_area2(r) > 0.0) == ccw || r.0.len() < 4 {
            self.coords(r.0.iter());
        } else {
            self.coords(r.0.iter().rev());
        }
    }

    fn polygon(&mut self, p: &Polygon<f64>) {
        self.out.push('[');
        self.ring(p.exterior(), true);
        for r in p.interiors() {
            self.out.push_str(", ");
            self.ring(r, false);
        }
        self.out.push(']');
    }

    fn list<T>(&mut self, items: &[T], mut f: impl FnMut(&mut Self, &T)) {
        self.out.push('[');
        for (i, x) in items.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            f(self, x);
        }
        self.out.push(']');
    }

    fn geometry(&mut self, g: &Geometry<f64>) {
        let kind = agis_core::geom::type_name(g);
        if let Geometry::GeometryCollection(c) = g {
            self.out
                .push_str("{\"type\": \"GeometryCollection\", \"geometries\": ");
            self.list(&c.0, |w, g| w.geometry(g));
            self.out.push('}');
            return;
        }
        let _ = write!(self.out, "{{\"type\": \"{kind}\", \"coordinates\": ");
        match g {
            Geometry::Point(p) => self.coord(p.0),
            Geometry::Line(l) => self.coords([l.start, l.end].iter()),
            Geometry::LineString(l) => self.coords(l.0.iter()),
            Geometry::Polygon(p) => self.polygon(p),
            Geometry::Rect(r) => self.polygon(&r.to_polygon()),
            Geometry::Triangle(t) => self.polygon(&t.to_polygon()),
            Geometry::MultiPoint(m) => self.list(&m.0, |w, p| w.coord(p.0)),
            Geometry::MultiLineString(m) => self.list(&m.0, |w, l| w.coords(l.0.iter())),
            Geometry::MultiPolygon(m) => self.list(&m.0, |w, p| w.polygon(p)),
            Geometry::GeometryCollection(_) => unreachable!("handled above"),
        }
        self.out.push('}');
    }
}

/// Writes a layer as a GeoJSON FeatureCollection, one feature per line.
///
/// A CRS other than WGS84 is written as the legacy `crs` member (as GDAL does), so the file
/// opens in the right place again; RFC 7946 itself only allows WGS84.
pub(crate) fn write(layer: &Layer, precision: Option<u32>) -> Result<Vec<u8>> {
    let mut w = Writer {
        out: String::new(),
        precision,
    };
    w.out.push_str("{\n\"type\": \"FeatureCollection\",\n");
    let _ = writeln!(
        w.out,
        "\"name\": {},",
        serde_json::to_string(&layer.id).expect("a string serialises")
    );
    // The legacy member, as GDAL writes it. Formally `urn:ogc:def:crs:EPSG::3059` means the
    // EPSG axis order (northing, easting for 3059), but GDAL, QGIS and A-GIS write and read
    // GeoJSON coordinates as easting, northing (x, y) whatever the CRS says.
    if let Some(crs) = layer.crs.filter(|c| *c != Crs::WGS84) {
        let _ = writeln!(
            w.out,
            "\"crs\": {{ \"type\": \"name\", \"properties\": {{ \"name\": \"urn:ogc:def:crs:EPSG::{}\" }} }},",
            crs.epsg
        );
    }
    w.out.push_str("\"features\": [\n");
    for (i, f) in layer.features.iter().enumerate() {
        if let Some(g) = &f.geometry {
            check_finite(g, i)?;
        }
        w.out.push_str("{ \"type\": \"Feature\", \"properties\": ");
        w.out.push_str(
            &serde_json::to_string(&f.properties).map_err(|e| Error::Write {
                path: layer.id.clone(),
                message: format!("feature {i}: {e}"),
            })?,
        );
        w.out.push_str(", \"geometry\": ");
        match &f.geometry {
            Some(g) => w.geometry(g),
            None => w.out.push_str("null"),
        }
        w.out.push_str(" }");
        if i + 1 < layer.features.len() {
            w.out.push(',');
        }
        w.out.push('\n');
    }
    w.out.push_str("]\n}\n");
    Ok(w.out.into_bytes())
}

/// NaN and infinity have no JSON form.
pub(crate) fn check_finite(g: &Geometry<f64>, i: usize) -> Result<()> {
    let mut ok = true;
    agis_core::geom::for_each_coord(g, &mut |c| ok &= c.x.is_finite() && c.y.is_finite());
    if ok {
        Ok(())
    } else {
        Err(Error::Write {
            path: format!("feature {i}"),
            message: "a coordinate is NaN or infinite; fix or drop the feature".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agis_core::geo_types::polygon;

    #[test]
    fn rounding() {
        assert_eq!(round(24.2074793541234, Some(9)).to_string(), "24.207479354");
        assert_eq!(round(-0.00001, Some(4)).to_string(), "0");
        assert_eq!(round(1.5, None), 1.5);
    }

    #[test]
    fn writes_rfc7946_orientation() {
        // Clockwise exterior, as in a Shapefile.
        let cw = polygon![(x: 0., y: 0.), (x: 0., y: 1.), (x: 1., y: 1.), (x: 1., y: 0.)];
        assert!(signed_area2(cw.exterior()) < 0.0);
        let layer = Layer {
            id: "t".into(),
            crs: Some(Crs::WGS84),
            features: vec![Feature {
                geometry: Some(Geometry::Polygon(cw)),
                properties: Map::new(),
            }],
        };
        let text = String::from_utf8(write(&layer, Some(9)).unwrap()).unwrap();
        assert!(
            text.contains("[[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]]"),
            "{text}"
        );
        let back = read(&text, Path::new("t"), "t".into()).unwrap();
        assert_eq!(back.declared_crs, None);
        assert_eq!(back.layer.features.len(), 1);
    }
}
