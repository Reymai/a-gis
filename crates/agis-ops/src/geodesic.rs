//! Distances and buffers in metres for layers in longitude/latitude, on the WGS84 ellipsoid.
//!
//! An edge is straight in longitude/latitude, as everywhere else in A-GIS, so what intersects is
//! at distance 0. Distances search in 3D (Earth-centred coordinates, where neither the poles nor
//! the antimeridian are special) and measure the closest points with a geodesic. Buffers are made
//! in azimuthal equidistant projections centred on pieces of the feature at most
//! [`LOCAL_RADIUS_M`] in radius, where distances from the piece are true.

use crate::index::{Index, Pos, PreparedArea, envelope};
use crate::ops::overlay::union_all;
use crate::par;
use agis_core::geo_types::{Coord, Geometry, LineString, MultiPolygon, Point, Polygon, Rect};
use agis_core::{Feature, geom};
use geo::algorithm::buffer::{BufferStyle, LineCap, LineJoin};
use geo::orient::{Direction, Orient};
use geo::{Bearing, BooleanOps, Buffer, Destination, Distance, Geodesic, Intersects, Simplify};
use rstar::{AABB, Envelope, PointDistance, RTree, RTreeObject};

type V3 = [f64; 3];

const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;
const E2: f64 = F * (2.0 - F);
/// The largest radius of curvature of the ellipsoid (at the poles), rounded up.
const MAX_CURVATURE_RADIUS: f64 = 6_399_600.0;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// `a + t·d`
fn along(a: V3, d: V3, t: f64) -> V3 {
    [a[0] + t * d[0], a[1] + t * d[1], a[2] + t * d[2]]
}

fn lerp(a: Coord<f64>, b: Coord<f64>, t: f64) -> Coord<f64> {
    if t == 0.0 {
        a
    } else if t == 1.0 {
        b
    } else {
        a + (b - a) * t
    }
}

/// Earth-centred coordinates of a longitude/latitude, and their derivatives by each radian.
fn ecef(c: Coord<f64>) -> (V3, V3, V3) {
    let (sl, cl) = c.x.to_radians().sin_cos();
    let (sp, cp) = c.y.to_radians().sin_cos();
    let w2 = 1.0 - E2 * sp * sp;
    let n = A / w2.sqrt();
    let m = A * (1.0 - E2) / (w2 * w2.sqrt());
    (
        [n * cp * cl, n * cp * sl, n * (1.0 - E2) * sp],
        [-n * cp * sl, n * cp * cl, 0.0],
        [-m * sp * cl, -m * sp * sl, m * cp],
    )
}

fn position(c: Coord<f64>) -> V3 {
    ecef(c).0
}

fn from_ecef(p: V3) -> Coord<f64> {
    Coord {
        x: p[1].atan2(p[0]).to_degrees(),
        y: p[2]
            .atan2(p[0].hypot(p[1]) * (1.0 - E2))
            .to_degrees()
            .clamp(-90.0, 90.0),
    }
}

fn ground(a: Coord<f64>, b: Coord<f64>) -> f64 {
    Geodesic.distance(Point(a), Point(b))
}

/// A lower bound of the geodesic distance between points `chord` metres apart in 3D: no path on
/// the ellipsoid bends less than a circle of the largest radius of curvature.
fn at_least(chord: f64) -> f64 {
    let r2 = 2.0 * MAX_CURVATURE_RADIUS;
    r2 * (chord.max(0.0) / r2).min(1.0).asin()
}

/// How far the curve of a [`Piece`] may be from its 3D chord, in metres.
const SAGITTA_M: f64 = 5.0;
/// Margin for the distance between two pieces taken from their chords.
const PAD_M: f64 = 3.0 * SAGITTA_M;

/// A part of an edge, short enough to be nearly straight in 3D; or a point.
#[derive(Clone, Copy)]
struct Piece {
    a: Coord<f64>,
    b: Coord<f64>,
    pa: V3,
    pb: V3,
}

impl RTreeObject for Piece {
    type Envelope = AABB<V3>;
    fn envelope(&self) -> AABB<V3> {
        AABB::from_corners(self.pa, self.pb)
    }
}

