//! Coordinate reference systems: the built-in EPSG set (`crs-definitions`), reprojection with
//! `proj4rs`, datum-shift warnings, and recognising the CRS of a `.prj` or a GeoJSON `crs` member.

use agis_core::geo_types::{Coord, Geometry, LineString, Polygon};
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

// `CRS_NAMES`: (EPSG code, name, datum name) for the whole built-in set, sorted by code (see build.rs).
include!(concat!(env!("OUT_DIR"), "/crs_names.rs"));

/// The WKT of every code, deflated by build.rs; inflated on first use.
static CRS_WKT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/crs_wkt.deflate"));

/// The name of an EPSG code in the built-in set.
fn crs_name(code: u16) -> Option<&'static str> {
    CRS_NAMES
        .binary_search_by_key(&code, |(c, ..)| *c)
        .ok()
        .map(|i| CRS_NAMES[i].1)
}

include!("crs_extra.rs");

/// The libraries that define and transform coordinates, with their versions: they ship no
/// grids and change only with an A-GIS release.
pub const ENGINE: &str = concat!(
    "proj4rs ",
    env!("AGIS_PROJ4RS_VERSION"),
    ", crs-definitions ",
    env!("AGIS_CRS_DEFINITIONS_VERSION"),
    " (plus LKS-2020), no grid files"
);

/// An EPSG code of the built-in set and its proj4 string.
pub(crate) struct Def {
    pub code: u16,
    pub proj4: &'static str,
}

