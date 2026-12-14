//! Stage 1 reference tests for I/O and reprojection. They fail until stage 1 is done:
//! run them with `cargo test -- --ignored`.

use agis_core::Crs;

/// `testdata/<rel>` at the workspace root.
fn path(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

#[test]
#[ignore = "stage 1"]
fn scenario5_shapefile_lks92_to_geojson_wgs84_matches_ogr2ogr() {
    let layer =
        agis_io::open(&path("riga/apkaimes_lks92.shp")).expect("open the Shapefile and its .prj");
    assert_eq!(layer.crs, Some(Crs::LKS92));
    let wgs = agis_io::reproject(&layer, Crs::WGS84).expect("reproject");
    let expected = agis_io::open(&path("reference/s5_apkaimes_wgs84.geojson")).expect("reference");
    // Tolerance: 1e-8 degrees, about 1 mm.
    assert_eq!(wgs.features.len(), expected.features.len());
    todo!("compare every vertex within 1e-8 degrees and every attribute");
}

#[test]
#[ignore = "stage 1"]
fn opens_zipped_shapefile() {
    let layer = agis_io::open(&path("riga/apkaimes_lks92.zip")).expect("open a zipped Shapefile");
    assert_eq!(layer.features.len(), 58);
}

#[test]
#[ignore = "stage 1"]
fn opens_csv_with_lat_lon_columns() {
    let layer = agis_io::open(&path("riga/addresses_synthetic.csv")).expect("points from lat/lon");
    assert_eq!(layer.features.len(), 3000);
    assert_eq!(layer.crs, Some(Crs::WGS84));
}

#[test]
#[ignore = "stage 1"]
fn opens_csv_with_wkt_column() {
    let layer = agis_io::open(&path("riga/competitors_synthetic.csv")).expect("points from WKT");
    assert_eq!(layer.features.len(), 60);
}

#[test]
#[ignore = "stage 1"]
fn reprojection_round_trip_returns_the_input() {
    let layer = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let back =
        agis_io::reproject(&agis_io::reproject(&layer, Crs::WGS84).unwrap(), Crs::LKS92).unwrap();
    assert_eq!(back.features.len(), layer.features.len());
    todo!("every vertex within 1 mm (make it a proptest over random points)");
}

#[test]
#[ignore = "stage 1"]
fn missing_crs_error_says_how_to_fix_it() {
    let mut layer = agis_io::open(&path("riga/addresses_synthetic.csv")).unwrap();
    layer.crs = None;
    let err = agis_io::reproject(&layer, Crs::LKS92)
        .unwrap_err()
        .to_string();
    assert!(err.contains("crs"), "{err}");
}
