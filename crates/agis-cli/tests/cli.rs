//! CLI tests: the commands of stages 1 and 2 on the test data.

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
    let names: Vec<&str> = ops["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["op"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 21);
    assert!(names.contains(&"spatial_join"));
    // Small enough for an agent's context (about 2 000 tokens).
    let text = serde_json::to_string(&ops).unwrap();
    assert!(text.len() < 8_000, "{} bytes", text.len());

    let buffer = json(&["ops", "buffer"]);
    assert!(buffer["params"]["distance"].is_string());
    assert_eq!(buffer["example"]["op"], "buffer");
    let out = agis(&["ops", "bufer"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("buffer"), "{}", stderr(&out));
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
    let out = agis(&["render", "x.geojson", "-o", "map.png"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("stage 3"));
}

#[test]
fn runs_the_scenario_pipelines() {
    let answer = json(&["run", &path("pipelines/s1_delivery_zones.json")]);
    let layers = answer["layers"].as_array().unwrap();
    assert_eq!(layers[0]["id"], "address_zone");
    assert_eq!(layers[0]["features"], 3000);
    assert_eq!(layers[1]["id"], "zone_counts");
    assert_eq!(layers[1]["fields"][1]["name"], "n");

    let answer = json(&["run", &path("pipelines/s2_shop_candidates.json")]);
    let last = answer["layers"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["id"], "large_candidates");
    assert_eq!(last["crs"]["epsg"], 3059);

    let answer = json(&["run", &path("pipelines/s3_parcels_near_river.json")]);
    assert_eq!(
        answer["layers"][1]["features"], 42,
        "as many as the QGIS reference"
    );

    for p in ["s4_choropleth_data", "s5_shapefile_to_wgs84"] {
        let answer = json(&["run", &path(&format!("pipelines/{p}.json"))]);
        assert_eq!(answer["layers"][0]["features"], 58, "{p}");
    }
}

#[test]
fn run_writes_outputs_only_after_every_step() {
    let dir = tempfile::tempdir().unwrap();
    let pipeline = serde_json::json!({
        "inputs": {"shops": path("riga/competitors_synthetic.csv")},
        "steps": [
            {"op": "reproject", "input": "shops", "crs": 3059, "as": "shops_m"},
            {"op": "buffer", "input": "shops_m", "distance": 500, "as": "areas"}
        ],
        "outputs": {"areas": "areas.geojson", "shops_m": {"path": "shops.csv", "crs": 4326}}
    });
    let file = dir.path().join("p.json");
    std::fs::write(&file, pipeline.to_string()).unwrap();
    let file = file.to_str().unwrap();
    let answer = json(&["run", file]);
    assert_eq!(answer["outputs"].as_array().unwrap().len(), 2);
    assert!(dir.path().join("areas.geojson").exists());
    let back = json(&["open", dir.path().join("shops.csv").to_str().unwrap()]);
    assert_eq!(back["features"], 60);

    // Existing outputs: refused before any step runs, unless --overwrite.
    let again = agis(&["run", file]);
    assert_eq!(again.status.code(), Some(1));
    assert!(stderr(&again).contains("--overwrite"), "{}", stderr(&again));
    json(&["run", file, "--overwrite"]);

    // A failing step writes nothing.
    let bad = serde_json::json!({
        "inputs": {"shops": path("riga/competitors_synthetic.csv")},
        "steps": [{"op": "buffer", "input": "shops", "distance": 500, "as": "areas"}],
        "outputs": {"areas": "never.geojson"}
    });
    std::fs::write(dir.path().join("bad.json"), bad.to_string()).unwrap();
    let out = agis(&["run", dir.path().join("bad.json").to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(
        err.contains("step 1 (`buffer`)") && err.contains("reproject"),
        "{err}"
    );
    assert!(!dir.path().join("never.geojson").exists());

    // A failing output leaves none of the others behind.
    let half = serde_json::json!({
        "inputs": {"shops": path("riga/competitors_synthetic.csv")},
        "steps": [{"op": "bbox", "input": "shops", "as": "box"}],
        "outputs": {"box": "fine.geojson", "shops": "no_such_dir/shops.csv"}
    });
    std::fs::write(dir.path().join("half.json"), half.to_string()).unwrap();
    let out = agis(&["run", dir.path().join("half.json").to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("no_such_dir"), "{}", stderr(&out));
    assert!(!dir.path().join("fine.geojson").exists());
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("agis-tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn run_reports_bad_pipelines() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.json");
    std::fs::write(&file, "{\"steps\": [").unwrap();
    let out = agis(&["run", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("not valid JSON"), "{}", stderr(&out));
    let out = agis(&["run", "missing.json"]);
    assert_eq!(out.status.code(), Some(1));
    // Over 1 MiB, cut inside a two-byte letter: the size is the error, not the UTF-8.
    let big = format!("{{\"description\": \"{}\"}}", "ā".repeat(600_000));
    std::fs::write(&file, big).unwrap();
    let out = agis(&["run", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("at most 1024 KB"), "{}", stderr(&out));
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

/// Runs a pipeline that touches every kind of geometry work (reprojection,
/// buffers, overlays, dissolve, simplify, joins, grids) and writes rounded
/// GeoJSON. Two runs must give the same bytes, and the bytes must match the
/// digests in `testdata/determinism.json`, which CI checks on Linux, macOS
/// and Windows. After a change that is meant to alter the outputs, rewrite
/// the digests with `AGIS_UPDATE_DETERMINISM=1 cargo test -p agis-cli
/// outputs_are` and say why in the pull request.
#[test]
fn outputs_are_byte_for_byte_reproducible() {
    let pipeline = serde_json::json!({
        "inputs": {
            "shops": path("riga/competitors_synthetic.csv"),
            "apkaimes": path("riga/apkaimes_lks92.zip"),
            "addresses": path("riga/addresses_synthetic.csv"),
            "river": path("riga/daugava_ne10m.geojson")
        },
        "steps": [
            {"op": "reproject", "input": "shops", "crs": 3059, "as": "shops_m"},
            {"op": "buffer", "input": "shops_m", "distance": 750, "as": "rings"},
            {"op": "buffer", "input": "shops_m", "distance": 1000, "dissolve": true, "as": "areas"},
            {"op": "difference", "input": "apkaimes", "overlay": "areas", "as": "candidates"},
            {"op": "intersect", "input": "apkaimes", "overlay": "rings", "fields": ["brand"], "as": "pieces"},
            {"op": "union", "input": "rings", "overlay": "areas", "as": "merged"},
            {"op": "simplify", "input": "apkaimes", "tolerance": 25, "as": "simple"},
            {"op": "convex_hull", "input": "shops_m", "as": "hull"},
            {"op": "reproject", "input": "addresses", "crs": 3059, "as": "addresses_m"},
            {"op": "spatial_join", "input": "addresses_m", "join": "apkaimes", "predicate": "within", "as": "joined"},
            {"op": "nearest", "input": "addresses_m", "target": "shops_m", "k": 2, "as": "near"},
            {"op": "aggregate", "input": "apkaimes", "source": "addresses_m", "as": "counts"},
            {"op": "area", "input": "counts", "as": "counts_area"},
            {"op": "dissolve", "input": "candidates", "as": "all_candidates"},
            {"op": "reproject", "input": "river", "crs": 3059, "as": "river_m"},
            {"op": "length", "input": "river_m", "as": "river_len"},
            {"op": "grid", "extent": "apkaimes", "size": 2000, "shape": "hexagon", "clip": true, "as": "hexes"},
            {"op": "centroid", "input": "candidates", "as": "centres"}
        ],
        "outputs": {
            "pieces": "pieces.geojson",
            "merged": "merged.geojson",
            "simple": "simple.geojson",
            "hull": "hull.geojson",
            "joined": "joined.geojson",
            "near": "near.geojson",
            "counts_area": "counts_area.geojson",
            "all_candidates": "all_candidates.geojson",
            "river_len": {"path": "river_len.geojson", "crs": 4326},
            "hexes": "hexes.geojson",
            "centres": "centres.geojson"
        }
    });
    let run = || {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.json");
        std::fs::write(&file, pipeline.to_string()).unwrap();
        json(&["run", file.to_str().unwrap()]);
        let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.file_name() != "p.json")
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (name, std::fs::read(e.path()).unwrap())
            })
            .collect();
        files.sort();
        files
    };
    let first = run();
    assert_eq!(first.len(), 11);
    let second = run();
    for ((name, a), (_, b)) in first.iter().zip(&second) {
        assert!(a == b, "{name} differs between two runs");
    }
    let digests: serde_json::Map<String, Value> = first
        .iter()
        .map(|(name, bytes)| (name.clone(), Value::from(fnv1a(bytes))))
        .collect();
    let expected = path("determinism.json");
    if std::env::var_os("AGIS_UPDATE_DETERMINISM").is_some() {
        let text = serde_json::to_string_pretty(&digests).unwrap() + "\n";
        std::fs::write(&expected, text).unwrap();
    }
    let committed: serde_json::Map<String, Value> =
        serde_json::from_slice(&std::fs::read(&expected).unwrap()).unwrap();
    let differ: Vec<&String> = digests
        .keys()
        .filter(|k| committed.get(*k) != digests.get(*k))
        .collect();
    assert!(
        differ.is_empty() && committed.len() == digests.len(),
        "outputs differ from testdata/determinism.json: {differ:?}"
    );
}

/// 64-bit FNV-1a as hex: enough to notice a changed byte, with no dependency.
fn fnv1a(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}
