//! Spatial index: an R-tree over feature envelopes (`rstar`), exact nearest-neighbour search,
//! and a prepared polygon for fast point-in-polygon tests.

use agis_core::Feature;
use agis_core::geo_types::{Coord, Geometry, LineString, Point};
use geo::{BoundingRect, Distance, Euclidean};
use rstar::{AABB, PointDistance, RTree, RTreeObject};

/// One feature in the tree: its envelope, its index in the layer and its geometry.
pub(crate) struct Entry<'a> {
    env: AABB<[f64; 2]>,
    pub idx: usize,
    pub geom: &'a Geometry<f64>,
}

impl RTreeObject for Entry<'_> {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        self.env
    }
}

impl PointDistance for Entry<'_> {
    /// Exact squared distance to the geometry, so nearest-neighbour queries are exact.
    fn distance_2(&self, p: &[f64; 2]) -> f64 {
        let d = Euclidean.distance(&Point::new(p[0], p[1]), self.geom);
        d * d
    }

    /// Envelope only: `locate_all_at_point` gives candidates, and the caller tests them.
    /// (rstar's default would compute the exact distance to every candidate.)
    fn contains_point(&self, p: &[f64; 2]) -> bool {
        use rstar::Envelope;
        self.env.contains_point(p)
    }
}

pub(crate) fn envelope(g: &Geometry<f64>) -> Option<AABB<[f64; 2]>> {
    let r = g.bounding_rect()?;
    Some(AABB::from_corners(
        [r.min().x, r.min().y],
        [r.max().x, r.max().y],
    ))
}

/// `env` grown by `d` on every side.
pub(crate) fn expand(env: &AABB<[f64; 2]>, d: f64) -> AABB<[f64; 2]> {
    let (lo, hi) = (env.lower(), env.upper());
    AABB::from_corners([lo[0] - d, lo[1] - d], [hi[0] + d, hi[1] + d])
}

/// R-tree over the features of a layer that have a geometry.
pub(crate) struct Index<'a> {
    tree: RTree<Entry<'a>>,
}

impl<'a> Index<'a> {
    pub fn new(features: &'a [Feature]) -> Self {
        let entries = features
            .iter()
            .enumerate()
            .filter_map(|(idx, f)| {
                let geom = f.geometry.as_ref()?;
                Some(Entry {
                    env: envelope(geom)?,
                    idx,
                    geom,
                })
            })
            .collect();
        Index {
            tree: RTree::bulk_load(entries),
        }
    }

    /// Features whose envelope intersects `env`, in layer order.
    pub fn candidates(&self, env: &AABB<[f64; 2]>) -> Vec<&Entry<'a>> {
        let mut v: Vec<_> = self.tree.locate_in_envelope_intersecting(*env).collect();
        v.sort_unstable_by_key(|e| e.idx);
        v
    }

    /// Features whose envelope contains the point, in layer order.
    pub fn at_point(&self, p: Coord<f64>) -> Vec<&Entry<'a>> {
        let mut v: Vec<_> = self.tree.locate_all_at_point([p.x, p.y]).collect();
        v.sort_unstable_by_key(|e| e.idx);
        v
    }

    pub fn is_empty(&self) -> bool {
        self.tree.size() == 0
    }

    /// The `k` features nearest to `g` with their distances, nearest first; ties keep layer
    /// order. With `max`, only features within that distance.
    pub fn nearest(&self, g: &Geometry<f64>, k: usize, max: Option<f64>) -> Vec<(usize, f64)> {
        if k == 0 || self.is_empty() {
            return vec![];
        }
        if let Geometry::Point(p) = g {
            // Exact: leaves are ordered by their exact distance (PointDistance above).
            let mut out: Vec<(usize, f64)> = vec![];
            for (e, d2) in self
                .tree
                .nearest_neighbor_iter_with_distance_2([p.x(), p.y()])
            {
                let d = d2.sqrt();
                if max.is_some_and(|m| d > m) {
                    break;
                }
                // Keep going past k while distances tie, so the tie-break is by layer order.
                if out.len() >= k && d > out[k - 1].1 {
                    break;
                }
                out.push((e.idx, d));
            }
            out.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            out.truncate(k);
            return out;
        }
        // Any other geometry: search a growing window. Every feature within distance r of
        // `g` has its envelope within r of g's envelope, so once k features are found within
        // r, no feature outside the window can be nearer.
        let Some(env) = envelope(g) else {
            return vec![];
        };
        let span = {
            let (lo, hi) = (env.lower(), env.upper());
            (hi[0] - lo[0]).max(hi[1] - lo[1])
        };
        let root = self.tree.root().envelope();
        let world = {
            let (lo, hi) = (root.lower(), root.upper());
            (hi[0] - lo[0]).max(hi[1] - lo[1]).max(span)
        };
        let mut r = (span / 4.0).max(world / 1024.0).max(f64::MIN_POSITIVE);
        if let Some(m) = max {
            r = r.min(m);
        }
        loop {
            let mut found: Vec<(usize, f64)> = self
                .candidates(&expand(&env, r))
                .into_iter()
                .map(|e| (e.idx, Euclidean.distance(g, e.geom)))
                .filter(|(_, d)| *d <= r)
                .collect();
            let done = found.len() >= k || max.is_some_and(|m| r >= m) || r > 4.0 * world;
            if done {
                found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                found.truncate(k);
                return found;
            }
            r *= 2.0;
            if let Some(m) = max {
                r = r.min(m);
            }
        }
    }
}

