//! A-GIS I/O: GeoJSON, CSV with coordinates or WKT, Shapefile (also zipped), reprojection.
//!
//! [`open`] reads a file into a [`Layer`]; [`export`] writes one. Both choose the format from
//! the extension. [`summary`] and [`inspect`] are the JSON answers of the `open` and `inspect`
//! commands, with the CRS described and its accuracy warnings attached.

use agis_core::{Crs, Detail, Error, Layer, Result, geom};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

mod archive;
pub mod crs;
mod format_csv;
mod format_geojson;
mod format_shp;
mod output;
pub mod valid;

pub use archive::{DEFAULT_MAX_BYTES, ReadLimits};
pub use crs::{CrsInfo, EdgeShift, reproject, reproject_edges, reproject_in_place};
pub use format_csv::CsvColumns;
pub use output::WritePolicy;

/// File formats of the MVP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    GeoJson,
    Csv,
    Shapefile,
}

const SUPPORTED: &str = "supported: GeoJSON (.geojson, .json), CSV (.csv, .tsv), Shapefile \
                         (.shp, or zipped as .zip); GeoPackage, FlatGeobuf, GeoParquet and KML \
                         come in a later version";

impl Format {
    /// `geojson`, `json`, `csv`, `tsv`, `shp`, `shapefile`, case-insensitive.
    pub fn from_name(name: &str) -> Result<Format> {
        match name.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "geojson" | "json" => Ok(Format::GeoJson),
            "csv" | "tsv" => Ok(Format::Csv),
            "shp" | "shapefile" => Ok(Format::Shapefile),
            other => Err(Error::UnsupportedFormat {
                format: other.to_string(),
                hint: SUPPORTED.to_string(),
            }),
        }
    }

    fn from_path(path: &Path) -> Result<Format> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext.is_empty() {
            return Err(Error::UnsupportedFormat {
                format: path.display().to_string(),
                hint: format!("the file has no extension; {SUPPORTED}"),
            });
        }
        Format::from_name(ext)
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::GeoJson => "geojson",
            Format::Csv => "csv",
            Format::Shapefile => "shapefile",
        }
    }
}

/// How to read a file. Everything is optional.
#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    /// The CRS of the data. Overrides what the file says (with a warning when they differ);
    /// needed when the file says nothing and the coordinates are not degrees.
    pub crs: Option<Crs>,
    /// The layer id; by default the file name without extension.
    pub layer_id: Option<String>,
    /// CSV geometry columns, when their names are not the usual ones.
    pub csv: CsvColumns,
    /// Text encoding of a Shapefile's `.dbf` when it has no `.cpg`, such as `windows-1257`.
    pub encoding: Option<String>,
    /// Size limits for files and archives (issue #3).
    pub limits: ReadLimits,
    /// Read only files inside this directory, after following symbolic links. It holds for
    /// every file of the dataset, such as the `.dbf` and `.prj` next to a `.shp`.
    pub allowed_dir: Option<PathBuf>,
}

/// A layer read from a file, with what the agent should know about how it was read.
#[derive(Debug, Clone)]
pub struct Opened {
    pub layer: Layer,
    pub format: Format,
    pub warnings: Vec<String>,
}

/// Reads a file into a layer. The format is chosen from the extension.
pub fn open(path: &Path) -> Result<Layer> {
    open_with(path, &OpenOptions::default()).map(|o| o.layer)
}

/// Whether a file with the stem of `path` and extension `ext` exists, in lower or upper case
/// (files from Windows often have `DATA.SHP`).
fn has_sibling(path: &Path, ext: &str) -> bool {
    [ext.to_lowercase(), ext.to_uppercase()]
        .iter()
        .any(|e| path.with_extension(e).exists())
}

/// The CRS in a `.prj` next to a CSV, as A-GIS and GDAL write it; not when the `.prj` belongs
/// to a Shapefile of the same name.
fn csv_prj(path: &Path, opts: &OpenOptions, warnings: &mut Vec<String>) -> Result<Option<Crs>> {
    let prj = path.with_extension("prj");
    if !prj.is_file() {
        return Ok(None);
    }
    if has_sibling(path, "shp") {
        warnings.push(format!(
            "`{}` belongs to the Shapefile of the same name, so it is not used for this CSV",
            prj.display()
        ));
        return Ok(None);
    }
    let wkt = String::from_utf8_lossy(&read_file(&prj, opts)?).into_owned();
    let crs = crs::from_prj(&wkt);
    if crs.is_none() {
        warnings.push(format!(
            "`{}` does not match a CRS in the built-in EPSG set; pass `crs` (CLI: --source-crs)",
            prj.display()
        ));
    }
    Ok(crs)
}

