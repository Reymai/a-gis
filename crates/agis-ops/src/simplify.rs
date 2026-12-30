//! Topology-preserving Douglas–Peucker simplification, following JTS/GEOS
//! `TopologyPreservingSimplifier` (tagged line strings, a segment index, the component jump
//! check and ring endpoint removal), so results match `ST_SimplifyPreserveTopology`.
//!
//! Every ring and line of one geometry is simplified against all the others: a simplified
//! segment may not cross any other segment of the input or of the output, and may not move a
//! ring to the other side of another ring.

use agis_core::geo_types::{Coord, Geometry, LineString, MultiLineString, MultiPolygon, Polygon};
use geo::kernels::{Kernel, Orientation, RobustKernel};
use rstar::{AABB, RTree, RTreeObject};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Seg {
    a: Coord<f64>,
    b: Coord<f64>,
    /// Line it comes from and its index there; `usize::MAX` for output segments.
    line: usize,
    idx: usize,
}

impl RTreeObject for Seg {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners([self.a.x, self.a.y], [self.b.x, self.b.y])
    }
}

struct Line {
    pts: Vec<Coord<f64>>,
    min_size: usize,
    /// Kept as it is: its vertices stay, and other lines are kept off it.
    keep: bool,
    result: Vec<(Coord<f64>, Coord<f64>)>,
}

impl Line {
    fn result_size(&self) -> usize {
        if self.result.is_empty() {
            0
        } else {
            self.result.len() + 1
        }
    }
    fn is_closed_ring(&self) -> bool {
        self.min_size == 4 && self.pts.len() >= 4 && self.pts.first() == self.pts.last()
    }
}

fn orient(p: Coord<f64>, q: Coord<f64>, r: Coord<f64>) -> i8 {
    match RobustKernel::orient2d(p, q, r) {
        Orientation::CounterClockwise => 1,
        Orientation::Clockwise => -1,
        Orientation::Collinear => 0,
    }
}

fn env_contains(a: Coord<f64>, b: Coord<f64>, p: Coord<f64>) -> bool {
    p.x >= a.x.min(b.x) && p.x <= a.x.max(b.x) && p.y >= a.y.min(b.y) && p.y <= a.y.max(b.y)
}

/// Point-to-segment distance, as JTS computes it.
fn seg_distance(p: Coord<f64>, a: Coord<f64>, b: Coord<f64>) -> f64 {
    if a == b {
        return (p.x - a.x).hypot(p.y - a.y);
    }
    let len2 = (b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y);
    let r = ((p.x - a.x) * (b.x - a.x) + (p.y - a.y) * (b.y - a.y)) / len2;
    if r <= 0.0 {
        return (p.x - a.x).hypot(p.y - a.y);
    }
    if r >= 1.0 {
        return (p.x - b.x).hypot(p.y - b.y);
    }
    let s = ((a.y - p.y) * (b.x - a.x) - (a.x - p.x) * (b.y - a.y)) / len2;
    s.abs() * len2.sqrt()
}

/// True when the segments are equal (in either direction) or meet at a point that is not an
/// endpoint of both (JTS `LineIntersector.isInteriorIntersection`).
fn invalid_intersection(p: (Coord<f64>, Coord<f64>), q: (Coord<f64>, Coord<f64>)) -> bool {
    let ((p1, p2), (q1, q2)) = (p, q);
    if (p1 == q1 && p2 == q2) || (p1 == q2 && p2 == q1) {
        return true;
    }
    let envs_meet = p1.x.min(p2.x) <= q1.x.max(q2.x)
        && q1.x.min(q2.x) <= p1.x.max(p2.x)
        && p1.y.min(p2.y) <= q1.y.max(q2.y)
        && q1.y.min(q2.y) <= p1.y.max(p2.y);
    if !envs_meet {
        return false;
    }
    let (pq1, pq2) = (orient(p1, p2, q1), orient(p1, p2, q2));
    if pq1 * pq2 > 0 {
        return false;
    }
    let (qp1, qp2) = (orient(q1, q2, p1), orient(q1, q2, p2));
    if qp1 * qp2 > 0 {
        return false;
    }
    let pts: Vec<Coord<f64>> = if pq1 == 0 && pq2 == 0 && qp1 == 0 && qp2 == 0 {
        let (q1p, q2p) = (env_contains(p1, p2, q1), env_contains(p1, p2, q2));
        let (p1q, p2q) = (env_contains(q1, q2, p1), env_contains(q1, q2, p2));
        if q1p && q2p {
            vec![q1, q2]
        } else if p1q && p2q {
            vec![p1, p2]
        } else if q1p && p1q {
            vec![q1, p1]
        } else if q1p && p2q {
            vec![q1, p2]
        } else if q2p && p1q {
            vec![q2, p1]
        } else if q2p && p2q {
            vec![q2, p2]
        } else {
            return false;
        }
    } else if pq1 == 0 || pq2 == 0 || qp1 == 0 || qp2 == 0 {
        let pt = if p1 == q1 || p1 == q2 {
            p1
        } else if p2 == q1 || p2 == q2 {
            p2
        } else if pq1 == 0 {
            q1
        } else if pq2 == 0 {
            q2
        } else if qp1 == 0 {
            p1
        } else {
            p2
        };
        vec![pt]
    } else {
        return true; // proper crossing
    };
    pts.iter()
        .any(|&x| !(x == p1 || x == p2) || !(x == q1 || x == q2))
}

