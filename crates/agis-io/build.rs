//! Builds the CRS tables of `src/crs.rs` from `crs-definitions`:
//!
//! - `crs_names.rs`: every EPSG code of the built-in set (with `src/crs_extra.rs`) with its name
//!   and the name of its datum, sorted by code;
//! - `crs_wkt.deflate`: `code<TAB>wkt` lines, compressed. The WKT strings are 4 MB as plain
//!   text and only needed to write `.prj` files, so they are inflated on first use.
//!
//! The binary links `crs-definitions` with only its proj4 strings.

use std::io::Write;

include!("src/crs_extra.rs");

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/crs_extra.rs");
    // The versions of the transformation stack, for the provenance in answers.
    let lock = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"))
        .join("../../Cargo.lock");
    println!("cargo::rerun-if-changed={}", lock.display());
    let lock = std::fs::read_to_string(&lock).unwrap_or_default();
    for (name, var) in [
        ("proj4rs", "AGIS_PROJ4RS_VERSION"),
        ("crs-definitions", "AGIS_CRS_DEFINITIONS_VERSION"),
    ] {
        // Line by line, so that a CRLF checkout (Windows) reads the same. Without a Cargo.lock
        // (a published crate built elsewhere) the versions are "unknown".
        let version = lock
            .split("[[package]]")
            .find(|p| p.lines().any(|l| l.trim() == format!("name = \"{name}\"")))
            .and_then(|p| {
                p.lines()
                    .find_map(|l| l.trim().strip_prefix("version = \""))
                    .and_then(|v| v.strip_suffix('"'))
            })
            .unwrap_or("unknown");
        println!("cargo::rustc-env={var}={version}");
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo"));
    let mut names = String::from("pub(crate) static CRS_NAMES: &[(u16, &str, &str)] = &[\n");
    let mut wkt = String::new();
    for code in 1..=u16::MAX {
        let def_wkt = match crs_definitions::from_code(code) {
            Some(def) => def.wkt,
            None => match EXTRA_CRS.iter().find(|(c, ..)| *c == code) {
                Some((_, _, _, wkt)) => wkt,
                None => continue,
            },
        };
        let name = def_wkt
            .split('"')
            .nth(1)
            .unwrap_or("unnamed")
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        // The datum name, so that comparing datums needs no WKT at run time.
        let datum = def_wkt
            .split_once("DATUM[\"")
            .and_then(|(_, rest)| rest.split('"').next())
            .unwrap_or("")
            .replace('\\', "\\\\");
        names.push_str(&format!("({code}, \"{name}\", \"{datum}\"),\n"));
        assert!(!def_wkt.contains('\n'), "EPSG:{code}: WKT on one line");
        wkt.push_str(&format!("{code}\t{def_wkt}\n"));
    }
    names.push_str("];\n");
    std::fs::write(out.join("crs_names.rs"), names).expect("write crs_names.rs");
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(wkt.as_bytes()).expect("compress");
    std::fs::write(out.join("crs_wkt.deflate"), z.finish().expect("compress"))
        .expect("write crs_wkt.deflate");
}