enum Source {
    File(PathBuf, Format),
    /// A zip archive and optionally the Shapefile inside it (`data.zip/roads.shp`).
    Zip(PathBuf, Option<String>),
}

fn locate(path: &Path) -> Result<Source> {
    let is_zip = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if path.is_file() {
        return Ok(if is_zip(path) {
            Source::Zip(path.to_path_buf(), None)
        } else {
            Source::File(path.to_path_buf(), Format::from_path(path)?)
        });
    }
    for zip in path.ancestors().skip(1) {
        if is_zip(zip) && zip.is_file() {
            let inner = path
                .strip_prefix(zip)
                .expect("an ancestor")
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            return Ok(Source::Zip(zip.to_path_buf(), Some(inner)));
        }
    }
    let message = if path.exists() && !path.is_dir() {
        "not a regular file (a device, pipe or socket); give a data file".to_string()
    } else if path.is_dir() {
        "it is a directory; give a file inside it".to_string()
    } else {
        let cwd = std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        format!("no such file; check the path (relative paths start from `{cwd}`)")
    };
    Err(Error::Read {
        path: path.display().to_string(),
        message,
    })
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("layer")
        .to_string()
}

fn read_file(path: &Path, opts: &OpenOptions) -> Result<Vec<u8>> {
    let mut budget = opts.limits.max_bytes;
    archive::read_capped(path, &mut budget, opts.limits, opts.allowed_dir.as_deref())
}

/// Reads a file into a layer, with options and warnings.
pub fn open_with(path: &Path, opts: &OpenOptions) -> Result<Opened> {
    let mut warnings = vec![];
    // The CRS the file states, and whether a missing one may be assumed to be WGS84 degrees
    // without a warning (GeoJSON by definition, CSV with lon/lat columns).
    let (mut layer, format, declared, wgs84_by_default, has_geometry) = match locate(path)? {
        Source::File(p, Format::GeoJson) => {
            let text = String::from_utf8(read_file(&p, opts)?).map_err(|_| Error::Read {
                path: p.display().to_string(),
                message: "GeoJSON must be UTF-8 text".into(),
            })?;
            let r = format_geojson::read(&text, &p, stem(&p))?;
            warnings.extend(r.warnings);
            let has = r.layer.features.iter().any(|f| f.geometry.is_some());
            (r.layer, Format::GeoJson, r.declared_crs, true, has)
        }
        Source::File(p, Format::Csv) => {
            let r = format_csv::read(&read_file(&p, opts)?, &p, stem(&p), &opts.csv)?;
            warnings.extend(r.warnings);
            let declared = csv_prj(&p, opts, &mut warnings)?;
            (r.layer, Format::Csv, declared, r.lon_lat, r.has_geometry)
        }
        Source::File(p, Format::Shapefile) => {
            let parts = format_shp::parts_from_disk(&p, opts.limits, opts.allowed_dir.as_deref())?;
            let r = format_shp::read(parts, &p, opts.encoding.as_deref())?;
            warnings.extend(r.warnings);
            (r.layer, Format::Shapefile, r.declared_crs, false, true)
        }
        Source::Zip(zip, inner) => {
            let parts = archive::read_shapefile(
                &zip,
                inner.as_deref(),
                opts.limits,
                opts.allowed_dir.as_deref(),
            )?;
            let r = format_shp::read(parts, &zip, opts.encoding.as_deref())?;
            warnings.extend(r.warnings);
            (r.layer, Format::Shapefile, r.declared_crs, false, true)
        }
    };
    if let Some(id) = &opts.layer_id {
        layer.id = id.clone();
    }
    layer.drop_negative_zeros();

    let bbox = layer.bbox();
    layer.crs = match (opts.crs, declared) {
        (Some(given), Some(file)) if given != file => {
            warnings.push(format!(
                "the file says {file}, but {given} was given and is used; this does not move \
                 the coordinates (use export with a crs, or reproject, for that)"
            ));
            Some(given)
        }
        (Some(given), _) => Some(given),
        (None, Some(file)) => Some(file),
        (None, None) if !has_geometry || bbox.is_none() => None,
        (None, None) if geom::looks_geographic(bbox) => {
            if !wgs84_by_default {
                warnings.push(
                    "the file does not say its CRS; the coordinates look like degrees, so \
                     EPSG:4326 (WGS84) is assumed. Pass `crs` (CLI: --source-crs) if that is \
                     wrong"
                        .to_string(),
                );
            }
            Some(Crs::WGS84)
        }
        (None, None) => {
            warnings.push(
                "the file does not say its CRS and the coordinates are not degrees; pass `crs`, \
                 for example \"crs\": 3059 for LKS-92 / Latvia TM (CLI: --source-crs 3059)"
                    .to_string(),
            );
            None
        }
    };
    if let Some(crs) = layer.crs
        && let Err(e) = crs::info(crs)
    {
        // A code the caller gave must work; one the file gave is reported and dropped.
        if opts.crs.is_some() {
            return Err(e);
        }
        warnings.push(format!("{e}; the layer is left without a CRS"));
        layer.crs = None;
    }
    // The coordinates must fit the CRS: a CRS assigned to the wrong numbers gives wrong
    // answers later without any error.
    if let Some(crs) = layer.crs {
        let boxes: Vec<_> = layer
            .features
            .iter()
            .map(|f| f.geometry.as_ref().and_then(|g| geom::bbox([g])))
            .collect();
        match crs::check_features(crs, &boxes, "feature", 0) {
            Ok(w) => warnings.extend(w),
            Err(e) if opts.crs.is_some() => return Err(e),
            Err(e) => {
                warnings.push(format!(
                    "the file says {crs}, but {e}; the layer is left without a CRS (open it again \
                     with `crs`, or --source-crs in the CLI, set to the CRS they are in)"
                ));
                layer.crs = None;
            }
        }
    }
    Ok(Opened {
        layer,
        format,
        warnings,
    })
}