/// JTS `RayCrossingCounter.countSegment`: does the segment cross the ray to the right of `p`?
fn crosses_ray(p: Coord<f64>, p1: Coord<f64>, p2: Coord<f64>) -> bool {
    if p1.x < p.x && p2.x < p.x {
        return false;
    }
    if p == p2 || (p1.y == p.y && p2.y == p.y) {
        return false;
    }
    if (p1.y > p.y && p2.y <= p.y) || (p2.y > p.y && p1.y <= p.y) {
        let mut o = orient(p1, p2, p);
        if o == 0 {
            return false;
        }
        if p2.y < p1.y {
            o = -o;
        }
        return o == 1;
    }
    false
}

struct Simplifier {
    lines: Vec<Line>,
    input: RTree<Seg>,
    output: RTree<Seg>,
    tolerance: f64,
}

fn query_env(a: Coord<f64>, b: Coord<f64>) -> AABB<[f64; 2]> {
    AABB::from_corners([a.x, a.y], [b.x, b.y])
}

impl Simplifier {
    fn has_output_intersection(&self, flat: (Coord<f64>, Coord<f64>)) -> bool {
        self.output
            .locate_in_envelope_intersecting(query_env(flat.0, flat.1))
            .any(|s| invalid_intersection((s.a, s.b), flat))
    }

    fn has_input_intersection(
        &self,
        section: Option<(usize, usize, usize)>,
        flat: (Coord<f64>, Coord<f64>),
    ) -> bool {
        self.input
            .locate_in_envelope_intersecting(query_env(flat.0, flat.1))
            .any(|s| {
                let in_section =
                    section.is_some_and(|(l, i, j)| s.line == l && s.idx >= i && s.idx < j);
                !in_section && invalid_intersection((s.a, s.b), flat)
            })
    }

    /// Would replacing `section` (points of `line`) by `flat` move another ring or line to
    /// the other side? Tested with the first point of every other component.
    fn has_jump(
        &self,
        line: usize,
        section: &[Coord<f64>],
        flat: (Coord<f64>, Coord<f64>),
    ) -> bool {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for c in section {
            x0 = x0.min(c.x);
            y0 = y0.min(c.y);
            x1 = x1.max(c.x);
            y1 = y1.max(c.y);
        }
        self.lines.iter().enumerate().any(|(k, comp)| {
            if k == line {
                return false;
            }
            let Some(&pt) = comp.pts.first() else {
                return false;
            };
            if pt.x < x0 || pt.x > x1 || pt.y < y0 || pt.y > y1 {
                return false;
            }
            let along = section
                .windows(2)
                .filter(|w| crosses_ray(pt, w[0], w[1]))
                .count();
            let across = usize::from(crosses_ray(pt, flat.0, flat.1));
            along % 2 != across % 2
        })
    }

    fn simplify_section(&mut self, l: usize, i: usize, j: usize, depth: usize) {
        let depth = depth + 1;
        let pts = &self.lines[l].pts;
        if i + 1 == j {
            let seg = (pts[i], pts[j]);
            self.lines[l].result.push(seg);
            return;
        }
        let line = &self.lines[l];
        let mut valid = !(line.result_size() < line.min_size && depth + 1 < line.min_size);
        let (mut far, mut max) = (i, -1.0);
        for k in i + 1..j {
            let d = seg_distance(pts[k], pts[i], pts[j]);
            if d > max {
                max = d;
                far = k;
            }
        }
        if max > self.tolerance || line.keep {
            valid = false;
        }
        if valid {
            let flat = (pts[i], pts[j]);
            let ok = !self.has_output_intersection(flat)
                && !self.has_input_intersection(Some((l, i, j)), flat)
                && !self.has_jump(l, &pts[i..=j], flat);
            if ok {
                for k in i..j {
                    let s = Seg {
                        a: self.lines[l].pts[k],
                        b: self.lines[l].pts[k + 1],
                        line: l,
                        idx: k,
                    };
                    self.input.remove(&s);
                }
                self.output.insert(Seg {
                    a: flat.0,
                    b: flat.1,
                    line: usize::MAX,
                    idx: 0,
                });
                self.lines[l].result.push(flat);
                return;
            }
        }
        self.simplify_section(l, i, far, depth);
        self.simplify_section(l, far, j, depth);
    }