/// Where a point is relative to an area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pos {
    Inside,
    Boundary,
    Outside,
}

/// A polygon or multipolygon prepared for many point-in-polygon tests: its edges are sorted
/// into horizontal bands, so a test looks at a few edges instead of all of them.
/// Even-odd rule over all rings, which is right for valid polygons.
pub(crate) struct PreparedArea {
    edges: Vec<(Coord<f64>, Coord<f64>)>,
    min_y: f64,
    band_h: f64,
    bands: Vec<Vec<u32>>,
    bbox: [f64; 4],
}

impl PreparedArea {
    /// `None` when `g` is not a polygon or multipolygon.
    pub fn new(g: &Geometry<f64>) -> Option<Self> {
        let mut rings: Vec<&LineString<f64>> = vec![];
        match g {
            Geometry::Polygon(p) => {
                rings.push(p.exterior());
                rings.extend(p.interiors());
            }
            Geometry::MultiPolygon(m) => {
                for p in &m.0 {
                    rings.push(p.exterior());
                    rings.extend(p.interiors());
                }
            }
            _ => return None,
        }
        let mut edges = vec![];
        for r in rings {
            for w in r.0.windows(2) {
                if w[0] != w[1] {
                    edges.push((w[0], w[1]));
                }
            }
            // Rings that are not closed are closed here, as readers would.
            if let (Some(a), Some(b)) = (r.0.last(), r.0.first())
                && a != b
            {
                edges.push((*a, *b));
            }
        }
        let bbox = agis_core::geom::bbox([g])?;
        // About one band per two edges. An edge is listed in every band it crosses, so tall
        // edges (a comb of long teeth) would make that edges × bands entries: halve the bands
        // until the lists hold at most 8 entries per edge, which bounds memory by the input.
        let height = bbox[3] - bbox[1];
        let mut n_bands = (edges.len() / 2).clamp(1, 1 << 16);
        let budget = 8 * edges.len() + n_bands;
        let span = |n: usize, lo: f64, hi: f64| -> (usize, usize) {
            let h = if height > 0.0 { height / n as f64 } else { 1.0 };
            let band = |y: f64| (((y - bbox[1]) / h) as usize).min(n - 1);
            (band(lo), band(hi))
        };
        while n_bands > 1 {
            let total: usize = edges
                .iter()
                .map(|(a, b)| {
                    let (lo, hi) = span(n_bands, a.y.min(b.y), a.y.max(b.y));
                    hi - lo + 1
                })
                .sum();
            if total <= budget {
                break;
            }
            n_bands /= 2;
        }
        let band_h = if height > 0.0 {
            height / n_bands as f64
        } else {
            1.0
        };
        let mut bands = vec![Vec::new(); n_bands];
        for (i, (a, b)) in edges.iter().enumerate() {
            let (lo, hi) = span(n_bands, a.y.min(b.y), a.y.max(b.y));
            for list in &mut bands[lo..=hi] {
                list.push(i as u32);
            }
        }
        Some(PreparedArea {
            edges,
            min_y: bbox[1],
            band_h,
            bands,
            bbox,
        })
    }