impl PointDistance for Piece {
    fn distance_2(&self, p: &V3) -> f64 {
        let d = sub(self.pb, self.pa);
        let len2 = dot(d, d);
        let t = if len2 > 0.0 {
            (dot(sub(*p, self.pa), d) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let r = sub(*p, along(self.pa, d, t));
        dot(r, r)
    }
}

impl Piece {
    fn point(c: Coord<f64>) -> Piece {
        let p = position(c);
        Piece {
            a: c,
            b: c,
            pa: p,
            pb: p,
        }
    }

    fn middle(&self) -> V3 {
        along(self.pa, sub(self.pb, self.pa), 0.5)
    }

    fn half(&self) -> f64 {
        norm(sub(self.pb, self.pa)) / 2.0
    }

    /// Position and derivative at `t` along the piece.
    fn at(&self, t: f64) -> (V3, V3) {
        let (p, dl, dp) = ecef(lerp(self.a, self.b, t));
        let (x, y) = (
            (self.b.x - self.a.x).to_radians(),
            (self.b.y - self.a.y).to_radians(),
        );
        (p, along(dl.map(|v| v * x), dp, y))
    }

    /// Geodesic distance between the closest points of two pieces, or `None` when it is
    /// certainly over `limit`.
    fn distance(&self, o: &Piece, limit: f64) -> Option<f64> {
        let (p, q) = (self.a == self.b, o.a == o.b);
        let ends = |fixed: bool| if fixed { &[0.0][..] } else { &[0.0, 1.0][..] };
        let mut best = (f64::INFINITY, 0.0, 0.0);
        for &t in ends(p) {
            for &u in ends(q) {
                let r = sub([self.pa, self.pb][t as usize], [o.pa, o.pb][u as usize]);
                let d = norm(r);
                if d < best.0 {
                    best = (d, t, u);
                }
            }
        }
        if !(p && q) {
            // Gauss-Newton on the true curves, for the least 3D distance.
            let (mut t, mut u) = (if p { 0.0 } else { 0.5 }, if q { 0.0 } else { 0.5 });
            let reach = self.half().max(o.half()) * 2.0;
            for _ in 0..40 {
                let (pt, dt) = self.at(t);
                let (qu, du) = o.at(u);
                let d = norm(sub(pt, qu));
                if d < best.0 {
                    best = (d, t, u);
                }
                let (t2, u2) = closest(along(pt, dt, -t), dt, along(qu, du, -u), du);
                let step = (t2 - t).abs().max((u2 - u).abs()) * reach;
                (t, u) = (t2, u2);
                if step < 1e-4 {
                    let d = norm(sub(self.at(t).0, o.at(u).0));
                    if d < best.0 {
                        best = (d, t, u);
                    }
                    break;
                }
            }
        }
        if at_least(best.0) > limit {
            return None;
        }
        Some(ground(lerp(self.a, self.b, best.1), lerp(o.a, o.b, best.2)))
    }
}

/// Parameters in 0..1 of the closest points of the segments `p + t·d` and `q + u·e`.
fn closest(p: V3, d: V3, q: V3, e: V3) -> (f64, f64) {
    let r = sub(p, q);
    let (a, c, f) = (dot(d, d), dot(e, e), dot(e, r));
    let unit = |v: f64| v.clamp(0.0, 1.0);
    if a == 0.0 {
        return (0.0, if c == 0.0 { 0.0 } else { unit(f / c) });
    }
    let g = dot(d, r);
    if c == 0.0 {
        return (unit(-g / a), 0.0);
    }
    let b = dot(d, e);
    let den = a * c - b * b;
    // Parallel: any point of one will do.
    let t = if den > 1e-12 * a * c {
        unit((b * f - c * g) / den)
    } else {
        0.5
    };
    let u = (b * t + f) / c;
    if (0.0..=1.0).contains(&u) {
        (t, u)
    } else {
        let u = unit(u);
        (unit((b * u - g) / a), u)
    }
}

/// Cuts an edge into pieces: under 10 degrees, and at most [`SAGITTA_M`] from their chords.
fn cut(a: Coord<f64>, b: Coord<f64>, pa: V3, pb: V3, depth: u32, out: &mut Vec<Piece>) {
    let small = (b.x - a.x).abs() <= 10.0 && (b.y - a.y).abs() <= 10.0;
    let chord = sub(pb, pa);
    // A parallel of this length bends most near a pole; 500 m is short anywhere below 89.9°.
    if depth == 0 || small && (norm(chord) < 500.0 && a.y.abs().max(b.y.abs()) < 89.9) {
        out.push(Piece { a, b, pa, pb });
        return;
    }
    let mid = lerp(a, b, 0.5);
    let pm = position(mid);
    let off = |t: f64| norm(sub(position(lerp(a, b, t)), along(pa, chord, t)));
    if small && off(0.5).max(off(0.25)).max(off(0.75)) <= SAGITTA_M {
        out.push(Piece { a, b, pa, pb });
        return;
    }
    cut(a, mid, pa, pm, depth - 1, out);
    cut(mid, b, pm, pb, depth - 1, out);
}

/// The lines (with polygon rings) and points of a geometry.
fn parts(
    g: &Geometry<f64>,
    line: &mut dyn FnMut(&LineString<f64>),
    pt: &mut dyn FnMut(Coord<f64>),
) {
    let mut polygon = |p: &Polygon<f64>| {
        line(p.exterior());
        p.interiors().iter().for_each(&mut *line);
    };
    match g {
        Geometry::Point(p) => pt(p.0),
        Geometry::MultiPoint(m) => m.0.iter().for_each(|p| pt(p.0)),
        Geometry::Line(l) => line(&LineString(vec![l.start, l.end])),
        Geometry::LineString(l) => line(l),
        Geometry::MultiLineString(m) => m.0.iter().for_each(line),
        Geometry::Polygon(p) => polygon(p),
        Geometry::MultiPolygon(m) => m.0.iter().for_each(polygon),
        Geometry::Rect(r) => polygon(&r.to_polygon()),
        Geometry::Triangle(t) => polygon(&t.to_polygon()),
        Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| parts(g, line, pt)),
    }
}

/// Whether a geometry has an edge that runs over 180 degrees of longitude, away from the poles:
/// nearly always one that should cross the antimeridian and was not split there.
pub(crate) fn spans_half_the_world(g: &Geometry<f64>) -> bool {
    let mut found = false;
    parts(
        g,
        &mut |l| {
            found |= l
                .0
                .windows(2)
                .any(|w| (w[1].x - w[0].x).abs() > 180.0 && w[0].y.abs().min(w[1].y.abs()) < 89.99);
        },
        &mut |_| {},
    );
    found
}

/// A geometry in 3D.
struct Shape {
    pieces: Vec<Piece>,
    tree: Option<RTree<Piece>>,
    env: AABB<V3>,
}

impl Shape {
    fn new(g: &Geometry<f64>) -> Option<Shape> {
        let mut pieces = vec![];
        let mut points = vec![];
        parts(
            g,
            &mut |l| {
                if let [only] = l.0[..] {
                    pieces.push(Piece::point(only));
                }
                let pos: Vec<V3> = l.0.iter().map(|c| position(*c)).collect();
                for (w, p) in l.0.windows(2).zip(pos.windows(2)) {
                    cut(w[0], w[1], p[0], p[1], 24, &mut pieces);
                }
            },
            &mut |c| points.push(Piece::point(c)),
        );
        pieces.append(&mut points);
        let mut env = pieces.first()?.envelope();
        for p in &pieces[1..] {
            env.merge(&p.envelope());
        }
        let tree = (pieces.len() > 16).then(|| RTree::bulk_load(pieces.clone()));
        Some(Shape { pieces, tree, env })
    }

