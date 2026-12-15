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

/// Review of #27: one value that is not a number must not turn a choropleth into categories.
#[test]
fn a_stray_text_value_is_no_data_with_a_warning() {
    let mut layer = choropleth_layer();
    layer.features[0]
        .properties
        .insert("population".into(), json!("n/a"));
    let out = render(&choropleth_spec(), &[&layer]).expect("render");
    let classes = &out.info.layers[0].classes;
    assert_eq!(
        classes.len(),
        6,
        "5 numeric classes and no data: {classes:?}"
    );
    let last = classes.last().unwrap();
    assert_eq!((last.label.as_str(), last.count), ("no data", 1));
    assert!(
        out.info
            .warnings
            .iter()
            .any(|w| w.contains("1 of 58 values of `population` are not numbers")),
        "{:?}",
        out.info.warnings
    );

    // A field with no numbers at all still cannot be classified by quantile.
    for f in &mut layer.features {
        f.properties.insert("population".into(), json!("many"));
    }
    let spec = MapSpec::from_json(json!({
        "layers": [{"layer": "apkaimes_population", "color_by": "population", "method": "quantile"}],
    }))
    .unwrap();
    let err = render(&spec, &[&layer]).unwrap_err().to_string();
    assert!(err.contains("has no numeric values"), "{err}");
}

/// Review of #27: categories of fractional numbers are the exact values, never rounded together.
#[test]
fn fractional_categories_are_not_merged() {
    let mut layer = choropleth_layer();
    for (i, f) in layer.features.iter_mut().enumerate() {
        let v = if i % 2 == 0 { 1.001 } else { 1.004 };
        f.properties.insert("share".into(), json!(v));
    }
    let spec = MapSpec::from_json(json!({
        "layers": [{"layer": "apkaimes_population", "color_by": "share", "method": "categories"}],
    }))
    .unwrap();
    let out = render(&spec, &[&layer]).expect("render");
    let labels: Vec<&str> = out.info.layers[0]
        .classes
        .iter()
        .map(|c| c.label.as_str())
        .collect();
    assert_eq!(labels, ["1.001", "1.004"]);
}

/// Review of #27: the labels of the layer drawn on top are placed first.
#[test]
fn labels_of_the_top_layer_win() {
    let apkaimes = open("apkaimes_lks92.shp");
    let shops = open("supermarkets_osm.csv");
    let placed = |layers: serde_json::Value| {
        let spec = MapSpec::from_json(json!({"layers": layers, "legend": false})).unwrap();
        let ids: Vec<String> = spec.layers.iter().map(|l| l.style().layer).collect();
        let refs: Vec<&Layer> = ids
            .iter()
            .map(|id| {
                if id == "apkaimes_lks92" {
                    &apkaimes
                } else {
                    &shops
                }
            })
            .collect();
        let map = render(&spec, &refs).expect("render");
        map.info
            .layers
            .iter()
            .map(|l| (l.layer.clone(), l.labels.as_ref().unwrap().placed))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let shops_on_top = placed(json!([
        {"layer": "apkaimes_lks92", "label": "apkaime"},
        {"layer": "supermarkets_osm", "label": "brand"}
    ]));
    let shops_below = placed(json!([
        {"layer": "supermarkets_osm", "label": "brand"},
        {"layer": "apkaimes_lks92", "label": "apkaime"}
    ]));
    assert!(
        shops_on_top["supermarkets_osm"] > shops_below["supermarkets_osm"],
        "{shops_on_top:?} vs {shops_below:?}"
    );
    assert!(
        shops_on_top["apkaimes_lks92"] < shops_below["apkaimes_lks92"],
        "{shops_on_top:?} vs {shops_below:?}"
    );
}

/// Review of #27: codes stored as text ("1001") are categories unless a numeric method is asked.
#[test]
fn numeric_looking_text_is_a_category() {
    let mut layer = choropleth_layer();
    for (i, f) in layer.features.iter_mut().enumerate() {
        f.properties
            .insert("code".into(), json!(format!("{}", 1001 + i % 3)));
    }
    let map = |method: Option<&str>| {
        let mut l = json!({"layer": "apkaimes_population", "color_by": "code"});
        if let Some(m) = method {
            l["method"] = json!(m);
        }
        let spec = MapSpec::from_json(json!({"layers": [l]})).unwrap();
        render(&spec, &[&layer]).expect("render").info.layers[0]
            .classes
            .iter()
            .map(|c| c.label.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(map(None), ["1001", "1002", "1003"]);
    let equal = map(Some("equal"));
    assert_eq!(equal.len(), 5, "{equal:?}");
    assert_eq!(equal[1], "1001 – 1002");
}

/// Review of #27: characters the font lacks are reported; bad coordinates get a clear error;
/// long legend lines stay inside the legend.
#[test]
fn glyphs_coordinates_and_long_legend_lines() {
    let mut layer = choropleth_layer();
    let spec = MapSpec::from_json(json!({
        "title": "Rīga 中",
        "layers": [{"layer": "apkaimes_population", "name": "x".repeat(80), "color_by": "apkaime"}],
    }))
    .unwrap();
    let out = render(&spec, &[&layer]).expect("render");
    let w = out.info.warnings.join("\n");
    assert!(w.contains("`中` (U+4E2D)"), "{w}");
    assert!(!w.contains('ī'), "Latvian letters are in the font: {w}");
    assert!(out.svg.contains(&format!("{}…", "x".repeat(38))));
    assert!(!out.svg.contains(&"x".repeat(40)));

    use geo::MapCoordsInPlace;
    layer.features[3]
        .geometry
        .as_mut()
        .unwrap()
        .map_coords_in_place(|c| geo::coord! {x: f64::NAN, y: c.y});
    let err = render(&choropleth_spec(), &[&layer])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("feature 3 has a coordinate that is not a finite number"),
        "{err}"
    );
}