/// How to write a layer.
#[derive(Debug, Clone, Default)]
pub struct ExportOptions {
    /// The format; by default from the extension of the path.
    pub format: Option<Format>,
    /// Reproject into this CRS before writing.
    pub crs: Option<Crs>,
    /// Decimals of coordinates in GeoJSON and CSV. By default 9 in degrees (about 0.1 mm)
    /// and 4 in projected units (0.1 mm in metres), which also makes the output the same on
    /// every platform; more when that would make a valid polygon invalid. Shapefiles keep full
    /// precision.
    pub precision: Option<u32>,
    pub policy: WritePolicy,
}

/// What `export` tells the agent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Exported {
    pub path: String,
    pub format: Format,
    /// Every file written; a Shapefile is several.
    pub files: Vec<String>,
    pub bytes: u64,
    pub features: usize,
    pub crs: Option<u32>,
    /// How the layer was reprojected into `crs`, when it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transformation: Option<crs::Transformation>,
    /// The CRS libraries and their versions, when the layer was reprojected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Writes files that belong together (a map's PNG and SVG) under the same rules as `export`:
/// checked against `policy` first, written under temporary names, then moved into place.
/// Returns the bytes written.
pub fn write_files(files: &[(PathBuf, Vec<u8>)], policy: &WritePolicy) -> Result<u64> {
    output::write_files(files, &[], policy)
}

/// Writes a layer to `path` in the format given by the extension, in `crs` (reprojecting when
/// it differs from the layer's). Refuses to overwrite. Returns the bytes written.
pub fn export(layer: &Layer, path: &Path, crs: Option<Crs>) -> Result<u64> {
    let opts = ExportOptions {
        crs,
        ..Default::default()
    };
    export_with(layer, path, &opts).map(|e| e.bytes)
}

/// Writes a layer, with options.
pub fn export_with(layer: &Layer, path: &Path, opts: &ExportOptions) -> Result<Exported> {
    let mut all = export_all(&[(layer, path, opts)])?;
    Ok(all.remove(0))
}

