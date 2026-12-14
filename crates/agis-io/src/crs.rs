//! Coordinate reference systems: the built-in EPSG set (`crs-definitions`), reprojection with
//! `proj4rs`, datum-shift warnings, and recognising the CRS of a `.prj` or a GeoJSON `crs` member.

use agis_core::{Crs, Error, Layer, Result, geom};
use proj4rs::Proj;
use serde::Serialize;

/// What the agent is told about a CRS.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CrsInfo {
    pub epsg: u32,
    pub name: String,
    /// Longitude/latitude in degrees, rather than projected coordinates.
    pub geographic: bool,
    pub units: String,
    /// Set when reprojecting from or to this CRS may be less accurate than PROJ.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

const HINT: &str = "use a code from the built-in EPSG set, for example 4326 (WGS84), \
                    3857 (Web Mercator) or 3059 (LKS-92 / Latvia TM)";

// `CRS_NAMES`: (EPSG code, name) for the whole built-in set, sorted by code (see build.rs).
include!(concat!(env!("OUT_DIR"), "/crs_names.rs"));

/// The WKT of every code, deflated by build.rs; inflated on first use.
static CRS_WKT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crs_wkt.deflate"));

/// The name of an EPSG code in the built-in set.
fn crs_name(code: u16) -> Option<&'static str> {
    CRS_NAMES
        .binary_search_by_key(&code, |(c, _)| *c)
        .ok()
        .map(|i| CRS_NAMES[i].1)
}

/// The proj4 definition of an EPSG code in the built-in set.
pub(crate) fn definition(crs: Crs) -> Result<crs_definitions::Def> {
    let code = u16::try_from(crs.epsg).map_err(|_| Error::UnknownCrs {
        epsg: crs.epsg,
        hint: format!(
            "the built-in EPSG set only has codes up to 65535 (proj4rs limit); {HINT}, \
             or reproject the data with GDAL first"
        ),
    })?;
    crs_definitions::from_code(code).ok_or_else(|| Error::UnknownCrs {
        epsg: crs.epsg,
        hint: format!("it is not in the built-in EPSG set; {HINT}"),
    })
}

/// Name, units and accuracy warning of a CRS.
pub fn info(crs: Crs) -> Result<CrsInfo> {
    let def = definition(crs)?;
    let geographic = is_geographic_proj4(def.proj4);
    Ok(CrsInfo {
        epsg: crs.epsg,
        name: crs_name(def.code).unwrap_or("unnamed").to_string(),
        geographic,
        units: units(def.proj4, geographic),
        warning: datum_warning(crs),
    })
}

/// True for longitude/latitude systems.
pub fn is_geographic(crs: Crs) -> Result<bool> {
    Ok(is_geographic_proj4(definition(crs)?.proj4))
}

fn is_geographic_proj4(proj4: &str) -> bool {
    proj4_param(proj4, "proj").is_some_and(|p| p == "longlat" || p == "latlong")
}

fn proj4_param<'a>(proj4: &'a str, key: &str) -> Option<&'a str> {
    proj4.split_whitespace().find_map(|t| {
        let t = t.strip_prefix('+')?;
        let (k, v) = t.split_once('=').unwrap_or((t, ""));
        (k == key).then_some(v)
    })
}

fn units(proj4: &str, geographic: bool) -> String {
    if geographic {
        return "degree".into();
    }
    match proj4_param(proj4, "units") {
        Some("m") | None => "metre".into(),
        Some("us-ft") => "US survey foot".into(),
        Some("ft") => "foot".into(),
        Some("km") => "kilometre".into(),
        Some(other) => other.into(),
    }
}

/// The first quoted string of a WKT: the name of its root element.
fn wkt_name(wkt: &str) -> Option<&str> {
    let start = wkt.find('"')? + 1;
    let len = wkt[start..].find('"')?;
    Some(&wkt[start..start + len])
}

/// Known differences between proj4rs (with the `crs-definitions` parameters) and PROJ 9,
/// measured by the stage 0 risk check (docs/risk-check-results.md), in metres.
const MEASURED: &[(u32, f64)] = &[(31467, 3.1), (5514, 16.3), (27700, 0.004)];