    /// Distance to another shape when it is at most `limit`. With `any`, the first distance
    /// found within the limit instead of the least.
    fn distance(&self, other: &Shape, limit: f64, any: bool) -> Option<f64> {
        let (few, many) = if self.pieces.len() <= other.pieces.len() {
            (self, other)
        } else {
            (other, self)
        };
        let mut limit = limit;
        let mut best = None;
        // Keeps a distance within the limit; whether that ends the search.
        let mut take = |d: Option<f64>, limit: &mut f64| match d.filter(|d| *d <= *limit) {
            Some(d) => {
                *limit = d;
                best = Some(d);
                any
            }
            None => false,
        };
        for q in &few.pieces {
            let (mid, half) = (q.middle(), q.half());
            let bound = |d2: f64| at_least(d2.sqrt() - half - PAD_M);
            if bound(many.env.distance_2(&mid)) > limit {
                continue;
            }
            match &many.tree {
                Some(tree) => {
                    for (p, d2) in tree.nearest_neighbor_iter_with_distance_2(mid) {
                        if bound(d2) > limit {
                            break;
                        }
                        if take(q.distance(p, limit), &mut limit) {
                            return best;
                        }
                    }
                }
                None => {
                    for p in &many.pieces {
                        if bound(p.distance_2(&mid)) <= limit
                            && take(q.distance(p, limit), &mut limit)
                        {
                            return best;
                        }
                    }
                }
            }
            if limit == 0.0 {
                break;
            }
        }
        best
    }
}

/// The envelope of one feature.
struct Box3 {
    env: AABB<V3>,
    idx: usize,
}

impl RTreeObject for Box3 {
    type Envelope = AABB<V3>;
    fn envelope(&self) -> AABB<V3> {
        self.env
    }
}

impl PointDistance for Box3 {
    fn distance_2(&self, p: &V3) -> f64 {
        self.env.distance_2(p)
    }
}

/// Distance between two boxes.
fn gap(a: &AABB<V3>, b: &AABB<V3>) -> f64 {
    let (al, au, bl, bu) = (a.lower(), a.upper(), b.lower(), b.upper());
    let mut d = [0.0; 3];
    for i in 0..3 {
        d[i] = (al[i] - bu[i]).max(bl[i] - au[i]).max(0.0);
    }
    norm(d)
}

/// Searches a layer in degrees by distances in metres; the counterpart of [`Index`].
pub(crate) struct GeodesicIndex<'a> {
    planar: Index<'a>,
    areas: Vec<Option<PreparedArea>>,
    shapes: Vec<Option<Shape>>,
    tree: RTree<Box3>,
}

impl<'a> GeodesicIndex<'a> {
    pub fn new(features: &'a [Feature]) -> Self {
        let shapes = par::map_slow(features, |f| f.geometry.as_ref().and_then(Shape::new));
        let boxes = shapes
            .iter()
            .enumerate()
            .filter_map(|(idx, s)| s.as_ref().map(|s| Box3 { env: s.env, idx }))
            .collect();
        GeodesicIndex {
            planar: Index::new(features),
            areas: par::map(features, |_, f| {
                f.geometry.as_ref().and_then(PreparedArea::new)
            }),
            shapes,
            tree: RTree::bulk_load(boxes),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.planar.is_empty()
    }

    /// The features that intersect `g`, in layer order.
    fn touching(&self, g: &Geometry<f64>) -> Vec<usize> {
        let Some(env) = envelope(g) else {
            return vec![];
        };
        let mut out: Vec<usize> = self
            .planar
            .candidates(&env)
            .into_iter()
            .filter(|e| match (g, &self.areas[e.idx]) {
                (Geometry::Point(p), Some(area)) => area.locate(p.0) != Pos::Outside,
                _ => g.intersects(e.geom),
            })
            .map(|e| e.idx)
            .collect();
        out.sort_unstable();
        out
    }

    /// The `k` nearest features within `max` metres and their distances, nearest first; ties by
    /// layer order.
    pub fn nearest(&self, g: &Geometry<f64>, k: usize, max: Option<f64>) -> Vec<(usize, f64)> {
        let Some(shape) = Shape::new(g).filter(|_| k > 0) else {
            return vec![];
        };
        let max = max.unwrap_or(f64::INFINITY);
        let touching = self.touching(g);
        let mut out: Vec<(usize, f64)> = touching.iter().map(|i| (*i, 0.0)).collect();
        if out.len() < k {
            let order =
                |a: &(usize, f64), b: &(usize, f64)| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0));
            let middle = shape.env.center();
            let reach = norm(sub(shape.env.upper(), shape.env.lower())) / 2.0;
            for (b, d2) in self.tree.nearest_neighbor_iter_with_distance_2(middle) {
                let limit = out.get(k - 1).map_or(max, |l| l.1);
                if at_least(d2.sqrt() - reach - PAD_M) > limit {
                    break;
                }
                if touching.binary_search(&b.idx).is_ok()
                    || at_least(gap(&b.env, &shape.env) - PAD_M) > limit
                {
                    continue;
                }
                let other = self.shapes[b.idx].as_ref().expect("in the tree");
                if let Some(d) = shape.distance(other, limit, false) {
                    let at = out.partition_point(|x| order(x, &(b.idx, d)).is_lt());
                    out.insert(at, (b.idx, d));
                    out.truncate(k);
                }
            }
        }
        out.truncate(k);
        out
    }

    /// The features at most `d` metres from `g`, in layer order.
    pub fn within(&self, g: &Geometry<f64>, d: f64) -> Vec<usize> {
        let Some(shape) = Shape::new(g) else {
            return vec![];
        };
        let touching = self.touching(g);
        let mut out = touching.clone();
        // A 3D distance is never more than the one on the ground.
        let (lo, hi) = (shape.env.lower(), shape.env.upper());
        let r = d + PAD_M;
        let window = AABB::from_corners(lo.map(|v| v - r), hi.map(|v| v + r));
        for b in self.tree.locate_in_envelope_intersecting(window) {
            if touching.binary_search(&b.idx).is_ok() {
                continue;
            }
            let other = self.shapes[b.idx].as_ref().expect("in the tree");
            if shape.distance(other, d, true).is_some() {
                out.push(b.idx);
            }
        }
        out.sort_unstable();
        out
    }
}