/// Writes several layers as one transaction: every layer is encoded first, then all files are
/// written under temporary names, and only then moved into place. An error while encoding or
/// writing leaves nothing behind; see `output::write_files` for the moves. Every item must use
/// the same `WritePolicy`.
pub fn export_all(items: &[(&Layer, &Path, &ExportOptions)]) -> Result<Vec<Exported>> {
    let Some((_, _, first)) = items.first() else {
        return Ok(vec![]);
    };
    assert!(
        items.iter().all(|(_, _, o)| o.policy == first.policy),
        "export_all needs one write policy"
    );
    let mut encoded = Vec::with_capacity(items.len());
    for (layer, path, opts) in items {
        encoded.push(encode(layer, path, opts).map_err(|e| match items.len() {
            1 => e,
            _ => Error::Invalid(format!("`{}`: {e}", path.display())),
        })?);
    }
    let files: Vec<(PathBuf, Vec<u8>)> = encoded
        .iter_mut()
        .flat_map(|(_, files, _)| std::mem::take(files))
        .collect();
    let stale: Vec<PathBuf> = encoded
        .iter()
        .flat_map(|(_, _, stale)| stale.iter().cloned())
        .collect();
    output::write_files(&files, &stale, &first.policy)?;
    Ok(encoded.into_iter().map(|(e, _, _)| e).collect())
}

