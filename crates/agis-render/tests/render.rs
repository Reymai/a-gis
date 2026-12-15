//! Rendering tests on the real Riga data. PNG snapshots are compared on x86_64 only, see
//! `png_snapshot`.

use agis_core::Layer;
use agis_render::{MapSpec, render};
use serde_json::json;
use std::path::Path;

fn data(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/riga")
        .join(name)
}

fn open(name: &str) -> Layer {
    agis_io::open(&data(name)).expect("open")
}

/// Scenario 4: neighbourhoods coloured by population, joined from the CSV.
fn choropleth_layer() -> Layer {
    let mut apkaimes = open("apkaimes_lks92.shp");
    let pop = open("apkaimes_population.csv");
    let mut session = agis_core::Session::new();
    apkaimes.id = "apkaimes".into();
    session.insert(apkaimes);
    let mut t = pop;
    t.id = "population".into();
    session.insert(t);
    let out = agis_ops::run(
        &json!({"steps": [{"op": "join_table", "input": "apkaimes", "table": "population", "on": "apkaime", "as": "apkaimes_population"}]}),
        &mut session,
        &Default::default(),
    )
    .expect("join");
    assert_eq!(out["layers"][0]["features"], 58);
    session.remove("apkaimes_population").unwrap()
}

fn choropleth_spec() -> MapSpec {
    MapSpec::from_json(json!({
        "title": "Riga neighbourhoods by population (2026)",
        "layers": [{"layer": "apkaimes_population", "color_by": "population", "label": "apkaime", "label_size": 9}],
    }))
    .unwrap()
}

#[test]
fn renders_choropleth_deterministically() {
    let layer = choropleth_layer();
    let spec = choropleth_spec();
    let a = render(&spec, &[&layer]).expect("render");
    let b = render(&spec, &[&layer]).expect("render");
    assert_eq!(a.svg, b.svg, "same input must give byte-identical SVG");
    assert_eq!(a.png, b.png, "same input must give byte-identical PNG");
    assert_eq!(&a.png[1..4], b"PNG");
    let info = &a.info.layers[0];
    assert_eq!(info.drawn, 58);
    assert_eq!(info.classes.len(), 5);
    assert_eq!(info.classes.iter().map(|c| c.count).sum::<usize>(), 58);
    png_snapshot("s4_choropleth", a.png);
}

/// The PNG snapshot (insta), on x86_64 only. tiny-skia rasterises with SIMD code that differs
/// between x86_64 (SSE/AVX) and ARM (NEON) in the last bit of some anti-aliased pixels, so a
/// byte-for-byte snapshot holds per architecture; the determinism tests above run everywhere.
fn png_snapshot(name: &str, png: Vec<u8>) {
    if cfg!(target_arch = "x86_64") {
        insta::assert_binary_snapshot!(&format!("{name}.png"), png);
    }
}

/// Scenario 2 style: points by category over polygons, a line, framed on one layer.
#[test]
fn renders_points_lines_and_categories() {
    let apkaimes = open("apkaimes_lks92.shp");
    let river = open("daugava_ne10m.geojson");
    let shops = open("supermarkets_osm.csv");
    let spec = MapSpec::from_json(json!({
        "title": "Supermarkets by brand",
        "extent": "apkaimes_lks92",
        "layers": [
            {"layer": "apkaimes_lks92", "fill": "#f2f2f2", "stroke": "#999999"},
            {"layer": "daugava_ne10m", "stroke": "#3a7bd5", "stroke_width": 3, "name": "Daugava"},
            {"layer": "supermarkets_osm", "color_by": "brand"}
        ],
    }))
    .unwrap();
    let map = render(&spec, &[&apkaimes, &river, &shops]).expect("render");
    let shops_info = &map.info.layers[2];
    assert_eq!(shops_info.drawn, 163);
    let brands: Vec<(&str, usize)> = shops_info
        .classes
        .iter()
        .map(|c| (c.label.as_str(), c.count))
        .collect();
    assert_eq!(brands, [("Maxima", 75), ("Rimi", 68), ("Lidl", 20)]);
    // The river is reprojected from WGS84 into the map's LKS-92 and clipped to the frame.
    assert_eq!(map.info.crs, Some(3059));
    assert_eq!(map.info.layers[1].drawn, 1);
    assert!(map.svg.contains("Daugava"));
    png_snapshot("s2_points_lines", map.png);
}

#[test]
fn errors_name_the_problem() {
    let apkaimes = open("apkaimes_lks92.shp");
    let e = MapSpec::from_json(json!({"layers": [{"layer": "a", "colour": "#fff"}]}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("unknown field `colour`"), "{e}");
    let bad = |v: serde_json::Value| {
        let spec = MapSpec::from_json(v).unwrap();
        render(&spec, &[&apkaimes]).unwrap_err().to_string()
    };
    let e = bad(json!({"layers": [{"layer": "apkaimes_lks92", "fill": "blue"}]}));
    assert!(e.contains("#rrggbb"), "{e}");
    let e = bad(
        json!({"layers": [{"layer": "apkaimes_lks92", "color_by": "apkaime", "method": "quantile"}]}),
    );
    assert!(e.contains("\"method\": \"categories\""), "{e}");
    let e = bad(json!({"layers": [{"layer": "apkaimes_lks92", "palette": "blues"}]}));
    assert!(e.contains("need `color_by`"), "{e}");
    let e = bad(json!({"layers": ["apkaimes_lks92"], "width": 50}));
    assert!(e.contains("200-4000"), "{e}");
    let e = bad(json!({"layers": ["apkaimes_lks92"], "extent": "elsewhere"}));
    assert!(e.contains("not one of the map's layers"), "{e}");
}

#[test]
fn layers_without_crs_are_drawn_with_a_warning() {
    let mut l = open("depots_synthetic.csv");
    l.crs = None;
    let spec =
        MapSpec::from_json(json!({"layers": [{"layer": "depots_synthetic", "label": "depot"}]}))
            .unwrap();
    let map = render(&spec, &[&l]).expect("render");
    assert!(
        map.info.warnings[0].contains("no CRS"),
        "{:?}",
        map.info.warnings
    );
    assert_eq!(map.info.scale_bar, None);
    assert_eq!(map.info.layers[0].labels.as_ref().unwrap().placed, 3);
}

#[test]
fn text_is_escaped() {
    let l = open("depots_synthetic.csv");
    let spec =
        MapSpec::from_json(json!({"title": "<b>&</b>", "layers": ["depots_synthetic"]})).unwrap();
    let map = render(&spec, &[&l]).expect("render");
    assert!(map.svg.contains("&lt;b&gt;&amp;&lt;/b&gt;"));
}
