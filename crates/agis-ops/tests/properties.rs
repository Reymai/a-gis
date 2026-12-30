//! Property tests on random geometries (the spec's list, and a few more invariants).

use agis_core::geo_types::{Coord, Geometry, Line, LineString, Point, Polygon};
use agis_core::{Crs, Feature, Layer, geom};
use agis_ops::{Layers, Limits};
use geo::{Area, Contains, Distance, Euclidean, Intersects};
use proptest::prelude::*;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

struct Data(HashMap<String, Layer>);

impl Layers for Data {
    fn layer(&self, name: &str) -> agis_core::Result<&Layer> {
        Ok(&self.0[name])
    }
}

fn layer(id: &str, crs: Crs, geoms: Vec<Geometry<f64>>) -> Layer {
    Layer {
        id: id.into(),
        crs: Some(crs),
        features: geoms
            .into_iter()
            .enumerate()
            .map(|(i, g)| {
                let mut properties = Map::new();
                properties.insert("n".into(), Value::from(i));
                Feature {
                    geometry: Some(g),
                    properties,
                }
            })
            .collect(),
    }
}

fn exec(layers: Vec<Layer>, op: &str, params: Value) -> Layer {
    let data = Data(layers.into_iter().map(|l| (l.id.clone(), l)).collect());
    agis_ops::execute(
        op,
        params.as_object().unwrap().clone(),
        &data,
        Limits::default(),
    )
    .unwrap_or_else(|e| panic!("{op}: {e}"))
    .layer
}

/// A star-shaped (so valid) polygon around a centre in LKS-92 metres: one
/// vertex per angular sector, at least four sectors, so neighbouring
/// vertices are always less than half a turn apart.
fn star() -> impl Strategy<Value = Polygon<f64>> {
    (
        500_000.0..520_000.0f64,
        300_000.0..320_000.0f64,
        prop::collection::vec((0.05..0.95f64, 10.0..2_000.0f64), 4..24),
    )
        .prop_map(|(cx, cy, spokes)| {
            let n = spokes.len() as f64;
            let ring: Vec<Coord<f64>> = spokes
                .iter()
                .enumerate()
                .map(|(i, (t, r))| {
                    let a = (i as f64 + t) / n * std::f64::consts::TAU;
                    Coord {
                        x: cx + r * a.cos(),
                        y: cy + r * a.sin(),
                    }
                })
                .collect();
            Polygon::new(LineString(ring), vec![])
        })
}