/// Encodes a layer in memory: what `export` will say, the files with their bytes, and the stale
/// sidecars to remove.
#[allow(clippy::type_complexity)]
fn encode(
    layer: &Layer,
    path: &Path,
    opts: &ExportOptions,
) -> Result<(Exported, Vec<(PathBuf, Vec<u8>)>, Vec<PathBuf>)> {
    let format = match opts.format {
        Some(f) => f,
        None => Format::from_path(path)?,
    };
    let mut warnings = vec![];
    let mut transformation = None;
    let reprojected;
    let layer = match opts.crs {
        Some(to) if layer.crs != Some(to) => {
            for c in layer.crs.into_iter().chain([to]) {
                warnings.extend(crs::datum_warning(c));
            }
            if let Some(from) = layer.crs {
                let t = crs::transformation(from, to)?;
                warnings.extend(crs::shift_warning(&t));
                transformation = Some(t);
            }
            let shift;
            (reprojected, shift) = reproject_edges(layer, to, false)?;
            if let Some(w) = crs::edge_warning(&shift) {
                warnings.push(format!(
                    "{w}; run the `reproject` operation before the export to keep them in place. \
                     To compare this file with its source later, `reproject` it back with \
                     `densify` false"
                ));
            }
            &reprojected
        }
        _ => layer,
    };
    let geographic = match layer.crs {
        Some(c) => Some(crs::is_geographic(c)?),
        None => None,
    };
    let mut precision = match opts.precision {
        Some(p) if p > format_geojson::MAX_PRECISION => {
            warnings.push(format!(
                "precision {p} is more than a 64-bit number holds; using {}",
                format_geojson::MAX_PRECISION
            ));
            Some(format_geojson::MAX_PRECISION)
        }
        Some(p) => Some(p),
        None => geographic.map(|g| if g { 9 } else { 4 }),
    };
    // RFC 7946 GeoJSON is WGS84 longitude/latitude only. A-GIS writes other CRSs with the
    // legacy `crs` member, as GDAL does; most web tools ignore it and misplace the data.
    if format == Format::GeoJson
        && let Some(c) = layer.crs
        && c != Crs::WGS84
    {
        warnings.push(format!(
            "the GeoJSON is in {c}, not WGS84 longitude/latitude, so it does not follow RFC \
             7946: most web tools will put it in the wrong place. Export with crs 4326 for \
             interchange"
        ));
    }
    // A Shapefile holds the coordinates as they are.
    if let Some(p) = precision
        && format != Format::Shapefile
    {
        let broken = broken_by_rounding(layer, p, None);
        if !broken.is_empty() {
            let (n, which) = (broken.len(), listed(&broken));
            if opts.precision.is_some() {
                warnings.push(format!(
                    "rounding to {p} decimals makes {n} valid polygon(s) invalid (features \
                     {which}); use a higher precision, or leave it out for the default"
                ));
            } else {
                // The whole layer gets more decimals, so that shared borders stay the same. More
                // decimals can break another polygon, so the last word is a look at all of them.
                precision = (p + 1..=format_geojson::MAX_PRECISION).find(|&p| {
                    broken_by_rounding(layer, p, Some(&broken)).is_empty()
                        && broken_by_rounding(layer, p, None).is_empty()
                });
                let (written, others) = match precision {
                    Some(enough) => (
                        format!("have {enough} decimals instead of {p}"),
                        format!(
                            ". Give `precision` {enough} to other files that share borders with \
                             this one"
                        ),
                    ),
                    None => (format!("are not rounded to {p} decimals"), String::new()),
                };
                warnings.push(format!(
                    "coordinates {written}: with {p}, {n} valid polygon(s) would become invalid \
                     (features {which}). Very narrow gaps or spikes cause this{others}"
                ));
            }
        }
    }
    let mut stale = vec![];
    let files: Vec<(PathBuf, Vec<u8>)> = match format {
        Format::GeoJson => vec![(path.to_path_buf(), format_geojson::write(layer, precision)?)],
        Format::Csv => {
            let mut files = vec![(
                path.to_path_buf(),
                format_csv::write(
                    layer,
                    precision,
                    geographic.unwrap_or_else(|| geom::looks_geographic(layer.bbox())),
                    if path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
                    {
                        b'\t'
                    } else {
                        b','
                    },
                )?,
            )];
            // CSV has no place for a CRS: a `.prj` next to it says it (GDAL reads it too),
            // unless that name belongs to a Shapefile.
            let prj = path.with_extension("prj");
            let shapefile = has_sibling(path, "shp");
            match layer.crs {
                Some(_) if shapefile => warnings.push(format!(
                    "`{}` belongs to a Shapefile, so the CRS of this CSV is not written; open it \
                     again with `crs` (CLI: --source-crs)",
                    prj.display()
                )),
                Some(c) => files.push((prj, crs::wkt(c)?.as_bytes().to_vec())),
                // An old `.prj` would give this CSV a CRS it does not have.
                None if !shapefile => stale.push(prj),
                None => {}
            }
            files
        }
        Format::Shapefile => {
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("shp"))
            {
                warnings.push(format!(
                    "a Shapefile is written as `{}` and its sidecar files, whatever the \
                     extension given",
                    path.with_extension("shp").display()
                ));
            }
            let (files, w) = format_shp::write(layer)?;
            warnings.extend(w);
            // Sidecars a reader would pick up but this dataset does not have: an old `.prj`
            // would give the new data the wrong CRS, an old spatial index the wrong records.
            stale = ["prj", "cpg", "qix", "sbn", "sbx", "qpj"]
                .into_iter()
                .filter(|ext| !files.iter().any(|(e, _)| e == ext))
                .map(|ext| path.with_extension(ext))
                .collect();
            files
                .into_iter()
                .map(|(ext, bytes)| (path.with_extension(ext), bytes))
                .collect()
        }
    };
    let exported = Exported {
        path: files[0].0.display().to_string(),
        format,
        files: files.iter().map(|(p, _)| p.display().to_string()).collect(),
        bytes: files.iter().map(|(_, b)| b.len() as u64).sum(),
        features: layer.features.len(),
        crs: layer.crs.map(|c| c.epsg),
        engine: transformation.as_ref().map(|_| crs::ENGINE),
        transformation,
        warnings,
    };
    Ok((exported, files, stale))
}

/// The features (all, or only some) with valid polygons that rounding to `precision` decimals would
/// make invalid: it moves vertices, and can put two of them in one place or an edge across another.
fn broken_by_rounding(layer: &Layer, precision: u32, only: Option<&[usize]>) -> Vec<usize> {
    let breaks = |&i: &usize| {
        let Some(g) = &layer.features[i].geometry else {
            return false;
        };
        // Rounding that moves no vertex cannot break anything: most layers stop here.
        let mut moved = false;
        let mut rounded = g.clone();
        let Ok(()) = geom::try_map_coords(&mut rounded, &mut |c| {
            let (x, y) = (
                format_geojson::round(c.x, Some(precision)),
                format_geojson::round(c.y, Some(precision)),
            );
            moved |= x != c.x || y != c.y;
            (c.x, c.y) = (x, y);
            Ok::<_, std::convert::Infallible>(())
        });
        moved
            && !valid::polygons_are_valid(&rounded)
            // Those in `only` are known to be valid as they are.
            && (only.is_some() || valid::polygons_are_valid(g))
    };
    match only {
        Some(some) => some.iter().copied().filter(breaks).collect(),
        None => (0..layer.features.len()).filter(breaks).collect(),
    }
}

