//! The polygons of a layer, ready to cut the features of another one.
//!
//! Most features lie wholly inside or outside a mask. When no edge of a polygon meets the
//! envelope of a feature, one point decides for all of it, and the slow exact overlay is left
//! for the features on a border, with only the polygons whose border it is.

use crate::index::envelope;
use agis_core::geo_types::{Geometry, Line, MultiPolygon, Point, Polygon, Rect};
use geo::kernels::{Kernel, Orientation};
use geo::{BoundingRect, Intersects};
use rstar::primitives::Line as Edge;
use rstar::{AABB, RTree, RTreeObject};

/// Polygons with fewer edges than this are searched edge by edge.
const FEW_EDGES: usize = 32;

enum Side {
    Inside,
    Outside,
    /// An edge of the polygon meets the envelope.
    Border,
}

/// One polygon of a mask.
struct Part {
    feature: usize,
    /// Its place among all polygons of the mask.
    number: usize,
    env: AABB<[f64; 2]>,
    polygon: Polygon<f64>,
    edges: Option<RTree<Edge<[f64; 2]>>>,
}

impl RTreeObject for Part {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        self.env
    }
}

impl Part {
    fn new(feature: usize, number: usize, polygon: Polygon<f64>) -> Option<Self> {
        let r = polygon.bounding_rect()?;
        let env = AABB::from_corners(r.min().into(), r.max().into());
        let edges: Vec<_> = lines(&polygon)
            .map(|l| Edge::new(l.start.into(), l.end.into()))
            .collect();
        Some(Part {
            feature,
            number,
            env,
            edges: (edges.len() >= FEW_EDGES).then(|| RTree::bulk_load(edges)),
            polygon,
        })
    }

    /// Whether `test` holds for an edge whose envelope meets `env`. Without a tree it is asked
    /// about all edges.
    fn any_edge(&self, env: AABB<[f64; 2]>, mut test: impl FnMut(Line<f64>) -> bool) -> bool {
        match &self.edges {
            Some(tree) => tree
                .locate_in_envelope_intersecting(env)
                .any(|e| test(Line::new(e.from, e.to))),
            None => lines(&self.polygon).any(test),
        }
    }

    fn side(&self, env: &AABB<[f64; 2]>) -> Side {
        let [x, y] = env.lower();
        let rect = Rect::new(env.lower(), env.upper());
        if self.any_edge(*env, |l| rect.intersects(&l)) {
            return Side::Border;
        }
        // The edges to the right of the corner, up to the end of the polygon: an odd number
        // means that the corner, and so the whole envelope, is inside.
        let mut inside = false;
        let ray = AABB::from_corners([x, y], [self.env.upper()[0].max(x), y]);
        self.any_edge(ray, |l| {
            let (lo, hi) = if l.start.y <= l.end.y {
                (l.start, l.end)
            } else {
                (l.end, l.start)
            };
            let corner = Point::new(x, y).0;
            if lo.y <= y
                && y < hi.y
                && <f64 as geo::GeoNum>::Ker::orient2d(lo, hi, corner)
                    == Orientation::CounterClockwise
            {
                inside = !inside;
            }
            false
        });
        if inside { Side::Inside } else { Side::Outside }
    }
}

fn lines(p: &Polygon<f64>) -> impl Iterator<Item = Line<f64>> + '_ {
    std::iter::once(p.exterior())
        .chain(p.interiors())
        .flat_map(|r| r.lines())
}

/// How a feature of the mask meets a geometry.
pub(crate) enum Cover {
    /// The geometry is wholly inside.
    Whole,
    /// The geometry may cross these polygons of the feature; the others are nowhere near.
    Partly(MultiPolygon<f64>),
}

pub(crate) struct Mask {
    parts: RTree<Part>,
}

impl Mask {
    /// From the polygons of each feature, `None` for a feature without them.
    pub fn new(polygons: Vec<Option<MultiPolygon<f64>>>) -> Self {
        let parts = polygons
            .into_iter()
            .enumerate()
            .flat_map(|(i, m)| m.into_iter().flatten().map(move |p| (i, p)))
            .enumerate()
            .filter_map(|(n, (i, p))| Part::new(i, n, p))
            .collect();
        Mask {
            parts: RTree::bulk_load(parts),
        }
    }

