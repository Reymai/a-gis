//! Stage 2 reference tests: every operation against the GDAL / QGIS results in
//! testdata/reference. They fail until stage 2 is done: `cargo test -- --ignored`.
//! Tolerances: coordinates 1 mm in LKS-92; areas 1e-6 relative for overlays, 0.2 %
//! for buffers (curve segmentation differs from QGIS/GEOS).

/// `testdata/<rel>` at the workspace root.
fn path(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

macro_rules! pending {
    ($($name:ident: $what:literal, $reference:literal;)*) => {$(
        #[test]
        #[ignore = "stage 2"]
        fn $name() {
            let reference = path($reference);
            assert!(reference.exists(), "missing reference {}", reference.display());
            todo!(concat!($what, " — compare with ", $reference));
        }
    )*};
}

pending! {
    scenario1_addresses_in_delivery_zones: "spatial_join addresses × zones (within)", "reference/s1_address_zone.csv";
    scenario1_counts_per_zone: "aggregate count per zone", "reference/s1_zone_counts.csv";
    scenario2_competitor_buffers_1km: "buffer 1000 m + dissolve", "reference/s2_competitor_buffers_1km_lks92.geojson";
    scenario2_candidate_areas: "difference neighbourhoods − buffers", "reference/s2_candidates_lks92.geojson";
    scenario3_river_buffer_200m: "buffer a line 200 m", "reference/s3_river_buffer_200m_lks92.geojson";
    scenario3_parcels_near_river: "spatial_join parcels × river buffer (intersects)", "reference/s3_parcel_ids.csv";
    scenario4_join_csv_by_name: "join_table on `apkaime`", "reference/s4_apkaimes_indicator.csv";
    op_area_and_length: "area and perimeter", "reference/op_area_length.csv";
    op_centroid: "centroid", "reference/op_centroid.geojson";
    op_convex_hull: "convex_hull", "reference/op_convex_hull.geojson";
    op_simplify_50m: "simplify, topology preserving", "reference/op_simplify_50m.geojson";
    op_dissolve_all: "dissolve without a field", "reference/op_dissolve_all.geojson";
    op_intersect_with_zones: "intersect neighbourhoods × zones", "reference/op_intersect_zones_lks92.geojson";
}

#[test]
#[ignore = "stage 2"]
fn ops_list_matches_the_spec() {
    assert_eq!(agis_ops::OPS.len(), 21);
    todo!("every op has parameters, an example and a reference test");
}