/// Largest radius of a piece that is buffered in one local projection. The error of a distance
/// grows with radius² / Earth radius²; at 100 km it is under 0.01 %.
const LOCAL_RADIUS_M: f64 = 100_000.0;

/// Longest buffer distance: beyond it a buffer is no longer a simple area around the feature.
pub(crate) const MAX_BUFFER_M: f64 = 5_000_000.0;

/// An azimuthal equidistant projection on the ellipsoid.
#[derive(Clone, Copy)]
struct Local(Coord<f64>);

impl Local {
    /// Around the middle of some points; also the largest distance of one from it.
    fn around(points: &[Coord<f64>]) -> (Local, f64) {
        let mut sum = [0.0; 3];
        for c in points {
            sum = along(sum, position(*c), 1.0);
        }
        let local = Local(from_ecef(sum));
        let centre = position(local.0);
        let far = points
            .iter()
            .map(|c| norm(sub(position(*c), centre)))
            .fold(0.0, f64::max);
        (local, far)
    }

    fn to_plane(self, c: Coord<f64>) -> Coord<f64> {
        let d = ground(self.0, c);
        if d < 1e-9 {
            return Coord { x: 0.0, y: 0.0 };
        }
        let (s, cos) = Geodesic
            .bearing(Point(self.0), Point(c))
            .to_radians()
            .sin_cos();
        Coord {
            x: d * s,
            y: d * cos,
        }
    }

    fn to_degrees(self, p: Coord<f64>) -> Coord<f64> {
        let d = p.x.hypot(p.y);
        if d < 1e-9 {
            return self.0;
        }
        Geodesic
            .destination(Point(self.0), p.x.atan2(p.y).to_degrees(), d)
            .0
    }

    /// A line in degrees in the plane, with vertices added where its edges bend.
    fn line_to_plane(self, l: &[Coord<f64>], tol: f64) -> LineString<f64> {
        fn bend(
            s: Local,
            (a, b): (Coord<f64>, Coord<f64>),
            (pa, pb): (Coord<f64>, Coord<f64>),
            tol: f64,
            depth: u32,
            out: &mut Vec<Coord<f64>>,
        ) {
            // Under 100 m an edge bends by less than 1 mm below 80° and by centimetres near 90°.
            if depth == 0 || (pb - pa).x.hypot((pb - pa).y) < 100.0 {
                return;
            }
            let m = lerp(a, b, 0.5);
            let pm = s.to_plane(m);
            let off = pm - lerp(pa, pb, 0.5);
            if off.x.hypot(off.y) > tol {
                bend(s, (a, m), (pa, pm), tol, depth - 1, out);
                out.push(pm);
                bend(s, (m, b), (pm, pb), tol, depth - 1, out);
            }
        }
        let mut out: Vec<Coord<f64>> = Vec::with_capacity(l.len());
        for (i, c) in l.iter().enumerate() {
            let p = self.to_plane(*c);
            if i > 0 {
                let before = *out.last().expect("a vertex");
                // Vertices at a pole are one point at any longitude.
                if (p - before).x.hypot((p - before).y) < tol * 0.01 {
                    continue;
                }
                bend(self, (l[i - 1], *c), (before, p), tol, 12, &mut out);
            }
            out.push(p);
        }
        LineString(out)
    }

