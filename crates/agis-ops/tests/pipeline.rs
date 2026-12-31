//! Pipelines: the catalog examples, sessions, error texts and limits.

use agis_core::geo_types::{Geometry, MultiPolygon, Point, polygon};
use agis_core::{Crs, Feature, Layer, Session, geom};
use agis_ops::{Limits, RunOptions};
use geo::orient::{Direction, Orient};
use serde_json::{Map, Value, json};

fn path(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

fn open(rel: &str, id: &str) -> Layer {
    let mut l = agis_io::open(&path(rel)).unwrap();
    l.id = id.into();
    l
}

fn lks(rel: &str, id: &str) -> Layer {
    agis_io::reproject(&open(rel, id), Crs::LKS92).unwrap()
}

/// The layers the examples of the catalog use (see `agis_ops::CATALOG_INPUTS`).
fn example_session() -> Session {
    let mut s = Session::new();
    let addresses = open("riga/addresses_vzd.csv", "addresses_wgs84");
    let table: Vec<Feature> = addresses
        .features
        .iter()
        .map(|f| {
            let Some(Geometry::Point(p)) = &f.geometry else {
                panic!()
            };
            let mut properties = f.properties.clone();
            properties.insert("lon".into(), json!(p.x()));
            properties.insert("lat".into(), json!(p.y()));
            Feature {
                geometry: None,
                properties,
            }
        })
        .collect();
    s.insert(Layer {
        id: "addresses_table".into(),
        crs: None,
        features: table,
    });
    s.insert(
        agis_io::reproject(&addresses, Crs::LKS92)
            .map(|mut l| {
                l.id = "addresses".into();
                l
            })
            .unwrap(),
    );
    s.insert(addresses);
    s.insert(open("riga/apkaimes_lks92.shp", "apkaimes"));
    s.insert(lks("riga/delivery_zones_synthetic.geojson", "zones"));
    s.insert(lks("riga/supermarkets_osm.csv", "shops"));
    s.insert(lks("riga/daugava_ne10m.geojson", "river"));
    s.insert(open("riga/apkaimes_population.csv", "indicator"));
    s
}

fn run(s: &mut Session, pipeline: Value) -> agis_core::Result<Value> {
    agis_ops::run(&pipeline, s, &RunOptions::default())
}

fn err(s: &mut Session, pipeline: Value) -> String {
    run(s, pipeline).unwrap_err().to_string()
}

fn step(op: Value) -> Value {
    json!({"steps": [op]})
}

#[test]
fn every_catalog_example_runs() {
    let mut s = example_session();
    let steps: Vec<Value> = agis_ops::CATALOG
        .iter()
        .map(|d| serde_json::from_str(d.example).unwrap())
        .collect();
    // In catalog order: `buffer` makes the `shop_areas` that later examples use.
    let answer = run(&mut s, json!({"steps": steps})).unwrap_or_else(|e| panic!("{e}"));
    let layers = answer["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 22);
    for (l, d) in layers.iter().zip(agis_ops::CATALOG) {
        assert_eq!(l["op"], d.name);
        assert!(
            l["features"].as_u64().unwrap() > 0,
            "{}: empty result",
            d.name
        );
        // Each example is also described on its own.
        let doc = agis_ops::describe(d.name).unwrap();
        assert!(
            serde_json::to_string(&doc).unwrap().len() < 4_000,
            "{}",
            d.name
        );
    }
    // Spot checks of what the examples computed.
    let by_id = |id: &str| s.get(id).unwrap();
    assert_eq!(by_id("riga").features.len(), 1);
    assert_eq!(by_id("address_zone").features.len(), 3000);
    assert_eq!(by_id("nearest_shops").features.len(), 6000, "k = 2");
    assert_eq!(
        by_id("zone_counts").features[0].properties["n"]
            .as_u64()
            .map(|n| n > 0),
        Some(true)
    );
    assert_eq!(by_id("addresses_points").crs, Some(Crs::WGS84));
    assert!(by_id("hexes").features.len() > 100);
    let answer_text = serde_json::to_string(&answer).unwrap();
    // The answer describes every layer without carrying any of them.
    assert!(answer_text.len() < 40_000, "{} bytes", answer_text.len());
}

#[test]
fn steps_use_session_layers_and_never_overwrite_them() {
    let mut s = example_session();
    let answer = run(
        &mut s,
        json!({"steps": [
            {"op": "buffer", "input": "shops", "distance": 100, "as": "zones"},
            {"op": "area", "input": "zones"}
        ]}),
    )
    .unwrap();
    // `zones` was taken: the new layer gets another id, and the next step uses the new one.
    assert_eq!(answer["layers"][0]["id"], "zones_2");
    assert_eq!(answer["layers"][1]["id"], "zones_area");
    assert_eq!(s.get("zones_area").unwrap().features.len(), 163);
    assert_eq!(
        s.get("zones").unwrap().features.len(),
        3,
        "the session's zones are untouched"
    );
}

#[test]
fn errors_say_what_is_wrong_and_how_to_fix_it() {
    let mut s = example_session();
    let cases: Vec<(Value, &[&str])> = vec![
        (
            step(json!({"op": "bufer", "input": "shops"})),
            &["unknown operation `bufer`", "did you mean buffer"],
        ),
        (
            step(json!({"op": "buffer", "input": "shops", "distnace": 5})),
            &[
                "step 1 (`buffer`)",
                "unknown field `distnace`",
                "agis ops buffer",
            ],
        ),
        (
            step(json!({"op": "buffer", "input": "shops"})),
            &["missing field `distance`"],
        ),
        (
            step(json!({"op": "buffer", "input": "addresses_wgs84", "distance": 6e6})),
            &["at most 5000000 m", "degrees"],
        ),
        (
            step(json!({"op": "buffer", "input": "shop", "distance": 100})),
            &["no layer `shop`", "shops"],
        ),
        (
            step(json!({"op": "buffer", "input": "shops", "distance": 100, "as": "Shop Areas"})),
            &["shop_areas"],
        ),
        (
            step(json!({"op": "buffer", "input": "shops", "distance": 1, "segments": 0})),
            &["`segments`", "1 to 90"],
        ),
        (
            step(json!({"op": "buffer", "input": "shops", "distance": f64::MAX})),
            &["`distance` must be"],
        ),
        (
            json!({"steps": [
            {"op": "centroid", "input": "apkaimes", "as": "c"},
            {"op": "centroid", "input": "apkaimes", "as": "c"}]}),
            &["`c` is already used"],
        ),
        (
            step(json!({"op": "filter", "input": "apkaimes", "where": "Apkaime = 'Avoti'"})),
            &["no field `Apkaime`", "did you mean `apkaime`"],
        ),
        (
            step(json!({"op": "filter", "input": "apkaimes", "where": "apkaime = Avoti"})),
            &["no field `Avoti`", "single quotes"],
        ),
        (
            step(
                json!({"op": "spatial_join", "input": "addresses", "join": "zones", "predicate": "within_distance"}),
            ),
            &["needs `distance`"],
        ),
        (
            step(
                json!({"op": "spatial_join", "input": "addresses", "join": "zones", "predicate": "near"}),
            ),
            &["unknown variant `near`", "within_distance"],
        ),
        (
            step(json!({"op": "nearest", "input": "addresses", "target": "shops", "k": 1000})),
            &["`k` must be from 1 to 100"],
        ),
        (
            step(json!({"op": "join_table", "input": "apkaimes", "table": "indicator"})),
            &["`on`", "left_on"],
        ),
        (
            step(
                json!({"op": "join_table", "input": "apkaimes", "table": "indicator", "on": "name"}),
            ),
            &["no field `name`", "apkaime"],
        ),
        (
            step(
                json!({"op": "aggregate", "input": "zones", "source": "addresses", "stats": [{"fn": "sum"}]}),
            ),
            &["needs a `field`"],
        ),
        (
            step(json!({"op": "aggregate", "input": "zones"})),
            &["`source`", "`by`"],
        ),
        (
            step(json!({"op": "intersect", "input": "apkaimes", "overlay": "shops"})),
            &["must have polygons", "buffer"],
        ),
        (
            step(json!({"op": "dissolve", "input": "apkaimes", "by": "district"})),
            &["no field `district`"],
        ),
        (
            step(json!({"op": "points_from_table", "input": "addresses_table", "x": "lon"})),
            &["`x` and `y`"],
        ),
        (
            step(json!({"op": "grid", "extent": "apkaimes", "size": 1})),
            &["more than 1000000", "at least"],
        ),
        (
            step(json!({"op": "grid", "extent": [0, 0, 10, 10], "size": 1})),
            &["give `crs`"],
        ),
        (
            step(json!({"op": "reproject", "input": "shops", "crs": 99999})),
            &["99999", "65535"],
        ),
        (
            json!({"steps": [{"input": "shops"}]}),
            &["has no `op`", "buffer"],
        ),
        (json!({"step": []}), &["unknown key `step`"]),
        (json!({"steps": []}), &["nothing to do"]),
        (
            json!({"inputs": {"a": "a.csv"}, "steps": [{"op": "bbox", "input": "a"}]}),
            &["not available here", "`open`"],
        ),
    ];
    for (pipeline, needles) in cases {
        let e = err(&mut s, pipeline.clone());
        for n in needles {
            assert!(e.contains(n), "{pipeline}\n  error: {e}\n  missing: {n}");
        }
    }
}

#[test]
fn limits_stop_runaway_steps() {
    let mut s = example_session();
    let opts = RunOptions {
        limits: Limits { max_features: 100 },
        ..Default::default()
    };
    let e = agis_ops::run(
        &json!({"steps": [{"op": "nearest", "input": "addresses", "target": "shops", "k": 5}]}),
        &mut s,
        &opts,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("more than the limit of 100"), "{e}");
    let many: Vec<Value> = (0..101)
        .map(|i| json!({"op": "bbox", "input": "shops", "as": format!("b{i}")}))
        .collect();
    let e = err(&mut s, json!({"steps": many}));
    assert!(e.contains("more than 100"), "{e}");
    let long = "a = 1 OR ".repeat(2000) + "a = 1";
    let e = err(
        &mut s,
        step(json!({"op": "filter", "input": "shops", "where": long})),
    );
    assert!(e.contains("longer than"), "{e}");
}

#[test]
fn warnings_explain_dropped_and_renamed_data() {
    let mut s = example_session();
    let answer = run(
        &mut s,
        json!({"steps": [
            {"op": "spatial_join", "input": "zones", "join": "apkaimes", "as": "zones_apk"},
            {"op": "join_table", "input": "apkaimes", "table": "indicator", "on": "apkaime",
             "fields": ["population"], "keep_unmatched": false, "as": "apk_value"},
            {"op": "intersect", "input": "zones", "overlay": "zones", "as": "self"}
        ]}),
    )
    .unwrap();
    let w = |i: usize| answer["layers"][i]["warnings"].to_string();
    // Each zone covers several neighbourhoods: only the first is kept, and the answer says so.
    assert!(
        w(0).contains("more than one") && w(0).contains("how"),
        "{}",
        w(0)
    );
    // Joining a layer with itself renames the copied fields instead of losing them.
    assert!(w(2).contains("depot_2"), "{}", w(2));
    let fields = s.get("self").unwrap().features[0].properties.clone();
    assert!(fields.contains_key("depot") && fields.contains_key("depot_2"));
}

#[test]
fn invalid_polygons_are_reported_and_still_processed() {
    let mut s = Session::new();
    // A bow-tie: the ring crosses itself.
    let bow = polygon![(x: 0., y: 0.), (x: 10., y: 10.), (x: 10., y: 0.), (x: 0., y: 10.), (x: 0., y: 0.)];
    let square = polygon![(x: 2., y: -5.), (x: 8., y: -5.), (x: 8., y: 15.), (x: 2., y: 15.)];
    let layer = |id: &str, g| Layer {
        id: id.into(),
        crs: Some(Crs::LKS92),
        features: vec![Feature {
            geometry: Some(Geometry::Polygon(g)),
            properties: Map::new(),
        }],
    };
    s.insert(layer("bow", bow));
    s.insert(layer("square", square));
    let answer = run(
        &mut s,
        json!({"steps": [
            {"op": "intersect", "input": "bow", "overlay": "square", "as": "ix"},
            {"op": "difference", "input": "bow", "overlay": "square", "as": "diff"},
            {"op": "dissolve", "input": "bow", "as": "fixed"},
            {"op": "area", "input": "fixed", "as": "fixed_area"}
        ]}),
    )
    .unwrap();
    let w = answer["layers"][0]["warnings"].to_string();
    assert!(
        w.contains("invalid polygons") && w.contains("repaired"),
        "{w}"
    );
    // The square (x from 2 to 8) cuts both lobes of the bow-tie: 9 m² from each. Without the
    // repair, one lobe would be lost.
    use geo::Area;
    let ix = s.get("ix").unwrap().features[0]
        .geometry
        .as_ref()
        .unwrap()
        .clone();
    assert_eq!(agis_core::geom::type_name(&ix), "MultiPolygon");
    assert!(
        (ix.unsigned_area() - 18.0).abs() < 1e-9,
        "{}",
        ix.unsigned_area()
    );
    // The union of a bow-tie with nothing is its two valid triangles: 2 × 25 m².
    let area = s.get("fixed_area").unwrap().features[0].properties["area_m2"]
        .as_f64()
        .unwrap();
    assert!((area - 50.0).abs() < 1e-9, "{area}");
    use geo::Validation;
    assert!(
        s.get("fixed").unwrap().features[0]
            .geometry
            .as_ref()
            .unwrap()
            .is_valid()
    );
}

#[test]
fn real_polygons_are_valid() {
    use geo::Validation;
    for rel in [
        "riga/apkaimes_lks92.shp",
        "stress/ne10m_countries_nordic_baltic.geojson",
    ] {
        let l = agis_io::open(&path(rel)).unwrap();
        let invalid = l
            .features
            .iter()
            .filter(|f| !f.geometry.as_ref().unwrap().is_valid())
            .count();
        assert_eq!(invalid, 0, "{rel}");
    }
}

#[test]
fn geographic_layers_get_geodesic_measures() {
    let mut s = Session::new();
    // One degree of longitude by one of latitude at the equator: about 12 308 km².
    s.insert(Layer {
        id: "cell".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::Polygon(
                polygon![(x: 0., y: 0.), (x: 1., y: 0.), (x: 1., y: 1.), (x: 0., y: 1.)],
            )),
            properties: Map::new(),
        }],
    });
    s.insert(Layer {
        id: "pt".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::Point(Point::new(0.5, 0.5))),
            properties: Map::new(),
        }],
    });
    let answer = run(
        &mut s,
        step(json!({"op": "area", "input": "cell", "as": "a"})),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["warnings"]
            .to_string()
            .contains("ellipsoid")
    );
    let a = s.get("a").unwrap().features[0].properties["area_m2"]
        .as_f64()
        .unwrap();
    assert!((a / 1e6 - 12_308.8).abs() < 1.0, "{a}");
}

