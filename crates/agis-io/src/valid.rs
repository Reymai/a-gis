//! Validity of geometries, by the rules of `geo` but fast for a multipolygon of many parts.
//! `geo` compares every pair of parts, which takes 20 s for 32,000 of them; here only parts whose
//! bounding boxes meet are compared.

use agis_core::geo_types::{Geometry, MultiPolygon};
use geo::coordinate_position::CoordPos;
use geo::dimensions::Dimensions;
use geo::validation::{GeometryIndex, InvalidMultiPolygon};
use geo::{BoundingRect, PreparedGeometry, Relate, Validation};
use rstar::primitives::{GeomWithData, Rectangle};
use rstar::{RTree, RTreeObject};

/// The same answer as `geo`'s `is_valid`.
pub fn is_valid(g: &Geometry<f64>) -> bool {
    check(g).is_ok()
}

/// Why a geometry is not valid, in the words of `geo`. Of several reasons in a multipolygon it is
/// not always the one that `geo` names first.
pub(crate) fn check(g: &Geometry<f64>) -> Result<(), String> {
    match g {
        Geometry::MultiPolygon(m) => multi_polygon(m).map_err(|e| e.to_string()),
        Geometry::GeometryCollection(c) => c.iter().enumerate().try_for_each(|(i, g)| {
            check(g).map_err(|e| format!("geometry at index {i} is invalid: {e}"))
        }),
        g => g.check_validation().map_err(|e| e.to_string()),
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

fn multi_polygon(m: &MultiPolygon<f64>) -> Result<(), InvalidMultiPolygon> {
    for (i, p) in m.iter().enumerate() {
        p.check_validation()
            .map_err(|e| InvalidMultiPolygon::InvalidPolygon(GeometryIndex(i), e))?;
    }
    let mut parts: Vec<GeomWithData<Rectangle<[f64; 2]>, usize>> = m
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let r = p.bounding_rect()?;
            Some(GeomWithData::new(
                Rectangle::from_corners(r.min().into(), r.max().into()),
                i,
            ))
        })
        .collect();
    let tree = RTree::bulk_load(parts.clone());
    // From the left, so that a part which holds others comes before them.
    parts.sort_by(|a, b| {
        let x = |p: &GeomWithData<Rectangle<[f64; 2]>, usize>| p.geom().lower()[0];
        x(a).total_cmp(&x(b)).then(a.data.cmp(&b.data))
    });
    let mut place = vec![0; m.0.len()];
    for (k, p) in parts.iter().enumerate() {
        place[p.data] = k;
    }
    for a in &parts {
        // Once per part: a large one may have thousands of small ones in its box.
        let mut prepared = None;
        let wrong = tree
            .locate_in_envelope_intersecting(a.envelope())
            .map(|b| b.data)
            .filter(|b| place[*b] > place[a.data])
            .filter_map(|b| {
                let im = prepared
                    .get_or_insert_with(|| PreparedGeometry::from(&m.0[a.data]))
                    .relate(&m.0[b]);
                let pair = (GeometryIndex(a.data.min(b)), GeometryIndex(a.data.max(b)));
                // Parts may touch only at points.
                if im.get(CoordPos::Inside, CoordPos::Inside) == Dimensions::TwoDimensional {
                    Some((b, InvalidMultiPolygon::ElementsOverlaps(pair.0, pair.1)))
                } else if im.get(CoordPos::OnBoundary, CoordPos::OnBoundary)
                    == Dimensions::OneDimensional
                {
                    Some((b, InvalidMultiPolygon::ElementsTouchOnALine(pair.0, pair.1)))
                } else {
                    None
                }
            })
            // The order within the tree is not a promise.
            .min_by_key(|(b, _)| *b);
        if let Some((_, e)) = wrong {
            return Err(e);
        }
    }
    Ok(())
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
                // With one pair and no wrong part, the reason is the same as well.
                if a.is_valid() && b.is_valid() {
                    assert_eq!(
                        check(&m.clone().into()),
                        m.check_validation().map_err(|e| e.to_string())
                    );
                }
            }
        }
        assert!(valid > 10 && invalid > 10, "{valid} {invalid}");
    }

    #[test]
    fn many_parts_are_fast() {
        let mut m: Vec<_> = (0..40_000)
            .map(|i| {
                let (x, y) = (f64::from(i % 200) * 3.0, f64::from(i / 200) * 3.0);
                rect(x, y, x + 2.0, y + 2.0)
            })
            .collect();
        let start = std::time::Instant::now();
        assert!(is_valid(&MultiPolygon(m.clone()).into()));
        // One wrong pair among them is found and named as fast.
        m.push(rect(301.0, 301.0, 302.0, 302.5));
        let why = check(&MultiPolygon(m).into());
        assert_eq!(
            why,
            Err("polygons at indices 20100 and 40000 overlap".into())
        );
        // Every pair would take minutes in a debug build.
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