/// proj4 `+datum=` names that proj4rs defines with a seven-parameter shift
/// (proj4rs 0.3.1, src/datums.rs).
const SEVEN_PARAMETER_DATUMS: &[&str] = &[
    "potsdam",
    "hermannskogel",
    "ire65",
    "nzgd49",
    "OSGB36",
    "osni52",
    "rnb72",
];

/// A warning when transformations involving `crs` are approximate in proj4rs:
/// seven-parameter (Helmert) datum shifts, grid shifts, and codes measured to differ from PROJ.
pub fn datum_warning(crs: Crs) -> Option<String> {
    let def = definition(crs).ok()?;
    let measured = MEASURED
        .iter()
        .find(|(c, _)| *c == crs.epsg)
        .map(|(_, m)| *m);
    let towgs84: Vec<f64> = proj4_param(def.proj4, "towgs84")
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_default();
    let datum = proj4_param(def.proj4, "datum").unwrap_or_default();
    let seven = (towgs84.len() == 7 && towgs84[3..].iter().any(|v| *v != 0.0))
        || SEVEN_PARAMETER_DATUMS
            .iter()
            .any(|d| d.eq_ignore_ascii_case(datum));
    // `@null` is the empty grid (Web Mercator uses it): nothing to warn about.
    let grids = proj4_param(def.proj4, "nadgrids")
        .is_some_and(|g| g.split(',').any(|g| g != "@null"))
        || datum.eq_ignore_ascii_case("NAD27");
    let name = crs_name(def.code).unwrap_or("unnamed");
    let what = if grids {
        "a datum shift that needs grid files (+nadgrids), which A-GIS does not ship"
    } else if seven {
        "a seven-parameter datum shift (+towgs84), which proj4rs applies without correction grids"
    } else if measured.is_some() {
        "a datum shift for which PROJ picks a different transformation from the EPSG database"
    } else {
        return None;
    };
    let accuracy = match measured {
        Some(m) if m >= 0.01 => {
            format!("positions differ from PROJ by up to {m} m (measured)")
        }
        Some(_) => "positions differ from PROJ by a few millimetres (measured)".to_string(),
        None => "positions can be off by a metre or more compared with PROJ".to_string(),
    };
    Some(format!(
        "{crs} ({name}) uses {what}: {accuracy}. Fine for maps and city-scale analysis, \
         not for survey-grade work"
    ))
}

/// A `proj4rs` projection for an EPSG code.
fn proj(crs: Crs) -> Result<Proj> {
    let def = definition(crs)?;
    Proj::from_proj_string(def.proj4).map_err(|e| Error::UnknownCrs {
        epsg: crs.epsg,
        hint: format!("proj4rs cannot use its definition ({e}); {HINT}"),
    })
}

/// Reprojects every geometry of a layer into `to`. The layer must have a CRS.
pub fn reproject(layer: &Layer, to: Crs) -> Result<Layer> {
    let mut out = layer.clone();
    reproject_in_place(&mut out, to)?;
    Ok(out)
}

/// Like [`reproject`], without copying the layer.
pub fn reproject_in_place(layer: &mut Layer, to: Crs) -> Result<()> {
    let from = layer.crs.ok_or_else(|| Error::MissingCrs {
        layer: layer.id.clone(),
    })?;
    // Check the target even when there is nothing to do, so a bad code is always reported.
    let dst = proj(to)?;
    if from == to {
        return Ok(());
    }
    let src = proj(from)?;
    let (src_deg, dst_deg) = (src.is_latlong(), dst.is_latlong());
    for (i, f) in layer.features.iter_mut().enumerate() {
        let Some(g) = f.geometry.as_mut() else {
            continue;
        };
        geom::try_map_coords(g, &mut |c| {
            let (x, y) = (c.x, c.y);
            let mut p = if src_deg {
                (x.to_radians(), y.to_radians(), 0.0)
            } else {
                (x, y, 0.0)
            };
            let bad = |why: String| Error::Reproject {
                from: from.epsg,
                to: to.epsg,
                message: format!(
                    "feature {i}, vertex ({x}, {y}): {why}; check that the layer's CRS \
                     ({from}) is right"
                ),
            };
            proj4rs::transform::transform(&src, &dst, &mut p).map_err(|e| bad(e.to_string()))?;
            let (nx, ny) = if dst_deg {
                (p.0.to_degrees(), p.1.to_degrees())
            } else {
                (p.0, p.1)
            };
            if !nx.is_finite() || !ny.is_finite() {
                return Err(bad("the result is not a finite number".into()));
            }
            c.x = nx;
            c.y = ny;
            Ok(())
        })?;
    }
    layer.crs = Some(to);
    Ok(())
}