fn total_area(l: &Layer) -> f64 {
    l.features
        .iter()
        .filter_map(|f| f.geometry.as_ref())
        .map(|g| g.unsigned_area())
        .sum()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn intersection_is_no_larger_than_either_input(a in star(), b in star()) {
        let (aa, ab) = (a.unsigned_area(), b.unsigned_area());
        let la = layer("a", Crs::LKS92, vec![Geometry::Polygon(a)]);
        let lb = layer("b", Crs::LKS92, vec![Geometry::Polygon(b)]);
        let ix = total_area(&exec(vec![la.clone(), lb.clone()], "intersect", json!({"input": "a", "overlay": "b"})));
        let tol = 1e-9 * aa.max(ab);
        prop_assert!(ix <= aa + tol && ix <= ab + tol, "{ix} vs {aa}, {ab}");
        // And the difference is the rest of `a`.
        let diff = total_area(&exec(vec![la, lb], "difference", json!({"input": "a", "overlay": "b"})));
        prop_assert!((ix + diff - aa).abs() <= 1e-6 * aa, "{ix} + {diff} vs {aa}");
    }

    #[test]
    fn zero_buffer_returns_the_input(a in star()) {
        let g = Geometry::Polygon(a);
        let out = exec(vec![layer("a", Crs::LKS92, vec![g.clone()])], "buffer", json!({"input": "a", "distance": 0}));
        prop_assert_eq!(out.features[0].geometry.as_ref(), Some(&g));
    }

    #[test]
    fn reprojecting_there_and_back_returns_the_input(a in star()) {
        let g = Geometry::Polygon(a);
        let l = layer("a", Crs::LKS92, vec![g.clone()]);
        let wgs = exec(vec![l], "reproject", json!({"input": "a", "crs": 4326}));
        let back = exec(vec![Layer { id: "a".into(), ..wgs }], "reproject", json!({"input": "a", "crs": 3059}));
        let mut original = vec![];
        geom::for_each_coord(&g, &mut |c| original.push(c));
        // Every vertex comes back, in order; those added between them are within the tolerance
        // of the edge (0.1 m each way).
        let mut i = 0;
        geom::for_each_coord(back.features[0].geometry.as_ref().unwrap(), &mut |c| {
            if i < original.len() && (c.x - original[i].x).hypot(c.y - original[i].y) < 1e-3 {
                i += 1;
                return;
            }
            let (a, b) = (original[i - 1], original[i]);
            let off = Euclidean.distance(&Point(c), &Line::new(a, b));
            assert!(off < 0.21, "{c:?} is {off} m from the edge {a:?} {b:?}");
        });
        prop_assert_eq!(i, original.len());
    }

    #[test]
    fn simplify_keeps_vertices_within_tolerance(a in star(), tol in 1.0..500.0f64) {
        let g = Geometry::Polygon(a);
        let out = exec(vec![layer("a", Crs::LKS92, vec![g.clone()])], "simplify", json!({"input": "a", "tolerance": tol}));
        let s = out.features[0].geometry.clone().unwrap();
        prop_assert!(geom::vertex_count(&s) <= geom::vertex_count(&g));
        prop_assert!(geom::vertex_count(&s) >= 4);
        let Geometry::Polygon(sp) = &s else { panic!("a polygon") };
        // Douglas-Peucker keeps every dropped vertex within the tolerance of
        // its new segment. Like GEOS, the ring's start point may then be
        // dropped too (when it lies within the tolerance of its neighbours'
        // segment), which can add up to one more tolerance near it.
        let mut ok = true;
        geom::for_each_coord(&g, &mut |c| {
            ok &= Euclidean.distance(&Point(c), sp.exterior()) <= 2.0 * tol * (1.0 + 1e-9);
        });
        prop_assert!(ok);
    }

    #[test]
    fn point_in_polygon_agrees_with_geo(a in star(), pts in prop::collection::vec((-2_000.0..2_000.0f64, -2_000.0..2_000.0f64), 1..200)) {
        let c = a.exterior().0[0];
        let points: Vec<Geometry<f64>> = pts.iter().map(|(dx, dy)| Geometry::Point(Point::new(c.x + dx, c.y + dy))).collect();
        let out = exec(
            vec![layer("p", Crs::LKS92, points.clone()), layer("a", Crs::LKS92, vec![Geometry::Polygon(a.clone())])],
            "spatial_join",
            json!({"input": "p", "join": "a", "predicate": "within", "fields": ["n"], "prefix": "a_"}),
        );
        for (f, g) in out.features.iter().zip(&points) {
            let Geometry::Point(p) = g else { unreachable!() };
            prop_assert_eq!(!f.properties["a_n"].is_null(), a.contains(p), "{:?}", p);
        }
        let out = exec(
            vec![layer("p", Crs::LKS92, points.clone()), layer("a", Crs::LKS92, vec![Geometry::Polygon(a.clone())])],
            "spatial_join",
            json!({"input": "p", "join": "a", "fields": ["n"], "prefix": "a_"}),
        );
        for (f, g) in out.features.iter().zip(&points) {
            let Geometry::Point(p) = g else { unreachable!() };
            prop_assert_eq!(!f.properties["a_n"].is_null(), a.intersects(p), "{:?}", p);
        }
    }

    #[test]
    fn filter_never_panics(src in "\\PC{0,60}") {
        let fields = vec!["a".to_string(), "name".to_string()];
        if let Ok(e) = agis_ops::expr::Expr::parse(&src, &fields) {
            let mut p = Map::new();
            p.insert("a".into(), json!(1.5));
            p.insert("name".into(), json!("x"));
            let _ = e.matches(&p);
        }
    }
}