    /// The start of a ring is an arbitrary point: drop it too when the ring stays valid.
    fn simplify_ring_endpoint(&mut self, l: usize) {
        let line = &self.lines[l];
        if line.keep || line.result_size() <= line.min_size {
            return;
        }
        let first = line.result[0];
        let last = *line.result.last().expect("non-empty");
        let flat = (last.0, first.1);
        let end = first.0;
        if seg_distance(end, flat.0, flat.1) > self.tolerance {
            return;
        }
        let valid = orient(flat.0, flat.1, end) == 0
            || (!self.has_output_intersection(flat)
                && !self.has_input_intersection(None, flat)
                && !self.has_jump(l, &[last.0, last.1, first.1], flat));
        if valid {
            let line = &mut self.lines[l];
            line.result[0].0 = last.0;
            line.result.pop();
        }
    }

    fn run(mut self) -> Vec<Vec<Coord<f64>>> {
        for l in 0..self.lines.len() {
            let n = self.lines[l].pts.len();
            if n < 2 {
                continue;
            }
            self.simplify_section(l, 0, n - 1, 0);
            if self.lines[l].is_closed_ring() {
                self.simplify_ring_endpoint(l);
            }
        }
        self.lines
            .into_iter()
            .map(|line| {
                if line.result.is_empty() {
                    return line.pts;
                }
                let mut out = vec![line.result[0].0];
                out.extend(line.result.iter().map(|s| s.1));
                out
            })
            .collect()
    }
}

pub(crate) fn simplify_lines(
    lines: Vec<(Vec<Coord<f64>>, bool)>,
    tolerance: f64,
) -> Vec<Vec<Coord<f64>>> {
    simplify_lines_keeping(lines, tolerance, &Default::default())
}

/// [`simplify_lines`], leaving the lines numbered in `keep` as they are.
pub(crate) fn simplify_lines_keeping(
    lines: Vec<(Vec<Coord<f64>>, bool)>,
    tolerance: f64,
    keep: &std::collections::HashSet<usize>,
) -> Vec<Vec<Coord<f64>>> {
    let mut segs = vec![];
    for (l, (pts, _)) in lines.iter().enumerate() {
        for (k, w) in pts.windows(2).enumerate() {
            segs.push(Seg {
                a: w[0],
                b: w[1],
                line: l,
                idx: k,
            });
        }
    }
    Simplifier {
        lines: lines
            .into_iter()
            .enumerate()
            .map(|(l, (pts, ring))| Line {
                pts,
                min_size: if ring { 4 } else { 2 },
                keep: keep.contains(&l),
                result: vec![],
            })
            .collect(),
        input: RTree::bulk_load(segs),
        output: RTree::new(),
        tolerance,
    }
    .run()
}

