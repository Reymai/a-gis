//! Stage 1 reference tests for I/O and reprojection, against the GDAL results in
//! testdata/reference (see testdata/README.md).

use agis_core::geo_types::{Coord, Geometry, Point};
use agis_core::{Crs, Feature, Layer, geom};
use proptest::prelude::*;

/// `testdata/<rel>` at the workspace root.
fn path(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

fn coords(g: &Geometry<f64>) -> Vec<Coord<f64>> {
    let mut v = vec![];
    geom::for_each_coord(g, &mut |c| v.push(c));
    v
}

/// Same features, attributes and geometry types; every vertex within `tol`.
fn assert_same(actual: &Layer, expected: &Layer, tol: f64) {
    assert_eq!(actual.features.len(), expected.features.len());
    for (i, (a, e)) in actual.features.iter().zip(&expected.features).enumerate() {
        assert_eq!(a.properties, e.properties, "feature {i} attributes");
        let (ga, ge) = (a.geometry.as_ref().unwrap(), e.geometry.as_ref().unwrap());
        assert_eq!(geom::type_name(ga), geom::type_name(ge), "feature {i} type");
        let (ca, ce) = (coords(ga), coords(ge));
        assert_eq!(ca.len(), ce.len(), "feature {i} vertex count");
        for (j, (p, q)) in ca.iter().zip(&ce).enumerate() {
            let d = (p.x - q.x).abs().max((p.y - q.y).abs());
            assert!(
                d <= tol,
                "feature {i} vertex {j}: {p:?} vs {q:?} (off by {d})"
            );
        }
    }
}

#[test]
fn scenario5_shapefile_lks92_to_geojson_wgs84_matches_ogr2ogr() {
    let layer =
        agis_io::open(&path("riga/apkaimes_lks92.shp")).expect("open the Shapefile and its .prj");
    assert_eq!(layer.crs, Some(Crs::LKS92));
    let wgs = agis_io::reproject(&layer, Crs::WGS84).expect("reproject");
    assert_eq!(wgs.crs, Some(Crs::WGS84));

    // The scenario end to end: write GeoJSON in WGS84 and compare the file with ogr2ogr's.
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("apkaimes_wgs84.geojson");
    let bytes = agis_io::export(&layer, &out, Some(Crs::WGS84)).expect("export");
    assert!(bytes > 100_000, "{bytes} bytes");
    let written = agis_io::open(&out).expect("reopen the export");
    assert_eq!(written.crs, Some(Crs::WGS84));
    let expected = agis_io::open(&path("reference/s5_apkaimes_wgs84.geojson")).expect("reference");
    // Tolerance: 1e-8 degrees, about 1 mm.
    assert_same(&written, &expected, 1e-8);
    // Attributes, Latvian letters included, come through the .dbf.
    assert!(
        written
            .features
            .iter()
            .any(|f| f.properties["apkaime"] == "Āgenskalns")
    );
}

#[test]
fn opens_zipped_shapefile() {
    let layer = agis_io::open(&path("riga/apkaimes_lks92.zip")).expect("open a zipped Shapefile");
    assert_eq!(layer.features.len(), 58);
    assert_eq!(layer.crs, Some(Crs::LKS92));
    let direct = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    assert_eq!(layer.features, direct.features);
    // A Shapefile inside the archive by name.
    let inner = agis_io::open(&path("riga/apkaimes_lks92.zip/apkaimes_lks92.shp")).unwrap();
    assert_eq!(inner.features.len(), 58);
}

#[test]
fn opens_csv_with_lat_lon_columns() {
    let opened = agis_io::open_with(
        &path("riga/addresses_synthetic.csv"),
        &agis_io::OpenOptions::default(),
    )
    .expect("points from lat/lon");
    let layer = opened.layer;
    assert_eq!(layer.features.len(), 3000);
    assert_eq!(layer.crs, Some(Crs::WGS84));
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
    let f = &layer.features[0];
    assert_eq!(f.properties["id"], 1);
    assert!(!f.properties.contains_key("lat"));
    assert_eq!(
        f.geometry,
        Some(Geometry::Point(Point::new(24.221751, 57.012168)))
    );
}

#[test]
fn opens_csv_with_wkt_column() {
    let opened = agis_io::open_with(
        &path("riga/competitors_synthetic.csv"),
        &agis_io::OpenOptions::default(),
    )
    .expect("points from WKT");
    assert_eq!(opened.layer.features.len(), 60);
    // WKT has no CRS: degrees are assumed to be WGS84, and the agent is told.
    assert_eq!(opened.layer.crs, Some(Crs::WGS84));
    assert!(
        opened.warnings[0].contains("EPSG:4326"),
        "{:?}",
        opened.warnings
    );
    assert_eq!(opened.layer.features[0].properties["brand"], "B");
}

#[test]
fn reads_geojson_crs_member() {
    let parcels = agis_io::open(&path("riga/parcels_synthetic.geojson")).unwrap();
    assert_eq!(parcels.crs, Some(Crs::LKS92));
    assert_eq!(parcels.features.len(), 576);
    let places = agis_io::open(&path("stress/ne10m_places_baltic.geojson")).unwrap();
    assert_eq!(places.crs, Some(Crs::WGS84));
}

#[test]
fn reprojection_round_trip_returns_the_input() {
    let layer = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let back =
        agis_io::reproject(&agis_io::reproject(&layer, Crs::WGS84).unwrap(), Crs::LKS92).unwrap();
    assert_eq!(back.crs, Some(Crs::LKS92));
    // 1 mm in LKS-92.
    assert_same(&back, &layer, 1e-3);
}

fn point_layer(crs: Crs, pts: &[(f64, f64)]) -> Layer {
    Layer {
        id: "p".into(),
        crs: Some(crs),
        features: pts
            .iter()
            .map(|&(x, y)| Feature {
                geometry: Some(Geometry::Point(Point::new(x, y))),
                properties: Default::default(),
            })
            .collect(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Random points over Latvia in LKS-92, to WGS84 and back, within 1 mm.
    #[test]
    fn lks92_wgs84_round_trip(pts in prop::collection::vec((300_000.0..780_000.0f64, 160_000.0..450_000.0f64), 1..50)) {
        let layer = point_layer(Crs::LKS92, &pts);
        let back = agis_io::reproject(&agis_io::reproject(&layer, Crs::WGS84).unwrap(), Crs::LKS92).unwrap();
        for (a, b) in back.features.iter().zip(&layer.features) {
            let (Some(Geometry::Point(p)), Some(Geometry::Point(q))) = (&a.geometry, &b.geometry) else { unreachable!() };
            prop_assert!((p.x() - q.x()).abs() < 1e-3 && (p.y() - q.y()).abs() < 1e-3, "{p:?} vs {q:?}");
        }
    }

    /// Random points in Europe in WGS84, through Web Mercator and LAEA Europe and back.
    #[test]
    fn wgs84_projected_round_trip(pts in prop::collection::vec((-10.0..40.0f64, 35.0..70.0f64), 1..50), via in prop::sample::select(vec![3857u32, 3035, 32635, 25832])) {
        let layer = point_layer(Crs::WGS84, &pts);
        let there = agis_io::reproject(&layer, Crs::epsg(via)).unwrap();
        let back = agis_io::reproject(&there, Crs::WGS84).unwrap();
        for (a, b) in back.features.iter().zip(&layer.features) {
            let (Some(Geometry::Point(p)), Some(Geometry::Point(q))) = (&a.geometry, &b.geometry) else { unreachable!() };
            prop_assert!((p.x() - q.x()).abs() < 1e-8 && (p.y() - q.y()).abs() < 1e-8, "{p:?} vs {q:?}");
        }
    }
}

#[test]
fn missing_crs_error_says_how_to_fix_it() {
    let mut layer = agis_io::open(&path("riga/addresses_synthetic.csv")).unwrap();
    layer.crs = None;
    let err = agis_io::reproject(&layer, Crs::LKS92)
        .unwrap_err()
        .to_string();
    assert!(err.contains("crs"), "{err}");
}
