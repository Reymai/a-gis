//! Stage 0 risk probe. Not part of the engine.
//!
//! `geom <in_dir> <out_dir>`: runs buffers and boolean operations of `geo` on real
//! polygons, writes every result as GeoJSON and the timings as JSON. tools/risk_check.py
//! repeats each operation with GEOS and compares.
//!
//! `proj <points.csv>`: reads `epsg,lon,lat` rows and prints `epsg,lon,lat,x,y` computed
//! with proj4rs from the crs-definitions proj4 strings (or `err` when it fails).

use geo::Geometry;
use geo::{
    Area, BooleanOps, BoundingRect, Buffer, Intersects, MultiPolygon, Validation, unary_union,
};
use std::{collections::BTreeMap, fs, path::Path, time::Instant};

fn read(path: &Path) -> Vec<(serde_json::Map<String, serde_json::Value>, Geometry<f64>)> {
    let fc: geojson::FeatureCollection = fs::read_to_string(path).unwrap().parse().unwrap();
    fc.features
        .into_iter()
        .filter_map(|f| {
            let g = Geometry::<f64>::try_from(f.geometry?).unwrap();
            Some((f.properties.unwrap_or_default(), g))
        })
        .collect()
}

fn mp(g: &Geometry<f64>) -> MultiPolygon<f64> {
    match g {
        Geometry::Polygon(p) => MultiPolygon(vec![p.clone()]),
        Geometry::MultiPolygon(m) => m.clone(),
        other => panic!("not a polygon: {other:?}"),
    }
}

struct Out {
    dir: String,
    report: BTreeMap<String, serde_json::Value>,
}

impl Out {
    fn write(&mut self, name: &str, items: Vec<(serde_json::Value, MultiPolygon<f64>)>, ms: f64) {
        let invalid = items.iter().filter(|(_, g)| !g.is_valid()).count();
        let area: f64 = items.iter().map(|(_, g)| g.unsigned_area()).sum();
        let feats: Vec<geojson::Feature> = items
            .into_iter()
            .map(|(key, g)| {
                let mut props = serde_json::Map::new();
                props.insert("key".into(), key);
                geojson::Feature {
                    geometry: Some(geojson::Geometry::from(&Geometry::MultiPolygon(g))),
                    properties: Some(props),
                    ..Default::default()
                }
            })
            .collect();
        let n = feats.len();
        let fc = geojson::FeatureCollection {
            features: feats,
            bbox: None,
            foreign_members: None,
        };
        fs::write(format!("{}/{name}.geojson", self.dir), fc.to_string()).unwrap();
        self.report.insert(
            name.into(),
            serde_json::json!({"ms": ms, "features": n, "invalid": invalid, "area": area}),
        );
        eprintln!("{name:32} {n:5} features  {invalid:3} invalid  {ms:9.1} ms");
    }
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let r = f();
    (r, t.elapsed().as_secs_f64() * 1000.0)
}

