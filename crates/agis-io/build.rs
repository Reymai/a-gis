//! Builds the CRS tables of `src/crs.rs` from `crs-definitions`:
//!
//! - `crs_names.rs`: every EPSG code of the built-in set with its name, sorted by code;
//! - `crs_wkt.deflate`: `code<TAB>wkt` lines, compressed. The WKT strings are 4 MB as plain
//!   text and only needed to write `.prj` files, so they are inflated on first use.
//!
//! The binary links `crs-definitions` with only its proj4 strings.

use std::io::Write;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo"));
    let mut names = String::from("pub(crate) static CRS_NAMES: &[(u16, &str)] = &[\n");
    let mut wkt = String::new();
    for code in 1..=u16::MAX {
        let Some(def) = crs_definitions::from_code(code) else {
            continue;
        };
        let name = def
            .wkt
            .split('"')
            .nth(1)
            .unwrap_or("unnamed")
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        names.push_str(&format!("({code}, \"{name}\"),\n"));
        assert!(!def.wkt.contains('\n'), "EPSG:{code}: WKT on one line");
        wkt.push_str(&format!("{code}\t{}\n", def.wkt));
    }
    names.push_str("];\n");
    std::fs::write(out.join("crs_names.rs"), names).expect("write crs_names.rs");
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(wkt.as_bytes()).expect("compress");
    std::fs::write(out.join("crs_wkt.deflate"), z.finish().expect("compress"))
        .expect("write crs_wkt.deflate");
}