    /// The area inside a counter-clockwise ring of the plane, in degrees between ±180.
    fn ring_to_degrees(self, ring: &LineString<f64>, tol: f64) -> MultiPolygon<f64> {
        /// The turn of longitude from `a` to `b`, the short way.
        fn turn(a: Coord<f64>, b: Coord<f64>) -> f64 {
            (b.x - a.x + 540.0).rem_euclid(360.0) - 180.0
        }
        fn bend(
            s: Local,
            (pa, pb): (Coord<f64>, Coord<f64>),
            (a, b): (Coord<f64>, Coord<f64>),
            tol: f64,
            depth: u32,
            out: &mut Vec<Coord<f64>>,
        ) {
            let pm = lerp(pa, pb, 0.5);
            if depth == 0 || (pb - pa).x.hypot((pb - pa).y) < 1.0 {
                return;
            }
            let m = s.to_degrees(pm);
            let straight = Coord {
                x: a.x + turn(a, b) / 2.0,
                y: (a.y + b.y) / 2.0,
            };
            if norm(sub(position(m), position(straight))) > tol {
                bend(s, (pa, pm), (a, m), tol, depth - 1, out);
                out.push(m);
                bend(s, (pm, pb), (m, b), tol, depth - 1, out);
            }
        }
        let mut out: Vec<Coord<f64>> = Vec::with_capacity(ring.0.len());
        for (i, p) in ring.0.iter().enumerate() {
            let c = self.to_degrees(*p);
            if i > 0 {
                let before = *out.last().expect("a vertex");
                bend(self, (ring.0[i - 1], *p), (before, c), tol, 16, &mut out);
            }
            out.push(c);
        }
        // Longitudes without jumps.
        for i in 1..out.len() {
            out[i].x = out[i - 1].x + turn(out[i - 1], out[i]);
        }
        if let [first, .., last] = out[..] {
            let turned = last.x - first.x;
            if turned.abs() > 180.0 {
                // The ring goes round a pole. The area is to its left: north when it goes east.
                let pole = 90.0 * turned.signum();
                out.push(Coord { x: last.x, y: pole });
                out.push(Coord {
                    x: first.x,
                    y: pole,
                });
                out.push(first);
            }
        }
        let closed = out.first().copied();
        if let (Some(first), Some(last)) = (closed, out.last_mut()) {
            *last = first;
        }
        between_180(Polygon::new(LineString(out), vec![]))
    }

    fn area_to_degrees(self, m: MultiPolygon<f64>, tol: f64) -> Vec<MultiPolygon<f64>> {
        let mut out = vec![];
        for p in m.orient(Direction::Default).0 {
            let (exterior, interiors) = p.into_inner();
            let area = self.ring_to_degrees(&exterior, tol);
            let holes: Vec<MultiPolygon<f64>> = interiors
                .into_iter()
                .map(|mut r| {
                    // Holes are clockwise.
                    r.0.reverse();
                    self.ring_to_degrees(&r, tol)
                })
                .collect();
            let simple = area.0.len() == 1 && holes.iter().all(|h| h.0.len() == 1);
            out.push(if holes.is_empty() {
                area
            } else if simple && self.0.y.abs() < 60.0 {
                let (exterior, _) = area.0.into_iter().next().expect("one").into_inner();
                let rings = holes
                    .into_iter()
                    .flat_map(|h| h.0)
                    .map(|p| p.into_inner().0)
                    .collect();
                MultiPolygon(vec![Polygon::new(exterior, rings)])
            } else {
                snapped(area.difference(&union_all(&holes)))
            });
        }
        out
    }
}

/// A polygon with longitudes beyond ±180 cut there, and its parts moved between them.
fn between_180(p: Polygon<f64>) -> MultiPolygon<f64> {
    use geo::BoundingRect;
    let Some(r) = p.bounding_rect() else {
        return MultiPolygon(vec![]);
    };
    if r.min().x >= -180.0 && r.max().x <= 180.0 {
        return MultiPolygon(vec![p]);
    }
    let first = ((r.min().x + 180.0) / 360.0).floor() as i32;
    let last = ((r.max().x + 180.0) / 360.0).ceil() as i32;
    let mut out = vec![];
    for turn in first..last {
        let x = f64::from(turn) * 360.0;
        let window = Rect::new((x - 180.0, -91.0), (x + 180.0, 91.0)).to_polygon();
        let mut part = p.intersection(&window);
        geo::MapCoordsInPlace::map_coords_in_place(&mut part, |c| Coord { x: c.x - x, y: c.y });
        out.push(snapped(part));
    }
    // A ring round a pole is cut where it starts as well: join its parts there.
    snapped(union_all(&out))
}

/// Coordinates back exactly on the antimeridian and the poles, which overlays round.
pub(crate) fn snapped(mut m: MultiPolygon<f64>) -> MultiPolygon<f64> {
    let snap = |v: f64, edge: f64| {
        if v.abs() > edge - 1e-6 {
            edge.copysign(v)
        } else {
            v
        }
    };
    geo::MapCoordsInPlace::map_coords_in_place(&mut m, |c| Coord {
        x: snap(c.x, 180.0),
        y: snap(c.y, 90.0),
    });
    m
}

