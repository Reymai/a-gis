//! Round trips between GeoJSON, CSV and Shapefile, determinism, and the size of the answers
//! `open` and `inspect` give the agent.

use agis_core::geo_types::{Geometry, LineString, Point};
use agis_core::{Crs, Feature, Layer, geom};
use agis_io::{ExportOptions, Format, OpenOptions};
use serde_json::json;
use std::path::{Path, PathBuf};

fn path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(rel)
}

fn max_diff(a: &Layer, b: &Layer) -> f64 {
    assert_eq!(a.features.len(), b.features.len());
    let mut max: f64 = 0.0;
    for (fa, fb) in a.features.iter().zip(&b.features) {
        let (mut ca, mut cb) = (vec![], vec![]);
        geom::for_each_coord(fa.geometry.as_ref().unwrap(), &mut |c| ca.push(c));
        geom::for_each_coord(fb.geometry.as_ref().unwrap(), &mut |c| cb.push(c));
        assert_eq!(ca.len(), cb.len());
        // Rings may come back reversed (RFC 7946 in GeoJSON, clockwise in Shapefiles).
        let d = |cb: &[agis_core::geo_types::Coord]| {
            ca.iter()
                .zip(cb)
                .map(|(p, q)| (p.x - q.x).abs().max((p.y - q.y).abs()))
                .fold(0.0, f64::max)
        };
        let fwd = d(&cb);
        cb.reverse();
        max = max.max(fwd.min(d(&cb)));
    }
    max
}

#[test]
fn shapefile_round_trips_through_every_format() {
    let src = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.shp", "a.geojson", "a.csv"] {
        let out = dir.path().join(name);
        let done = agis_io::export_with(&src, &out, &ExportOptions::default()).unwrap();
        // A WKT column has no CRS: say it when opening again.
        let opts = OpenOptions {
            crs: Some(Crs::LKS92),
            ..Default::default()
        };
        let back = agis_io::open_with(&out, &opts).unwrap().layer;
        assert_eq!(back.crs, Some(Crs::LKS92), "{name}");
        for (a, b) in back.features.iter().zip(&src.features) {
            assert_eq!(a.properties, b.properties, "{name}");
        }
        let d = max_diff(&back, &src);
        // Shapefiles keep full precision; text formats round to 0.1 mm.
        assert!(d <= 5e-5, "{name}: off by {d}");
        if name.ends_with(".shp") {
            assert_eq!(done.files.len(), 5, "{:?}", done.files);
            assert_eq!(d, 0.0);
        }
    }
}