/// The first few indices, for a message.
fn listed(indices: &[usize]) -> String {
    let first: Vec<String> = indices.iter().take(5).map(usize::to_string).collect();
    first.join(", ") + if indices.len() > 5 { ", …" } else { "" }
}

fn crs_value(layer: &Layer) -> (Value, Vec<String>) {
    let has_geometry = layer.features.iter().any(|f| f.geometry.is_some());
    match layer.crs {
        Some(c) => match crs::info(c) {
            Ok(info) => {
                let w = info.warning.clone().into_iter().collect();
                (serde_json::to_value(info).expect("serialisable"), w)
            }
            Err(e) => (Value::from(c.epsg), vec![e.to_string()]),
        },
        None if has_geometry => (
            Value::Null,
            vec![format!(
                "layer `{}` has no CRS; pass `crs` when opening, for example \"crs\": 3059 \
                 (CLI: --source-crs 3059)",
                layer.id
            )],
        ),
        None => (Value::Null, vec![]),
    }
}

/// Rounds the coordinates in an answer (`bbox`, sample `coordinates`) to 0.1 mm, so the agent
/// does not read float noise such as `495970.00015000015`.
fn round_coords(v: &mut Value, precision: u32) {
    match v {
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if matches!(k.as_str(), "bbox" | "coordinates") {
                    if let Value::Array(a) = x {
                        for n in a.iter_mut() {
                            if let Some(f) = n.as_f64() {
                                *n = Value::from(format_geojson::round(f, Some(precision)));
                            }
                        }
                    }
                } else {
                    round_coords(x, precision);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| round_coords(x, precision)),
        _ => {}
    }
}

/// Decimals of coordinates in answers: 0.1 mm.
fn coordinate_decimals(layer: &Layer) -> u32 {
    let geographic = match layer.crs {
        Some(c) => crs::is_geographic(c).unwrap_or(false),
        None => geom::looks_geographic(layer.bbox()),
    };
    if geographic { 9 } else { 4 }
}

fn with_crs(mut v: Value, layer: &Layer) -> Value {
    let (crs, warnings) = crs_value(layer);
    round_coords(&mut v, coordinate_decimals(layer));
    let obj = v.as_object_mut().expect("a struct serialises to an object");
    obj.insert("crs".into(), crs);
    if !warnings.is_empty() {
        obj.insert("warnings".into(), Value::from(warnings));
    }
    v
}

/// The answer of `open`: id, feature count, geometry types, CRS, bounds and fields.
pub fn summary(layer: &Layer) -> Value {
    with_crs(
        serde_json::to_value(layer.summary()).expect("serialisable"),
        layer,
    )
}

/// Replaces the bare names and types under `fields` by a description of each field.
fn with_fields(v: &mut Value, layer: &Layer, chosen: Option<&[String]>, detail: Detail) {
    let list = serde_json::to_value(layer.describe_fields(chosen, detail)).expect("serialisable");
    let (Value::Object(v), Value::Object(list)) = (v, list) else {
        unreachable!("structs serialise to objects")
    };
    v.extend(list);
}

/// The answer of `open`: the summary with a short description of each field, and the geometry
/// check.
pub fn open_summary(layer: &Layer) -> Value {
    let mut v = summary(layer);
    with_fields(&mut v, layer, None, Detail::Brief);
    v["geometry_check"] = geometry_check(layer);
    v
}

/// The most rows [`inspect_with`] gives at a time.
pub const MAX_ROWS: usize = 200;

/// What to tell about a layer.
#[derive(Debug, Clone, Default)]
pub struct InspectOptions {
    /// Only these fields (default all).
    pub fields: Option<Vec<String>>,
    /// Give the first rows instead of the statistics.
    pub rows: Option<usize>,
    /// Skip this many rows.
    pub offset: usize,
}

/// The answer of `inspect`: the summary with statistics of each field, and the geometry check.
pub fn inspect(layer: &Layer) -> Value {
    inspect_with(layer, &InspectOptions::default()).expect("the default options are valid")
}

