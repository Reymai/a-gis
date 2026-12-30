//! Stage 2 reference tests: every operation against the GDAL / QGIS results in
//! testdata/reference (see testdata/README.md for how they were made).
//!
//! Tolerances, from the README: coordinates 1 mm in LKS-92; areas 1e-6 relative for overlays;
//! 0.2 % of area for buffers, whose arcs are segmented differently from GEOS.

use agis_core::geo_types::{Coord, Geometry, MultiPolygon};
use agis_core::{Crs, Feature, Layer, geom};
use agis_ops::{Layers, Limits};
use geo::{Area, BooleanOps};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// `testdata/<rel>` at the workspace root.
fn path(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

fn open(rel: &str) -> Layer {
    agis_io::open(&path(rel)).unwrap_or_else(|e| panic!("open {rel}: {e}"))
}

#[derive(Default)]
struct Data(HashMap<String, Layer>);

impl Layers for Data {
    fn layer(&self, name: &str) -> agis_core::Result<&Layer> {
        self.0
            .get(name)
            .ok_or_else(|| agis_core::Error::Invalid(format!("no {name}")))
    }
}

impl Data {
    fn with(mut self, name: &str, layer: Layer) -> Self {
        self.0.insert(name.into(), layer);
        self
    }

    /// Runs one step and keeps its result under `as`.
    fn run(&mut self, step: Value) -> Layer {
        let mut p = step.as_object().unwrap().clone();
        let op = p.remove("op").unwrap();
        let name = p.remove("as").map(|v| v.as_str().unwrap().to_string());
        let out = agis_ops::execute(op.as_str().unwrap(), p, self, Limits::default())
            .unwrap_or_else(|e| panic!("{step}: {e}"));
        for w in &out.warnings {
            eprintln!("warning: {w}");
        }
        if let Some(n) = name {
            self.0.insert(n, out.layer.clone());
        }
        out.layer
    }
}

fn lks(rel: &str) -> Layer {
    agis_io::reproject(&open(rel), Crs::LKS92).unwrap()
}

fn mp(g: &Geometry<f64>) -> MultiPolygon<f64> {
    match g {
        Geometry::Polygon(p) => MultiPolygon(vec![p.clone()]),
        Geometry::MultiPolygon(m) => m.clone(),
        other => panic!("not a polygon: {}", geom::type_name(other)),
    }
}

fn area(g: &Geometry<f64>) -> f64 {
    mp(g).unsigned_area()
}

/// Area of the symmetric difference of two polygonal geometries.
fn xor_area(a: &Geometry<f64>, b: &Geometry<f64>) -> f64 {
    mp(a).xor(&mp(b)).unsigned_area()
}

fn int(f: &Feature, k: &str) -> i64 {
    match &f.properties[k] {
        Value::Number(n) => n.as_i64().unwrap(),
        Value::String(s) => s.parse().unwrap(),
        other => panic!("{k} = {other}"),
    }
}

fn csv_rows(rel: &str) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(path(rel)).unwrap();
    text.lines()
        .skip(1)
        .map(|l| {
            l.split(',')
                .map(|c| c.trim_matches('"').to_string())
                .collect()
        })
        .collect()
}

fn coords(g: &Geometry<f64>) -> Vec<Coord<f64>> {
    let mut v = vec![];
    geom::for_each_coord(g, &mut |c| v.push(c));
    v
}

fn close(a: Coord<f64>, b: Coord<f64>, tol: f64) -> bool {
    (a.x - b.x).abs() <= tol && (a.y - b.y).abs() <= tol
}

/// Vertex for vertex within `tol`, in the same order.
fn assert_same_vertices(actual: &Geometry<f64>, expected: &Geometry<f64>, tol: f64, what: &str) {
    let (a, e) = (coords(actual), coords(expected));
    assert_eq!(a.len(), e.len(), "{what}: vertex count");
    for (i, (p, q)) in a.iter().zip(&e).enumerate() {
        assert!(close(*p, *q, tol), "{what}: vertex {i}: {p:?} vs {q:?}");
    }
}

