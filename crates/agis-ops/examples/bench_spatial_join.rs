//! Benchmark from the spec: spatial join of 1 million points with 1 000 polygons in under
//! 5 seconds on an ordinary laptop.
//!
//! `cargo run --release -p agis-ops --example bench_spatial_join [-- --max-seconds 5]`
//!
//! The polygons tile a 40 × 25 km area: 1 km cells whose shared edges are jagged (25 vertices
//! per side, 100 per polygon), so point-in-polygon tests are not trivially rectangular. The
//! points are uniform over an area 5 % larger, so some match nothing. Everything is generated
//! from a fixed seed. Prints one JSON line; with `--max-seconds`, exits 1 when slower.

use agis_core::geo_types::{Coord, Geometry, LineString, Point, Polygon};
use agis_core::{Crs, Feature, Layer};
use agis_ops::{Layers, Limits};
use serde_json::{Map, Value, json};
use std::time::Instant;

/// musl's allocator is slow when several threads allocate; see docs/stack.md.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const COLS: usize = 40;
const ROWS: usize = 25;
const CELL: f64 = 1000.0;
const STEPS: usize = 25;
const POINTS: usize = 1_000_000;

/// SplitMix64: a small deterministic generator.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as f64 / u64::MAX as f64
    }
}

/// Offset of the k-th vertex of a shared edge; the same for both cells that share it.
fn wobble(a: usize, b: usize, k: usize, vertical: bool) -> f64 {
    if k == 0 || k == STEPS {
        return 0.0;
    }
    let mut r = Rng((a as u64) << 40 ^ (b as u64) << 20 ^ (k as u64) << 1 ^ u64::from(vertical));
    (r.next() - 0.5) * CELL * 0.2
}

/// Vertices along the bottom edge of cell (i, j), left to right.
fn horizontal(i: usize, j: usize) -> Vec<Coord<f64>> {
    (0..=STEPS)
        .map(|k| Coord {
            x: (i as f64 + k as f64 / STEPS as f64) * CELL,
            y: j as f64 * CELL + wobble(i, j, k, false),
        })
        .collect()
}

/// Vertices along the left edge of cell (i, j), bottom to top.
fn vertical(i: usize, j: usize) -> Vec<Coord<f64>> {
    (0..=STEPS)
        .map(|k| Coord {
            x: i as f64 * CELL + wobble(i, j, k, true),
            y: (j as f64 + k as f64 / STEPS as f64) * CELL,
        })
        .collect()
}

fn polygons() -> Layer {
    let mut features = vec![];
    for j in 0..ROWS {
        for i in 0..COLS {
            let mut ring = horizontal(i, j);
            ring.extend(vertical(i + 1, j).into_iter().skip(1));
            ring.extend(horizontal(i, j + 1).into_iter().rev().skip(1));
            ring.extend(vertical(i, j).into_iter().rev().skip(1));
            let mut properties = Map::new();
            properties.insert("zone".into(), Value::from(j * COLS + i + 1));
            features.push(Feature {
                geometry: Some(Geometry::Polygon(Polygon::new(LineString(ring), vec![]))),
                properties,
            });
        }
    }
    Layer {
        id: "zones".into(),
        crs: Some(Crs::LKS92),
        features,
    }
}

fn points() -> Layer {
    let mut rng = Rng(42);
    let (w, h) = (COLS as f64 * CELL, ROWS as f64 * CELL);
    let features = (0..POINTS)
        .map(|n| {
            let mut properties = Map::new();
            properties.insert("id".into(), Value::from(n + 1));
            Feature {
                geometry: Some(Geometry::Point(Point::new(
                    -0.025 * w + rng.next() * 1.05 * w,
                    -0.025 * h + rng.next() * 1.05 * h,
                ))),
                properties,
            }
        })
        .collect();
    Layer {
        id: "points".into(),
        crs: Some(Crs::LKS92),
        features,
    }
}

struct Data(Layer, Layer);
impl Layers for Data {
    fn layer(&self, name: &str) -> agis_core::Result<&Layer> {
        Ok(if name == "points" { &self.0 } else { &self.1 })
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let max: Option<f64> = args
        .iter()
        .position(|a| a == "--max-seconds")
        .and_then(|i| args.get(i + 1))
        .map(|s| s.parse().expect("--max-seconds takes a number"));
    let data = Data(points(), polygons());
    let params = json!({"input": "points", "join": "zones", "predicate": "within"});
    let t = Instant::now();
    let out = agis_ops::execute(
        "spatial_join",
        params.as_object().unwrap().clone(),
        &data,
        Limits::default(),
    )
    .expect("spatial_join");
    let secs = t.elapsed().as_secs_f64();
    let matched = out
        .layer
        .features
        .iter()
        .filter(|f| !f.properties["zone"].is_null())
        .count();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!(
        "{}",
        json!({"points": POINTS, "polygons": COLS * ROWS, "vertices_per_polygon": 4 * STEPS,
            "matched": matched, "seconds": (secs * 1000.0).round() / 1000.0, "threads": threads})
    );
    if let Some(m) = max
        && secs > m
    {
        eprintln!("spatial join took {secs:.2} s, more than {m} s");
        std::process::exit(1);
    }
}