/// The answer of `inspect` for chosen fields, or the first rows of the layer.
pub fn inspect_with(layer: &Layer, opts: &InspectOptions) -> Result<Value> {
    let chosen = opts.fields.as_deref();
    if let (Some(chosen), false) = (chosen, layer.features.is_empty()) {
        let have = layer.fields();
        if chosen.is_empty() {
            return Err(Error::Invalid("`fields` is empty; name some fields".into()));
        }
        if let Some(n) = chosen.iter().find(|n| !have.iter().any(|f| f.name == **n)) {
            let have: Vec<String> = have.into_iter().map(|f| f.name).collect();
            return Err(Error::Invalid(format!(
                "`fields`: layer `{}` has no field `{n}`; its fields are: {}",
                layer.id,
                have.join(", ")
            )));
        }
    }
    let Some(count) = opts.rows else {
        if opts.offset > 0 {
            return Err(Error::Invalid(
                "`offset` skips rows, so it needs `rows`: how many to give".into(),
            ));
        }
        let mut v = summary(layer);
        with_fields(&mut v, layer, chosen, Detail::Full);
        v["geometry_check"] = geometry_check(layer);
        return Ok(v);
    };
    if !(1..=MAX_ROWS).contains(&count) {
        return Err(Error::Invalid(format!(
            "`rows` must be from 1 to {MAX_ROWS}, got {count}; use `offset` for later rows, or \
             export the layer"
        )));
    }
    let mut v = serde_json::json!({
        "id": layer.id,
        "features": layer.features.len(),
        "offset": opts.offset,
    });
    v["rows"] = match chosen {
        Some(fields) => serde_json::to_value(layer.rows(fields, opts.offset, count)),
        None => serde_json::to_value(layer.samples(opts.offset, count)),
    }
    .expect("serialisable");
    if chosen.is_none() {
        round_coords(&mut v["rows"], coordinate_decimals(layer));
    }
    Ok(v)
}

/// Features without geometry, with an empty one, and with an invalid one (OGC rules: rings
/// that cross themselves or each other, holes outside their shell…), with the first of each
/// and why. Research 05 §4 and §6: validity is an acceptance check, told up front.
pub fn geometry_check(layer: &Layer) -> Value {
    enum State {
        Ok,
        Null,
        Empty,
        Invalid(String),
    }
    let check = |f: &agis_core::Feature| match &f.geometry {
        None => State::Null,
        Some(g) if geom::vertex_count(g) == 0 => State::Empty,
        Some(g) => match valid::check(g) {
            Ok(()) => State::Ok,
            Err(e) => State::Invalid(e),
        },
    };
    // Validation is the slow part of opening a large layer: spread it over a few threads, in
    // chunks that keep the feature order.
    let features = &layer.features;
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
        .min(features.len() / 4_096)
        .max(1);
    let states: Vec<State> = if threads == 1 {
        features.iter().map(check).collect()
    } else {
        let chunk = features.len().div_ceil(threads);
        std::thread::scope(|s| {
            let parts: Vec<_> = features
                .chunks(chunk)
                .map(|part| s.spawn(move || part.iter().map(check).collect::<Vec<_>>()))
                .collect();
            parts
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect()
        })
    };
    let (mut null, mut empty, mut invalid) = (vec![], vec![], vec![]);
    let mut reason = None;
    for (i, st) in states.into_iter().enumerate() {
        match st {
            State::Ok => {}
            State::Null => null.push(i),
            State::Empty => empty.push(i),
            State::Invalid(e) => {
                reason.get_or_insert(e);
                invalid.push(i);
            }
        }
    }
    let part = |v: &[usize]| {
        let mut o = serde_json::json!({ "count": v.len() });
        if let Some(first) = v.first() {
            o["first"] = Value::from(*first);
        }
        o
    };
    let mut out = serde_json::json!({
        "null": part(&null),
        "empty": part(&empty),
        "invalid": part(&invalid),
    });
    if let Some(r) = reason {
        out["invalid"]["reason"] = Value::from(r);
        out["invalid"]["note"] = Value::from(
            "overlays and buffers repair invalid polygons (and say so); filter them out or \
             check the source if the repair is not wanted",
        );
    }
    out
}