#[test]
fn a_failed_pipeline_leaves_the_session_as_it_was() {
    let mut s = example_session();
    let before: Vec<String> = s.ids().map(String::from).collect();
    let e = err(
        &mut s,
        json!({"steps": [
            {"op": "buffer", "input": "shops", "distance": 100, "as": "rings"},
            {"op": "area", "input": "rings", "as": "rings_area"},
            {"op": "filter", "input": "rings_area", "where": "nope > 1"}
        ]}),
    );
    assert!(e.contains("step 3"), "{e}");
    let after: Vec<String> = s.ids().map(String::from).collect();
    assert_eq!(before, after);
}

#[test]
fn an_empty_result_still_works_with_the_next_step() {
    let mut s = example_session();
    let answer = run(
        &mut s,
        json!({"steps": [
            {"op": "filter", "input": "shops", "where": "brand = 'nobody'", "as": "none"},
            {"op": "filter", "input": "none", "where": "brand = 'x'", "as": "still_none"},
            {"op": "spatial_join", "input": "zones", "join": "none", "fields": ["brand"], "as": "z"}
        ]}),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["warnings"]
            .to_string()
            .contains("no feature of `shops` matches"),
        "{answer}"
    );
    assert_eq!(answer["layers"][1]["features"], 0);
    assert!(
        answer["layers"][1]["warnings"].to_string().contains(
            "layer `none` has no features; any field names given for it were not checked"
        ),
        "{answer}"
    );
    assert_eq!(answer["layers"][2]["features"], 3);
}

#[test]
fn a_number_used_as_a_condition_is_reported() {
    let mut s = example_session();
    let answer = run(
        &mut s,
        json!({"steps": [
            {"op": "area", "input": "zones", "as": "za"},
            {"op": "filter", "input": "za", "where": "area_m2", "as": "f"}
        ]}),
    )
    .unwrap();
    assert_eq!(answer["layers"][1]["features"], 0);
    let w = answer["layers"][1]["warnings"].to_string();
    assert!(
        w.contains("3 feature(s) were left out") && w.contains("`area_m2`"),
        "{w}"
    );
}

#[test]
fn two_outputs_to_one_file_are_refused_before_any_step() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = example_session();
    let opts = RunOptions {
        files: Some(agis_ops::FileAccess {
            base_dir: dir.path().to_path_buf(),
            read: Default::default(),
            write: Default::default(),
        }),
        ..Default::default()
    };
    for outputs in [
        json!({"shops": "a.geojson", "zones": "A.geojson"}),
        json!({"shops": "a.shp", "zones": {"path": "a.dbf", "format": "shapefile"}}),
    ] {
        let pipeline = json!({"steps": [{"op": "bbox", "input": "shops"}], "outputs": outputs});
        let e = agis_ops::run(&pipeline, &mut s, &opts)
            .unwrap_err()
            .to_string();
        assert!(e.contains("write the same file"), "{e}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn row_limits_apply_while_matching() {
    let mut s = example_session();
    let opts = RunOptions {
        limits: Limits { max_features: 1000 },
        ..Default::default()
    };
    let e = agis_ops::run(
        &json!({"steps": [{"op": "spatial_join", "input": "addresses", "join": "zones",
                           "predicate": "within_distance", "distance": 100000, "how": "all"}]}),
        &mut s,
        &opts,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("more than the limit of 1000"), "{e}");
}

fn total(s: &Session, id: &str, field: &str) -> f64 {
    s.get(id)
        .unwrap()
        .features
        .iter()
        .map(|f| f.properties[field].as_f64().unwrap())
        .sum()
}

#[test]
fn geodesic_area_does_not_depend_on_ring_orientation() {
    let mut s = Session::new();
    // A clockwise exterior with a counter-clockwise hole, as Shapefiles store them.
    let cw = polygon!(
        exterior: [(x: 0., y: 0.), (x: 0., y: 1.), (x: 1., y: 1.), (x: 1., y: 0.)],
        interiors: [[(x: 0.25, y: 0.25), (x: 0.75, y: 0.25), (x: 0.75, y: 0.75), (x: 0.25, y: 0.75)]],
    );
    s.insert(Layer {
        id: "cw".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::Polygon(cw)),
            properties: Map::new(),
        }],
    });
    run(
        &mut s,
        step(json!({"op": "area", "input": "cw", "as": "a"})),
    )
    .unwrap();
    // 12 308.8 km² for the cell less about a quarter of it for the hole.
    let a = total(&s, "a", "area_m2") / 1e6;
    assert!((a - 12_308.8 * 0.75).abs() < 5.0, "{a}");
}