/// The area within `d` metres of a geometry in degrees; a negative `d` shrinks polygons. `angle`
/// is the step of round corners, in radians.
pub(crate) fn buffer(g: &Geometry<f64>, d: f64, angle: f64) -> MultiPolygon<f64> {
    let tol = (d.abs() * 1e-4).clamp(0.01, 100.0);
    let style = |d: f64| {
        BufferStyle::new(d)
            .line_join(LineJoin::Round(angle))
            .line_cap(LineCap::Round(angle))
    };
    let mut coords = vec![];
    geom::for_each_coord(g, &mut |c| coords.push(c));
    if coords.is_empty() {
        return MultiPolygon(vec![]);
    }
    let (local, radius) = Local::around(&coords);
    if radius <= LOCAL_RADIUS_M && !spans_half_the_world(g) {
        let plane = to_plane(g, local, tol).buffer_with_style(style(d));
        return one(local.area_to_degrees(plane, tol));
    }
    // Too large for one projection: a strip along the lines and rings, run by run.
    let polygons = polygons_of(g);
    let mut lines: Vec<LineString<f64>> = vec![];
    let mut points = vec![];
    if d > 0.0 {
        parts(g, &mut |l| lines.push(l.clone()), &mut |c| points.push(c));
    } else {
        let areas = Geometry::MultiPolygon(MultiPolygon(polygons.clone()));
        parts(&areas, &mut |l| lines.push(l.clone()), &mut |_| {});
    }
    let mut runs: Vec<Vec<Coord<f64>>> = points.into_iter().map(|c| vec![c]).collect();
    for l in &lines {
        // Vertices at most half a radius apart, so that pieces can end at any of them.
        let mut dense: Vec<Coord<f64>> = vec![];
        for w in l.0.windows(2) {
            dense.push(w[0]);
            split(w[0], w[1], &mut dense);
        }
        dense.extend(l.0.last());
        let pos: Vec<V3> = dense.iter().map(|c| position(*c)).collect();
        let mut start = 0;
        while start < dense.len() {
            let mut end = start + 1;
            while end < dense.len() && norm(sub(pos[end], pos[start])) <= LOCAL_RADIUS_M {
                end += 1;
            }
            if end - start == 1 && start > 0 {
                break;
            }
            runs.push(dense[start..end].to_vec());
            if end == dense.len() {
                break;
            }
            start = end - 1;
        }
    }
    let mut strips: Vec<MultiPolygon<f64>> = par::map_slow(&runs, |points| {
        let (local, _) = Local::around(points);
        let strip = match &points[..] {
            [c] => Geometry::Point(Point(local.to_plane(*c))),
            // Without detail far finer than the distance: each vertex gets an arc, and the overlay
            // is slow when many of them nearly coincide.
            l => Geometry::LineString(local.line_to_plane(l, tol).simplify(tol / 2.0)),
        };
        local.area_to_degrees(strip.buffer_with_style(style(d.abs())), tol)
    })
    .into_iter()
    .flatten()
    .collect();
    let areas: Vec<MultiPolygon<f64>> = polygons.into_iter().map(between_180).collect();
    if d < 0.0 {
        return snapped(union_all(&areas).difference(&union_all(&strips)));
    }
    strips.extend(areas);
    snapped(union_all(&strips))
}

/// Pushes the points that cut an edge into parts of at most half a [`LOCAL_RADIUS_M`].
fn split(a: Coord<f64>, b: Coord<f64>, out: &mut Vec<Coord<f64>>) {
    let turn = (b.x - a.x).abs().max((b.y - a.y).abs());
    if turn <= 10.0 && norm(sub(position(a), position(b))) <= LOCAL_RADIUS_M / 2.0 {
        return;
    }
    let m = lerp(a, b, 0.5);
    split(a, m, out);
    out.push(m);
    split(m, b, out);
}

fn one(mut parts: Vec<MultiPolygon<f64>>) -> MultiPolygon<f64> {
    match parts.len() {
        1 => parts.pop().expect("one"),
        // Parts of one buffer do not overlap, but may touch along the antimeridian.
        _ => MultiPolygon(parts.into_iter().flat_map(|m| m.0).collect()),
    }
}

fn polygons_of(g: &Geometry<f64>) -> Vec<Polygon<f64>> {
    match g {
        Geometry::GeometryCollection(c) => c.0.iter().flat_map(polygons_of).collect(),
        // The union of overlapping parts needs them all turned the same way.
        g => crate::util::as_multi_polygon(g).map_or(vec![], |m| m.orient(Direction::Default).0),
    }
}