/// The same ring up to its start and direction, within `tol`.
fn assert_same_ring(actual: &[Coord<f64>], expected: &[Coord<f64>], tol: f64, what: &str) {
    let open = |r: &[Coord<f64>]| r[..r.len() - 1].to_vec();
    let (a, e) = (open(actual), open(expected));
    assert_eq!(a.len(), e.len(), "{what}: vertex count");
    let n = e.len();
    let ok = (0..n).any(|shift| {
        (0..n).all(|i| close(a[(i + shift) % n], e[i], tol))
            || (0..n).all(|i| close(a[(shift + n - i) % n], e[i], tol))
    });
    assert!(ok, "{what}: rings differ\n{a:?}\n{e:?}");
}

fn by_gid(layer: &Layer) -> BTreeMap<i64, &Feature> {
    layer.features.iter().map(|f| (int(f, "gid"), f)).collect()
}

#[test]
fn scenario1_addresses_in_delivery_zones() {
    // QGIS joined in WGS84, both layers being in WGS84; so does this.
    let mut d = Data::default()
        .with("addresses", open("riga/addresses_vzd.csv"))
        .with("zones", open("riga/delivery_zones_synthetic.geojson"));
    let out = d.run(
        json!({"op": "spatial_join", "input": "addresses", "join": "zones",
        "predicate": "within", "fields": ["depot"]}),
    );
    let mut actual: Vec<(i64, String)> = out
        .features
        .iter()
        .map(|f| {
            (
                int(f, "id"),
                f.properties["depot"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    actual.sort();
    let mut expected: Vec<(i64, String)> = csv_rows("reference/s1_address_zone.csv")
        .into_iter()
        .map(|r| (r[0].parse().unwrap(), r[1].clone()))
        .collect();
    expected.sort();
    assert_eq!(actual.len(), 3000);
    assert_eq!(actual, expected);
}

#[test]
fn scenario1_counts_per_zone() {
    let mut d = Data::default()
        .with("addresses", open("riga/addresses_vzd.csv"))
        .with("zones", open("riga/delivery_zones_synthetic.geojson"));
    let out = d.run(
        json!({"op": "aggregate", "input": "zones", "source": "addresses",
        "stats": [{"fn": "count", "as": "n"}]}),
    );
    let mut actual: Vec<(String, i64)> = out
        .features
        .iter()
        .map(|f| {
            (
                f.properties["depot"].as_str().unwrap().to_string(),
                int(f, "n"),
            )
        })
        .collect();
    actual.sort();
    let expected: Vec<(String, i64)> = csv_rows("reference/s1_zone_counts.csv")
        .into_iter()
        .map(|r| (r[0].clone(), r[1].parse().unwrap()))
        .collect();
    assert_eq!(actual, expected);
}

/// Scenario 2's buffers: the competitors in LKS-92, 1 km, 32 segments per quarter, dissolved.
fn competitor_buffers(d: &mut Data) -> Layer {
    d.run(
        json!({"op": "buffer", "input": "shops", "distance": 1000, "segments": 32,
        "dissolve": true, "as": "shop_areas"}),
    )
}

fn scenario2_data() -> Data {
    Data::default()
        .with("shops", lks("riga/supermarkets_osm.csv"))
        .with("apkaimes", open("riga/apkaimes_lks92.shp"))
}

#[test]
fn scenario2_competitor_buffers_1km() {
    let mut d = scenario2_data();
    let out = competitor_buffers(&mut d);
    let expected = open("reference/s2_competitor_buffers_1km_lks92.geojson");
    assert_eq!(out.features.len(), 1);
    let (a, e) = (
        out.features[0].geometry.as_ref().unwrap(),
        expected.features[0].geometry.as_ref().unwrap(),
    );
    let rel = (area(a) - area(e)).abs() / area(e);
    assert!(rel < 0.002, "area differs by {:.4} %", rel * 100.0);
    assert_eq!(mp(a).0.len(), mp(e).0.len(), "same number of parts");
    let xor = xor_area(a, e) / area(e);
    eprintln!(
        "buffer: area {:.4} %, symmetric difference {:.4} %",
        rel * 100.0,
        xor * 100.0
    );
    assert!(
        xor < 0.002,
        "symmetric difference {:.4} % of the area",
        xor * 100.0
    );
}

#[test]
fn scenario2_candidate_areas() {
    let mut d = scenario2_data();
    competitor_buffers(&mut d);
    let out = d.run(json!({"op": "difference", "input": "apkaimes", "overlay": "shop_areas"}));
    let expected = open("reference/s2_candidates_lks92.geojson");
    let (a, e) = (by_gid(&out), by_gid(&expected));
    assert_eq!(a.keys().collect::<Vec<_>>(), e.keys().collect::<Vec<_>>());
    let original = by_gid(&d.0["apkaimes"]);
    let mut worst: f64 = 0.0;
    for (gid, f) in &e {
        let (ga, ge) = (
            a[gid].geometry.as_ref().unwrap(),
            f.geometry.as_ref().unwrap(),
        );
        assert_eq!(a[gid].properties["apkaime"], f.properties["apkaime"]);
        // The cut follows the buffer's arcs, so the buffer tolerance applies, relative to the
        // neighbourhood: 0.2 % of its area.
        let whole = area(original[gid].geometry.as_ref().unwrap());
        let diff = xor_area(ga, ge);
        worst = worst.max(diff / whole);
        assert!(
            diff < 0.002 * whole,
            "gid {gid}: {diff:.1} m² of {whole:.0} m² differ"
        );
    }
    eprintln!(
        "candidates: worst symmetric difference {:.4} % of a neighbourhood",
        worst * 100.0
    );
}

#[test]
fn scenario3_river_buffer_200m() {
    let mut d = Data::default().with("river", lks("riga/daugava_ne10m.geojson"));
    let out = d.run(
        json!({"op": "buffer", "input": "river", "distance": 200, "segments": 32,
        "dissolve": true}),
    );
    let expected = open("reference/s3_river_buffer_200m_lks92.geojson");
    let (a, e) = (
        out.features[0].geometry.as_ref().unwrap(),
        expected.features[0].geometry.as_ref().unwrap(),
    );
    let rel = (area(a) - area(e)).abs() / area(e);
    assert!(rel < 0.002, "area differs by {:.4} %", rel * 100.0);
    let xor = xor_area(a, e) / area(e);
    eprintln!(
        "buffer: area {:.4} %, symmetric difference {:.4} %",
        rel * 100.0,
        xor * 100.0
    );
    assert!(
        xor < 0.002,
        "symmetric difference {:.4} % of the area",
        xor * 100.0
    );
}

#[test]
fn scenario3_parcels_near_river() {
    let mut d = Data::default()
        .with("river", lks("riga/daugava_ne10m.geojson"))
        .with("parcels", open("riga/parcels_vzd.geojson"));
    d.run(
        json!({"op": "buffer", "input": "river", "distance": 200, "segments": 32,
        "dissolve": true, "as": "near_river"}),
    );
    let out = d.run(
        json!({"op": "spatial_join", "input": "parcels", "join": "near_river",
        "keep_unmatched": false, "fields": []}),
    );
    // Cadastral numbers are text with leading zeros.
    let mut actual: Vec<String> = out
        .features
        .iter()
        .map(|f| f.properties["parcel_id"].as_str().unwrap().to_string())
        .collect();
    actual.sort();
    let expected: Vec<String> = csv_rows("reference/s3_parcel_ids.csv")
        .into_iter()
        .map(|r| r[0].clone())
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn scenario4_join_csv_by_name() {
    let mut d = Data::default()
        .with("apkaimes", open("riga/apkaimes_lks92.shp"))
        .with("indicator", open("riga/apkaimes_population.csv"));
    let out = d.run(
        json!({"op": "join_table", "input": "apkaimes", "table": "indicator",
        "on": "apkaime", "fields": ["population"]}),
    );
    let actual: BTreeMap<i64, (String, Value)> = out
        .features
        .iter()
        .map(|f| {
            let name = f.properties["apkaime"].as_str().unwrap().to_string();
            (int(f, "gid"), (name, f.properties["population"].clone()))
        })
        .collect();
    let rows = csv_rows("reference/s4_apkaimes_indicator.csv");
    assert_eq!(actual.len(), rows.len());
    for r in rows {
        let (name, value) = &actual[&r[0].parse::<i64>().unwrap()];
        assert_eq!(name, &r[1]);
        assert_eq!(value.as_i64(), r[2].parse::<i64>().ok(), "{}", r[1]);
    }
}

#[test]
fn op_area_and_length() {
    let mut d = Data::default().with("apkaimes", open("riga/apkaimes_lks92.shp"));
    d.run(json!({"op": "area", "input": "apkaimes", "as": "a"}));
    let out = d.run(json!({"op": "length", "input": "a"}));
    let got = by_gid(&out);
    for r in csv_rows("reference/op_area_length.csv") {
        let f = got[&r[0].parse::<i64>().unwrap()];
        let (area, perimeter): (f64, f64) = (r[1].parse().unwrap(), r[2].parse().unwrap());
        // The reference is rounded to 4 decimals.
        assert!(
            (f.properties["area_m2"].as_f64().unwrap() - area).abs() < 1e-3,
            "{r:?}"
        );
        assert!(
            (f.properties["length_m"].as_f64().unwrap() - perimeter).abs() < 1e-3,
            "{r:?}"
        );
    }
}

#[test]
fn op_centroid() {
    let mut d = Data::default().with("apkaimes", open("riga/apkaimes_lks92.shp"));
    let out = d.run(json!({"op": "centroid", "input": "apkaimes"}));
    let expected = open("reference/op_centroid.geojson");
    let got = by_gid(&out);
    for (gid, e) in by_gid(&expected) {
        assert_same_vertices(
            got[&gid].geometry.as_ref().unwrap(),
            e.geometry.as_ref().unwrap(),
            1e-3,
            &format!("gid {gid}"),
        );
    }
}

#[test]
fn op_convex_hull() {
    let mut d = Data::default().with("apkaimes", open("riga/apkaimes_lks92.shp"));
    let out = d.run(json!({"op": "convex_hull", "input": "apkaimes"}));
    let expected = open("reference/op_convex_hull.geojson");
    let got = by_gid(&out);
    for (gid, e) in by_gid(&expected) {
        let (a, e) = (
            got[&gid].geometry.as_ref().unwrap(),
            e.geometry.as_ref().unwrap(),
        );
        let ring = |g: &Geometry<f64>| match g {
            Geometry::Polygon(p) => p.exterior().0.clone(),
            other => panic!("{other:?}"),
        };
        assert_same_ring(&ring(a), &ring(e), 1e-3, &format!("gid {gid}"));
    }
}

#[test]
fn op_simplify_50m() {
    let mut d = Data::default().with("apkaimes", open("riga/apkaimes_lks92.shp"));
    // The reference is PostGIS ST_SimplifyPreserveTopology, feature by feature: without the
    // coverage simplification that A-GIS uses by default for polygons sharing borders.
    let out =
        d.run(json!({"op": "simplify", "input": "apkaimes", "tolerance": 50, "coverage": false}));
    let expected = open("reference/op_simplify_50m.geojson");
    let got = by_gid(&out);
    for (gid, e) in by_gid(&expected) {
        let (a, e) = (
            got[&gid].geometry.as_ref().unwrap(),
            e.geometry.as_ref().unwrap(),
        );
        assert_eq!(geom::type_name(a), geom::type_name(e), "gid {gid}");
        assert_same_vertices(a, e, 1e-3, &format!("gid {gid}"));
    }
}

#[test]
fn op_dissolve_all() {
    let mut d = Data::default().with("apkaimes", open("riga/apkaimes_lks92.shp"));
    let out = d.run(json!({"op": "dissolve", "input": "apkaimes"}));
    let expected = open("reference/op_dissolve_all.geojson");
    assert_eq!(out.features.len(), 1);
    assert_eq!(out.features[0].properties["count"], 58);
    let (a, e) = (
        out.features[0].geometry.as_ref().unwrap(),
        expected.features[0].geometry.as_ref().unwrap(),
    );
    assert_eq!(geom::type_name(a), geom::type_name(e));
    let rel = (area(a) - area(e)).abs() / area(e);
    eprintln!("dissolve: area differs by {rel:e}");
    assert!(rel < 1e-6, "area differs by {rel:e}");
    assert!(xor_area(a, e) / area(e) < 1e-6);
    // Same rings: exterior and holes, each within 1 mm.
    let (pa, pe) = (mp(a), mp(e));
    for (x, y) in pa.0.iter().zip(&pe.0) {
        assert_eq!(x.interiors().len(), y.interiors().len(), "holes");
        assert_same_ring(&x.exterior().0, &y.exterior().0, 1e-3, "exterior");
    }
}

#[test]
fn op_intersect_with_zones() {
    let mut d = Data::default()
        .with("apkaimes", open("riga/apkaimes_lks92.shp"))
        .with("zones_wgs84", open("riga/delivery_zones_synthetic.geojson"));
    // QGIS reprojects only the vertices of the zones, so the comparison does too.
    let mut zones =
        d.run(json!({"op": "reproject", "input": "zones_wgs84", "crs": 3059, "densify": false}));
    zones.id = "zones".into();
    d = d.with("zones", zones);
    let out =
        d.run(json!({"op": "intersect", "input": "apkaimes", "overlay": "zones", "prefix": "z_"}));
    let expected = open("reference/op_intersect_zones_lks92.geojson");
    let key = |f: &Feature| {
        (
            int(f, "gid"),
            f.properties["z_depot"].as_str().unwrap().to_string(),
        )
    };
    let actual: BTreeMap<_, _> = out.features.iter().map(|f| (key(f), f)).collect();
    let wanted: BTreeMap<_, _> = expected.features.iter().map(|f| (key(f), f)).collect();
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        wanted.keys().collect::<Vec<_>>()
    );
    for (k, e) in wanted {
        let (ga, ge) = (
            actual[&k].geometry.as_ref().unwrap(),
            e.geometry.as_ref().unwrap(),
        );
        // Edges match within 1 mm, so
        // areas within 1e-6 or a square millimetre per metre of boundary.
        let diff = (area(ga) - area(ge)).abs();
        assert!(
            diff <= 1e-6 * area(ge) + 1.0,
            "{k:?}: {} vs {}",
            area(ga),
            area(ge)
        );
        assert!(xor_area(ga, ge) <= 1e-6 * area(ge) + 1.0, "{k:?}");
    }
}

#[test]
fn ops_list_matches_the_spec() {
    // The 21 of the spec, and `sort`.
    assert_eq!(agis_ops::OPS.len(), 22);
    let names: Vec<&str> = agis_ops::CATALOG.iter().map(|d| d.name).collect();
    assert_eq!(
        names,
        agis_ops::OPS,
        "the catalog describes every op, in order"
    );
    for d in agis_ops::CATALOG {
        assert!(!d.params.is_empty(), "{}", d.name);
        let ex: Value = serde_json::from_str(d.example).unwrap();
        assert_eq!(ex["op"], d.name);
    }
}