fn geom(input: &Path, out_dir: &str) {
    let apk = read(&input.join("apkaimes_lks92.geojson"));
    let comp = read(&input.join("competitors_lks92.geojson"));
    let river = read(&input.join("river_lks92.geojson"));
    let zones = read(&input.join("zones_lks92.geojson"));
    let countries = read(&input.join("countries_3035.geojson"));
    let key = |p: &serde_json::Map<String, serde_json::Value>, k: &str| {
        p.get(k).cloned().unwrap_or_default()
    };
    let mut o = Out {
        dir: out_dir.into(),
        report: BTreeMap::new(),
    };

    for (name, d) in [("buf_apk_p1000", 1000.0), ("buf_apk_m200", -200.0)] {
        let (r, ms) = timed(|| {
            apk.iter()
                .map(|(p, g)| (key(p, "gid"), g.buffer(d)))
                .collect()
        });
        o.write(name, r, ms);
    }
    let (comp_buf, ms) = timed(|| {
        let bufs: Vec<_> = comp.iter().map(|(_, g)| g.buffer(1000.0)).collect();
        unary_union(bufs.iter())
    });
    o.write(
        "buf_comp_1000_union",
        vec![("all".into(), comp_buf.clone())],
        ms,
    );
    let (r, ms) = timed(|| {
        river
            .iter()
            .map(|(_, g)| ("river".into(), g.buffer(200.0)))
            .collect()
    });
    o.write("buf_river_200", r, ms);
    for (name, d) in [
        ("buf_countries_p5000", 5000.0),
        ("buf_countries_m2000", -2000.0),
    ] {
        let (r, ms) = timed(|| {
            countries
                .iter()
                .map(|(p, g)| (key(p, "ADMIN"), g.buffer(d)))
                .collect()
        });
        o.write(name, r, ms);
    }

    let (r, ms) = timed(|| {
        apk.iter()
            .map(|(p, g)| (key(p, "gid"), mp(g).difference(&comp_buf)))
            .collect()
    });
    o.write("diff_apk_minus_comp", r, ms);
    let (r, ms) = timed(|| {
        let polys: Vec<_> = apk.iter().map(|(_, g)| mp(g)).collect();
        unary_union(polys.iter())
    });
    o.write("dissolve_apk", vec![("all".into(), r)], ms);
    let (r, ms) = timed(|| {
        let mut out = vec![];
        for (pa, a) in &apk {
            for (pz, z) in &zones {
                if a.bounding_rect()
                    .unwrap()
                    .intersects(&z.bounding_rect().unwrap())
                {
                    let ix = mp(a).intersection(&mp(z));
                    if ix.unsigned_area() > 0.0 {
                        // same filter as the GEOS side
                        out.push((
                            format!("{}|{}", key(pa, "gid"), key(pz, "depot").as_str().unwrap())
                                .into(),
                            ix,
                        ));
                    }
                }
            }
        }
        out
    });
    o.write("ix_apk_zones", r, ms);
    let (r, ms) = timed(|| {
        let bufs: Vec<_> = countries.iter().map(|(_, g)| g.buffer(5000.0)).collect();
        unary_union(bufs.iter())
    });
    o.write("union_countries_p5000", vec![("all".into(), r)], ms);
    let get = |n: &str| mp(&countries.iter().find(|(p, _)| p["ADMIN"] == n).unwrap().1);
    let (r, ms) = timed(|| get("Norway").difference(&get("Sweden").buffer(20000.0)));
    o.write(
        "diff_norway_minus_sweden20k",
        vec![("Norway".into(), r)],
        ms,
    );
    let (r, ms) = timed(|| get("Finland").intersection(&get("Sweden").buffer(50000.0)));
    o.write("ix_finland_sweden50k", vec![("Finland".into(), r)], ms);

    // Robustness: near-coincident edges. Every pair of touching neighbourhoods, the second
    // shifted by a tiny offset, through union, intersection and difference. Counts panics
    // and invalid outputs; there is nothing to compare against, the point is not to crash.
    let mut stats = serde_json::Map::new();
    for eps in [1e-9, 1e-6, 1e-3] {
        let (mut pairs, mut panics, mut invalid) = (0, 0, 0);
        let t = Instant::now();
        for (i, (_, a)) in apk.iter().enumerate() {
            for (_, b) in apk.iter().skip(i + 1) {
                if !a
                    .bounding_rect()
                    .unwrap()
                    .intersects(&b.bounding_rect().unwrap())
                {
                    continue;
                }
                pairs += 1;
                let (a, b) = (mp(a), mp(b));
                let b = geo::Translate::translate(&b, eps, eps);
                let r = std::panic::catch_unwind(|| {
                    [a.union(&b), a.intersection(&b), a.difference(&b)]
                });
                match r {
                    Ok(rs) => invalid += rs.iter().filter(|g| !g.is_valid()).count(),
                    Err(_) => panics += 1,
                }
            }
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "near-coincident eps={eps:e}: {pairs} pairs, {panics} panics, {invalid} invalid, {ms:.0} ms"
        );
        stats.insert(
            format!("{eps:e}"),
            serde_json::json!({"pairs": pairs, "panics": panics, "invalid": invalid, "ms": ms}),
        );
    }
    o.report.insert("near_coincident".into(), stats.into());

    fs::write(
        format!("{out_dir}/geo_report.json"),
        serde_json::to_string_pretty(&o.report).unwrap(),
    )
    .unwrap();
}

fn proj(csv: &Path) {
    let wgs = proj4rs::Proj::from_proj_string("+proj=longlat +datum=WGS84 +no_defs").unwrap();
    println!("epsg,lon,lat,x,y");
    for line in fs::read_to_string(csv).unwrap().lines().skip(1) {
        let v: Vec<&str> = line.split(',').collect();
        let (epsg, lon, lat): (u16, f64, f64) = (
            v[0].parse().unwrap(),
            v[1].parse().unwrap(),
            v[2].parse().unwrap(),
        );
        let res = proj4rs::Proj::from_epsg_code(epsg)
            .map_err(|e| e.to_string())
            .and_then(|dst| {
                let mut pt = (lon.to_radians(), lat.to_radians(), 0.0);
                proj4rs::transform::transform(&wgs, &dst, &mut pt).map_err(|e| e.to_string())?;
                Ok(if dst.is_latlong() {
                    (pt.0.to_degrees(), pt.1.to_degrees())
                } else {
                    (pt.0, pt.1)
                })
            });
        match res {
            Ok((x, y)) => println!("{epsg},{lon},{lat},{x:.6},{y:.6}"),
            Err(e) => println!("{epsg},{lon},{lat},err,{}", e.replace(',', ";")),
        }
    }
}

/// Prints `epsg,proj4` for each code, as proj4rs gets it from crs-definitions.
fn defs(codes: &[String]) {
    for c in codes {
        let def = crs_definitions::from_code(c.parse().unwrap()).expect("unknown EPSG code");
        println!("{c},{}", def.proj4);
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("geom") => geom(Path::new(&a[2]), &a[3]),
        Some("proj") => proj(Path::new(&a[2])),
        Some("defs") => defs(&a[2..]),
        _ => eprintln!(
            "usage: risk_probe geom <in_dir> <out_dir> | proj <points.csv> | defs <epsg>..."
        ),
    }
}