#[test]
fn csv_points_to_geojson_and_shapefile() {
    let src = agis_io::open(&path("riga/addresses_vzd.csv")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for name in ["p.geojson", "p.shp", "p.csv"] {
        let out = dir.path().join(name);
        agis_io::export(&src, &out, None).unwrap();
        let back = agis_io::open(&out).unwrap();
        assert_eq!(back.crs, Some(Crs::WGS84), "{name}");
        assert_eq!(back.features[0].properties, src.features[0].properties);
        assert!(max_diff(&back, &src) < 1e-9, "{name}");
    }
    // Points in CSV come back as lon/lat columns.
    let text = std::fs::read_to_string(dir.path().join("p.csv")).unwrap();
    assert!(
        text.starts_with("id,kods,lon,lat\n1,101108562,24.134393,56.955453\n"),
        "{text}"
    );
}

#[test]
fn export_reprojects_and_records_the_crs() {
    let src = agis_io::open(&path("riga/addresses_vzd.csv")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("lks.geojson");
    let done = agis_io::export_with(
        &src,
        &out,
        &ExportOptions {
            crs: Some(Crs::LKS92),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(done.crs, Some(3059));
    assert_eq!(done.features, 3000);
    assert_eq!(done.bytes, std::fs::metadata(&out).unwrap().len());
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("urn:ogc:def:crs:EPSG::3059"));
    let back = agis_io::open(&out).unwrap();
    assert_eq!(back.crs, Some(Crs::LKS92));
    let [x0, y0, x1, y1] = back.bbox().unwrap();
    assert!(x0 > 490_000.0 && x1 < 530_000.0 && y0 > 290_000.0 && y1 < 330_000.0);
}

#[test]
fn output_is_deterministic() {
    let src = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for ext in ["geojson", "csv", "shp"] {
        // One name per format: a CSV writes a `.prj` too.
        let a = dir.path().join(format!("a_{ext}.{ext}"));
        let b = dir.path().join(format!("b_{ext}.{ext}"));
        let opts = ExportOptions {
            crs: Some(Crs::WGS84),
            ..Default::default()
        };
        agis_io::export_with(&src, &a, &opts).unwrap();
        agis_io::export_with(&src, &b, &opts).unwrap();
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "{ext}"
        );
    }
}

#[test]
fn shapefile_export_explains_what_it_cannot_store() {
    let dir = tempfile::tempdir().unwrap();
    let f = |g: Option<Geometry<f64>>| Feature {
        geometry: g,
        properties: json!({"a_very_long_field_name": "x"})
            .as_object()
            .unwrap()
            .clone(),
    };
    let mixed = Layer {
        id: "mixed".into(),
        crs: Some(Crs::WGS84),
        features: vec![
            f(Some(Geometry::Point(Point::new(24.0, 57.0)))),
            f(Some(Geometry::LineString(LineString::from(vec![
                (24.0, 57.0),
                (24.1, 57.1),
            ])))),
        ],
    };
    let err = agis_io::export(&mixed, &dir.path().join("m.shp"), None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("one kind of geometry") && err.contains("GeoJSON"),
        "{err}"
    );

    let mut points = mixed.clone();
    points.features.truncate(1);
    let done = agis_io::export_with(
        &points,
        &dir.path().join("p.shp"),
        &ExportOptions::default(),
    )
    .unwrap();
    assert!(
        done.warnings[0].contains("a_very_lon"),
        "{:?}",
        done.warnings
    );
    let back = agis_io::open(&dir.path().join("p.shp")).unwrap();
    assert_eq!(back.features[0].properties["a_very_lon"], "x");

    points.features.push(f(None));
    let err = agis_io::export(&points, &dir.path().join("n.shp"), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no geometry"), "{err}");
}

#[test]
fn unsupported_formats_name_the_supported_ones() {
    let err = agis_io::open(&path("README.md")).unwrap_err().to_string();
    assert!(err.contains("`md`") && err.contains("GeoJSON"), "{err}");
    let err = Format::from_name("gpkg").unwrap_err().to_string();
    assert!(err.contains("GeoPackage") && err.contains("later"), "{err}");
    let err = agis_io::open(&path("riga/no_such_file.geojson"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("no such file"), "{err}");
}

#[test]
fn open_warns_when_the_crs_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("lks.csv");
    std::fs::write(&csv, "name,x,y\na,506000,312000\n").unwrap();
    let o = agis_io::open_with(&csv, &OpenOptions::default()).unwrap();
    assert_eq!(o.layer.crs, None);
    assert!(o.warnings[0].contains("\"crs\": 3059"), "{:?}", o.warnings);
    let s = agis_io::summary(&o.layer);
    assert!(s["warnings"][0].as_str().unwrap().contains("no CRS"), "{s}");
    let err = agis_io::reproject(&o.layer, Crs::WGS84)
        .unwrap_err()
        .to_string();
    assert!(err.contains("has no CRS; pass `crs`"), "{err}");
}

#[test]
fn summary_and_inspect_stay_small() {
    for (file, features) in [
        ("riga/addresses_vzd.csv", 3000),
        ("riga/apkaimes_lks92.zip", 58),
        ("stress/ne10m_countries_nordic_baltic.geojson", 9),
    ] {
        let layer = agis_io::open(&path(file)).unwrap();
        let s = agis_io::summary(&layer);
        assert_eq!(s["features"], features, "{file}");
        let i = agis_io::inspect(&layer);
        let size = i.to_string().len();
        // About 2 000 tokens.
        assert!(size < 8_000, "{file}: inspect answer is {size} bytes");
        assert_eq!(i["features"], features);
        let size = agis_io::open_summary(&layer).to_string().len();
        assert!(size < 8_000, "{file}: open answer is {size} bytes");
    }
    let apk = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let s = agis_io::summary(&apk);
    assert_eq!(s["crs"]["epsg"], 3059);
    assert_eq!(s["crs"]["name"], "LKS92 / Latvia TM");
    assert_eq!(s["geometry_types"]["Polygon"], 58);
    assert_eq!(
        s["fields"],
        json!([{"name": "gid", "type": "integer"}, {"name": "apkaime", "type": "string"}])
    );
}

#[test]
fn inspect_reads_rows_and_chosen_fields() {
    let layer = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let ask = |fields: Option<&[&str]>, rows, offset| {
        let opts = agis_io::InspectOptions {
            fields: fields.map(|f| f.iter().map(|n| n.to_string()).collect()),
            rows,
            offset,
        };
        agis_io::inspect_with(&layer, &opts).map_err(|e| e.to_string())
    };
    let v = ask(Some(&["apkaime"]), Some(2), 57).unwrap();
    assert_eq!(v["features"], 58);
    assert_eq!(v["offset"], 57);
    assert_eq!(v["rows"].as_array().unwrap().len(), 1);
    assert!(v["rows"][0]["apkaime"].is_string(), "{v}");
    assert!(v["rows"][0].get("gid").is_none(), "{v}");
    // Without `fields`: whole features, the geometry described.
    let v = ask(None, Some(3), 0).unwrap();
    assert_eq!(v["rows"][2]["geometry"]["type"], "Polygon");
    assert!(v["rows"][2]["properties"]["gid"].is_number(), "{v}");
    // Without `rows`: the statistics of these fields only.
    let v = ask(Some(&["gid"]), None, 0).unwrap();
    assert_eq!(v["fields"].as_array().unwrap().len(), 1);
    assert!(v["fields"][0]["mean"].is_number(), "{v}");

    for (fields, rows, offset, expected) in [
        (Some(&["Gid"][..]), None, 0, "its fields are: gid, apkaime"),
        (Some(&[][..]), None, 0, "is empty"),
        (None, Some(0), 0, "from 1 to 200"),
        (None, Some(201), 0, "from 1 to 200"),
        (None, None, 5, "needs `rows`"),
    ] {
        let e = ask(fields, rows, offset).unwrap_err();
        assert!(e.contains(expected), "{e}");
    }
}

#[test]
fn inspect_warns_about_datum_shifts() {
    let mut layer = agis_io::open(&path("riga/depots_synthetic.csv")).unwrap();
    layer = agis_io::reproject(&layer, Crs::epsg(31467)).unwrap();
    let i = agis_io::inspect(&layer);
    let w = i["warnings"][0].as_str().unwrap();
    assert!(w.contains("seven-parameter"), "{w}");
    assert_eq!(i["crs"]["warning"], w);
    // export reports it too.
    let dir = tempfile::tempdir().unwrap();
    let done = agis_io::export_with(
        &layer,
        &dir.path().join("d.geojson"),
        &ExportOptions {
            crs: Some(Crs::WGS84),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        done.warnings[0].contains("EPSG:31467"),
        "{:?}",
        done.warnings
    );
}

#[test]
fn unknown_crs_in_a_file_is_a_warning_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let gj = dir.path().join("g.geojson");
    std::fs::write(
        &gj,
        r#"{"type": "FeatureCollection", "crs": {"type": "name", "properties": {"name": "EPSG:900913"}},
            "features": [{"type": "Feature", "properties": {}, "geometry": {"type": "Point", "coordinates": [2700000, 7700000]}}]}"#,
    )
    .unwrap();
    let o = agis_io::open_with(&gj, &OpenOptions::default()).unwrap();
    assert_eq!(o.layer.crs, None);
    assert!(o.warnings[0].contains("EPSG:900913"), "{:?}", o.warnings);
    let given = OpenOptions {
        crs: Some(Crs::epsg(900_913)),
        ..Default::default()
    };
    assert!(agis_io::open_with(&gj, &given).is_err());
}

fn point_layer(crs: Option<Crs>, props: serde_json::Value) -> Layer {
    Layer {
        id: "p".into(),
        crs,
        features: vec![Feature {
            geometry: Some(Geometry::Point(Point::new(506000.0, 312000.0))),
            properties: props.as_object().unwrap().clone(),
        }],
    }
}

#[test]
fn overwriting_a_shapefile_removes_sidecars_it_no_longer_has() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("b.shp");
    let with_crs = point_layer(Some(Crs::LKS92), json!({"n": 1}));
    agis_io::export_with(&with_crs, &out, &ExportOptions::default()).unwrap();
    assert!(dir.path().join("b.prj").exists());
    std::fs::write(dir.path().join("b.qix"), b"old index").unwrap();

    let without = point_layer(None, json!({"n": 2}));
    // Without overwrite, the old files (the .prj among them) are left alone.
    assert!(agis_io::export_with(&without, &out, &ExportOptions::default()).is_err());
    let opts = ExportOptions {
        policy: agis_io::WritePolicy {
            overwrite: true,
            ..Default::default()
        },
        ..Default::default()
    };
    agis_io::export_with(&without, &out, &opts).unwrap();
    assert!(!dir.path().join("b.prj").exists());
    assert!(!dir.path().join("b.qix").exists());
    let back = agis_io::open_with(&out, &OpenOptions::default()).unwrap();
    assert_eq!(back.layer.crs, None);
    assert_eq!(back.layer.features[0].properties["n"], 2);
}

#[test]
fn large_integers_keep_every_digit_in_a_shapefile() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("big.shp");
    let layer = point_layer(
        Some(Crs::LKS92),
        json!({"big": 1234567890123456789_i64, "small": 9007199254740992_i64}),
    );
    let done = agis_io::export_with(&layer, &out, &ExportOptions::default()).unwrap();
    assert!(
        done.warnings
            .iter()
            .any(|w| w.contains("2^53") && w.contains("big") && !w.contains("small")),
        "{:?}",
        done.warnings
    );
    let back = agis_io::open(&out).unwrap();
    let p = &back.features[0].properties;
    assert_eq!(p["big"], "1234567890123456789");
    assert_eq!(p["small"], 9007199254740992_i64);
}