/// OGC WKT of a CRS, written to `.prj` files.
pub(crate) fn wkt(crs: Crs) -> Result<&'static str> {
    use std::collections::HashMap;
    use std::io::Read;
    use std::sync::OnceLock;
    static TABLE: OnceLock<HashMap<u16, &'static str>> = OnceLock::new();
    let code = definition(crs)?.code;
    let table = TABLE.get_or_init(|| {
        let mut text = String::new();
        flate2::read::DeflateDecoder::new(CRS_WKT)
            .read_to_string(&mut text)
            .expect("the WKT table built by build.rs inflates");
        let text: &'static str = Box::leak(text.into_boxed_str());
        text.lines()
            .filter_map(|l| {
                let (c, w) = l.split_once('\t')?;
                Some((c.parse().ok()?, w))
            })
            .collect()
    });
    table.get(&code).copied().ok_or_else(|| Error::UnknownCrs {
        epsg: crs.epsg,
        hint: format!("it has no WKT in the built-in set; {HINT}"),
    })
}

/// The EPSG code of a CRS name as used in GeoJSON `crs` members and by users:
/// `EPSG:3059`, `urn:ogc:def:crs:EPSG::3059`, `urn:ogc:def:crs:OGC:1.3:CRS84`, `3059`.
pub fn parse_crs_name(name: &str) -> Option<Crs> {
    let n = name.trim();
    let upper = n.to_ascii_uppercase();
    if upper.ends_with("CRS84") || upper.ends_with("CRS:84") {
        return Some(Crs::WGS84);
    }
    let digits = upper
        .rsplit([':', '/'])
        .next()
        .filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))?;
    if upper.contains("EPSG") || upper == digits {
        return digits.parse().ok().map(Crs::epsg);
    }
    None
}

/// ESRI names (as written in `.prj` files by ArcGIS and GDAL) that differ from the EPSG name,
/// normalised to lowercase letters and digits.
const ESRI_NAMES: &[(&str, u32)] = &[
    ("gcswgs1984", 4326),
    ("wgs84", 4326),
    ("gcsetrs1989", 4258),
    ("gcslks1992", 4661),
    ("lks1992latviatm", 3059),
    ("gcslks1994", 4669),
    ("lks1994lithuaniatm", 3346),
    ("estonian1997", 3301),
    ("estoniancoordinatesystemof1997", 3301),
    ("etrs1989tmbaltic1993", 25884),
    ("etrs1989laea", 3035),
    ("etrs1989lambertazimuthalequalarea", 3035),
    ("wgs1984webmercatorauxiliarysphere", 3857),
    ("wgs1984webmercator", 3857),
    ("wgs84pseudomercator", 3857),
    ("wgs1984worldmercator", 3395),
    ("sweref99tm", 3006),
    ("etrs1989poland19922000", 2180),
    ("etrs1989poland1992", 2180),
];