#[test]
fn riga_neighbourhoods_have_one_area_in_every_crs() {
    // The Shapefile has clockwise rings; in degrees they used to measure as the Earth
    // minus the polygon.
    let mut s = Session::new();
    s.insert(open("riga/apkaimes_lks92.shp", "lks"));
    for (id, code) in [("wgs", 4326), ("merc", 3857)] {
        let mut l =
            agis_io::reproject(&open("riga/apkaimes_lks92.shp", id), Crs::epsg(code)).unwrap();
        l.id = id.into();
        s.insert(l);
    }
    let mut areas = vec![];
    for id in ["lks", "wgs", "merc"] {
        let answer = run(
            &mut s,
            step(json!({"op": "area", "input": id, "as": format!("{id}_a")})),
        )
        .unwrap();
        if id == "merc" {
            assert!(
                answer["layers"][0]["warnings"]
                    .to_string()
                    .contains("Mercator"),
                "{answer}"
            );
        }
        areas.push(total(&s, &format!("{id}_a"), "area_m2"));
    }
    // About 304 km²; the planar LKS-92 area and the geodesic one differ by under 0.1 %.
    assert!((areas[0] / 1e6 - 303.75).abs() < 0.1, "{areas:?}");
    for a in &areas[1..] {
        assert!((a / areas[0] - 1.0).abs() < 1e-3, "{areas:?}");
    }
    // The Mercator answer keeps the Mercator geometries.
    assert_eq!(s.get("merc_a").unwrap().crs, Some(Crs::epsg(3857)));
}

#[test]
fn mercator_lengths_are_ground_metres() {
    let mut s = example_session();
    let mut merc = agis_io::reproject(s.get("river").unwrap(), Crs::epsg(3857)).unwrap();
    merc.id = "river_merc".into();
    s.insert(merc);
    for id in ["river", "river_merc"] {
        run(
            &mut s,
            step(json!({"op": "length", "input": id, "as": format!("{id}_len")})),
        )
        .unwrap();
    }
    let (lks, merc) = (
        total(&s, "river_len", "length_m"),
        total(&s, "river_merc_len", "length_m"),
    );
    assert!((merc / lks - 1.0).abs() < 1e-3, "{lks} {merc}");
}

#[test]
fn buffer_and_distance_refuse_mercator_metres() {
    let mut s = example_session();
    for id in ["shops", "river"] {
        let mut l = agis_io::reproject(s.get(id).unwrap(), Crs::epsg(3857)).unwrap();
        l.id = format!("{id}_merc");
        s.insert(l);
    }
    let e = err(
        &mut s,
        step(json!({"op": "buffer", "input": "shops_merc", "distance": 100, "as": "b"})),
    );
    assert!(e.contains("Mercator") && e.contains("reproject"), "{e}");
    for op in [
        json!({"op": "distance", "input": "shops_merc", "target": "river_merc", "as": "d"}),
        json!({"op": "nearest", "input": "shops_merc", "target": "river_merc", "as": "n"}),
        json!({"op": "spatial_join", "input": "shops_merc", "join": "river_merc", "predicate": "within_distance", "distance": 100, "as": "j"}),
    ] {
        let e = err(&mut s, step(op));
        assert!(e.contains("Mercator"), "{e}");
    }
}

#[test]
fn points_from_table_checks_the_crs_against_the_numbers() {
    let mut s = example_session();
    // lon/lat in degrees declared as LKS-92 metres.
    let e = err(
        &mut s,
        step(
            json!({"op": "points_from_table", "input": "addresses_table", "x": "lon", "y": "lat", "crs": 3059, "as": "p"}),
        ),
    );
    assert!(e.contains("pass 4326"), "{e}");
    // A projected CRS A-GIS has no area for gets a warning.
    let answer = run(
        &mut s,
        step(json!({"op": "points_from_table", "input": "addresses_table", "x": "lon", "y": "lat", "crs": 32635, "as": "p"})),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["warnings"]
            .to_string()
            .contains("look like longitude/latitude"),
        "{answer}"
    );
}

#[test]
fn a_clockwise_multipolygon_measures_each_part() {
    use agis_core::geo_types::MultiPolygon;
    let mut s = Session::new();
    let cw =
        |x: f64| polygon![(x: x, y: 0.), (x: x, y: 1.), (x: x + 1., y: 1.), (x: x + 1., y: 0.)];
    s.insert(Layer {
        id: "two".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::MultiPolygon(MultiPolygon(vec![cw(0.), cw(10.)]))),
            properties: Map::new(),
        }],
    });
    run(
        &mut s,
        step(json!({"op": "area", "input": "two", "as": "a"})),
    )
    .unwrap();
    let a = total(&s, "a", "area_m2") / 1e6;
    assert!((a - 2.0 * 12_308.8).abs() < 2.0, "{a}");
}

#[test]
fn mercator_layers_outside_latvia_get_a_utm_suggestion() {
    let mut s = Session::new();
    let berlin = Layer {
        id: "berlin".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::Point(Point::new(13.4, 52.5))),
            properties: Map::new(),
        }],
    };
    let mut merc = agis_io::reproject(&berlin, Crs::epsg(3857)).unwrap();
    merc.id = "berlin".into();
    s.insert(merc);
    let e = err(
        &mut s,
        step(json!({"op": "buffer", "input": "berlin", "distance": 100, "as": "b"})),
    );
    assert!(e.contains("32633") && !e.contains("3059"), "{e}");
}

#[test]
fn grid_and_simplify_warn_about_mercator_units() {
    let mut s = example_session();
    let mut merc = agis_io::reproject(s.get("apkaimes").unwrap(), Crs::epsg(3857)).unwrap();
    merc.id = "merc".into();
    s.insert(merc);
    let answer = run(
        &mut s,
        step(json!({"op": "simplify", "input": "merc", "tolerance": 10, "as": "m"})),
    )
    .unwrap();
    let w = answer["layers"][0]["warnings"].to_string();
    assert!(
        w.contains("Mercator") && w.contains("about 5 on the ground"),
        "{w}"
    );
    let answer = run(
        &mut s,
        step(json!({"op": "grid", "extent": "merc", "size": 1000, "as": "g"})),
    )
    .unwrap();
    let w = answer["layers"][0]["warnings"].to_string();
    assert!(w.contains("Mercator") && w.contains("`size` 1000"), "{w}");
}

#[test]
fn a_mercator_polygon_with_a_hole_measures_on_the_ellipsoid() {
    let mut s = Session::new();
    // A 0.1° cell at Riga with a hole of a quarter of it, both rings counter-clockwise.
    let cell = polygon!(
        exterior: [(x: 24.0, y: 56.9), (x: 24.1, y: 56.9), (x: 24.1, y: 57.0), (x: 24.0, y: 57.0)],
        interiors: [[(x: 24.025, y: 56.925), (x: 24.075, y: 56.925), (x: 24.075, y: 56.975), (x: 24.025, y: 56.975)]],
    );
    let wgs = Layer {
        id: "wgs".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::Polygon(cell)),
            properties: Map::new(),
        }],
    };
    let mut merc = agis_io::reproject(&wgs, Crs::epsg(3857)).unwrap();
    merc.id = "merc".into();
    s.insert(wgs);
    s.insert(merc);
    run(
        &mut s,
        step(json!({"op": "area", "input": "wgs", "as": "a"})),
    )
    .unwrap();
    run(
        &mut s,
        step(json!({"op": "area", "input": "merc", "as": "b"})),
    )
    .unwrap();
    let (a, b) = (total(&s, "a", "area_m2"), total(&s, "b", "area_m2"));
    // About 67.4 km² for the cell, three quarters of it with the hole.
    assert!((a / 1e6 - 50.5).abs() < 1.0, "{a}");
    assert!((b / a - 1.0).abs() < 1e-6, "{a} {b}");
}

#[test]
fn an_area_over_half_the_earth_is_flagged() {
    let mut s = Session::new();
    // A box around Fiji written across the antimeridian: 179 → −179.
    s.insert(Layer {
        id: "fiji".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::Polygon(
                polygon![(x: 179., y: -18.), (x: -179., y: -18.), (x: -179., y: -17.), (x: 179., y: -17.)],
            )),
            properties: Map::new(),
        }],
    });
    let answer = run(
        &mut s,
        step(json!({"op": "area", "input": "fiji", "as": "a"})),
    )
    .unwrap();
    let w = answer["layers"][0]["warnings"].to_string();
    assert!(w.contains("antimeridian"), "{w}");
}

#[test]
fn a_few_bad_rows_do_not_condemn_the_table() {
    let mut s = Session::new();
    let rows = [(506_000.0, 312_000.0), (507_000.0, 313_000.0), (0.0, 0.0)];
    s.insert(Layer {
        id: "t".into(),
        crs: None,
        features: rows
            .iter()
            .map(|(x, y)| Feature {
                geometry: None,
                properties: json!({"x": x, "y": y}).as_object().unwrap().clone(),
            })
            .collect(),
    });
    let answer = run(
        &mut s,
        step(json!({"op": "points_from_table", "input": "t", "x": "x", "y": "y", "crs": 3059, "as": "p"})),
    )
    .unwrap();
    let w = answer["layers"][0]["warnings"].to_string();
    assert!(w.contains("exactly 0,0 (rows 3)"), "{w}");
    assert_eq!(s.get("p").unwrap().crs, Some(Crs::LKS92));
}

#[test]
fn a_grid_box_must_fit_its_crs() {
    let mut s = Session::new();
    let e = err(
        &mut s,
        step(
            json!({"op": "grid", "extent": [24.0, 56.9, 24.3, 57.1], "crs": 3059, "size": 1000, "as": "g"}),
        ),
    );
    assert!(e.contains("pass 4326"), "{e}");
}