    /// The features of the mask that `g` may meet, in layer order.
    pub fn covers(&self, g: &Geometry<f64>) -> Vec<(usize, Cover)> {
        let Some(env) = envelope(g) else {
            return vec![];
        };
        let mut parts: Vec<(&Part, Side)> = self
            .parts
            .locate_in_envelope_intersecting(env)
            .map(|p| (p, p.side(&env)))
            .filter(|(_, side)| !matches!(side, Side::Outside))
            .collect();
        // The order within the tree is not a promise.
        parts.sort_by_key(|(p, _)| (p.feature, p.number));
        let mut out: Vec<(usize, Cover)> = vec![];
        for (p, side) in parts {
            if out.last().is_none_or(|(i, _)| *i != p.feature) {
                out.push((p.feature, Cover::Partly(MultiPolygon(vec![]))));
            }
            let cover = &mut out.last_mut().expect("just added").1;
            match (side, &mut *cover) {
                (Side::Inside, _) => *cover = Cover::Whole,
                (_, Cover::Partly(m)) => m.0.push(p.polygon.clone()),
                (_, Cover::Whole) => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agis_core::geo_types::{Coord, LineString};
    use geo::{Contains, Relate};

    /// A star with a square hole; `n` points.
    fn star(n: usize) -> Polygon<f64> {
        let ring = (0..n)
            .map(|i| {
                let a = i as f64 / n as f64 * std::f64::consts::TAU;
                let r = if i % 2 == 0 { 10.0 } else { 6.0 };
                Coord {
                    x: r * a.cos(),
                    y: r * a.sin(),
                }
            })
            .collect();
        let hole = vec![(-2., -2.), (-2., 2.), (2., 2.), (2., -2.), (-2., -2.)];
        Polygon::new(LineString(ring), vec![hole.into()])
    }

    #[test]
    fn sides_agree_with_geo() {
        // Below and above FEW_EDGES.
        for n in [10, 200] {
            let p = star(n);
            let mask = Mask::new(vec![None, Some(MultiPolygon(vec![p.clone()]))]);
            let mut seen = [0; 3];
            for i in 0..60 {
                for j in 0..60 {
                    let (x, y) = (f64::from(i) * 0.4 - 12.0, f64::from(j) * 0.4 - 12.0);
                    for w in [0.0, 0.3, 2.0] {
                        let r = Rect::new((x, y), (x + w, y + w));
                        let g: Geometry<f64> = if w == 0.0 {
                            Point::new(x, y).into()
                        } else {
                            r.to_polygon().into()
                        };
                        let expected = if w == 0.0 {
                            (
                                p.contains(&Point::new(x, y)),
                                p.intersects(&Point::new(x, y)),
                            )
                        } else {
                            let im = r.to_polygon().relate(&p);
                            (im.is_within(), im.is_intersects())
                        };
                        let covers = mask.covers(&g);
                        match covers.as_slice() {
                            [] => {
                                seen[0] += 1;
                                assert_eq!(expected, (false, false), "{r:?}");
                            }
                            [(1, Cover::Whole)] => {
                                seen[1] += 1;
                                assert_eq!(expected, (true, true), "{r:?}");
                            }
                            [(1, Cover::Partly(m))] => {
                                seen[2] += 1;
                                assert_eq!(m.0, std::slice::from_ref(&p));
                                assert!(expected.1, "{r:?}");
                            }
                            _ => panic!("one feature expected"),
                        }
                    }
                }
            }
            assert!(seen.iter().all(|n| *n > 5), "{seen:?}");
        }
    }

    #[test]
    fn only_the_near_parts_of_a_feature_are_used() {
        let square = |x: f64| Rect::new((x, 0.), (x + 1., 1.)).to_polygon();
        let m = MultiPolygon((0..100).map(|i| square(f64::from(i) * 2.0)).collect());
        let mask = Mask::new(vec![Some(m)]);
        let line = Geometry::LineString(vec![(0.5, 0.5), (2.5, 0.5)].into());
        let covers = mask.covers(&line);
        let [(0, Cover::Partly(near))] = covers.as_slice() else {
            panic!("expected a part of one feature");
        };
        assert_eq!(near.0, [square(0.0), square(2.0)]);
    }
}