fn normalise(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The EPSG code of the CRS in a `.prj` file (OGC or ESRI WKT), if it can be recognised:
/// by the root `AUTHORITY`/`ID`, by a table of ESRI names, by UTM zone, or by the EPSG name.
pub fn from_prj(wkt: &str) -> Option<Crs> {
    let wkt = wkt.trim().trim_start_matches('\u{feff}');
    if let Some(c) = root_authority(wkt) {
        return Some(c);
    }
    let name = normalise(wkt_name(wkt)?);
    if let Some((_, c)) = ESRI_NAMES.iter().find(|(n, _)| *n == name) {
        return Some(Crs::epsg(*c));
    }
    if let Some(c) = utm(&name) {
        return Some(c);
    }
    // Last resort: the EPSG name of every code in the built-in set.
    CRS_NAMES
        .iter()
        .find(|(_, n)| normalise(n) == name)
        .map(|(code, _)| Crs::epsg((*code).into()))
}

/// `AUTHORITY["EPSG","3059"]` or `ID["EPSG",3059]` closing the root element.
fn root_authority(wkt: &str) -> Option<Crs> {
    let at = wkt
        .rfind("AUTHORITY[\"EPSG\",")
        .or_else(|| wkt.rfind("ID[\"EPSG\","))?;
    let rest = &wkt[at..];
    let open = rest.find(',')? + 1;
    let close = rest.find(']')?;
    let code: u32 = rest[open..close].trim().trim_matches('"').parse().ok()?;
    // Only `]` may follow: otherwise this authority belongs to an inner element.
    rest[close + 1..]
        .chars()
        .all(|c| c == ']' || c.is_whitespace())
        .then_some(Crs::epsg(code))
}

/// `wgs1984utmzone35n` → 32635, `etrs1989utmzone34n` → 25834.
fn utm(name: &str) -> Option<Crs> {
    let (datum, zone) = name.split_once("utmzone")?;
    let (num, hemi) = zone.split_at(zone.find(|c: char| !c.is_ascii_digit())?);
    let n: u32 = num.parse().ok().filter(|n| (1..=60).contains(n))?;
    let code = match (datum, hemi) {
        ("wgs1984" | "wgs84", "n") => 32600 + n,
        ("wgs1984" | "wgs84", "s") => 32700 + n,
        ("etrs1989" | "etrs89", "n") if (28..=38).contains(&n) => 25800 + n,
        _ => return None,
    };
    Some(Crs::epsg(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_prj_files() {
        let esri = r#"PROJCS["LKS_1992_Latvia_TM",GEOGCS["GCS_LKS_1992",DATUM["D_Latvia_1992",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",-6000000.0],PARAMETER["Central_Meridian",24.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#;
        assert_eq!(from_prj(esri), Some(Crs::LKS92));
        assert_eq!(from_prj(wkt(Crs::LKS92).unwrap()), Some(Crs::LKS92));
        assert_eq!(
            from_prj(wkt(Crs::epsg(2180)).unwrap()),
            Some(Crs::epsg(2180))
        );
        assert_eq!(
            from_prj(r#"PROJCS["WGS_1984_UTM_Zone_35N",GEOGCS["GCS_WGS_1984"]]"#),
            Some(Crs::epsg(32635))
        );
        assert_eq!(
            from_prj(r#"GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984"]]"#),
            Some(Crs::WGS84)
        );
        // An inner authority (the datum's) is not the CRS.
        assert_eq!(
            from_prj(r#"PROJCS["Made up",GEOGCS["x",AUTHORITY["EPSG","4326"]],UNIT["m",1]]"#),
            None
        );
    }

    #[test]
    fn parses_crs_names() {
        assert_eq!(parse_crs_name("EPSG:3059"), Some(Crs::LKS92));
        assert_eq!(
            parse_crs_name("urn:ogc:def:crs:EPSG::3059"),
            Some(Crs::LKS92)
        );
        assert_eq!(
            parse_crs_name("urn:ogc:def:crs:OGC:1.3:CRS84"),
            Some(Crs::WGS84)
        );
        assert_eq!(parse_crs_name("4326"), Some(Crs::WGS84));
        assert_eq!(parse_crs_name("ESRI:102100"), None);
    }

    #[test]
    fn describes_crs() {
        let lks = info(Crs::LKS92).unwrap();
        assert_eq!(lks.name, "LKS92 / Latvia TM");
        assert!(!lks.geographic);
        assert_eq!(lks.units, "metre");
        assert_eq!(lks.warning, None);
        let wgs = info(Crs::WGS84).unwrap();
        assert!(wgs.geographic);
        assert_eq!(wgs.units, "degree");
    }

    #[test]
    fn warns_about_datum_shifts() {
        let w = datum_warning(Crs::epsg(31467)).expect("DHDN has a 7-parameter shift");
        assert!(w.contains("seven-parameter") && w.contains("3.1 m"), "{w}");
        let w = datum_warning(Crs::epsg(5514)).expect("Krovak differs from PROJ");
        assert!(w.contains("16.3 m"), "{w}");
        for ok in [4326, 3059, 3857, 3035, 32635, 2056] {
            assert_eq!(datum_warning(Crs::epsg(ok)), None, "EPSG:{ok}");
        }
    }

    #[test]
    fn rejects_codes_outside_the_built_in_set() {
        let err = info(Crs::epsg(70_000)).unwrap_err().to_string();
        assert!(err.contains("65535") && err.contains("4326"), "{err}");
        let err = info(Crs::epsg(1)).unwrap_err().to_string();
        assert!(err.contains("built-in EPSG set"), "{err}");
    }
}