#[test]
fn reproject_reports_its_transformation() {
    let mut s = example_session();
    let answer = run(
        &mut s,
        step(json!({"op": "reproject", "input": "apkaimes", "crs": 4326, "as": "w"})),
    )
    .unwrap();
    let t = &answer["layers"][0]["transformation"];
    assert_eq!(t["method"], "null datum shift", "{answer}");
    assert_eq!(t["accuracy_m"], 1.0, "{answer}");
    let answer = run(
        &mut s,
        step(json!({"op": "reproject", "input": "w", "crs": 3857, "as": "m"})),
    )
    .unwrap();
    assert_eq!(
        answer["layers"][0]["transformation"]["method"],
        "projection only"
    );
}

#[test]
fn mixing_lks_92_and_lks_2020_is_never_silent() {
    let mut s = example_session();
    let mut zones = s.get("zones").unwrap().clone();
    zones.id = "zones_2020".into();
    zones.crs = Some(Crs::epsg(10306));
    s.insert(zones);
    let answer = run(
        &mut s,
        step(json!({"op": "spatial_join", "input": "addresses", "join": "zones_2020", "predicate": "within", "fields": ["depot"], "as": "j"})),
    )
    .unwrap();
    let w = answer["layers"][0]["warnings"].to_string();
    assert!(
        w.contains("reprojected") && w.contains("0.07–0.15 m"),
        "{w}"
    );
    let aligned = &answer["layers"][0]["aligned"][0];
    assert_eq!(aligned["layer"], "zones_2020", "{answer}");
    assert_eq!(aligned["transformation"]["accuracy_m"], 0.15, "{answer}");
}

#[test]
fn measures_say_how_they_were_made_and_how_exact_they_are() {
    let mut s = example_session();
    let answer = run(
        &mut s,
        step(json!({"op": "area", "input": "apkaimes", "as": "grid"})),
    )
    .unwrap();
    let m = &answer["layers"][0]["measure"];
    assert!(
        m["method"].as_str().unwrap().starts_with("planar"),
        "{answer}"
    );
    assert!(m["accuracy"].as_str().unwrap().contains("input geometries"));
    assert!(
        answer["engine"]["crs"]
            .as_str()
            .unwrap()
            .contains("proj4rs"),
        "{answer}"
    );
    let answer = run(
        &mut s,
        step(json!({"op": "area", "input": "apkaimes", "geodesic": true, "as": "ground"})),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["measure"]["method"]
            .as_str()
            .unwrap()
            .starts_with("geodesic")
    );
    // Grid area in LKS-92 is 0.08 % below the ground area at Riga.
    let (grid, ground) = (total(&s, "grid", "area_m2"), total(&s, "ground", "area_m2"));
    assert!(
        (ground / grid - 1.0 - 0.0008).abs() < 0.0001,
        "{grid} {ground}"
    );
    assert_eq!(s.get("ground").unwrap().crs, Some(Crs::LKS92));
    let answer = run(
        &mut s,
        step(json!({"op": "distance", "input": "shops", "target": "river", "as": "d"})),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["measure"]["method"].is_string(),
        "{answer}"
    );
}

fn holes(s: &Session, id: &str) -> usize {
    s.get(id)
        .unwrap()
        .features
        .iter()
        .map(|f| match f.geometry.as_ref().unwrap() {
            Geometry::Polygon(p) => p.interiors().len(),
            Geometry::MultiPolygon(m) => m.0.iter().map(|p| p.interiors().len()).sum(),
            _ => 0,
        })
        .sum()
}

#[test]
fn simplify_keeps_shared_borders_shared() {
    use geo::Validation;
    let mut s = example_session();
    let answer = run(
        &mut s,
        json!({"steps": [
            {"op": "simplify", "input": "apkaimes", "tolerance": 50, "as": "simple"},
            {"op": "area", "input": "simple", "as": "simple_area"},
            {"op": "dissolve", "input": "simple", "as": "simple_all"},
            {"op": "area", "input": "simple_all", "as": "simple_all_area"},
            {"op": "dissolve", "input": "apkaimes", "as": "all"}
        ]}),
    )
    .unwrap();
    assert_eq!(answer["layers"][0]["coverage"], true, "{answer}");
    let before: usize = s
        .get("apkaimes")
        .unwrap()
        .features
        .iter()
        .map(|f| geom::vertex_count(f.geometry.as_ref().unwrap()))
        .sum();
    let after: usize = s
        .get("simple")
        .unwrap()
        .features
        .iter()
        .map(|f| geom::vertex_count(f.geometry.as_ref().unwrap()))
        .sum();
    assert!(after * 2 < before, "{before} → {after}");
    for f in &s.get("simple").unwrap().features {
        assert!(f.geometry.as_ref().unwrap().is_valid());
    }
    // No overlaps: the parts add up to their union. No gaps: the union has no new holes.
    let parts = total(&s, "simple_area", "area_m2");
    let union = total(&s, "simple_all_area", "area_m2");
    assert!((parts / union - 1.0).abs() < 1e-9, "{parts} {union}");
    assert_eq!(holes(&s, "simple_all"), holes(&s, "all"));

    // Without coverage, the neighbours drift apart, and the answer says so.
    let answer = run(
        &mut s,
        step(json!({"op": "simplify", "input": "apkaimes", "tolerance": 50, "coverage": false, "as": "apart"})),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["warnings"]
            .to_string()
            .contains("drift apart"),
        "{answer}"
    );
}

#[test]
fn planar_measures_name_the_scale_of_their_own_projection() {
    let mut s = example_session();
    let mut utm = agis_io::reproject(s.get("apkaimes").unwrap(), Crs::epsg(32635)).unwrap();
    utm.id = "utm".into();
    s.insert(utm);
    let answer = run(
        &mut s,
        step(json!({"op": "length", "input": "utm", "as": "l"})),
    )
    .unwrap();
    let m = answer["layers"][0]["measure"]["method"].as_str().unwrap();
    assert!(m.contains("UTM") && !m.contains("Riga"), "{m}");
    let answer = run(
        &mut s,
        step(json!({"op": "length", "input": "apkaimes", "geodesic": true, "as": "lg"})),
    )
    .unwrap();
    let m = &answer["layers"][0]["measure"];
    assert!(
        m["method"].as_str().unwrap().starts_with("geodesic"),
        "{answer}"
    );
    assert_eq!(
        m["transformation"]["method"], "null datum shift",
        "{answer}"
    );
}

#[test]
fn overlays_report_slivers() {
    let mut s = Session::new();
    let sq = |x0: f64, x1: f64| Feature {
        geometry: Some(Geometry::Polygon(
            polygon![(x: x0, y: 0.), (x: x1, y: 0.), (x: x1, y: 100.), (x: x0, y: 100.)],
        )),
        properties: Map::new(),
    };
    // Two squares whose shared border is off by 0.1 m: their intersection is a sliver.
    s.insert(Layer {
        id: "a".into(),
        crs: Some(Crs::LKS92),
        features: vec![sq(500_000., 500_100.)],
    });
    s.insert(Layer {
        id: "b".into(),
        crs: Some(Crs::LKS92),
        features: vec![sq(500_099.9, 500_200.)],
    });
    let answer = run(
        &mut s,
        step(json!({"op": "intersect", "input": "a", "overlay": "b", "as": "i"})),
    )
    .unwrap();
    let l = &answer["layers"][0];
    assert_eq!(l["slivers"]["pieces"], 1, "{answer}");
    assert!(l["warnings"].to_string().contains("sliver"), "{answer}");
    assert_eq!(s.get("i").unwrap().features.len(), 1, "slivers are kept");
}