#[test]
fn tsv_export_uses_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("a.tsv");
    let layer = point_layer(Some(Crs::LKS92), json!({"name": "a,b"}));
    agis_io::export_with(&layer, &out, &ExportOptions::default()).unwrap();
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.starts_with("name\tx\ty\n"), "{text}");
    let opts = OpenOptions {
        crs: Some(Crs::LKS92),
        ..Default::default()
    };
    let back = agis_io::open_with(&out, &opts).unwrap().layer;
    assert_eq!(back.features[0].properties["name"], "a,b");
    assert_eq!(back.features[0].geometry, layer.features[0].geometry);
}

#[test]
fn huge_precision_is_capped() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("p.geojson");
    let layer = point_layer(Some(Crs::LKS92), json!({}));
    let opts = ExportOptions {
        precision: Some(400),
        ..Default::default()
    };
    let done = agis_io::export_with(&layer, &out, &opts).unwrap();
    assert!(
        done.warnings.iter().any(|w| w.contains("using 15")),
        "{:?}",
        done.warnings
    );
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(!text.contains("NaN"), "{text}");
    serde_json::from_str::<serde_json::Value>(&text).unwrap();
}

#[test]
fn a_crs_that_does_not_fit_the_coordinates_is_refused() {
    // Metres in LKS-92 opened as degrees: an error, not a mismatch warning.
    let shp = path("riga/apkaimes_lks92.shp");
    let as_degrees = OpenOptions {
        crs: Some(Crs::WGS84),
        ..Default::default()
    };
    let e = agis_io::open_with(&shp, &as_degrees)
        .unwrap_err()
        .to_string();
    assert!(e.contains("are not degrees"), "{e}");

    // Degrees in a CSV opened as LKS-92.
    let csv = path("riga/addresses_vzd.csv");
    let as_lks = OpenOptions {
        crs: Some(Crs::LKS92),
        ..Default::default()
    };
    let e = agis_io::open_with(&csv, &as_lks).unwrap_err().to_string();
    assert!(e.contains("pass 4326"), "{e}");

    // A file that declares the wrong CRS keeps its data but loses the CRS, with a warning.
    let dir = tempfile::tempdir().unwrap();
    let gj = dir.path().join("g.geojson");
    std::fs::write(
        &gj,
        r#"{"type": "FeatureCollection", "crs": {"type": "name", "properties": {"name": "EPSG:3059"}},
            "features": [{"type": "Feature", "properties": {}, "geometry": {"type": "Point", "coordinates": [24.1, 56.95]}}]}"#,
    )
    .unwrap();
    let o = agis_io::open_with(&gj, &OpenOptions::default()).unwrap();
    assert_eq!(o.layer.crs, None);
    assert_eq!(o.layer.features.len(), 1);
    assert!(
        o.warnings.iter().any(|w| w.contains("the file says")),
        "{:?}",
        o.warnings
    );
}

