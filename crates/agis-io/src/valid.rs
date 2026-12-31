//! Validity of geometries, by the rules of `geo` but fast for a multipolygon of many parts.
//! `geo` compares every pair of parts, which takes 20 s for 32,000 of them; here only parts whose
//! bounding boxes meet are compared.

use agis_core::geo_types::{Geometry, MultiPolygon, Rect};
use geo::coordinate_position::CoordPos;
use geo::dimensions::Dimensions;
use geo::{BoundingRect, PreparedGeometry, Relate, Validation};

/// The same answer as `geo`'s `is_valid`.
pub fn is_valid(g: &Geometry<f64>) -> bool {
    match g {
        Geometry::MultiPolygon(m) => multi_polygon(m),
        Geometry::GeometryCollection(c) => c.iter().all(is_valid),
        g => g.is_valid(),
    }
}

/// True when the polygons of a geometry are valid; points and lines are not looked at.
pub(crate) fn polygons_are_valid(g: &Geometry<f64>) -> bool {
    match g {
        Geometry::Polygon(_) | Geometry::MultiPolygon(_) => is_valid(g),
        Geometry::GeometryCollection(c) => c.iter().all(polygons_are_valid),
        _ => true,
    }
}

fn multi_polygon(m: &MultiPolygon<f64>) -> bool {
    if !m.iter().all(Validation::is_valid) {
        return false;
    }
    let mut parts: Vec<(Rect<f64>, usize)> = m
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((p.bounding_rect()?, i)))
        .collect();
    parts.sort_by(|(a, _), (b, _)| a.min().x.total_cmp(&b.min().x));
    parts.iter().enumerate().all(|(k, (a, i))| {
        // Once per part: a large one may have thousands of small ones in its box.
        let mut prepared = None;
        parts[k + 1..]
            .iter()
            .take_while(|(b, _)| b.min().x <= a.max().x)
            .filter(|(b, _)| b.min().y <= a.max().y && a.min().y <= b.max().y)
            .all(|(_, j)| {
                // Parts may touch only at points.
                let im = prepared
                    .get_or_insert_with(|| PreparedGeometry::from(&m.0[*i]))
                    .relate(&m.0[*j]);
                im.get(CoordPos::Inside, CoordPos::Inside) != Dimensions::TwoDimensional
                    && im.get(CoordPos::OnBoundary, CoordPos::OnBoundary)
                        != Dimensions::OneDimensional
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use agis_core::geo_types::{Polygon, polygon};

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Polygon<f64> {
        polygon![(x: x0, y: y0), (x: x1, y: y0), (x: x1, y: y1), (x: x0, y: y1)]
    }

    /// Every pair of these squares, in either order: apart, touching at a corner or along an
    /// edge, overlapping, one inside the other, the same; and one in the hole of another.
    #[test]
    fn agrees_with_geo() {
        let ring = Polygon::new(
            rect(0.0, 0.0, 10.0, 10.0).exterior().clone(),
            vec![rect(2.0, 2.0, 8.0, 8.0).exterior().clone()],
        );
        let shapes = [
            rect(0.0, 0.0, 10.0, 10.0),
            rect(20.0, 0.0, 30.0, 10.0),
            rect(10.0, 10.0, 20.0, 20.0),
            rect(10.0, 2.0, 20.0, 8.0),
            rect(5.0, 5.0, 15.0, 15.0),
            rect(3.0, 3.0, 4.0, 4.0),
            rect(0.0, 20.0, 10.0, 30.0),
            ring,
            polygon![(x: 0.0, y: 0.0), (x: 4.0, y: 4.0), (x: 4.0, y: 0.0), (x: 0.0, y: 4.0)],
            Polygon::new(agis_core::geo_types::LineString(vec![]), vec![]),
        ];
        let (mut valid, mut invalid) = (0, 0);
        for a in &shapes {
            for b in &shapes {
                let m = MultiPolygon(vec![a.clone(), b.clone()]);
                let expected = m.is_valid();
                *(if expected { &mut valid } else { &mut invalid }) += 1;
                assert_eq!(is_valid(&m.clone().into()), expected, "{m:?}");
            }
        }
        assert!(valid > 10 && invalid > 10, "{valid} {invalid}");
    }

    #[test]
    fn many_parts_are_fast() {
        let m: Vec<_> = (0..40_000)
            .map(|i| {
                let (x, y) = (f64::from(i % 200) * 3.0, f64::from(i / 200) * 3.0);
                rect(x, y, x + 2.0, y + 2.0)
            })
            .collect();
        let start = std::time::Instant::now();
        assert!(is_valid(&MultiPolygon(m).into()));
        // Every pair would take minutes in a debug build.
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