#[test]
fn a_shapefile_and_a_csv_of_one_name_are_refused_up_front() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = example_session();
    let opts = RunOptions {
        files: Some(agis_ops::FileAccess {
            base_dir: dir.path().to_path_buf(),
            read: Default::default(),
            write: Default::default(),
        }),
        ..Default::default()
    };
    let e = agis_ops::run(
        &json!({"outputs": {"apkaimes": "x.shp", "shops": "x.csv"}, "steps": [{"op": "bbox", "input": "shops"}]}),
        &mut s,
        &opts,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("x.prj"), "{e}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// The rings of one polygon, in local coordinates; the first is the exterior.
type Rings = Vec<Vec<(f64, f64)>>;

/// A layer of polygons in LKS-92, given as rings of local coordinates (metres from a point in
/// Riga): each feature is a list of polygons.
fn coverage_layer(id: &str, features: Vec<Vec<Rings>>) -> Layer {
    use agis_core::geo_types::{LineString, MultiPolygon, Polygon};
    let ring = |r: &Vec<(f64, f64)>| {
        LineString::from(
            r.iter()
                .map(|(x, y)| (506_000.0 + x, 312_000.0 + y))
                .collect::<Vec<_>>(),
        )
    };
    let features = features
        .into_iter()
        .map(|parts| {
            let polys: Vec<Polygon<f64>> = parts
                .iter()
                .map(|rs| Polygon::new(ring(&rs[0]), rs[1..].iter().map(ring).collect()))
                .collect();
            let geometry = if polys.len() == 1 {
                Geometry::Polygon(polys.into_iter().next().unwrap())
            } else {
                Geometry::MultiPolygon(MultiPolygon(polys))
            };
            Feature {
                geometry: Some(geometry),
                properties: Map::new(),
            }
        })
        .collect();
    Layer {
        id: id.into(),
        crs: Some(Crs::LKS92),
        features,
    }
}

/// Simplifies `id` as a coverage and checks that the parts still tile their union: no overlaps
/// (the areas add up) and no gaps (no new holes). Returns the answer.
fn simplify_coverage(s: &mut Session, id: &str, tolerance: f64) -> Value {
    use geo::Validation;
    let answer = run(
        s,
        json!({"steps": [
            {"op": "simplify", "input": id, "tolerance": tolerance, "coverage": true, "as": "c_simple"},
            {"op": "area", "input": "c_simple", "as": "c_area"},
            {"op": "dissolve", "input": "c_simple", "as": "c_all"},
            {"op": "area", "input": "c_all", "as": "c_all_area"},
            {"op": "dissolve", "input": id, "as": "c_before"}
        ]}),
    )
    .unwrap();
    assert_eq!(answer["layers"][0]["coverage"], true, "{answer}");
    for f in &s.get("c_simple").unwrap().features {
        let g = f.geometry.as_ref().unwrap();
        assert!(geom::vertex_count(g) == 0 || g.is_valid(), "{g:?}");
    }
    let parts = total(s, "c_area", "area_m2");
    let union = total(s, "c_all_area", "area_m2");
    assert!((parts - union).abs() < 1e-6, "overlap: {parts} vs {union}");
    assert_eq!(holes(s, "c_all"), holes(s, "c_before"), "gap");
    answer
}

#[test]
fn a_tiny_ring_survives_a_large_tolerance() {
    // A 1 m square touching a 10 m one at a corner, at a tolerance of 5 m: its ring (one arc,
    // from the corner back to it) keeps at least a triangle, and the coverage still tiles.
    let big = vec![vec![(0., 0.), (10., 0.), (10., 10.), (0., 10.), (0., 0.)]];
    let small = vec![vec![
        (10., 10.),
        (11., 10.),
        (11., 11.),
        (10., 11.),
        (10., 10.),
    ]];
    let mut s = Session::new();
    s.insert(coverage_layer("c", vec![vec![big], vec![small]]));
    simplify_coverage(&mut s, "c", 5.0);
    let out = &s.get("c_simple").unwrap().features;
    assert!(geom::vertex_count(out[1].geometry.as_ref().unwrap()) >= 4);
    // One shared corner is not a coverage: auto mode stays off.
    let answer = run(
        &mut s,
        step(json!({"op": "simplify", "input": "c", "tolerance": 5, "as": "auto"})),
    )
    .unwrap();
    assert!(answer["layers"][0].get("coverage").is_none(), "{answer}");
}

#[test]
fn coverages_with_holes_islands_multipolygons_and_empties() {
    // A: a square with a hole; B: the island filling the hole; C: two squares on A's right
    // edge, as one multipolygon; D: an empty polygon. Borders have 0.2 m wiggles to remove.
    let a = vec![
        vec![
            (0., 0.),
            (5., 0.2),
            (10., 0.),
            (10., 2.),
            (10., 8.),
            (10., 10.),
            (5., 9.8),
            (0., 10.),
            (0., 0.),
        ],
        vec![(4., 4.), (5., 4.2), (6., 4.), (6., 6.), (4., 6.), (4., 4.)],
    ];
    let b = vec![vec![
        (4., 4.),
        (5., 4.2),
        (6., 4.),
        (6., 6.),
        (4., 6.),
        (4., 4.),
    ]];
    let c = vec![
        vec![vec![(10., 0.), (12., 0.), (12., 2.), (10., 2.), (10., 0.)]],
        vec![vec![
            (10., 8.),
            (12., 8.),
            (12., 10.),
            (10., 10.),
            (10., 8.),
        ]],
    ];
    let mut s = Session::new();
    let mut layer = coverage_layer("c", vec![vec![a], vec![b], c]);
    layer.features.push(Feature {
        geometry: Some(Geometry::Polygon(agis_core::geo_types::Polygon::new(
            agis_core::geo_types::LineString(vec![]),
            vec![],
        ))),
        properties: Map::new(),
    });
    s.insert(layer);
    let answer = simplify_coverage(&mut s, "c", 0.5);
    let w = answer["layers"][0]["warnings"].to_string();
    assert!(!w.contains("collapse"), "{w}");
    let out = &s.get("c_simple").unwrap().features;
    // The wiggles are gone on both sides of the hole.
    assert_eq!(geom::vertex_count(out[1].geometry.as_ref().unwrap()), 5);
    assert!(matches!(out[2].geometry, Some(Geometry::MultiPolygon(_))));
}

#[test]
fn coverage_simplification_needs_polygons_and_says_what_it_ignores() {
    let mut s = example_session();
    let e = run(
        &mut s,
        step(json!({"op": "simplify", "input": "shops", "tolerance": 5, "coverage": true, "as": "x"})),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("polygons only"), "{e}");
    let answer = run(
        &mut s,
        step(json!({"op": "simplify", "input": "apkaimes", "tolerance": 5, "preserve_topology": false, "as": "y"})),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["warnings"]
            .to_string()
            .contains("preserve_topology"),
        "{answer}"
    );
}

#[test]
fn long_narrow_features_are_not_slivers_but_thin_gaps_are() {
    let mut s = Session::new();
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        vec![vec![vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]]]
    };
    // A 12 m × 1 km road, and a park of 1 km² with 81 holes, cut out of a big square.
    let mut park = vec![vec![
        (0., 2000.),
        (1000., 2000.),
        (1000., 3000.),
        (0., 3000.),
        (0., 2000.),
    ]];
    for i in 0..9 {
        for j in 0..9 {
            let (x, y) = (60. + 100. * i as f64, 2060. + 100. * j as f64);
            park.push(vec![
                (x, y),
                (x, y + 40.),
                (x + 40., y + 40.),
                (x + 40., y),
                (x, y),
            ]);
        }
    }
    s.insert(coverage_layer(
        "things",
        vec![rect(0., 0., 1000., 12.), vec![park]],
    ));
    s.insert(coverage_layer("all", vec![rect(-10., -10., 2000., 4000.)]));
    let answer = run(
        &mut s,
        step(json!({"op": "intersect", "input": "things", "overlay": "all", "as": "i"})),
    )
    .unwrap();
    assert!(answer["layers"][0].get("slivers").is_none(), "{answer}");

    // Two squares 0.1 m apart, bridged above and below: dissolved, the gap is a thin hole.
    s.insert(coverage_layer(
        "gap",
        vec![
            rect(0., 0., 100., 100.),
            rect(100.1, 0., 200., 100.),
            rect(0., 100., 200., 110.),
            rect(0., -10., 200., 0.),
        ],
    ));
    let answer = run(
        &mut s,
        step(json!({"op": "dissolve", "input": "gap", "as": "d"})),
    )
    .unwrap();
    let l = &answer["layers"][0];
    assert_eq!(l["slivers"]["holes"], 1, "{answer}");
    let w = l["warnings"].to_string();
    assert!(
        w.contains("sliver hole") && w.contains("check whether"),
        "{w}"
    );
}

/// Addresses per zone, by the zone's name.
fn addresses_by_zone(s: &mut Session, points: &str, zones: &str) -> Vec<(String, usize)> {
    let joined = format!("in_{zones}_{points}");
    run(
        s,
        step(
            json!({"op": "spatial_join", "input": points, "join": zones, "predicate": "within", "fields": ["depot"], "as": joined}),
        ),
    )
    .unwrap();
    let mut n = std::collections::BTreeMap::new();
    for f in &s.get(&joined).unwrap().features {
        *n.entry(f.properties["depot"].as_str().unwrap_or("none").to_string())
            .or_insert(0) += 1;
    }
    n.into_iter().collect()
}

#[test]
fn reprojecting_zones_keeps_their_long_borders_in_place() {
    // An address 1.3 m inside a border of several kilometres: the border must not jump over it.
    let mut s = example_session();
    s.insert(open("riga/delivery_zones_synthetic.geojson", "zones_wgs84"));
    let expected = addresses_by_zone(&mut s, "addresses_wgs84", "zones_wgs84");
    let answer = run(
        &mut s,
        step(json!({"op": "reproject", "input": "zones_wgs84", "crs": 3059, "as": "zones_m"})),
    )
    .unwrap();
    let edges = &answer["layers"][0]["edges"];
    assert!(edges["added_vertices"].as_u64().unwrap() > 0, "{answer}");
    let shift = edges["max_shift_m"].as_f64().unwrap();
    assert!((5.0..7.0).contains(&shift), "{answer}");
    assert_eq!(addresses_by_zone(&mut s, "addresses", "zones_m"), expected);
    // The same when a step aligns the zones itself.
    assert_eq!(
        addresses_by_zone(&mut s, "addresses", "zones_wgs84"),
        expected
    );

    let answer = run(
        &mut s,
        step(json!({"op": "aggregate", "input": "addresses", "source": "zones_wgs84", "as": "n"})),
    )
    .unwrap();
    assert_eq!(&answer["layers"][0]["aligned"][0]["edges"], edges);

    let answer = run(
        &mut s,
        step(
            json!({"op": "reproject", "input": "zones_wgs84", "crs": 3059, "densify": false, "as": "zones_v"}),
        ),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["warnings"]
            .to_string()
            .contains("only vertices"),
        "{answer}"
    );
    assert_ne!(addresses_by_zone(&mut s, "addresses", "zones_v"), expected);
}

#[test]
fn edges_that_stay_off_are_a_warning() {
    let mut s = Session::new();
    for (id, line) in [
        ("diagonal", vec![(-85.0, -85.0), (85.0, 85.0)]),
        ("jump", vec![(179.0, 10.0), (-179.0, 12.0)]),
    ] {
        s.insert(Layer {
            id: id.into(),
            crs: Some(Crs::WGS84),
            features: vec![Feature {
                geometry: Some(Geometry::LineString(line.into())),
                properties: Map::new(),
            }],
        });
    }
    for (id, text) in [("diagonal", "still up to"), ("jump", "antimeridian")] {
        let answer = run(
            &mut s,
            step(json!({"op": "reproject", "input": id, "crs": 3857, "as": "m"})),
        )
        .unwrap();
        let w = answer["layers"][0]["warnings"].to_string();
        assert!(w.contains(text), "{id}: {answer}");
    }
}

/// Review of #59: the check for numbers in text walked the leading nulls again for each value.
#[test]
fn sorting_text_after_many_nulls_is_fast() {
    let n = 100_000;
    let rows = (0..n)
        .map(|i| match i < n / 2 {
            true => json!({"code": null}),
            false => json!({"code": format!("{i:06}")}),
        })
        .collect();
    let mut s = Session::new();
    s.insert(table("t", rows));
    let start = std::time::Instant::now();
    let step = json!({"op": "sort", "input": "t", "by": "code", "show": "code"});
    let a = run(&mut s, json!({"steps": [step]})).unwrap();
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    assert_eq!(a["layers"][0]["rows"][0]["code"], "050000");
    assert_eq!(a["layers"][0]["rows_not_shown"], n - 20);
}