#[test]
fn one_placeholder_row_does_not_condemn_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("p.csv");
    std::fs::write(&csv, "x,y\n506000,312000\n507000,313000\n0,0\n").unwrap();
    let opts = OpenOptions {
        crs: Some(Crs::LKS92),
        ..Default::default()
    };
    let o = agis_io::open_with(&csv, &opts).unwrap();
    assert_eq!(o.layer.crs, Some(Crs::LKS92));
    assert!(
        o.warnings
            .iter()
            .any(|w| w.contains("exactly 0,0 (features 2)")),
        "{:?}",
        o.warnings
    );

    // The same in a file that declares its CRS: the CRS is kept.
    let gj = dir.path().join("g.geojson");
    std::fs::write(
        &gj,
        r#"{"type": "FeatureCollection", "crs": {"type": "name", "properties": {"name": "EPSG:3059"}},
            "features": [
              {"type": "Feature", "properties": {}, "geometry": {"type": "Point", "coordinates": [506000, 312000]}},
              {"type": "Feature", "properties": {}, "geometry": {"type": "Point", "coordinates": [507000, 313000]}},
              {"type": "Feature", "properties": {}, "geometry": {"type": "Point", "coordinates": [0, 0]}}]}"#,
    )
    .unwrap();
    let o = agis_io::open_with(&gj, &OpenOptions::default()).unwrap();
    assert_eq!(o.layer.crs, Some(Crs::LKS92));
    assert!(
        o.warnings.iter().any(|w| w.contains("features 2")),
        "{:?}",
        o.warnings
    );
}