fn to_plane(g: &Geometry<f64>, local: Local, tol: f64) -> Geometry<f64> {
    use agis_core::geo_types::{GeometryCollection, MultiLineString, MultiPoint};
    let line = |l: &LineString<f64>| local.line_to_plane(&l.0, tol);
    let polygon = |p: &Polygon<f64>| {
        Polygon::new(line(p.exterior()), p.interiors().iter().map(line).collect())
    };
    match g {
        Geometry::Point(p) => Geometry::Point(Point(local.to_plane(p.0))),
        Geometry::MultiPoint(m) => Geometry::MultiPoint(MultiPoint(
            m.0.iter().map(|p| Point(local.to_plane(p.0))).collect(),
        )),
        Geometry::Line(l) => Geometry::LineString(local.line_to_plane(&[l.start, l.end], tol)),
        Geometry::LineString(l) => Geometry::LineString(line(l)),
        Geometry::MultiLineString(m) => {
            Geometry::MultiLineString(MultiLineString(m.0.iter().map(line).collect()))
        }
        Geometry::Polygon(p) => Geometry::Polygon(polygon(p)),
        Geometry::MultiPolygon(m) => {
            Geometry::MultiPolygon(MultiPolygon(m.0.iter().map(polygon).collect()))
        }
        Geometry::Rect(r) => Geometry::Polygon(polygon(&r.to_polygon())),
        Geometry::Triangle(t) => Geometry::Polygon(polygon(&t.to_polygon())),
        Geometry::GeometryCollection(c) => Geometry::GeometryCollection(GeometryCollection(
            c.0.iter().map(|g| to_plane(g, local, tol)).collect(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::Validation;

    /// A small deterministic generator: numbers in 0..1.
    struct Random(u64);
    impl Random {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn within(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next()
        }
    }

    fn feature(g: Geometry<f64>) -> Feature {
        Feature {
            geometry: Some(g),
            properties: Default::default(),
        }
    }

    fn line(l: &[(f64, f64)]) -> Geometry<f64> {
        Geometry::LineString(l.to_vec().into())
    }

    /// The least distance between dense samples of two edges, refined around the best pair.
    fn sampled(a: [Coord<f64>; 2], b: [Coord<f64>; 2]) -> f64 {
        let (mut t, mut u, mut w) = (0.5, 0.5, 0.5);
        let mut best = f64::INFINITY;
        while w > 1e-9 {
            let (t0, u0) = (t, u);
            for i in -20..=20 {
                for j in -20..=20 {
                    let ti = (t0 + w * f64::from(i) / 20.0).clamp(0.0, 1.0);
                    let uj = (u0 + w * f64::from(j) / 20.0).clamp(0.0, 1.0);
                    let d = ground(lerp(a[0], a[1], ti), lerp(b[0], b[1], uj));
                    if d < best {
                        (best, t, u) = (d, ti, uj);
                    }
                }
            }
            w /= 4.0;
        }
        best
    }

    #[test]
    fn distances_between_edges_match_a_dense_search() {
        let mut r = Random(1);
        let mut worst: f64 = 0.0;
        for i in 0..60 {
            // Near and far, up to the poles and over the antimeridian.
            let (x, y) = (r.within(-180.0, 180.0), r.within(-89.0, 89.0));
            let reach = [0.01, 1.0, 20.0][i % 3];
            let mut near = || Coord {
                x: x + r.within(-reach, reach),
                y: (y + r.within(-reach, reach)).clamp(-90.0, 90.0),
            };
            let (a, b) = ([near(), near()], [near(), near()]);
            let (ga, gb) = (
                Geometry::LineString(LineString(a.to_vec())),
                Geometry::LineString(LineString(b.to_vec())),
            );
            let index = [feature(gb.clone())];
            let index = GeodesicIndex::new(&index);
            let d = index.nearest(&ga, 1, None)[0].1;
            if ga.intersects(&gb) {
                assert_eq!(d, 0.0);
                continue;
            }
            let s = sampled(a, b);
            // The search can stop in a local minimum: it may only be larger.
            assert!(d <= s + 1e-3, "{d} > {s} for {a:?} {b:?}");
            worst = worst.max(s - d);
            // And the distance is one between points of the edges.
            assert!(s - d < 1e-3 || reach > 10.0, "{d} < {s} for {a:?} {b:?}");
            assert!(index.within(&ga, d * (1.0 + 1e-9) + 1e-6) == [0], "{d}");
            assert!(index.within(&ga, d * (1.0 - 1e-9) - 1e-3).is_empty(), "{d}");
        }
        eprintln!("largest difference {worst} m");
    }

    #[test]
    fn neighbours_are_found_over_the_antimeridian_and_the_pole() {
        let at = |x, y| feature(Geometry::Point(Point::new(x, y)));
        let layer = [
            at(170.0, 0.0),
            at(-179.5, 0.0),
            at(0.0, 89.5),
            at(179.0, 89.6),
        ];
        let index = GeodesicIndex::new(&layer);
        let near = index.nearest(&Geometry::Point(Point::new(179.5, 0.0)), 2, None);
        assert_eq!((near[0].0, near[1].0), (1, 0));
        assert!((near[0].1 - 111_319.491).abs() < 0.01, "{near:?}");
        let near = index.nearest(&Geometry::Point(Point::new(0.0, 89.9)), 2, None);
        assert_eq!((near[0].0, near[1].0), (2, 3));
        // The limit counts, and k larger than the layer gives all of it.
        let q = Geometry::Point(Point::new(0.0, 10.0));
        assert!(index.nearest(&q, 1, Some(1000.0)).is_empty());
        assert_eq!(index.nearest(&q, 9, None).len(), 4);
    }

    #[test]
    fn nearest_agrees_with_measuring_every_feature() {
        let mut r = Random(7);
        let layer: Vec<Feature> = (0..400)
            .map(|i| {
                let (x, y) = (r.within(-179.0, 178.0), r.within(-85.0, 85.0));
                feature(match i % 3 {
                    0 => Geometry::Point(Point::new(x, y)),
                    1 => line(&[(x, y), (x + r.next(), y + r.next())]),
                    _ => Rect::new((x, y), (x + r.next(), y + r.next()))
                        .to_polygon()
                        .into(),
                })
            })
            .collect();
        let index = GeodesicIndex::new(&layer);
        for _ in 0..60 {
            let q = Geometry::Point(Point::new(r.within(-180.0, 180.0), r.within(-90.0, 90.0)));
            let mut all: Vec<(usize, f64)> = layer
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let one = [f.clone()];
                    (i, GeodesicIndex::new(&one).nearest(&q, 1, None)[0].1)
                })
                .collect();
            all.sort_by(|a, b| a.1.total_cmp(&b.1));
            assert_eq!(index.nearest(&q, 5, None), all[..5]);
            let d = all[20].1;
            let mut near: Vec<usize> = all[..=20].iter().map(|n| n.0).collect();
            near.sort_unstable();
            assert_eq!(index.within(&q, d), near);
        }
    }

    const STEP: f64 = std::f64::consts::FRAC_PI_2 / 16.0;

    /// Least and largest distance of the vertices of `m` from `g`, relative to `d`; those on
    /// the antimeridian or at a pole are cuts, not part of the outline.
    fn radii(m: &MultiPolygon<f64>, g: &Geometry<f64>, d: f64) -> (f64, f64) {
        let layer = [feature(g.clone())];
        let index = GeodesicIndex::new(&layer);
        let (mut lo, mut hi) = (f64::INFINITY, 0.0_f64);
        geom::for_each_coord(&Geometry::MultiPolygon(m.clone()), &mut |c| {
            if c.x.abs() == 180.0 || c.y.abs() == 90.0 {
                return;
            }
            let r = index.nearest(&Geometry::Point(Point(c)), 1, None)[0].1 / d;
            (lo, hi) = (lo.min(r), hi.max(r));
        });
        (lo, hi)
    }

    #[test]
    fn buffers_have_their_radius_everywhere() {
        let shapes = [
            ("point", Geometry::Point(Point::new(24.1, 56.9))),
            ("equator", Geometry::Point(Point::new(0.0, 0.0))),
            ("70 north", Geometry::Point(Point::new(-150.0, 70.0))),
            ("antimeridian", Geometry::Point(Point::new(179.99, -17.0))),
            ("near the pole", Geometry::Point(Point::new(10.0, 89.95))),
            ("line", line(&[(24.0, 56.0), (24.5, 56.2), (24.4, 56.6)])),
            (
                "long line",
                line(&[(-10.0, 40.0), (20.0, 60.0), (60.0, 20.0)]),
            ),
            (
                "large polygon",
                Polygon::new(
                    vec![(0.0, 40.0), (20.0, 42.0), (15.0, 60.0), (0.0, 40.0)].into(),
                    vec![vec![(8.0, 46.0), (14.0, 46.0), (12.0, 50.0), (8.0, 46.0)].into()],
                )
                .into(),
            ),
        ];
        for (name, g) in &shapes {
            for d in [100.0, 10_000.0, 300_000.0] {
                let m = buffer(g, d, STEP);
                let (lo, hi) = radii(&m, g, d);
                eprintln!("{name} {d}: {lo} {hi}");
                assert!(m.is_valid(), "{name} {d}");
                // Where two arcs of 16 steps meet, the outline is up to 0.12 % inside.
                assert!(lo > 0.997 && hi < 1.001, "{name} {d}: {lo} {hi}");
            }
        }
    }

    #[test]
    fn a_buffer_round_a_pole_or_the_antimeridian_covers_it() {
        let inside = |m: &MultiPolygon<f64>, x: f64, y: f64| m.intersects(&Point::new(x, y));
        // A polygon cut along the antimeridian down to the pole, like Antarctica.
        let ring = vec![
            (-180.0, -80.0),
            (0.0, -78.0),
            (180.0, -80.0),
            (180.0, -90.0),
            (-180.0, -90.0),
            (-180.0, -80.0),
        ];
        let m = buffer(&Polygon::new(ring.into(), vec![]).into(), 200_000.0, STEP);
        assert!(m.is_valid());
        for (x, y) in [
            (0.0, -90.0),
            (-180.0, -89.0),
            (180.0, -79.0),
            (0.0, -76.5),
            (60.0, -85.0),
        ] {
            assert!(inside(&m, x, y), "{x} {y}");
        }
        assert!(!inside(&m, 0.0, -75.0));
        for sign in [1.0, -1.0] {
            let g = Geometry::Point(Point::new(10.0, sign * 89.0));
            let m = buffer(&g, 300_000.0, STEP);
            for x in [-179.0, -90.0, 0.0, 90.0, 179.0] {
                assert!(inside(&m, x, sign * 89.9), "{x} {sign}");
            }
            assert!(!inside(&m, 0.0, sign * 80.0));
            assert!(!inside(&m, 0.0, sign * -89.0));
        }
        let m = buffer(&Geometry::Point(Point::new(179.9, 10.0)), 50_000.0, STEP);
        assert_eq!(m.0.len(), 2);
        assert!(inside(&m, 179.8, 10.0) && inside(&m, -179.9, 10.0));
        assert!(!inside(&m, 0.0, 10.0));
    }

    #[test]
    fn buffers_do_not_depend_on_the_direction_of_rings() {
        for side in [0.5, 8.0] {
            let p = Rect::new((20.0, 50.0), (20.0 + side, 50.0 + side)).to_polygon();
            let mut clockwise = p.exterior().clone();
            clockwise.0.reverse();
            let clockwise = Geometry::Polygon(Polygon::new(clockwise, vec![]));
            for d in [10_000.0, -10_000.0] {
                let (a, b) = (
                    buffer(&p.clone().into(), d, STEP),
                    buffer(&clockwise, d, STEP),
                );
                assert_eq!(a.0.len(), 1);
                assert!(a.0[0].interiors().is_empty() && b.0[0].interiors().is_empty());
                use geo::Area;
                let (a, b) = (a.unsigned_area(), b.unsigned_area());
                assert!((a - b).abs() < 1e-6 * a, "{side} {d}: {a} {b}");
            }
        }
    }

    #[test]
    fn a_negative_buffer_shrinks_and_erases() {
        for side in [0.5, 8.0] {
            let g: Geometry<f64> = Rect::new((20.0, 50.0), (20.0 + side, 50.0 + side))
                .to_polygon()
                .into();
            let m = buffer(&g, -10_000.0, STEP);
            let edge = Geometry::LineString(match &g {
                Geometry::Polygon(p) => p.exterior().clone(),
                _ => unreachable!(),
            });
            let (lo, hi) = radii(&m, &edge, 10_000.0);
            assert!(lo > 0.998 && hi < 1.001, "{side}: {lo} {hi}");
            assert!(m.intersects(&Point::new(20.0 + side / 2.0, 50.0 + side / 2.0)));
            assert!(buffer(&g, -2_000_000.0, STEP).0.is_empty());
        }
        assert!(
            buffer(&line(&[(0.0, 0.0), (30.0, 10.0)]), -10.0, STEP)
                .0
                .is_empty()
        );
    }
}