#[test]
fn a_statistic_can_be_just_its_name() {
    let mut s = example_session();
    let mut stats = |v: Value| {
        let step = json!({"op": "aggregate", "input": "zones", "source": "addresses", "stats": v});
        run(&mut s, json!({"steps": [step]})).map(|a| a["layers"][0]["fields"].clone())
    };
    assert_eq!(
        stats(json!(["count"])).unwrap(),
        stats(json!([{"fn": "count"}])).unwrap()
    );
    let e = stats(json!(["median"])).unwrap_err().to_string();
    assert!(e.contains("unknown variant `median`"), "{e}");
}

/// Features without geometry, one per object.
fn table(id: &str, rows: Value) -> Layer {
    Layer {
        id: id.into(),
        crs: None,
        features: rows
            .as_array()
            .unwrap()
            .iter()
            .map(|r| Feature {
                geometry: None,
                properties: r.as_object().unwrap().clone(),
            })
            .collect(),
    }
}

#[test]
fn sort_orders_features_and_keeps_the_first() {
    let mut s = Session::new();
    s.insert(table(
        "t",
        json!([
            {"id": 1, "a": "x", "n": 2},
            {"id": 2, "a": "y", "n": 10.5},
            {"id": 3, "a": "x", "n": null},
            {"id": 4, "a": "y", "n": -3},
            {"id": 5, "a": "x", "n": 10},
            {"id": 6, "n": 2.0}
        ]),
    ));
    let mut sorted = |params: Value| {
        let mut step = json!({"op": "sort", "input": "t", "as": "r"});
        step.as_object_mut()
            .unwrap()
            .extend(params.as_object().unwrap().clone());
        let answer = run(&mut s, json!({"steps": [step]})).unwrap_or_else(|e| panic!("{e}"));
        let layer = &answer["layers"][0];
        let id = layer["id"].as_str().unwrap();
        let ids: Vec<i64> = s
            .get(id)
            .unwrap()
            .features
            .iter()
            .map(|f| f.properties["id"].as_i64().unwrap())
            .collect();
        (ids, layer.clone())
    };
    // Equal values (2 and 2.0) keep their order in both directions; nulls stay last.
    let (ids, up) = sorted(json!({"by": "n"}));
    assert_eq!(ids, [4, 1, 6, 5, 2, 3]);
    assert!(
        up["warnings"][0]
            .as_str()
            .unwrap()
            .starts_with("1 feature(s) have no `n`"),
        "{up}"
    );
    assert_eq!(
        sorted(json!({"by": "n", "descending": true})).0,
        [2, 5, 1, 6, 4, 3]
    );
    // An order of its own for one field; a missing field counts as null.
    assert_eq!(
        sorted(json!({"by": ["a", {"field": "n", "descending": true}]})).0,
        [5, 1, 3, 2, 4, 6]
    );
    // `limit` that cuts between equals says so, and `show` gives the values.
    let (ids, top) = sorted(json!({"by": "n", "limit": 2, "show": ["id", "n"]}));
    assert_eq!(ids, [4, 1]);
    assert_eq!(top["rows"], json!([{"id": 4, "n": -3}, {"id": 1, "n": 2}]));
    assert!(top.to_string().contains("1 more feature(s) have the same"));
    assert!(top.get("rows_not_shown").is_none(), "{top}");
    let (ids, all) = sorted(json!({"by": "id", "limit": 100}));
    assert_eq!(ids.len(), 6);
    assert!(all.get("warnings").is_none(), "{all}");
}

#[test]
fn sort_warns_about_text_and_explains_errors() {
    let mut s = Session::new();
    s.insert(table(
        "t",
        json!([
            {"n": "9", "code": "010", "minus": "-1", "comma": "9,5", "m": 1},
            {"n": "10", "code": "009", "minus": "-2", "comma": "10,5", "m": "a"}
        ]),
    ));
    let mut answer = |by: Value, limit: Value| {
        let step = json!({"op": "sort", "input": "t", "by": by, "limit": limit});
        run(&mut s, json!({"steps": [step]})).map(|a| a["layers"][0]["warnings"].to_string())
    };
    let w = |a: agis_core::Result<String>| a.unwrap();
    assert!(w(answer(json!("n"), json!(null))).contains("written as text"));
    assert_eq!(w(answer(json!("code"), json!(null))), "null");
    assert!(w(answer(json!("minus"), json!(null))).contains("\\\"-1\\\" comes before \\\"-2\\\""));
    assert!(w(answer(json!("comma"), json!(null))).contains("written as text"));
    let down = json!({"field": "minus", "descending": true});
    assert!(w(answer(down, json!(null))).contains("\\\"-1\\\" comes after \\\"-2\\\""));
    let down = json!({"field": "m", "descending": true});
    assert!(w(answer(down, json!(null))).contains("numbers come after text"));
    assert!(w(answer(json!("m"), json!(null))).contains("numbers come before text"));
    for (by, limit, expected) in [
        (json!("N"), json!(null), "has no field `N`"),
        (json!([]), json!(null), "`by` must be a field name"),
        (
            json!({"field": "n", "order": "desc"}),
            json!(null),
            "`by` must be a field name",
        ),
        (json!("n"), json!(0), "at least 1"),
    ] {
        let e = answer(by, limit).unwrap_err().to_string();
        assert!(e.contains(expected), "{e}");
    }
}

#[test]
fn degrees_and_metres_give_the_same_answers() {
    // On the ground against the plane of LKS-92, whose scale is off by up to 0.04 % at Riga.
    let mut s = example_session();
    s.insert(open("riga/supermarkets_osm.csv", "shops_wgs84"));
    // The river again, with its long edges kept in place.
    let river = open("riga/daugava_ne10m.geojson", "river_wgs84");
    let (mut dense, _) = agis_io::reproject_edges(&river, Crs::LKS92, true).unwrap();
    dense.id = "river_dense".into();
    s.insert(dense);
    s.insert(river.clone());
    s.insert(Layer {
        id: "river_dense_wgs84".into(),
        ..river
    });
    let mut both = |op: Value| -> [Layer; 2] {
        ["", "_wgs84"].map(|suffix| {
            let mut op = op.clone();
            for k in ["input", "join", "target"] {
                if let Some(v) = op.get(k).and_then(Value::as_str) {
                    op[k] = json!(format!("{v}{suffix}"));
                }
            }
            let answer = run(&mut s, step(op)).unwrap();
            let answer = &answer["layers"][0];
            if !suffix.is_empty() {
                let method = answer["measure"]["method"].as_str().unwrap();
                assert!(method.contains("geodesic, in metres"), "{answer}");
            }
            s.get(answer["id"].as_str().unwrap()).unwrap().clone()
        })
    };
    let close = |a: &Layer, b: &Layer, field: &str| {
        for (f, g) in a.features.iter().zip(&b.features) {
            let (x, y) = (
                f.properties[field].as_f64().unwrap(),
                g.properties[field].as_f64().unwrap(),
            );
            assert!((x - y).abs() <= 6e-4 * x + 0.2, "{field}: {x} vs {y}");
        }
    };
    let [a, b] = both(json!({"op": "distance", "input": "shops", "target": "river_dense"}));
    close(&a, &b, "distance_m");
    let [a, b] = both(
        json!({"op": "nearest", "input": "addresses", "target": "shops", "k": 2, "fields": []}),
    );
    assert_eq!(a.features.len(), b.features.len());
    close(&a, &b, "nearest_distance");
    let [a, b] = both(
        json!({"op": "spatial_join", "input": "addresses", "join": "shops", "predicate": "within_distance", "distance": 500, "how": "all", "fields": ["brand"], "keep_unmatched": false}),
    );
    let (n, m) = (a.features.len(), b.features.len());
    assert!(n > 100 && n.abs_diff(m) * 200 <= n, "{n} vs {m}");
    let [a, b] =
        both(json!({"op": "buffer", "input": "shops", "distance": 1000, "dissolve": true}));
    s.insert(Layer {
        id: "a".into(),
        ..a
    });
    s.insert(Layer {
        id: "b".into(),
        ..b
    });
    let mut areas = ["a", "b"].map(|id| {
        run(
            &mut s,
            step(json!({"op": "area", "input": id, "geodesic": true, "field": "m2", "as": format!("{id}_area")})),
        )
        .unwrap();
        s.get(&format!("{id}_area")).unwrap().features[0].properties["m2"]
            .as_f64()
            .unwrap()
    });
    areas.sort_by(f64::total_cmp);
    assert!(areas[1] / areas[0] < 1.002, "{areas:?}");
}

#[test]
fn an_edge_round_the_world_is_a_warning_when_measuring() {
    let mut s = Session::new();
    s.insert(Layer {
        id: "jump".into(),
        crs: Some(Crs::WGS84),
        features: vec![Feature {
            geometry: Some(Geometry::LineString(
                vec![(179.0, 10.0), (-179.0, 12.0)].into(),
            )),
            properties: Map::new(),
        }],
    });
    let answer = run(
        &mut s,
        step(json!({"op": "buffer", "input": "jump", "distance": 1000})),
    )
    .unwrap();
    assert!(
        answer["layers"][0]["warnings"]
            .to_string()
            .contains("antimeridian"),
        "{answer}"
    );
}