#[test]
fn swapped_and_zero_coordinates_are_flagged_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("swapped.csv");
    // Riga with the values of lat and lon swapped, and an empty position written as 0,0.
    std::fs::write(&csv, "name,lat,lon\nriga,24.1,56.95\nnone,0,0\n").unwrap();
    let o = agis_io::open_with(&csv, &OpenOptions::default()).unwrap();
    let w = o.warnings.join("\n");
    assert!(w.contains("wrong order"), "{w}");
    assert!(w.contains("exactly 0,0"), "{w}");
}

#[test]
fn opens_lks_2020_shapefiles() {
    let dir = tempfile::tempdir().unwrap();
    for ext in ["shp", "shx", "dbf", "cpg"] {
        std::fs::copy(
            path(&format!("riga/apkaimes_lks92.{ext}")),
            dir.path().join(format!("a.{ext}")),
        )
        .unwrap();
    }
    std::fs::write(
        dir.path().join("a.prj"),
        r#"PROJCS["LKS-2020_Latvia_TM",GEOGCS["LKS-2020",DATUM["Latvian_coordinate_system_2020",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",-6000000.0],PARAMETER["Central_Meridian",24.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#,
    )
    .unwrap();
    let o = agis_io::open_with(&dir.path().join("a.shp"), &OpenOptions::default()).unwrap();
    assert_eq!(o.layer.crs, Some(Crs::epsg(10306)), "{:?}", o.warnings);

    // Exported to LKS-92, it says how: a null shift, off by up to 0.15 m.
    let out = dir.path().join("b.geojson");
    let done = agis_io::export_with(
        &o.layer,
        &out,
        &ExportOptions {
            crs: Some(Crs::LKS92),
            ..Default::default()
        },
    )
    .unwrap();
    let t = done.transformation.expect("reprojected");
    assert_eq!((t.method, t.accuracy_m), ("null datum shift", Some(0.15)));
    assert!(
        done.warnings.iter().any(|w| w.contains("EPSG:10838")),
        "{:?}",
        done.warnings
    );
}

#[test]
fn projected_geojson_is_written_with_a_warning() {
    let src = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let done = agis_io::export_with(
        &src,
        &dir.path().join("p.geojson"),
        &ExportOptions::default(),
    )
    .unwrap();
    assert!(
        done.warnings.iter().any(|w| w.contains("RFC 7946")),
        "{:?}",
        done.warnings
    );
    let wgs = ExportOptions {
        crs: Some(Crs::WGS84),
        ..Default::default()
    };
    let done = agis_io::export_with(&src, &dir.path().join("w.geojson"), &wgs).unwrap();
    assert!(!done.warnings.iter().any(|w| w.contains("RFC 7946")));
}