    pub fn locate(&self, p: Coord<f64>) -> Pos {
        let [x0, y0, x1, y1] = self.bbox;
        if p.x < x0 || p.x > x1 || p.y < y0 || p.y > y1 {
            return Pos::Outside;
        }
        let band = (((p.y - self.min_y) / self.band_h) as usize).min(self.bands.len() - 1);
        let mut inside = false;
        for &i in &self.bands[band] {
            let (a, b) = self.edges[i as usize];
            let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
            if cross == 0.0
                && p.x >= a.x.min(b.x)
                && p.x <= a.x.max(b.x)
                && p.y >= a.y.min(b.y)
                && p.y <= a.y.max(b.y)
            {
                return Pos::Boundary;
            }
            // Half-open rule on y, so a vertex on the ray is counted once.
            if (a.y <= p.y) != (b.y <= p.y) && ((b.y > a.y) == (cross > 0.0)) {
                inside = !inside;
            }
        }
        if inside { Pos::Inside } else { Pos::Outside }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agis_core::geo_types::{Polygon, coord, polygon};
    use geo::{CoordinatePosition, coordinate_position::CoordPos};

    #[test]
    fn prepared_area_agrees_with_geo() {
        let poly = polygon!(
            exterior: [(x: 0., y: 0.), (x: 10., y: 0.), (x: 10., y: 10.), (x: 5., y: 4.), (x: 0., y: 10.)],
            interiors: [[(x: 2., y: 1.), (x: 3., y: 1.), (x: 3., y: 2.), (x: 2., y: 2.)]],
        );
        let g = Geometry::Polygon(poly.clone());
        let prep = PreparedArea::new(&g).unwrap();
        for i in 0..=40 {
            for j in 0..=40 {
                let c = coord! {x: i as f64 * 0.25 - 0.0, y: j as f64 * 0.25};
                let expected = match poly.coordinate_position(&c) {
                    CoordPos::Inside => Pos::Inside,
                    CoordPos::OnBoundary => Pos::Boundary,
                    CoordPos::Outside => Pos::Outside,
                };
                assert_eq!(prep.locate(c), expected, "{c:?}");
            }
        }
    }

    #[test]
    fn tall_edges_keep_memory_bounded() {
        // A comb of 30 000 teeth 1 000 units tall: with one band per two edges every tooth
        // would be listed in every band (about 1.8 billion entries).
        let teeth = 30_000;
        let mut ring = vec![coord! {x: 0., y: -1.}];
        for i in 0..teeth {
            let x = i as f64 * 2.0;
            ring.extend([
                coord! {x: x, y: 1000.},
                coord! {x: x + 1., y: 1000.},
                coord! {x: x + 1., y: 0.},
                coord! {x: x + 2., y: 0.},
            ]);
        }
        ring.push(coord! {x: teeth as f64 * 2.0, y: -1.});
        let g = Geometry::Polygon(Polygon::new(LineString(ring), vec![]));
        let prep = PreparedArea::new(&g).unwrap();
        let entries: usize = prep.bands.iter().map(Vec::len).sum();
        assert!(
            entries <= 8 * prep.edges.len() + prep.bands.len(),
            "{entries}"
        );
        assert_eq!(prep.locate(coord! {x: 0.5, y: 500.}), Pos::Inside);
        assert_eq!(prep.locate(coord! {x: 1.5, y: 500.}), Pos::Outside);
        assert_eq!(prep.locate(coord! {x: 1.5, y: -0.5}), Pos::Inside);
    }
}