/// Review of #58: coordinates that are no degrees are refused before anything is measured, in
/// either layer; and edges round the world are reported for either layer.
#[test]
fn measuring_in_degrees_checks_both_layers() {
    let line = |a: (f64, f64), b: (f64, f64)| Geometry::LineString(vec![a, b].into());
    let mut s = Session::new();
    let mut add = |id: &str, crs: u32, g: Geometry<f64>| {
        s.insert(Layer {
            id: id.into(),
            crs: Some(Crs::epsg(crs)),
            features: vec![Feature {
                geometry: Some(g),
                properties: Map::new(),
            }],
        });
    };
    add("point", 4326, Geometry::Point(Point::new(0.0, 10.0)));
    add("lost", 4326, line((24.1, 56.9), (241_052.0, 56.9)));
    add("nan", 4326, line((24.1, 56.9), (f64::NAN, 56.9)));
    add("round", 4326, line((179.0, 10.0), (-179.0, 12.0)));
    add("grads", 4807, Geometry::Point(Point::new(1.0, 50.0)));
    for (step, expected) in [
        (
            json!({"op": "buffer", "input": "lost", "distance": 10}),
            "241052",
        ),
        (
            json!({"op": "distance", "input": "point", "target": "lost"}),
            "feature 0 of `lost`",
        ),
        (
            json!({"op": "nearest", "input": "nan", "target": "point"}),
            "NaN",
        ),
        (
            json!({"op": "buffer", "input": "grads", "distance": 10}),
            "grads",
        ),
    ] {
        let e = err(&mut s, json!({"steps": [step]}));
        assert!(e.contains(expected), "{e}");
    }
    let a = run(
        &mut s,
        json!({"steps": [{"op": "distance", "input": "point", "target": "round"}]}),
    )
    .unwrap();
    let w = a["layers"][0]["warnings"].to_string();
    assert!(w.contains("feature(s) of `round` have an edge"), "{w}");
}

/// The union used to drop, without a word, every polygon wound unlike the first one: 8.6 of
/// 152.3 km² here, where `difference` leaves neighbourhoods without shops as the Shapefile has
/// them (clockwise) and turns the others round.
#[test]
fn dissolve_keeps_polygons_wound_either_way() {
    let mut s = example_session();
    run(
        &mut s,
        json!({"steps": [
            {"op": "buffer", "input": "shops", "distance": 1000, "dissolve": true, "as": "near"},
            {"op": "difference", "input": "apkaimes", "overlay": "near", "as": "far"},
            {"op": "area", "input": "far", "as": "parts"},
            {"op": "dissolve", "input": "far", "as": "d"},
            {"op": "area", "input": "d", "as": "dissolved"},
            {"op": "union", "input": "far", "as": "u"},
            {"op": "area", "input": "u", "as": "united"},
        ]}),
    )
    .unwrap();
    let parts = total(&s, "parts", "area_m2");
    assert!((parts - 152.285e6).abs() < 0.01e6, "{parts}");
    for id in ["dissolved", "united"] {
        let whole = total(&s, id, "area_m2");
        assert!((whole - parts).abs() < 10.0, "{id}: {whole}, parts {parts}");
    }
}

/// `geo` already orients what it buffers; this guards the dissolve after it.
#[test]
fn buffers_keep_polygons_wound_either_way() {
    let square = |x: f64, ccw: bool| {
        let p = polygon![(x: x, y: 0.0), (x: x + 100.0, y: 0.0), (x: x + 100.0, y: 100.0), (x: x, y: 100.0)];
        let direction = if ccw {
            Direction::Default
        } else {
            Direction::Reversed
        };
        p.orient(direction)
    };
    let (a, b) = (square(500_000.0, true), square(500_500.0, false));
    let feature = |g: Geometry<f64>| Feature {
        geometry: Some(g),
        properties: Map::new(),
    };
    for (id, geometries) in [
        (
            "multi",
            vec![Geometry::from(MultiPolygon(vec![a.clone(), b.clone()]))],
        ),
        (
            "multi_reversed",
            vec![Geometry::from(MultiPolygon(vec![b.clone(), a.clone()]))],
        ),
        ("features", vec![a.clone().into(), b.clone().into()]),
    ] {
        let mut s = Session::new();
        s.insert(Layer {
            id: id.into(),
            crs: Some(Crs::LKS92),
            features: geometries.into_iter().map(feature).collect(),
        });
        run(
            &mut s,
            json!({"steps": [
                {"op": "buffer", "input": id, "distance": 10, "dissolve": true, "as": "b"},
                {"op": "area", "input": "b", "as": "out"},
            ]}),
        )
        .unwrap();
        let area = total(&s, "out", "area_m2");
        // Two squares of 100 m, each with a 10 m margin and rounded corners.
        assert!((area - 2.0 * 14_312.0).abs() < 10.0, "{id}: {area}");
    }
}

/// `difference`, `clip` and a zero buffer merge the overlay with the same union.
#[test]
fn masks_may_mix_winding_orders() {
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| polygon![(x: x0, y: y0), (x: x1, y: y0), (x: x1, y: y1), (x: x0, y: y1)];
    let layer = |id: &str, polygons: Vec<geo::Polygon<f64>>| Layer {
        id: id.into(),
        crs: Some(Crs::LKS92),
        features: polygons
            .into_iter()
            .map(|p| Feature {
                geometry: Some(p.into()),
                properties: Map::new(),
            })
            .collect(),
    };
    let (x, y) = (500_000.0, 300_000.0);
    let mut s = Session::new();
    s.insert(layer("base", vec![rect(x, y, x + 1000.0, y + 1000.0)]));
    // Together 1000 x 600 m, overlapping by 200 m.
    let left = rect(x, y, x + 600.0, y + 600.0);
    let right = rect(x + 400.0, y, x + 1000.0, y + 600.0).orient(Direction::Reversed);
    s.insert(layer("mask", vec![left, right]));
    // A hole of 10 x 10 m wound like the exterior.
    let holed = geo::Polygon::new(
        rect(x, y, x + 100.0, y + 100.0).exterior().clone(),
        vec![
            rect(x + 40.0, y + 40.0, x + 50.0, y + 50.0)
                .exterior()
                .clone(),
        ],
    );
    s.insert(layer("holed", vec![holed]));
    for (mut step, expected) in [
        (
            json!({"op": "difference", "input": "base", "overlay": "mask"}),
            400_000.0,
        ),
        (
            json!({"op": "clip", "input": "base", "mask": "mask"}),
            600_000.0,
        ),
        (
            json!({"op": "buffer", "input": "mask", "distance": 0, "dissolve": true}),
            600_000.0,
        ),
        (json!({"op": "dissolve", "input": "holed"}), 9_900.0),
    ] {
        let op = step["op"].as_str().unwrap().to_owned();
        let (result, out) = (format!("{op}_r"), format!("{op}_area"));
        step["as"] = json!(result);
        run(
            &mut s,
            json!({"steps": [step, {"op": "area", "input": result, "as": out}]}),
        )
        .unwrap();
        let area = total(&s, &out, "area_m2");
        assert!((area - expected).abs() < 0.01, "{step}: {area}");
    }
}

fn overlay_layer(id: &str, geometries: Vec<Geometry<f64>>) -> Layer {
    Layer {
        id: id.into(),
        crs: Some(Crs::WGS84),
        features: geometries
            .into_iter()
            .map(|g| Feature {
                geometry: Some(g),
                properties: Map::new(),
            })
            .collect(),
    }
}

/// A street on the edge of a city, from the data of Los Angeles. The box of a far district meets
/// it as well; a union with that district rounded the edge away from under the street.
#[test]
fn a_line_on_the_edge_of_a_mask_is_inside() {
    use geo::{Euclidean, Length};
    let street = vec![
        (-118.6593632, 34.2360828),
        (-118.6593386, 34.2360012),
        (-118.6715, 34.241578),
    ];
    let near = polygon![(x: -118.6593632, y: 34.2360828), (x: -118.6593386, y: 34.2360012), (x: -118.659227, y: 34.2358587)];
    let far = polygon![(x: -118.168262, y: 34.124302), (x: -118.6052369, y: 34.2778315), (x: -118.6612282, y: 34.1894584)];
    let mut s = Session::new();
    s.insert(overlay_layer(
        "street",
        vec![Geometry::LineString(street.into())],
    ));
    s.insert(overlay_layer("mask", vec![far.into(), near.into()]));
    run(
        &mut s,
        json!({"steps": [{"op": "clip", "input": "street", "mask": "mask", "as": "r"}]}),
    )
    .unwrap();
    let Some(Geometry::LineString(l)) = &s.get("r").unwrap().features[0].geometry else {
        panic!("expected one line");
    };
    let edge = (0.0000246_f64).hypot(0.0000816);
    assert!((Euclidean.length(l) - edge).abs() < 1e-9, "{l:?}");
}

/// A point on the border between two polygons is in both, and one part stands alone.
#[test]
fn clip_keeps_points_on_borders_and_unwraps_one_part() {
    let rect = |x0: f64, x1: f64| polygon![(x: x0, y: 0.1), (x: x1, y: 0.1), (x: x1, y: 0.7), (x: x0, y: 0.7)];
    let mut s = Session::new();
    s.insert(overlay_layer(
        "mask",
        vec![rect(0.1, 0.3).into(), rect(0.3, 0.9).into()],
    ));
    s.insert(overlay_layer(
        "points",
        vec![
            Point::new(0.3, 0.1).into(),
            Point::new(0.3, 0.7).into(),
            Point::new(0.3, 0.4).into(),
        ],
    ));
    let inside = polygon![(x: 0.5, y: 0.2), (x: 0.6, y: 0.2), (x: 0.6, y: 0.3)];
    s.insert(overlay_layer(
        "one",
        vec![MultiPolygon(vec![inside]).into()],
    ));
    run(
        &mut s,
        json!({"steps": [
            {"op": "clip", "input": "points", "mask": "mask", "as": "p"},
            {"op": "clip", "input": "one", "mask": "mask", "as": "q"},
        ]}),
    )
    .unwrap();
    assert_eq!(s.get("p").unwrap().features.len(), 3);
    assert!(matches!(
        s.get("q").unwrap().features[0].geometry,
        Some(Geometry::Polygon(_))
    ));
}