#[test]
fn csv_keeps_its_crs_in_a_prj() {
    let src = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("c.csv");
    let done = agis_io::export_with(&src, &csv, &ExportOptions::default()).unwrap();
    assert!(
        done.files.iter().any(|f| f.ends_with("c.prj")),
        "{:?}",
        done.files
    );
    let back = agis_io::open_with(&csv, &OpenOptions::default()).unwrap();
    assert_eq!(back.layer.crs, Some(Crs::LKS92), "{:?}", back.warnings);

    // Next to a Shapefile of the same name, the `.prj` is the Shapefile's.
    agis_io::export_with(&src, &dir.path().join("s.shp"), &ExportOptions::default()).unwrap();
    let done = agis_io::export_with(
        &src,
        &dir.path().join("s.csv"),
        &ExportOptions {
            crs: Some(Crs::WGS84),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        done.warnings
            .iter()
            .any(|w| w.contains("belongs to a Shapefile")),
        "{:?}",
        done.warnings
    );
    assert!(!done.files.iter().any(|f| f.ends_with(".prj")));
    let shp = agis_io::open(&dir.path().join("s.shp")).unwrap();
    assert_eq!(shp.crs, Some(Crs::LKS92));
}

#[test]
fn coarse_rounding_that_breaks_polygons_is_reported() {
    use agis_core::geo_types::polygon;
    let thin = Layer {
        id: "t".into(),
        crs: Some(Crs::LKS92),
        features: vec![Feature {
            geometry: Some(Geometry::Polygon(
                polygon![(x: 500_000.0, y: 300_000.0), (x: 500_010.0, y: 300_000.4), (x: 500_020.0, y: 300_000.0)],
            )),
            properties: Default::default(),
        }],
    };
    let dir = tempfile::tempdir().unwrap();
    let opts = |p| ExportOptions {
        precision: Some(p),
        ..Default::default()
    };
    let done = agis_io::export_with(&thin, &dir.path().join("a.csv"), &opts(0)).unwrap();
    assert!(
        done.warnings.iter().any(|w| w.contains("0 decimals")),
        "{:?}",
        done.warnings
    );
    let done = agis_io::export_with(&thin, &dir.path().join("b.csv"), &opts(2)).unwrap();
    assert!(!done.warnings.iter().any(|w| w.contains("decimals")));
}

/// `0.0` beside `-0.0` made the validity check panic (#62).
#[test]
fn negative_zeros_are_read_as_zeros() {
    let dir = tempfile::tempdir().unwrap();
    let geojson = dir.path().join("z.geojson");
    std::fs::write(
        &geojson,
        r#"{"type":"Feature","properties":{},"geometry":{"type":"MultiPolygon","coordinates":[
            [[[-0.0,1.0],[1.0,-1.0],[2.0,-2.0],[-0.0,1.0]]],
            [[[0.0,-0.0],[2.0,-0.0],[-0.0,-0.0],[0.0,-0.0]]]]}}"#,
    )
    .unwrap();
    let csv = dir.path().join("z.csv");
    std::fs::write(
        &csv,
        "id,wkt\n1,\"MULTIPOLYGON(((-0.0 1,1 -1,2 -2,-0.0 1)),((0 -0.0,2 -0.0,-0.0 -0.0,0 -0.0)))\"\n",
    )
    .unwrap();
    for file in [geojson, csv] {
        let layer = agis_io::open(&file).unwrap();
        // It has polygons without area, so it is invalid, not a panic.
        assert_eq!(agis_io::geometry_check(&layer)["invalid"]["count"], 1);
    }
}