/// The proj4 definition of an EPSG code in the built-in set.
pub(crate) fn definition(crs: Crs) -> Result<Def> {
    let code = u16::try_from(crs.epsg).map_err(|_| Error::UnknownCrs {
        epsg: crs.epsg,
        hint: format!(
            "the built-in EPSG set only has codes up to 65535 (proj4rs limit); {HINT}, \
             or reproject the data with GDAL first"
        ),
    })?;
    let builtin = crs_definitions::from_code(code).map(|d| Def {
        code: d.code,
        proj4: d.proj4,
    });
    let extra = || {
        EXTRA_CRS
            .iter()
            .find(|(c, ..)| *c == code)
            .map(|(code, _, proj4, _)| Def { code: *code, proj4 })
    };
    builtin.or_else(extra).ok_or_else(|| Error::UnknownCrs {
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

/// True for longitude/latitude systems whose definition counts in grads (400 to a circle), such
/// as EPSG:4807. The proj4 definitions A-GIS computes with do not say so.
pub fn is_in_grads(crs: Crs) -> Result<bool> {
    Ok(is_geographic(crs)? && wkt(crs)?.contains("UNIT[\"grad\""))
}

/// True for Mercator projections such as Web Mercator (3857) and World Mercator (3395).
/// Their metres are only metres at the equator: lengths are 1/cos(latitude) times too long and
/// areas 1/cos²(latitude) times too large (×1.83 and ×3.36 at Riga), so nothing is measured in
/// them directly.
pub fn is_mercator(crs: Crs) -> Result<bool> {
    Ok(proj4_param(definition(crs)?.proj4, "proj").is_some_and(|p| p == "merc"))
}

/// Where the coordinates of some codes can be, with a margin around the EPSG area of use:
/// (code, name, [min_x, min_y, max_x, max_y], the area of use in words).
const KNOWN_EXTENTS: &[(u32, &str, [f64; 4], &str)] = &[
    (
        3059,
        "LKS-92 / Latvia TM",
        [100_000.0, 100_000.0, 860_000.0, 520_000.0],
        "E ≈ 200–761 km, N ≈ 170–440 km (false northing −6 000 000 m)",
    ),
    (
        10306,
        "LKS-2020 / Latvia TM",
        [100_000.0, 100_000.0, 860_000.0, 520_000.0],
        "E ≈ 200–761 km, N ≈ 170–440 km (false northing −6 000 000 m)",
    ),
    (
        25884,
        "ETRS89 / TM Baltic93",
        [-300_000.0, 5_900_000.0, 1_300_000.0, 6_800_000.0],
        "E ≈ 0–1 100 km, N ≈ 6 000–6 700 km",
    ),
];

/// Whether coordinates spanning `bbox` cannot be in a CRS at all: the cases where
/// [`check_coordinates`] gives an error.
fn misfits(geographic: bool, extent: Option<[f64; 4]>, [x0, y0, x1, y1]: [f64; 4]) -> bool {
    if geographic {
        let eps = GEOGRAPHIC_SLACK;
        return !(y0 >= -90.0 - eps && y1 <= 90.0 + eps && x0 >= -180.0 - eps && x1 <= 360.0 + eps);
    }
    extent.is_some_and(|[ex0, ey0, ex1, ey1]| !(x0 <= ex1 && x1 >= ex0 && y0 <= ey1 && y1 >= ey0))
}

fn union_bbox(boxes: impl IntoIterator<Item = [f64; 4]>) -> Option<[f64; 4]> {
    boxes.into_iter().reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// Slack for round-off from reprojection (180.000000001), in degrees.
const GEOGRAPHIC_SLACK: f64 = 1e-6;

/// Checks the coordinates of each feature against `crs`, given the bounding box of each
/// (`None` for no geometry), so that a few bad rows do not condemn a whole file.
///
/// - `Err` when most features cannot be in `crs`: the CRS is wrong.
/// - Otherwise the warnings: the features that cannot be in `crs` (bad values such as 0,0
///   placeholders, or data outside its area), numbered from `first` and called `noun` ("feature", "row"), and what
///   [`check_coordinates`] says about the rest.
pub fn check_features(
    crs: Crs,
    bboxes: &[Option<[f64; 4]>],
    noun: &str,
    first: usize,
) -> Result<Vec<String>> {
    let mut warnings = fit_warnings(crs, bboxes, noun, first)?;
    let geographic = is_geographic(crs)?;
    warnings.extend(placeholder_warning(bboxes, noun, first, geographic));
    warnings.extend(swap_warning(crs, geographic, bboxes, noun, first));
    Ok(warnings)
}

/// Feature numbers for a message: the first five, then "…".
fn numbers(list: &[usize], first: usize) -> String {
    let mut s: Vec<String> = list
        .iter()
        .take(5)
        .map(|i| (i + first).to_string())
        .collect();
    if list.len() > 5 {
        s.push("…".into());
    }
    s.join(", ")
}

/// Points at exactly 0,0 ("Null Island") or with one coordinate exactly 0: what an empty
/// coordinate becomes in many exports.
fn placeholder_warning(
    bboxes: &[Option<[f64; 4]>],
    noun: &str,
    first: usize,
    geographic: bool,
) -> Option<String> {
    let (mut zero, mut axis) = (vec![], vec![]);
    for (i, b) in bboxes.iter().enumerate() {
        let Some([x0, y0, x1, y1]) = *b else { continue };
        if x0 != x1 || y0 != y1 {
            continue;
        }
        match (x0 == 0.0, y0 == 0.0) {
            (true, true) => zero.push(i),
            // On the equator or the Greenwich meridian, one degree coordinate can be 0.
            (true, false) | (false, true) if !geographic => axis.push(i),
            _ => {}
        }
    }
    let mut parts = vec![];
    if !zero.is_empty() {
        parts.push(format!(
            "{} {noun}(s) at exactly 0,0 ({noun}s {})",
            zero.len(),
            numbers(&zero, first)
        ));
    }
    if !axis.is_empty() {
        parts.push(format!(
            "{} with one coordinate exactly 0 ({noun}s {})",
            axis.len(),
            numbers(&axis, first)
        ));
    }
    (!parts.is_empty()).then(|| {
        format!(
            "{}: usually empty coordinates written as 0 rather than real places; check them \
             and filter out the placeholders",
            parts.join(" and ")
        )
    })
}

/// Longitude/latitude of the Baltic states, with a margin.
const BALTICS: [f64; 4] = [20.0, 53.5, 28.5, 60.0];

/// Easting/northing of Latvia in LKS-92 and LKS-2020 / Latvia TM (research 05: E ≈ 200–761 km,
/// N ≈ 170–440 km).
const LATVIA_TM: [f64; 4] = [195_000.0, 165_000.0, 765_000.0, 445_000.0];

fn within(b: [f64; 4], r: [f64; 4]) -> bool {
    b[0] >= r[0] && b[2] <= r[2] && b[1] >= r[1] && b[3] <= r[3]
}

/// Coordinates in the wrong axis order. A swap cannot be told from the numbers in general, so
/// this looks for the region A-GIS is mostly used for: features that land in it only when
/// swapped. In degrees, the Baltics swapped are in the UAE, Oman and southern Iran, where real
/// data is possible, so the warning says both; in Latvia TM (3059, 10306), whose EPSG axis
/// order is northing, easting, swapped Latvian data has northings above 445 km, outside Latvia.
fn swap_warning(
    crs: Crs,
    geographic: bool,
    bboxes: &[Option<[f64; 4]>],
    noun: &str,
    first: usize,
) -> Option<String> {
    let (region, what, fix, elsewhere) = if geographic {
        (
            BALTICS,
            "latitude/longitude",
            "put the longitude first (x = lon, y = lat)",
            ", but unswapped they are in the UAE, Oman or southern Iran; if the data is there, \
             all is well",
        )
    } else if [3059, 10306].contains(&crs.epsg) {
        (
            LATVIA_TM,
            "northing/easting",
            "put the easting first (x = E, y = N: EPSG lists 3059 as N, E, and some tools \
             write it that way)",
            "",
        )
    } else {
        return None;
    };
    let (mut inside, mut swapped) = (0, vec![]);
    for (i, b) in bboxes.iter().enumerate() {
        let Some(b) = *b else { continue };
        if within(b, region) {
            inside += 1;
        } else if within([b[1], b[0], b[3], b[2]], region) {
            swapped.push(i);
        }
    }
    if swapped.is_empty() {
        return None;
    }
    let place = if geographic {
        "the Baltic states"
    } else {
        "Latvia"
    };
    Some(if inside == 0 {
        format!(
            "the coordinates may be {what} in the wrong order: swapped, they fall in {place}\
             {elsewhere}. If the data is in {place}, {fix}"
        )
    } else {
        format!(
            "{} {noun}(s) may be {what} in the wrong order ({noun}s {}): swapped, they fall in \
             {place} with the rest of the layer{elsewhere}. If they belong in {place}, {fix}",
            swapped.len(),
            numbers(&swapped, first)
        )
    })
}

/// The checks of [`check_features`] on where the coordinates may be in `crs`.
fn fit_warnings(
    crs: Crs,
    bboxes: &[Option<[f64; 4]>],
    noun: &str,
    first: usize,
) -> Result<Vec<String>> {
    let all = union_bbox(bboxes.iter().flatten().copied());
    let Some(all) = all else { return Ok(vec![]) };
    // Most layers fit as a whole: one check.
    if let Ok(None) = check_coordinates(crs, all) {
        return Ok(vec![]);
    }
    let geographic = is_geographic(crs)?;
    let extent = KNOWN_EXTENTS
        .iter()
        .find(|(c, ..)| *c == crs.epsg)
        .map(|(_, _, e, _)| *e);
    let (mut outside, mut inside) = (vec![], vec![]);
    for (i, b) in bboxes.iter().enumerate() {
        if let Some(b) = b {
            // 0,0 placeholders are reported on their own (see `placeholder_warning`).
            if *b == [0.0; 4] {
                continue;
            }
            if misfits(geographic, extent, *b) {
                outside.push((i, *b));
            } else {
                inside.push(*b);
            }
        }
    }
    if outside.is_empty() {
        return match union_bbox(inside) {
            Some(b) => check_coordinates(crs, b).map(|w| w.into_iter().collect()),
            None => Ok(vec![]),
        };
    }
    if outside.len() * 2 > outside.len() + inside.len() || inside.is_empty() {
        let union = union_bbox(outside.iter().map(|(_, b)| *b)).unwrap_or(all);
        return match check_coordinates(crs, union) {
            Err(e) => Err(e),
            Ok(_) => check_coordinates(crs, outside[0].1).map(|_| vec![]),
        };
    }
    let idx: Vec<usize> = outside.iter().map(|(i, _)| *i).collect();
    let mut warnings = vec![format!(
        "{} of {} {noun}s have coordinates that cannot be in {crs} ({noun}s {}): bad values \
         such as 0,0 placeholders, or data outside the area of the CRS. They are kept as they \
         are; filter out the bad ones before measuring",
        outside.len(),
        outside.len() + inside.len(),
        numbers(&idx, first)
    )];
    if let Some(b) = union_bbox(inside) {
        warnings.extend(check_coordinates(crs, b)?);
    }
    Ok(warnings)
}

/// Checks that coordinates spanning `bbox` can be in `crs`.
///
/// - `Err`: they cannot (degrees out of range, or far outside the area of use of a code A-GIS
///   knows): the CRS is wrong, and using it would give wrong answers without any error.
/// - `Ok(Some(warning))`: they probably are not (a projected CRS with coordinates that look
///   like degrees, or that do not map back onto the Earth).
pub fn check_coordinates(crs: Crs, bbox: [f64; 4]) -> Result<Option<String>> {
    let [x0, y0, x1, y1] = bbox;
    let span = format!("x {x0:.6}…{x1:.6}, y {y0:.6}…{y1:.6}");
    let wrong = |why: String| Error::Invalid(format!("the coordinates ({span}) {why}"));
    if is_geographic(crs)? {
        const EPS: f64 = GEOGRAPHIC_SLACK;
        let lat_ok = y0 >= -90.0 - EPS && y1 <= 90.0 + EPS;
        if lat_ok && x0 >= -180.0 - EPS && x1 <= 180.0 + EPS {
            return Ok(None);
        }
        if lat_ok && x0 >= -180.0 - EPS && x1 <= 360.0 + EPS {
            return Ok(Some(format!(
                "the coordinates ({span}) have longitudes above 180°: degrees in the 0…360 \
                 convention, or data that crosses the antimeridian. A-GIS works in −180…180, so \
                 operations across 180° may give wrong results"
            )));
        }
        return Err(wrong(format!(
            "are not degrees, so they cannot be in {crs}, where longitude is −180…180 and \
             latitude −90…90. They look projected: pass the CRS they are in (for Latvian data \
             in metres usually 3059, LKS-92 / Latvia TM), not {crs}"
        )));
    }
    if let Some((code, name, [ex0, ey0, ex1, ey1], area)) =
        KNOWN_EXTENTS.iter().find(|(c, ..)| *c == crs.epsg)
    {
        if x0 >= *ex0 && x1 <= *ex1 && y0 >= *ey0 && y1 <= *ey1 {
            return Ok(None);
        }
        // Data that only partly leaves the area (Baltic-wide, offshore) can be right.
        if x0 <= *ex1 && x1 >= *ex0 && y0 <= *ey1 && y1 >= *ey0 {
            return Ok(Some(format!(
                "the coordinates ({span}) extend beyond the area of EPSG:{code} ({name}), \
                 {area}; that is fine for data reaching past Latvia, otherwise check the CRS"
            )));
        }
        let hint = if geom::looks_geographic(Some(bbox)) {
            "They look like longitude/latitude in degrees: pass 4326 (WGS84)".to_string()
        } else {
            match KNOWN_EXTENTS.iter().find(|(c, _, [a, b, c2, d], _)| {
                *c != *code && x0 >= *a && x1 <= *c2 && y0 >= *b && y1 <= *d
            }) {
                Some((other, other_name, ..)) => {
                    format!("They fit EPSG:{other} ({other_name}): pass {other}")
                }
                None => "Pass the CRS they are in".to_string(),
            }
        };
        return Err(wrong(format!(
            "are entirely outside the area of EPSG:{code} ({name}), {area}. {hint}"
        )));
    }
    if geom::looks_geographic(Some(bbox)) && (x1 - x0).max(y1 - y0) < 360.0 {
        return Ok(Some(format!(
            "the coordinates ({span}) look like longitude/latitude in degrees, but {crs} is in \
             metres; if they are degrees, open the file with crs 4326"
        )));
    }
    // A projected CRS must map the coordinates back onto the Earth.
    let mid = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
    let corners = [[x0, y0], [x0, y1], [x1, y0], [x1, y1], mid];
    let off_earth = proj(crs).and_then(|src| {
        let dst = proj(Crs::WGS84)?;
        Ok(corners.iter().any(|[x, y]| {
            let mut p = (*x, *y, 0.0);
            proj4rs::transform::transform(&src, &dst, &mut p).is_err()
                || !p.0.is_finite()
                || !p.1.is_finite()
                || p.1.to_degrees().abs() > 90.0
        }))
    })?;
    Ok(off_earth.then(|| {
        format!(
            "the coordinates ({span}) do not map onto the Earth in {crs}; check that this is \
             the CRS they are in"
        )
    }))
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

/// How proj4rs takes a CRS to WGS 84, read from its proj4 string.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shift {
    /// None needed: WGS 84, or a GRS80/WGS84 datum with a zero or no shift.
    None,
    Helmert3,
    Helmert7,
    /// Grid files (`+nadgrids`, NAD27), which A-GIS does not ship.
    Grid,
    /// Another ellipsoid without shift parameters: proj4rs applies no shift, though the real
    /// one is tens to hundreds of metres.
    Unknown,
}

fn shift_of(proj4: &str) -> Shift {
    let datum = proj4_param(proj4, "datum").unwrap_or_default();
    let real_grids =
        proj4_param(proj4, "nadgrids").is_some_and(|g| g.split(',').any(|g| g != "@null"));
    if real_grids || datum.eq_ignore_ascii_case("NAD27") {
        return Shift::Grid;
    }
    if SEVEN_PARAMETER_DATUMS
        .iter()
        .any(|d| d.eq_ignore_ascii_case(datum))
    {
        return Shift::Helmert7;
    }
    let towgs84: Vec<f64> = proj4_param(proj4, "towgs84")
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_default();
    if towgs84.len() == 7 && towgs84[3..].iter().any(|v| *v != 0.0) {
        return Shift::Helmert7;
    }
    if towgs84.iter().any(|v| *v != 0.0) {
        return Shift::Helmert3;
    }
    if !towgs84.is_empty()
        || ["WGS84", "NAD83"].iter().any(|d| d.eq_ignore_ascii_case(datum))
        // `+nadgrids=@null`: the empty grid, which Web Mercator uses to say "no shift".
        || proj4_param(proj4, "nadgrids").is_some()
    {
        return Shift::None;
    }
    if !datum.is_empty() {
        // The other `+datum=` names of proj4rs carry their own shift.
        return Shift::Helmert3;
    }
    let ellps = proj4_param(proj4, "ellps").unwrap_or_default();
    let a = proj4_param(proj4, "a").and_then(|a| a.parse::<f64>().ok());
    if ["GRS80", "WGS84"].contains(&ellps) || (ellps.is_empty() && a == Some(6_378_137.0)) {
        Shift::None
    } else {
        Shift::Unknown
    }
}

/// The datum parameters of a proj4 string, to tell whether two CRSs share a datum.
fn datum_params(proj4: &str) -> Vec<(&str, &str)> {
    [
        "datum", "ellps", "a", "b", "rf", "towgs84", "nadgrids", "pm",
    ]
    .into_iter()
    .filter_map(|k| Some((k, proj4_param(proj4, k)?)))
    .collect()
}

/// A warning when transformations involving `crs` are approximate in proj4rs:
/// seven-parameter (Helmert) datum shifts, grid shifts, datums without shift parameters, and
/// codes measured to differ from PROJ.
pub fn datum_warning(crs: Crs) -> Option<String> {
    let def = definition(crs).ok()?;
    let measured = MEASURED
        .iter()
        .find(|(c, _)| *c == crs.epsg)
        .map(|(_, m)| *m);
    let name = crs_name(def.code).unwrap_or("unnamed");
    let what = match (shift_of(def.proj4), measured) {
        (Shift::Grid, _) => {
            "a datum shift that needs grid files (+nadgrids), which A-GIS does not ship"
        }
        (Shift::Helmert7, _) => {
            "a seven-parameter datum shift (+towgs84), which proj4rs applies without correction \
             grids"
        }
        (Shift::Unknown, _) => {
            return Some(format!(
                "{crs} ({name}) has no datum shift to WGS 84 in its definition, so proj4rs \
                 applies none: positions can be off by tens to hundreds of metres. Reproject \
                 the data with GDAL/PROJ first if position matters"
            ));
        }
        (_, Some(_)) => {
            "a datum shift for which PROJ picks a different transformation from the EPSG database"
        }
        _ => return None,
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

/// How reprojecting between two CRSs moves positions, and how accurately: told to the agent
/// with every reprojection, because an unknown accuracy is not zero error.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Transformation {
    pub from: u32,
    pub to: u32,
    /// `projection only` (same datum), `null datum shift`, `Helmert (3 parameters)`,
    /// `Helmert (7 parameters)`, `grid shift (not supported)` or
    /// `no datum shift (parameters unknown)`.
    pub method: &'static str,
    /// Metres; `None` when unknown.
    pub accuracy_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The datum named in the WKT of a CRS (`DATUM["..."]`), from the table build.rs makes.
fn datum_name(code: u16) -> Option<&'static str> {
    CRS_NAMES
        .binary_search_by_key(&code, |(c, ..)| *c)
        .ok()
        .map(|i| CRS_NAMES[i].2)
        .filter(|d| !d.is_empty())
}

const LKS92_DATUM: &str = "Latvia_1992";
const LKS2020_DATUM: &str = "Latvian_coordinate_system_2020";

/// Datums realised from ITRF/ETRF, for which EPSG gives the null transformation to WGS 84 an
/// accuracy of 1 m (mostly plate motion since the datum's epoch).
fn tied_to_itrf(datum: &str) -> bool {
    const NAMES: &[&str] = &[
        "WGS_1984",
        "European_Terrestrial_Reference_System_1989",
        LKS92_DATUM,
        LKS2020_DATUM,
        "Lithuania_1994_ETRS89",
        "Estonia_1997",
        "SWEREF99",
        "ETRF2000_Poland",
    ];
    NAMES.contains(&datum) || datum.contains("ETRS89")
}

/// The transformation A-GIS applies between two CRSs (proj4rs, without grid files).
pub fn transformation(from: Crs, to: Crs) -> Result<Transformation> {
    let (df, dt) = (definition(from)?, definition(to)?);
    let t = |method, accuracy_m, note: Option<&str>| Transformation {
        from: from.epsg,
        to: to.epsg,
        method,
        accuracy_m,
        note: note.map(String::from),
    };
    let (nf, nt) = (datum_name(df.code), datum_name(dt.code));
    let (sf, st) = (shift_of(df.proj4), shift_of(dt.proj4));
    // The same datum by name and, for proj4rs, by its parameters (one name can come with
    // different shifts in different definitions).
    let same_params = (sf == Shift::None && st == Shift::None)
        || datum_params(df.proj4) == datum_params(dt.proj4);
    if nf.is_some() && nf == nt && same_params {
        return Ok(t("projection only", Some(0.0), None));
    }
    let either = |s| sf == s || st == s;
    if either(Shift::Grid) {
        return Ok(t(
            "grid shift (not supported)",
            None,
            Some("the datum shift needs grid files, which A-GIS does not ship"),
        ));
    }
    if either(Shift::Unknown) {
        return Ok(t(
            "no datum shift (parameters unknown)",
            None,
            Some(
                "the CRS definition has no datum shift to WGS 84, so proj4rs applies none; the \
                 real shift can be tens to hundreds of metres",
            ),
        ));
    }
    if either(Shift::Helmert7) {
        return Ok(t("Helmert (7 parameters)", None, None));
    }
    if either(Shift::Helmert3) {
        return Ok(t("Helmert (3 parameters)", None, None));
    }
    let names = [nf, nt];
    if names.contains(&Some(LKS92_DATUM)) && names.contains(&Some(LKS2020_DATUM)) {
        return Ok(t(
            "null datum shift",
            Some(0.15),
            Some(
                "LKS-92 and LKS-2020 positions differ by about 0.07–0.15 m (north-west); the \
                 NTv2 grid that corrects this (EPSG:10838) is not in A-GIS, so coordinates are \
                 carried over unchanged. Do not mix the two in survey or cadastre work",
            ),
        ));
    }
    if names.iter().all(|n| n.is_some_and(tied_to_itrf)) {
        return Ok(t("null datum shift", Some(1.0), None));
    }
    Ok(t(
        "null datum shift",
        None,
        Some(
            "the datums are taken as equal; EPSG gives such null transformations an accuracy \
             of 1 m to a few metres",
        ),
    ))
}

/// The note of a null datum shift that is known to move positions (LKS-92 ↔ LKS-2020), as a
/// warning; the other cases are covered by [`datum_warning`].
pub fn shift_warning(t: &Transformation) -> Option<String> {
    (t.method == "null datum shift" && t.accuracy_m.is_some())
        .then(|| t.note.clone())
        .flatten()
        .map(|n| format!("EPSG:{} → EPSG:{}: {n}", t.from, t.to))
}

/// A `proj4rs` projection for an EPSG code.
fn proj(crs: Crs) -> Result<Proj> {
    let def = definition(crs)?;
    Proj::from_proj_string(def.proj4).map_err(|e| Error::UnknownCrs {
        epsg: crs.epsg,
        hint: format!("proj4rs cannot use its definition ({e}); {HINT}"),
    })
}

/// Moves coordinates between two CRSs with proj4rs.
struct Mover {
    from: Crs,
    to: Crs,
    src: Proj,
    dst: Proj,
}

impl Mover {
    /// `None` when the layer is already in `to`.
    fn new(layer: &Layer, to: Crs) -> Result<Option<Mover>> {
        let from = layer.crs.ok_or_else(|| Error::MissingCrs {
            layer: layer.id.clone(),
        })?;
        // Check the target even when there is nothing to do, so a bad code is always reported.
        let dst = proj(to)?;
        if from == to {
            return Ok(None);
        }
        let src = proj(from)?;
        Ok(Some(Mover { from, to, src, dst }))
    }

    fn apply(&self, c: Coord<f64>) -> std::result::Result<Coord<f64>, String> {
        let mut p = if self.src.is_latlong() {
            (c.x.to_radians(), c.y.to_radians(), 0.0)
        } else {
            (c.x, c.y, 0.0)
        };
        proj4rs::transform::transform(&self.src, &self.dst, &mut p).map_err(|e| e.to_string())?;
        let (x, y) = if self.dst.is_latlong() {
            (p.0.to_degrees(), p.1.to_degrees())
        } else {
            (p.0, p.1)
        };
        if !x.is_finite() || !y.is_finite() {
            return Err("the result is not a finite number".into());
        }
        Ok(Coord { x, y })
    }

    /// [`Mover::apply`] for a vertex of feature `i`, with an error that names it.
    fn vertex(&self, i: usize, c: Coord<f64>) -> Result<Coord<f64>> {
        self.apply(c)
            .map(geom::positive_zero)
            .map_err(|why| Error::Reproject {
                from: self.from.epsg,
                to: self.to.epsg,
                message: format!(
                    "feature {i}, vertex ({}, {}): {why}; check that the layer's CRS ({}) is right",
                    c.x, c.y, self.from
                ),
            })
    }
}

/// Reprojects every geometry of a layer into `to`, vertex by vertex: the edges between them are
/// straight again in the new CRS (as in GDAL and QGIS), see [`reproject_edges`]. The layer must
/// have a CRS.
pub fn reproject(layer: &Layer, to: Crs) -> Result<Layer> {
    let mut out = layer.clone();
    reproject_in_place(&mut out, to)?;
    Ok(out)
}

/// Like [`reproject`], without copying the layer.
pub fn reproject_in_place(layer: &mut Layer, to: Crs) -> Result<()> {
    let Some(mover) = Mover::new(layer, to)? else {
        return Ok(());
    };
    for (i, f) in layer.features.iter_mut().enumerate() {
        if let Some(g) = f.geometry.as_mut() {
            geom::try_map_coords(g, &mut |c| {
                *c = mover.vertex(i, *c)?;
                Ok(())
            })?;
        }
    }
    layer.crs = Some(to);
    Ok(())
}

/// How far a straight edge may move, in metres, before [`reproject_edges`] adds vertices to it.
pub const EDGE_TOLERANCE_M: f64 = 0.1;

/// Edges shorter than this (in metres) are not checked: their shift is about
/// length² · tan(latitude) / (8 · Earth radius), 1 cm at 57° for 500 m.
const SHORT_EDGE_M: f64 = 500.0;

/// An edge is halved at most this many times (1024 pieces).
const MAX_HALVINGS: u32 = 10;

/// Most vertices [`reproject_edges`] adds to a layer, so that a dense layer of long edges cannot
/// exhaust memory. Past it the whole layer is done again with a larger tolerance, never a part of
/// it: two sides of a shared border must get the same vertices.
const MAX_ADDED_VERTICES: usize = 2_000_000;

const METRES_PER_DEGREE: f64 = 111_320.0;

/// What reprojection does to the straight edges of a layer. Lengths are in metres of the new CRS;
/// on the ground for degrees and Mercator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct EdgeShift {
    /// Vertices added to keep edges in place.
    pub added_vertices: usize,
    /// How far the edges move when only their ends are reprojected.
    pub max_shift_m: f64,
    /// Shift above which vertices were added: [`EDGE_TOLERANCE_M`], or more for a layer that
    /// would have become too large.
    pub tolerance_m: f64,
    /// The largest shift left in the result.
    pub left_m: f64,
    /// Edges that were not checked: they jump across the antimeridian (over half the world), or
    /// the projection does not take a point on them.
    pub unchecked_edges: usize,
}

/// Like [`reproject`], and measures how far edges move: an edge that is straight in the CRS of
/// the layer is a curve in `to`. With `densify`, vertices are added along the edges where that
/// curve is over [`EDGE_TOLERANCE_M`] from the straight line between the reprojected ends.
/// Existing vertices stay, and an edge shared by two features gets the same vertices in both.
pub fn reproject_edges(layer: &Layer, to: Crs, densify: bool) -> Result<(Layer, EdgeShift)> {
    walk_edges(layer, to, densify, MAX_ADDED_VERTICES)
}

fn walk_edges(
    layer: &Layer,
    to: Crs,
    densify: bool,
    max_added: usize,
) -> Result<(Layer, EdgeShift)> {
    let Some(mover) = Mover::new(layer, to)? else {
        return Ok((layer.clone(), EdgeShift::default()));
    };
    let mercator = is_mercator(to)?;
    // The number of vertices goes down with the square root of the tolerance.
    let mut tolerance = if densify {
        EDGE_TOLERANCE_M
    } else {
        f64::INFINITY
    };
    'again: loop {
        let mut out = layer.clone();
        let mut shift = EdgeShift {
            tolerance_m: tolerance,
            ..Default::default()
        };
        for (i, f) in out.features.iter_mut().enumerate() {
            if let Some(g) = f.geometry.as_mut() {
                let mut edges = Edges {
                    mover: &mover,
                    mercator,
                    feature: i,
                    max_added,
                    unchecked: false,
                    shift: &mut shift,
                };
                edges.geometry(g)?;
            }
            if shift.added_vertices > max_added {
                tolerance *= 4.0;
                continue 'again;
            }
        }
        out.crs = Some(to);
        return Ok((out, shift));
    }
}

struct Edges<'a> {
    mover: &'a Mover,
    /// Whether the new CRS is a Mercator projection.
    mercator: bool,
    feature: usize,
    max_added: usize,
    /// Whether a piece of the present edge could not be checked.
    unchecked: bool,
    shift: &'a mut EdgeShift,
}

impl Edges<'_> {
    fn geometry(&mut self, g: &mut Geometry<f64>) -> Result<()> {
        match g {
            Geometry::LineString(l) => self.line(l),
            Geometry::MultiLineString(m) => m.0.iter_mut().try_for_each(|l| self.line(l)),
            Geometry::Polygon(p) => self.polygon(p),
            Geometry::MultiPolygon(m) => m.0.iter_mut().try_for_each(|p| self.polygon(p)),
            Geometry::GeometryCollection(c) => c.0.iter_mut().try_for_each(|g| self.geometry(g)),
            other => geom::try_map_coords(other, &mut |c| {
                *c = self.mover.vertex(self.feature, *c)?;
                Ok(())
            }),
        }
    }

    fn polygon(&mut self, p: &mut Polygon<f64>) -> Result<()> {
        let (mut exterior, mut interiors) =
            std::mem::replace(p, Polygon::new(LineString(vec![]), vec![])).into_inner();
        self.line(&mut exterior)?;
        interiors.iter_mut().try_for_each(|l| self.line(l))?;
        *p = Polygon::new(exterior, interiors);
        Ok(())
    }

    fn line(&mut self, l: &mut LineString<f64>) -> Result<()> {
        let mut out = Vec::with_capacity(l.0.len());
        let mut previous: Option<(Coord<f64>, Coord<f64>)> = None;
        for &c in &l.0 {
            let moved = self.mover.vertex(self.feature, c)?;
            if let Some((a, moved_a)) = previous {
                self.unchecked = false;
                self.edge(a, c, moved_a, moved, 0, &mut out);
                self.shift.unchecked_edges += usize::from(self.unchecked);
            }
            out.push(moved);
            previous = Some((c, moved));
        }
        l.0 = out;
        Ok(())
    }

    /// Pushes the vertices to add between the ends `a` and `b` (at `ma` and `mb` in the new
    /// CRS), in order. Halving takes the same points in both directions of an edge.
    fn edge(
        &mut self,
        a: Coord<f64>,
        b: Coord<f64>,
        ma: Coord<f64>,
        mb: Coord<f64>,
        depth: u32,
        out: &mut Vec<Coord<f64>>,
    ) {
        if length_m(a, b, &self.mover.src) < SHORT_EDGE_M {
            return;
        }
        // Over half the world: nearly always a jump across the antimeridian, not a line.
        let src_jump = self.mover.src.is_latlong() && (b.x - a.x).abs() > 180.0;
        let half_world = if self.mover.dst.is_latlong() {
            180.0
        } else if self.mercator {
            std::f64::consts::PI * 6_378_137.0 / self.mover.dst.to_meter()
        } else {
            f64::INFINITY
        };
        if src_jump || (mb.x - ma.x).abs() > half_world {
            self.unchecked = true;
            return;
        }
        // The curve can cross the straight line (an edge over the central meridian), so the
        // middle alone is not enough. An edge with points the projection cannot take is left as is.
        let middle = middle_of(a, b);
        let points = [middle, middle_of(a, middle), middle_of(b, middle)];
        let Ok([moved, q1, q3]) = points
            .map(|c| self.mover.apply(c))
            .into_iter()
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(|v| [v[0], v[1], v[2]])
        else {
            self.unchecked = true;
            return;
        };
        let gap = [moved, q1, q3]
            .into_iter()
            .map(|p| self.gap(p, ma, mb))
            .fold(0.0, f64::max);
        if depth == 0 {
            self.shift.max_shift_m = self.shift.max_shift_m.max(gap);
        }
        if gap <= self.shift.tolerance_m || depth == MAX_HALVINGS {
            self.shift.left_m = self.shift.left_m.max(gap);
            return;
        }
        // Too many: `walk_edges` starts again with a larger tolerance.
        if self.shift.added_vertices > self.max_added {
            return;
        }
        self.shift.added_vertices += 1;
        self.edge(a, middle, ma, moved, depth + 1, out);
        out.push(moved);
        self.edge(middle, b, moved, mb, depth + 1, out);
    }

    /// Distance of `p` from the segment `a`-`b` in the new CRS, in metres.
    fn gap(&self, p: Coord<f64>, a: Coord<f64>, b: Coord<f64>) -> f64 {
        let crs = &self.mover.dst;
        // Compare in metres, or in degrees with longitudes shortened as on the ground.
        let sx = if crs.is_latlong() {
            p.y.to_radians().cos()
        } else {
            1.0
        };
        let (dx, dy) = ((b.x - a.x) * sx, b.y - a.y);
        let (px, py) = ((p.x - a.x) * sx, p.y - a.y);
        let length2 = dx * dx + dy * dy;
        let t = if length2 > 0.0 {
            ((px * dx + py * dy) / length2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (px - t * dx).hypot(py - t * dy);
        if crs.is_latlong() {
            d * METRES_PER_DEGREE
        } else if self.mercator {
            // Mercator metres are stretched by 1/cos(latitude); see `mercator_units_warning`.
            let y = p.y * crs.to_meter() - crs.false_northing();
            d * crs.to_meter() / (y / 6_378_137.0).cosh()
        } else {
            d * crs.to_meter()
        }
    }
}

fn middle_of(a: Coord<f64>, b: Coord<f64>) -> Coord<f64> {
    Coord {
        x: (a.x + b.x) / 2.0,
        y: (a.y + b.y) / 2.0,
    }
}

/// Approximate length in metres, enough to compare with a tolerance.
fn length_m(a: Coord<f64>, b: Coord<f64>, crs: &Proj) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    if crs.is_latlong() {
        let lat = ((a.y + b.y) / 2.0).to_radians();
        (dx * lat.cos()).hypot(dy) * METRES_PER_DEGREE
    } else {
        dx.hypot(dy) * crs.to_meter()
    }
}

/// A warning for a layer whose edges were left straight and moved by a metre or more.
pub fn edge_warning(shift: &EdgeShift) -> Option<String> {
    (shift.max_shift_m >= 1.0).then(|| {
        format!(
            "only vertices were reprojected, so long edges moved by up to {:.1} m between them",
            shift.max_shift_m
        )
    })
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
    ("lks2020", 10305),
    ("lks2020latviatm", 10306),
    ("lks2020tm", 10306),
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
        .find(|(_, n, _)| normalise(n) == name)
        .map(|(code, ..)| Crs::epsg((*code).into()))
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
        // The systems in grads of the EPSG set.
        let grads: Vec<u32> = (4001..=4999)
            .filter(|c| is_in_grads(Crs::epsg(*c)).unwrap_or(false))
            .collect();
        assert_eq!(grads, [4807, 4810, 4811, 4816, 4819, 4821, 4901, 4902]);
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
    fn mercator_is_recognised() {
        assert!(is_mercator(Crs::epsg(3857)).unwrap());
        for not in [4326, 3059, 32635] {
            assert!(!is_mercator(Crs::epsg(not)).unwrap(), "EPSG:{not}");
        }
    }

    #[test]
    fn coordinates_must_fit_the_crs() {
        // Riga in degrees and in LKS-92 metres.
        let deg = [24.0, 56.9, 24.3, 57.1];
        let lks = [496_000.0, 300_000.0, 519_000.0, 323_000.0];
        assert_eq!(check_coordinates(Crs::WGS84, deg).unwrap(), None);
        assert_eq!(check_coordinates(Crs::LKS92, lks).unwrap(), None);
        // Metres declared as degrees.
        let e = check_coordinates(Crs::WGS84, lks).unwrap_err().to_string();
        assert!(e.contains("are not degrees") && e.contains("3059"), "{e}");
        // Degrees declared as LKS-92.
        let e = check_coordinates(Crs::LKS92, deg).unwrap_err().to_string();
        assert!(e.contains("pass 4326"), "{e}");
        // LKS-92 declared as Latvia TM on the other false northing (EPSG:25884).
        let e = check_coordinates(Crs::epsg(25884), lks)
            .unwrap_err()
            .to_string();
        assert!(e.contains("pass 3059"), "{e}");
        // Swapped latitude/longitude still are degrees: no error from this check.
        assert_eq!(
            check_coordinates(Crs::WGS84, [56.9, 24.0, 57.1, 24.3]).unwrap(),
            None
        );
        // Degrees declared as TM Baltic93.
        let e = check_coordinates(Crs::epsg(25884), deg)
            .unwrap_err()
            .to_string();
        assert!(e.contains("pass 4326"), "{e}");
        // Baltic-wide data in LKS-92 that only partly leaves Latvia: a warning.
        let w = check_coordinates(Crs::LKS92, [300_000.0, -50_000.0, 600_000.0, 400_000.0])
            .unwrap()
            .unwrap();
        assert!(w.contains("extend beyond"), "{w}");
        // Round-off past 180° is fine; 0…360 longitudes are a warning.
        assert_eq!(
            check_coordinates(Crs::WGS84, [170.0, -10.0, 180.000_000_001, 10.0]).unwrap(),
            None
        );
        let w = check_coordinates(Crs::WGS84, [0.0, -60.0, 359.5, 60.0])
            .unwrap()
            .unwrap();
        assert!(w.contains("0…360"), "{w}");
        // A projected CRS A-GIS has no area for: degrees are a warning, not an error.
        let w = check_coordinates(Crs::epsg(32635), deg).unwrap().unwrap();
        assert!(w.contains("look like longitude/latitude"), "{w}");
        assert_eq!(
            check_coordinates(
                Crs::epsg(32635),
                [300_000.0, 6_300_000.0, 330_000.0, 6_330_000.0]
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn knows_lks_2020() {
        let i = info(Crs::epsg(10306)).unwrap();
        assert_eq!(i.name, "LKS-2020 / Latvia TM");
        assert!(!i.geographic);
        assert!(info(Crs::epsg(10305)).unwrap().geographic);
        assert!(
            wkt(Crs::epsg(10306))
                .unwrap()
                .contains("AUTHORITY[\"EPSG\",\"10306\"]]")
        );
        let esri = r#"PROJCS["LKS-2020_Latvia_TM",GEOGCS["LKS-2020",DATUM["Latvian_coordinate_system_2020",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",-6000000.0],PARAMETER["Central_Meridian",24.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#;
        assert_eq!(from_prj(esri), Some(Crs::epsg(10306)));
        assert_eq!(
            from_prj(wkt(Crs::epsg(10306)).unwrap()),
            Some(Crs::epsg(10306))
        );
        // Same projection as LKS-92: Riga keeps its coordinates under the null shift.
        let mut l = Layer {
            id: "p".into(),
            crs: Some(Crs::LKS92),
            features: vec![agis_core::Feature {
                geometry: Some(agis_core::geo_types::Point::new(506_387.0, 311_825.0).into()),
                properties: Default::default(),
            }],
        };
        reproject_in_place(&mut l, Crs::epsg(10306)).unwrap();
        let b = l.bbox().unwrap();
        assert!(
            (b[0] - 506_387.0).abs() < 1e-6 && (b[1] - 311_825.0).abs() < 1e-6,
            "{b:?}"
        );
    }

    #[test]
    fn describes_transformations() {
        let t = |a, b| transformation(Crs::epsg(a), Crs::epsg(b)).unwrap();
        let same = t(4326, 3857);
        assert_eq!(
            (same.method, same.accuracy_m),
            ("projection only", Some(0.0))
        );
        assert_eq!(t(3059, 4661).method, "projection only");
        let null = t(3059, 4326);
        assert_eq!(
            (null.method, null.accuracy_m),
            ("null datum shift", Some(1.0))
        );
        assert_eq!(t(25884, 4326).accuracy_m, Some(1.0));
        let lks = t(3059, 10306);
        assert_eq!(
            (lks.method, lks.accuracy_m),
            ("null datum shift", Some(0.15))
        );
        assert!(shift_warning(&lks).unwrap().contains("EPSG:10838"));
        assert_eq!(shift_warning(&null), None);
        let helmert = t(31467, 4326);
        assert_eq!(
            (helmert.method, helmert.accuracy_m),
            ("Helmert (7 parameters)", None)
        );
        // ED50: a three-parameter shift.
        assert_eq!(t(4230, 4326).method, "Helmert (3 parameters)");
        // NAD27: grid files.
        assert_eq!(t(4267, 4326).method, "grid shift (not supported)");
        // Clarke ellipsoids without shift parameters: no shift is applied, accuracy unknown.
        for code in [2000, 2027] {
            let u = t(code, 4326);
            assert_eq!(
                (u.method, u.accuracy_m),
                ("no datum shift (parameters unknown)", None),
                "EPSG:{code}"
            );
            let w = datum_warning(Crs::epsg(code)).expect("warned");
            assert!(w.contains("tens to hundreds of metres"), "{w}");
        }
        // One datum name with two different shifts is not "projection only".
        let sad69 = t(4291, 4618);
        assert_ne!(sad69.method, "projection only");
        assert_eq!(sad69.accuracy_m, None);
        // GRS80 datums not tied to ITRF: a null shift of unknown accuracy, said in a note.
        let nad83 = t(4269, 4326);
        assert_eq!((nad83.method, nad83.accuracy_m), ("null datum shift", None));
        assert_eq!(shift_warning(&nad83), None);
    }

    #[test]
    fn flags_placeholders_and_swapped_axes() {
        let riga = Some([24.1, 56.95, 24.1, 56.95]);
        let swapped = Some([56.95, 24.1, 56.95, 24.1]);
        let zero = Some([0.0; 4]);
        let w = check_features(Crs::WGS84, &[swapped, zero, None], "feature", 0).unwrap();
        let w = w.join("\n");
        assert!(w.contains("exactly 0,0 (features 1)"), "{w}");
        assert!(w.contains("wrong order: swapped"), "{w}");
        let w = check_features(Crs::WGS84, &[riga, riga, swapped], "row", 1)
            .unwrap()
            .join("\n");
        assert!(
            w.contains("1 row(s) may be latitude/longitude") && w.contains("rows 3"),
            "{w}"
        );
        // On the equator or the Greenwich meridian a 0 is a real degree value.
        let greenwich = Some([0.0, 51.5, 0.0, 51.5]);
        assert!(
            check_features(Crs::WGS84, &[greenwich], "feature", 0)
                .unwrap()
                .is_empty()
        );
        // In metres it is a placeholder.
        let lks = Some([506_000.0, 312_000.0, 506_000.0, 312_000.0]);
        let axis = Some([506_000.0, 0.0, 506_000.0, 0.0]);
        let w = check_features(Crs::LKS92, &[lks, lks, lks, axis], "feature", 0)
            .unwrap()
            .join("\n");
        assert!(w.contains("one coordinate exactly 0 (features 3)"), "{w}");
        // Real data in Dubai: the warning names both readings.
        let dubai = Some([55.27, 25.2, 55.27, 25.2]);
        let w = check_features(Crs::WGS84, &[dubai], "feature", 0)
            .unwrap()
            .join("\n");
        assert!(w.contains("UAE") && w.contains("all is well"), "{w}");
        // Any geographic CRS, not only 4326.
        let w = check_features(Crs::epsg(4661), &[swapped], "feature", 0)
            .unwrap()
            .join("\n");
        assert!(w.contains("wrong order"), "{w}");
        // Northing, easting in Latvia TM (3059 and 10306).
        let ne = Some([311_825.0, 506_387.0, 311_825.0, 506_387.0]);
        for code in [3059, 10306] {
            let w = check_features(Crs::epsg(code), &[ne], "feature", 0)
                .unwrap()
                .join("\n");
            assert!(w.contains("northing/easting"), "EPSG:{code}: {w}");
        }
        let w = check_features(Crs::LKS92, &[lks, lks, ne], "feature", 0)
            .unwrap()
            .join("\n");
        assert!(w.contains("1 feature(s) may be northing/easting"), "{w}");
        assert!(
            check_features(Crs::LKS92, &[lks, lks], "feature", 0)
                .unwrap()
                .is_empty()
        );
        assert!(
            check_features(Crs::WGS84, &[riga, riga], "feature", 0)
                .unwrap()
                .is_empty()
        );
        // A 0,0 placeholder in LKS-92 is reported once, as a placeholder.
        let lks = Some([506_000.0, 312_000.0, 506_000.0, 312_000.0]);
        let w = check_features(Crs::LKS92, &[lks, lks, zero], "feature", 0).unwrap();
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("exactly 0,0"), "{w:?}");
    }

    #[test]
    fn rejects_codes_outside_the_built_in_set() {
        let err = info(Crs::epsg(70_000)).unwrap_err().to_string();
        assert!(err.contains("65535") && err.contains("4326"), "{err}");
        let err = info(Crs::epsg(1)).unwrap_err().to_string();
        assert!(err.contains("built-in EPSG set"), "{err}");
    }

    fn lines(crs: Crs, lines: Vec<Vec<(f64, f64)>>) -> Layer {
        Layer {
            id: "l".into(),
            crs: Some(crs),
            features: lines
                .into_iter()
                .map(|l| agis_core::Feature {
                    geometry: Some(Geometry::LineString(l.into())),
                    properties: Default::default(),
                })
                .collect(),
        }
    }

    fn coords(layer: &Layer, i: usize) -> Vec<Coord<f64>> {
        match layer.features[i].geometry.as_ref().unwrap() {
            Geometry::LineString(l) => l.0.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn long_edges_stay_in_place() {
        let (a, b) = ((23.0, 57.0), (25.5, 57.3));
        let layer = lines(Crs::WGS84, vec![vec![a, b], vec![b, a]]);
        let (out, shift) = reproject_edges(&layer, Crs::LKS92, true).unwrap();
        let (there, mut back) = (coords(&out, 0), coords(&out, 1));
        assert!(
            shift.max_shift_m > 100.0 && shift.left_m <= EDGE_TOLERANCE_M,
            "{shift:?}"
        );
        assert_eq!(shift.added_vertices, there.len() + back.len() - 4);
        // Both directions of a shared border get the same vertices.
        back.reverse();
        assert_eq!(there, back);
        // Points of the true edge are within the tolerance of the new line.
        let mover = Mover::new(&layer, Crs::LKS92).unwrap().unwrap();
        for i in 0..=1000 {
            let t = f64::from(i) / 1000.0;
            let c = Coord {
                x: a.0 + t * (b.0 - a.0),
                y: a.1 + t * (b.1 - a.1),
            };
            let p = mover.apply(c).unwrap();
            let off = there
                .windows(2)
                .map(|w| {
                    let (d, q) = (w[1] - w[0], p - w[0]);
                    let u = ((q.x * d.x + q.y * d.y) / (d.x * d.x + d.y * d.y)).clamp(0.0, 1.0);
                    (q.x - u * d.x).hypot(q.y - u * d.y)
                })
                .fold(f64::INFINITY, f64::min);
            assert!(off <= EDGE_TOLERANCE_M * 1.05, "{off} m at {t}");
        }
        // Without vertices the shift is the same and all of it is left.
        let (out, measured) = reproject_edges(&layer, Crs::LKS92, false).unwrap();
        assert_eq!(out, reproject(&layer, Crs::LKS92).unwrap());
        assert_eq!(measured.added_vertices, 0);
        assert_eq!(measured.max_shift_m, shift.max_shift_m);
        assert_eq!(measured.left_m, shift.max_shift_m);
    }

    #[test]
    fn a_layer_over_the_vertex_budget_keeps_shared_borders() {
        let (a, b, c) = ((23.0, 57.0), (25.5, 57.3), (28.0, 57.0));
        let layer = lines(Crs::WGS84, vec![vec![a, b], vec![b, c], vec![b, a]]);
        let (_, full) = reproject_edges(&layer, Crs::LKS92, true).unwrap();
        let budget = full.added_vertices / 2;
        let (out, shift) = walk_edges(&layer, Crs::LKS92, true, budget).unwrap();
        assert!((1..=budget).contains(&shift.added_vertices), "{shift:?}");
        assert!(shift.tolerance_m > EDGE_TOLERANCE_M, "{shift:?}");
        assert!(shift.left_m <= shift.tolerance_m, "{shift:?}");
        let mut back = coords(&out, 2);
        back.reverse();
        assert_eq!(coords(&out, 0), back);
        // No room at all: only the vertices move.
        let (out, shift) = walk_edges(&layer, Crs::LKS92, true, 0).unwrap();
        assert_eq!(shift.added_vertices, 0);
        assert_eq!(out, reproject(&layer, Crs::LKS92).unwrap());
    }

    #[test]
    fn what_is_left_of_a_shift_is_reported() {
        // Longer than 1024 pieces can follow within the tolerance.
        let layer = lines(Crs::WGS84, vec![vec![(-85.0, -85.0), (85.0, 85.0)]]);
        let (_, shift) = reproject_edges(&layer, Crs::epsg(3857), true).unwrap();
        assert!(shift.left_m > 1.0 && shift.left_m < 100.0, "{shift:?}");
    }

    #[test]
    fn jumps_over_the_antimeridian_are_not_densified() {
        // LAEA North Pole Alaska: an edge across 180 degrees.
        let edge = lines(Crs::WGS84, vec![vec![(179.0, 60.0), (181.0, 61.0)]]);
        let polar = reproject(&edge, Crs::epsg(3572)).unwrap();
        for to in [4326, 3857] {
            let (out, shift) = reproject_edges(&polar, Crs::epsg(to), true).unwrap();
            assert_eq!(coords(&out, 0).len(), 2, "{to}: {shift:?}");
            assert_eq!((shift.unchecked_edges, shift.max_shift_m), (1, 0.0), "{to}");
        }
    }

    #[test]
    fn mercator_shifts_are_metres_on_the_ground() {
        // The edge moves by the same distance on the ground in Mercator and back in degrees.
        let layer = lines(Crs::WGS84, vec![vec![(24.0, 56.5), (25.0, 57.5)]]);
        let (_, there) = reproject_edges(&layer, Crs::epsg(3857), false).unwrap();
        let moved = reproject(&layer, Crs::epsg(3857)).unwrap();
        let (_, back) = reproject_edges(&moved, Crs::WGS84, false).unwrap();
        let ratio = there.max_shift_m / back.max_shift_m;
        assert!((0.98..1.02).contains(&ratio), "{there:?} {back:?}");
        // EPSG:5641 has a false northing of 10 000 km; 3395 has none.
        let layer = lines(Crs::WGS84, vec![vec![(-45.0, 0.0), (-41.0, 2.0)]]);
        let shift = |to| {
            let (_, s) = reproject_edges(&layer, Crs::epsg(to), false).unwrap();
            s.max_shift_m
        };
        let ratio = shift(5641) / shift(3395);
        assert!((0.98..1.02).contains(&ratio), "{ratio}");
    }

    #[test]
    fn neighbours_keep_their_border_from_metres_to_degrees() {
        let ring = |v: Vec<(f64, f64)>| LineString::from(v);
        let (p, q) = ((400_000.0, 250_000.0), (420_000.0, 390_000.0));
        let hole = vec![
            (300_000.0, 280_000.0),
            (370_000.0, 280_000.0),
            (370_000.0, 340_000.0),
            (300_000.0, 280_000.0),
        ];
        let left = vec![p, q, (250_000.0, 390_000.0), (250_000.0, 250_000.0), p];
        let right = vec![q, p, (560_000.0, 250_000.0), (560_000.0, 390_000.0), q];
        let mut layer = lines(Crs::LKS92, vec![vec![], vec![]]);
        layer.features[0].geometry =
            Some(Polygon::new(ring(left), vec![ring(hole.clone())]).into());
        layer.features[1].geometry = Some(Polygon::new(ring(right), vec![]).into());
        let (out, shift) = reproject_edges(&layer, Crs::WGS84, true).unwrap();
        let rings: Vec<&Polygon<f64>> = out
            .features
            .iter()
            .map(|f| match f.geometry.as_ref().unwrap() {
                Geometry::Polygon(p) => p,
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(rings[0].interiors()[0].0.len() > hole.len(), "{shift:?}");
        // The border is the first edge of both rings, up to the second of their own corners.
        let mover = Mover::new(&layer, Crs::WGS84).unwrap().unwrap();
        let border = |p: &Polygon<f64>, end: (f64, f64)| {
            let end = mover.apply(end.into()).unwrap();
            let v = &p.exterior().0;
            v[..=v.iter().position(|c| *c == end).unwrap()].to_vec()
        };
        let (a, mut b) = (border(rings[0], q), border(rings[1], p));
        b.reverse();
        assert!(a.len() > 2, "{shift:?}");
        assert_eq!(a, b);
    }

    #[test]
    fn edges_that_need_no_vertices_get_none() {
        // Short; along a meridian to Mercator (straight in both); over the antimeridian.
        for (to, line) in [
            (3059, vec![(24.1, 56.9), (24.105, 56.902)]),
            (3857, vec![(24.0, 56.0), (24.0, 58.0)]),
            (3857, vec![(179.9, 10.0), (-179.9, 10.0)]),
        ] {
            let (out, shift) =
                reproject_edges(&lines(Crs::WGS84, vec![line]), Crs::epsg(to), true).unwrap();
            assert_eq!(coords(&out, 0).len(), 2, "{to}: {shift:?}");
        }
    }
}