/// Such a mask would have a wrong inside, and the overlay of `geo` panics on it.
#[test]
fn overlays_refuse_coordinates_that_are_not_finite() {
    for bad in [f64::NAN, f64::INFINITY] {
        let ring = (0..60)
            .map(|i| {
                let a = f64::from(i) / 60.0 * std::f64::consts::TAU;
                (if i == 2 { bad } else { 24.0 + a.cos() }, 56.0 + a.sin())
            })
            .collect::<Vec<_>>();
        let circle = geo::Polygon::new(ring.into(), vec![]);
        let line = geo::LineString::from(vec![(24.0, 55.74), (24.3, 55.76)]);
        let mut s = Session::new();
        s.insert(overlay_layer("line", vec![line.into()]));
        s.insert(overlay_layer(
            "good",
            vec![polygon![(x: 24.0, y: 55.0), (x: 25.0, y: 55.0), (x: 25.0, y: 56.0)].into()],
        ));
        s.insert(overlay_layer("circle", vec![circle.into()]));
        for step in [
            json!({"op": "clip", "input": "line", "mask": "circle", "as": "r"}),
            json!({"op": "intersect", "input": "line", "overlay": "circle", "as": "r"}),
            json!({"op": "difference", "input": "line", "overlay": "circle", "as": "r"}),
            json!({"op": "difference", "input": "circle", "overlay": "good", "as": "r"}),
            json!({"op": "union", "input": "good", "overlay": "circle", "as": "r"}),
            json!({"op": "union", "input": "circle", "as": "r"}),
        ] {
            let e = run(&mut s, json!({ "steps": [step] }))
                .unwrap_err()
                .to_string();
            assert!(
                e.contains("feature 0 of `circle`") && e.contains("NaN or infinite"),
                "{step}: {e}"
            );
        }
    }
}

/// The first edge of the line is the lower edge of the first polygon. A union with the second
/// one rounded that edge away from under the line.
#[test]
fn a_line_along_one_of_several_near_polygons_is_whole() {
    use geo::{Euclidean, Length};
    let line: Vec<(f64, f64)> = vec![
        (24.0322056, 55.9984635),
        (24.0376543, 56.0003076),
        (24.0649375, 56.035966),
    ];
    let edge = (line[1].0 - line[0].0).hypot(line[1].1 - line[0].1);
    let mask = [
        polygon![(x: 24.0322056, y: 55.9984635), (x: 24.0376543, y: 56.0003076), (x: 24.0412394, y: 56.0102846), (x: 24.0289512, y: 56.0122228)],
        polygon![(x: 24.0281464, y: 56.0204051), (x: 24.0418868, y: 56.0202417), (x: 24.042783, y: 56.0306191), (x: 24.0284317, y: 56.0328052)],
    ];
    let line = geo::LineString::from(line);
    let length = Euclidean.length(&line);
    // Wound alike or not.
    for turned in [mask[1].clone(), mask[1].orient(Direction::Reversed)] {
        let mut s = Session::new();
        s.insert(overlay_layer("line", vec![line.clone().into()]));
        s.insert(overlay_layer(
            "mask",
            vec![mask[0].clone().into(), turned.into()],
        ));
        run(
            &mut s,
            json!({"steps": [
                {"op": "clip", "input": "line", "mask": "mask", "as": "in"},
                {"op": "difference", "input": "line", "overlay": "mask", "as": "out"},
            ]}),
        )
        .unwrap();
        let of = |id: &str| match &s.get(id).unwrap().features[0].geometry {
            Some(Geometry::LineString(l)) => Euclidean.length(l),
            g => panic!("expected one line, got {g:?}"),
        };
        assert!((of("in") - edge).abs() < 1e-8, "{}", of("in"));
        assert!((of("out") - (length - edge)).abs() < 1e-8, "{}", of("out"));
    }
}

/// Edges were counted over the whole multipolygon, so two overlapping parts cancelled out.
#[test]
fn a_point_in_two_overlapping_parts_is_joined() {
    let square = |a: f64, b: f64| polygon![(x: a, y: a), (x: b, y: a), (x: b, y: b), (x: a, y: b)];
    let mut s = Session::new();
    s.insert(overlay_layer("p", vec![Point::new(1.5, 1.5).into()]));
    let both = MultiPolygon(vec![square(0.0, 2.0), square(1.0, 3.0)]);
    s.insert(overlay_layer("m", vec![both.into()]));
    for predicate in ["within", "intersects"] {
        let out = run(
            &mut s,
            json!({"steps": [{"op": "spatial_join", "input": "p", "join": "m", "as": predicate,
                "predicate": predicate, "keep_unmatched": false}]}),
        )
        .unwrap();
        assert_eq!(s.get(predicate).unwrap().features.len(), 1, "{predicate}");
        assert!(out.to_string().contains("into a hole"), "{out}");
    }
    let out = run(
        &mut s,
        json!({"steps": [{"op": "aggregate", "input": "m", "source": "p", "as": "n",
            "stats": [{"fn": "count", "as": "n"}]}]}),
    )
    .unwrap();
    assert_eq!(s.get("n").unwrap().features[0].properties["n"], 1);
    assert!(out.to_string().contains("into a hole"), "{out}");
}

#[test]
fn any_step_can_show_values() {
    let mut s = example_session();
    let steps = json!([
        {"op": "area", "input": "zones", "as": "z", "show": ["depot", "area_m2"]},
        {"op": "area", "input": "addresses", "as": "a", "show": "area_m2"},
        {"op": "aggregate", "input": "zones", "source": "addresses", "as": "n"},
    ]);
    let a = run(&mut s, json!({"steps": steps})).unwrap();
    let rows = a["layers"][0]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), a["layers"][0]["features"]);
    assert!(rows.iter().all(|r| r["area_m2"].as_f64().unwrap() > 0.0));
    assert!(a["layers"][0].get("rows_not_shown").is_none());
    // Up to 50 rows are given in full, of more only the first 20.
    let n = a["layers"][1]["features"].as_u64().unwrap();
    assert!(n > 50, "{n}");
    assert_eq!(a["layers"][1]["rows"].as_array().unwrap().len(), 20);
    assert_eq!(a["layers"][1]["rows_not_shown"], n - 20);
    assert!(a["layers"][2].get("rows").is_none());

    // A wrong name fails the step, names the fields there are and leaves the session alone.
    let before = s.ids().count();
    let step = json!({"op": "area", "input": "zones", "as": "bad", "show": ["size"]});
    let e = run(&mut s, json!({"steps": [step]})).unwrap_err();
    let e = e.to_string();
    assert!(e.contains("step 1 (`area`)") && e.contains("`size`") && e.contains("area_m2"));
    assert_eq!(s.ids().count(), before);
    for bad in [json!([]), json!(3), json!({"a": 1})] {
        let step = json!({"op": "area", "input": "zones", "as": "bad", "show": bad});
        let e = run(&mut s, json!({"steps": [step]})).unwrap_err();
        assert!(e.to_string().contains("step 1: `show` must be"), "{e}");
    }
}

#[test]
fn fields_of_a_wide_input_are_not_listed_again() {
    let wide = |n: usize| {
        let row = |i: usize| {
            let mut r: serde_json::Map<String, Value> =
                (0..n).map(|k| (format!("f{k}"), json!(i))).collect();
            r.insert(
                "maybe".into(),
                if i == 0 { json!("x") } else { Value::Null },
            );
            Value::Object(r)
        };
        let mut s = Session::new();
        s.insert(table("t", (0..3).map(row).collect()));
        let steps = json!([
            {"op": "filter", "input": "t", "where": "f0 >= 1", "as": "some"},
            {"op": "join_table", "input": "t", "table": "t", "on": "f0", "fields": ["f1"], "prefix": "new_", "as": "joined"},
            {"op": "aggregate", "input": "t", "by": "f0", "as": "groups"},
        ]);
        run(&mut s, json!({"steps": steps})).unwrap()["layers"].clone()
    };
    let names = |l: &Value| -> Vec<String> {
        let f = l["fields"].as_array().unwrap();
        f.iter()
            .map(|f| f["name"].as_str().unwrap().into())
            .collect()
    };
    let l = wide(30);
    // `maybe` is all null after the filter: its type changed, so it is still listed.
    assert_eq!(names(&l[0]), ["maybe"]);
    assert_eq!(
        l[0]["unchanged_fields"],
        "30 of the 31 fields of `t`, not listed again"
    );
    assert_eq!(names(&l[1]), ["new_f1"]);
    assert_eq!(
        l[1]["unchanged_fields"],
        "31 of the 31 fields of `t`, not listed again"
    );
    // A layer that lost fields lists what it has.
    assert_eq!(names(&l[2]), ["f0", "count"]);
    assert!(l[2].get("unchanged_fields").is_none());
    // Narrow layers are listed in full.
    let l = wide(5);
    assert_eq!(names(&l[0]).len(), 6);
    assert!(l[0].get("unchanged_fields").is_none());
}

/// The compact list spells out the values agents guessed wrong, and says once what holds for
/// several operations.
#[test]
fn the_list_of_operations_names_shared_parameters_and_forms() {
    let c = agis_ops::catalog();
    let ops = c["operations"].as_array().unwrap();
    let params = |op: &str| ops.iter().find(|o| o["op"] == op).unwrap()["params"].to_string();
    assert!(params("spatial_join").contains("how: first|all"));
    assert!(params("aggregate").contains("stats: ["));
    assert!(params("grid").contains("shape: square|hexagon"));
    assert!(params("buffer").contains("\"segments\""));
    assert!(c["common"]["show"].is_string() && c["common"]["as"].is_string());
    assert_eq!(c.to_string().matches("slivers, usually").count(), 1);
    // A full description still has the note.
    let clip = agis_ops::describe("clip").unwrap();
    assert!(clip["does"].as_str().unwrap().contains("slivers, usually"));
}