/// The default rounding used to write such a polygon as an invalid one, without a word.
#[test]
fn default_rounding_keeps_valid_polygons_valid() {
    use agis_core::geo_types::{Coord, polygon};
    use geo::{MapCoords, Validation};
    // An hourglass with a neck of 0.03 mm, which 4 decimals close.
    let (x, y) = (500_000.0, 300_000.0);
    let neck = polygon![
        (x: x, y: y), (x: x + 10.0, y: y), (x: x + 5.00003, y: y + 5.0),
        (x: x + 10.0, y: y + 10.0), (x: x, y: y + 10.0), (x: x + 5.0, y: y + 5.0)
    ];
    let square = polygon![(x: x, y: y), (x: x, y: y - 1.23456789), (x: x + 9.0, y: y)];
    let layer = |polygons: Vec<agis_core::geo_types::Polygon<f64>>| Layer {
        id: "n".into(),
        crs: Some(Crs::LKS92),
        features: polygons
            .into_iter()
            .map(|p| Feature {
                geometry: Some(p.into()),
                properties: Default::default(),
            })
            .collect(),
    };
    let dir = tempfile::tempdir().unwrap();
    for name in ["n.geojson", "n.csv"] {
        let file = dir.path().join(name);
        let both = layer(vec![square.clone(), neck.clone()]);
        let done = agis_io::export_with(&both, &file, &ExportOptions::default()).unwrap();
        assert!(
            done.warnings
                .iter()
                .any(|w| w.contains("5 decimals instead of 4") && w.contains("features 1")),
            "{name}: {:?}",
            done.warnings
        );
        for f in agis_io::open(&file).unwrap().features {
            assert!(f.geometry.unwrap().is_valid(), "{name}");
        }
        // Every feature gets the same number of decimals.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("299998.76543"), "{text}");
    }
    // The same in degrees, in parts of a multipolygon and a collection, and a neck that takes
    // more than one more decimal.
    let small = |p: &agis_core::geo_types::Polygon<f64>| {
        p.map_coords(|c| Coord {
            x: 24.0 + (c.x - x) * 1e-5,
            y: 56.0 + (c.y - y) * 1e-5,
        })
    };
    let narrow = polygon![
        (x: x, y: y), (x: x + 10.0, y: y), (x: x + 5.0000003, y: y + 5.0),
        (x: x + 10.0, y: y + 10.0), (x: x, y: y + 10.0), (x: x + 5.0, y: y + 5.0)
    ];
    let far = square.map_coords(|c| Coord {
        x: c.x + 100.0,
        y: c.y,
    });
    let multi = Geometry::from(geo::MultiPolygon(vec![far, narrow.clone()]));
    let collection = Geometry::GeometryCollection(geo::GeometryCollection(vec![narrow.into()]));
    // Next to longitude 0 numbers are finer than any rounding: written as they are.
    let zero = polygon![
        (x: 0.0, y: 1.0), (x: 1e-3, y: 1.0), (x: 2e-17, y: 1.5),
        (x: 1e-3, y: 2.0), (x: 0.0, y: 2.0), (x: 1e-17, y: 1.5)
    ];
    assert!(zero.is_valid());
    for (name, crs, g, decimals) in [
        (
            "degrees",
            Crs::WGS84,
            small(&neck).into(),
            "10 decimals instead of 9",
        ),
        (
            "zero",
            Crs::WGS84,
            zero.into(),
            "are not rounded to 9 decimals",
        ),
        ("multi", Crs::LKS92, multi, "7 decimals instead of 4"),
        (
            "collection",
            Crs::LKS92,
            collection,
            "7 decimals instead of 4",
        ),
    ] {
        let mut one = layer(vec![]);
        one.crs = Some(crs);
        one.features = vec![Feature {
            geometry: Some(g),
            properties: Default::default(),
        }];
        let file = dir.path().join(format!("{name}.geojson"));
        let done = agis_io::export_with(&one, &file, &ExportOptions::default()).unwrap();
        assert!(
            done.warnings.iter().any(|w| w.contains(decimals)),
            "{name}: {:?}",
            done.warnings
        );
        for f in agis_io::open(&file).unwrap().features {
            assert!(f.geometry.unwrap().is_valid(), "{name}");
        }
    }
    // Nothing breaks: 4 decimals, no warning.
    let file = dir.path().join("s.geojson");
    let done = agis_io::export_with(&layer(vec![square]), &file, &ExportOptions::default());
    assert!(
        !done
            .unwrap()
            .warnings
            .iter()
            .any(|w| w.contains("decimals"))
    );
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("299998.7654]")
    );
}

#[test]
fn shapefile_says_which_polygon_parts_it_leaves_out() {
    use agis_core::geo_types::{MultiPolygon, Polygon, polygon};
    let layer = Layer {
        id: "m".into(),
        crs: Some(Crs::LKS92),
        features: vec![Feature {
            geometry: Some(Geometry::MultiPolygon(MultiPolygon(vec![
                polygon![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 1.0, y: 1.0)],
                Polygon::new(LineString(vec![]), vec![]),
            ]))),
            properties: Default::default(),
        }],
    };
    let dir = tempfile::tempdir().unwrap();
    let done =
        agis_io::export_with(&layer, &dir.path().join("m.shp"), &ExportOptions::default()).unwrap();
    assert!(
        done.warnings
            .iter()
            .any(|w| w.contains("rings with fewer than 3 points, which were left out (features 0)")),
        "{:?}",
        done.warnings
    );
}

#[test]
fn export_to_a_crs_needs_the_crs_of_the_layer() {
    let layer = Layer {
        id: "p".into(),
        crs: None,
        features: vec![Feature {
            geometry: Some(Geometry::Point(Point::new(506000.0, 312000.0))),
            properties: Default::default(),
        }],
    };
    let dir = tempfile::tempdir().unwrap();
    let opts = ExportOptions {
        crs: Some(Crs::WGS84),
        ..Default::default()
    };
    assert!(agis_io::export_with(&layer, &dir.path().join("p.geojson"), &opts).is_err());
}