/// Simplifies a geometry with tolerance `tolerance` (in CRS units), preserving topology.
pub(crate) fn preserve_topology(g: &Geometry<f64>, tolerance: f64) -> Geometry<f64> {
    let rings_of = |p: &Polygon<f64>| {
        let mut v = vec![(p.exterior().0.clone(), true)];
        v.extend(p.interiors().iter().map(|r| (r.0.clone(), true)));
        v
    };
    let rebuild = |parts: &[usize], out: &mut std::vec::IntoIter<Vec<Coord<f64>>>| {
        parts
            .iter()
            .map(|&n| {
                let ext = LineString(out.next().expect("ring"));
                let holes = (1..n)
                    .map(|_| LineString(out.next().expect("ring")))
                    .collect();
                Polygon::new(ext, holes)
            })
            .collect::<Vec<_>>()
    };
    match g {
        Geometry::Polygon(p) => {
            let mut out = simplify_lines(rings_of(p), tolerance).into_iter();
            let mut polys = rebuild(&[1 + p.interiors().len()], &mut out);
            Geometry::Polygon(polys.pop().expect("one polygon"))
        }
        Geometry::MultiPolygon(m) => {
            let lines: Vec<_> = m.0.iter().flat_map(rings_of).collect();
            let parts: Vec<usize> = m.0.iter().map(|p| 1 + p.interiors().len()).collect();
            let mut out = simplify_lines(lines, tolerance).into_iter();
            Geometry::MultiPolygon(MultiPolygon(rebuild(&parts, &mut out)))
        }
        Geometry::LineString(l) => {
            let mut out = simplify_lines(vec![(l.0.clone(), false)], tolerance);
            Geometry::LineString(LineString(out.pop().expect("one line")))
        }
        Geometry::MultiLineString(m) => {
            let lines = m.0.iter().map(|l| (l.0.clone(), false)).collect();
            let out = simplify_lines(lines, tolerance);
            Geometry::MultiLineString(MultiLineString(out.into_iter().map(LineString).collect()))
        }
        Geometry::Rect(r) => preserve_topology(&Geometry::Polygon(r.to_polygon()), tolerance),
        Geometry::Triangle(t) => preserve_topology(&Geometry::Polygon(t.to_polygon()), tolerance),
        Geometry::GeometryCollection(c) => Geometry::GeometryCollection(
            c.0.iter()
                .map(|g| preserve_topology(g, tolerance))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agis_core::geo_types::{line_string, polygon};

    #[test]
    fn flattens_within_tolerance() {
        let l =
            Geometry::LineString(line_string![(x: 0., y: 0.), (x: 5., y: 0.4), (x: 10., y: 0.)]);
        let s = preserve_topology(&l, 1.0);
        assert_eq!(
            s,
            Geometry::LineString(line_string![(x: 0., y: 0.), (x: 10., y: 0.)])
        );
        let s = preserve_topology(&l, 0.1);
        assert_eq!(s, l);
    }

    #[test]
    fn does_not_cut_through_a_hole() {
        // The bump of the exterior would be flattened across the hole: not allowed.
        let p = Geometry::Polygon(polygon!(
            exterior: [(x: 0., y: 0.), (x: 10., y: 0.), (x: 10., y: 10.), (x: 5., y: 11.), (x: 0., y: 10.), (x: 0., y: 0.)],
            interiors: [[(x: 4., y: 9.8), (x: 6., y: 9.8), (x: 6., y: 10.5), (x: 4., y: 10.5), (x: 4., y: 9.8)]],
        ));
        let Geometry::Polygon(s) = preserve_topology(&p, 2.0) else {
            panic!("a polygon")
        };
        assert!(s.exterior().0.contains(&Coord { x: 5., y: 11. }), "{s:?}");
    }

    #[test]
    fn rings_keep_four_points() {
        let p = Geometry::Polygon(
            polygon![(x: 0., y: 0.), (x: 1., y: 0.), (x: 1., y: 1.), (x: 0., y: 1.)],
        );
        let s = preserve_topology(&p, 100.0);
        assert!(agis_core::geom::vertex_count(&s) >= 4);
    }

    #[test]
    fn kept_lines_keep_their_vertices() {
        let c = |x, y| Coord { x, y };
        let wiggly = vec![c(0., 0.), c(1., 0.1), c(2., 0.), c(3., 0.1), c(4., 0.)];
        let above: Vec<_> = wiggly.iter().map(|p| c(p.x, p.y + 5.)).collect();
        let lines = vec![(above, false), (wiggly.clone(), false)];
        let keep = std::collections::HashSet::from([1]);
        let out = simplify_lines_keeping(lines, 1.0, &keep);
        assert_eq!(out[0].len(), 2, "the other line is simplified");
        assert_eq!(out[1], wiggly);
    }

    #[test]
    fn interior_intersections() {
        let c = |x, y| Coord { x, y };
        // Crossing.
        assert!(invalid_intersection(
            (c(0., 0.), c(2., 2.)),
            (c(0., 2.), c(2., 0.))
        ));
        // Shared endpoint only.
        assert!(!invalid_intersection(
            (c(0., 0.), c(1., 1.)),
            (c(1., 1.), c(2., 0.))
        ));
        // T: endpoint of one inside the other.
        assert!(invalid_intersection(
            (c(0., 0.), c(2., 0.)),
            (c(1., 0.), c(1., 1.))
        ));
        // Disjoint.
        assert!(!invalid_intersection(
            (c(0., 0.), c(1., 0.)),
            (c(0., 1.), c(1., 1.))
        ));
        // Same segment.
        assert!(invalid_intersection(
            (c(0., 0.), c(1., 0.)),
            (c(1., 0.), c(0., 0.))
        ));
    }
}
