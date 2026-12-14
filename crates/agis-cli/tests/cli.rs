//! CLI tests: the commands of stage 1 on the test data.

use serde_json::Value;
use std::process::{Command, Output};

/// `testdata/<rel>` at the workspace root.
fn path(rel: &str) -> String {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
        .to_str()
        .unwrap()
        .to_string()
}

fn agis(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agis"))
        .args(args)
        .output()
        .unwrap()
}

/// Runs a command that must succeed and returns its JSON answer.
fn json(args: &[&str]) -> Value {
    let out = agis(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("stdout is JSON")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn ops_lists_operations() {
    let ops = json(&["ops"]);
    assert!(
        ops.as_array()
            .unwrap()
            .contains(&Value::from("spatial_join"))
    );
}

#[test]
fn open_prints_layer_summary() {
    let s = json(&["open", &path("riga/apkaimes_lks92.shp")]);
    assert_eq!(s["id"], "apkaimes_lks92");
    assert_eq!(s["features"], 58);
    assert_eq!(s["format"], "shapefile");
    assert_eq!(s["crs"]["epsg"], 3059);
    assert_eq!(s["bbox"][0], 495970.0002);
    assert_eq!(s["fields"][1]["name"], "apkaime");
}

#[test]
fn inspect_prints_samples_and_stats() {
    let i = json(&["inspect", &path("riga/supermarkets_osm.csv")]);
    assert_eq!(i["features"], 163);
    assert_eq!(i["samples"].as_array().unwrap().len(), 5);
    let brand = i["field_stats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "brand")
        .expect("stats for the brand column");
    assert!(!brand["top"].as_array().unwrap().is_empty());
    // The CRS of a WKT column is assumed, and the answer says so.
    assert!(i["warnings"][0].as_str().unwrap().contains("EPSG:4326"));
}

#[test]
fn csv_columns_and_source_crs_can_be_given() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("pts.csv");
    std::fs::write(&csv, "name,E,N\na,506000,312000\n").unwrap();
    let csv = csv.to_str().unwrap();
    let s = json(&["open", csv, "--x", "E", "--y", "N", "--source-crs", "3059"]);
    assert_eq!(s["crs"]["epsg"], 3059);
    assert_eq!(s["geometry_types"]["Point"], 1);
    let out = agis(&["open", csv, "--x", "E"]);
    assert!(!out.status.success());
}

#[test]
fn export_converts_and_refuses_to_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("apk.geojson");
    let out = out.to_str().unwrap();
    let shp = path("riga/apkaimes_lks92.zip");
    let done = json(&["export", &shp, "-o", out, "--crs", "4326"]);
    assert_eq!(done["features"], 58);
    assert_eq!(done["crs"], 4326);
    assert_eq!(done["format"], "geojson");
    assert!(done["bytes"].as_u64().unwrap() > 100_000);

    let again = agis(&["export", &shp, "-o", out, "--crs", "4326"]);
    assert_eq!(again.status.code(), Some(1));
    assert!(stderr(&again).contains("--overwrite"), "{}", stderr(&again));
    json(&["export", &shp, "-o", out, "--crs", "4326", "--overwrite"]);

    // To a Shapefile, by explicit format.
    let shp_out = dir.path().join("apk_wgs.shp");
    let done = json(&["export", out, "-o", shp_out.to_str().unwrap(), "-f", "shp"]);
    assert_eq!(done["files"].as_array().unwrap().len(), 5);
    let back = json(&["open", shp_out.to_str().unwrap()]);
    assert_eq!(back["crs"]["epsg"], 4326);
}

#[test]
fn errors_say_what_to_do() {
    let out = agis(&["open", &path("riga/nope.geojson")]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("no such file"), "{}", stderr(&out));
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("x.gpkg");
    let out = agis(&[
        "export",
        &path("riga/depots_synthetic.csv"),
        "-o",
        to.to_str().unwrap(),
    ]);
    assert!(stderr(&out).contains("GeoPackage"), "{}", stderr(&out));
}

#[test]
fn later_stages_exit_with_code_2() {
    let out = agis(&["run", "pipeline.json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("stage 2"));
}

#[test]
fn input_size_limit_can_be_raised() {
    let shp = path("riga/apkaimes_lks92.shp");
    // 80 KB of Shapefile is under the default limit and over 0 MB.
    json(&["open", &shp]);
    let out = agis(&["open", &shp, "--max-mb", "0"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("--max-mb"), "{}", stderr(&out));
}