#[test]
fn open_and_inspect_check_geometries() {
    use agis_core::geo_types::{MultiPolygon, polygon};
    let bowtie = polygon![(x: 0.0, y: 0.0), (x: 2.0, y: 2.0), (x: 2.0, y: 0.0), (x: 0.0, y: 2.0)];
    let square = polygon![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 1.0, y: 1.0), (x: 0.0, y: 1.0)];
    let f = |g: Option<Geometry>| Feature {
        geometry: g,
        properties: Default::default(),
    };
    let layer = Layer {
        id: "g".into(),
        crs: Some(Crs::LKS92),
        features: vec![
            f(Some(Geometry::Polygon(square))),
            f(None),
            f(Some(Geometry::MultiPolygon(MultiPolygon(vec![])))),
            f(Some(Geometry::Polygon(bowtie))),
        ],
    };
    for answer in [agis_io::open_summary(&layer), agis_io::inspect(&layer)] {
        let c = &answer["geometry_check"];
        assert_eq!(c["null"], json!({"count": 1, "first": 1}), "{answer}");
        assert_eq!(c["empty"], json!({"count": 1, "first": 2}), "{answer}");
        assert_eq!(c["invalid"]["count"], 1, "{answer}");
        assert_eq!(c["invalid"]["first"], 3, "{answer}");
        assert!(c["invalid"]["reason"].is_string(), "{answer}");
    }
    let ok = agis_io::open_summary(&agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap());
    assert_eq!(ok["geometry_check"]["invalid"], json!({"count": 0}));
}

#[test]
fn a_csv_without_crs_does_not_keep_an_old_prj() {
    let src = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("z.tsv");
    agis_io::export_with(&src, &csv, &ExportOptions::default()).unwrap();
    assert!(dir.path().join("z.prj").exists(), "a TSV writes a .prj too");
    let mut table = src.clone();
    table.crs = None;
    for f in &mut table.features {
        f.geometry = None;
    }
    let over = ExportOptions {
        policy: agis_io::WritePolicy {
            overwrite: true,
            ..Default::default()
        },
        ..Default::default()
    };
    agis_io::export_with(&table, &csv, &over).unwrap();
    assert!(!dir.path().join("z.prj").exists(), "the old .prj is gone");
    assert_eq!(agis_io::open(&csv).unwrap().crs, None);
}

#[test]
fn a_prj_of_an_upper_case_shapefile_is_not_the_csvs() {
    let src = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("D.SHP"), b"").unwrap();
    let wgs = ExportOptions {
        crs: Some(Crs::WGS84),
        ..Default::default()
    };
    let done = agis_io::export_with(&src, &dir.path().join("D.csv"), &wgs).unwrap();
    assert!(
        done.warnings
            .iter()
            .any(|w| w.contains("belongs to a Shapefile")),
        "{:?}",
        done.warnings
    );
    std::fs::write(
        dir.path().join("D.prj"),
        r#"PROJCS["LKS_1992_Latvia_TM",GEOGCS["GCS_LKS_1992"]]"#,
    )
    .unwrap();
    let o = agis_io::open_with(&dir.path().join("D.csv"), &OpenOptions::default()).unwrap();
    assert_eq!(
        o.layer.crs,
        Some(Crs::WGS84),
        "assumed from the degrees, not the .prj"
    );
    assert!(
        o.warnings
            .iter()
            .any(|w| w.contains("not used for this CSV")),
        "{:?}",
        o.warnings
    );
}

#[test]
fn engine_versions_are_known() {
    assert!(
        !agis_io::crs::ENGINE.contains("unknown"),
        "{}",
        agis_io::crs::ENGINE
    );
    let src = agis_io::open(&path("riga/apkaimes_lks92.shp")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let wgs = ExportOptions {
        crs: Some(Crs::WGS84),
        ..Default::default()
    };
    let done = agis_io::export_with(&src, &dir.path().join("e.geojson"), &wgs).unwrap();
    assert_eq!(done.engine, Some(agis_io::crs::ENGINE));
}

#[test]
fn export_warns_when_long_edges_move() {
    let zones = agis_io::open(&path("riga/delivery_zones_synthetic.geojson")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let export = |layer: &Layer, crs: u32| {
        let opts = ExportOptions {
            crs: Some(Crs::epsg(crs)),
            ..Default::default()
        };
        let file = dir.path().join(format!("{}_{crs}.geojson", layer.id));
        agis_io::export_with(layer, &file, &opts).unwrap().warnings
    };
    let moved = |w: &[String]| {
        w.iter()
            .any(|w| w.contains("long edges moved by up to 5.9 m"))
    };
    let w = export(&zones, 3059);
    assert!(moved(&w), "{w:?}");
    // Once `reproject` has added vertices, the way back is quiet.
    let (mut dense, _) = agis_io::reproject_edges(&zones, Crs::LKS92, true).unwrap();
    dense.id = "dense".into();
    let w = export(&dense, 4326);
    assert!(!w.iter().any(|w| w.contains("long edges")), "{w:?}");
}
