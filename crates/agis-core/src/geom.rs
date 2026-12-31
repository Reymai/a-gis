//! Small geometry helpers that need nothing beyond `geo-types`: type names, vertex visits,
//! bounding boxes. Spatial operations live in `agis-ops`.

use geo_types::{Coord, Geometry, LineString};

/// The GeoJSON name of a geometry type. `Line`, `Rect` and `Triangle` have no GeoJSON
/// type and are reported as what they are written as.
pub fn type_name(g: &Geometry<f64>) -> &'static str {
    match g {
        Geometry::Point(_) => "Point",
        Geometry::Line(_) | Geometry::LineString(_) => "LineString",
        Geometry::Polygon(_) | Geometry::Rect(_) | Geometry::Triangle(_) => "Polygon",
        Geometry::MultiPoint(_) => "MultiPoint",
        Geometry::MultiLineString(_) => "MultiLineString",
        Geometry::MultiPolygon(_) => "MultiPolygon",
        Geometry::GeometryCollection(_) => "GeometryCollection",
    }
}

/// Calls `f` on every vertex, in order. Closing vertices of rings are visited too.
pub fn for_each_coord(g: &Geometry<f64>, f: &mut impl FnMut(Coord<f64>)) {
    fn line(l: &LineString<f64>, f: &mut impl FnMut(Coord<f64>)) {
        l.0.iter().for_each(|c| f(*c));
    }
    match g {
        Geometry::Point(p) => f(p.0),
        Geometry::Line(l) => {
            f(l.start);
            f(l.end);
        }
        Geometry::LineString(l) => line(l, f),
        Geometry::Polygon(p) => {
            line(p.exterior(), f);
            p.interiors().iter().for_each(|r| line(r, f));
        }
        Geometry::MultiPoint(m) => m.0.iter().for_each(|p| f(p.0)),
        Geometry::MultiLineString(m) => m.0.iter().for_each(|l| line(l, f)),
        Geometry::MultiPolygon(m) => m.0.iter().for_each(|p| {
            line(p.exterior(), f);
            p.interiors().iter().for_each(|r| line(r, f));
        }),
        Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| for_each_coord(g, f)),
        Geometry::Rect(r) => line(r.to_polygon().exterior(), f),
        Geometry::Triangle(t) => line(t.to_polygon().exterior(), f),
    }
}

/// Changes every vertex in place with `f`, stopping at the first error.
///
/// `Rect` and `Triangle` become `Polygon` first: after a reprojection they are neither.
pub fn try_map_coords<E>(
    g: &mut Geometry<f64>,
    f: &mut impl FnMut(&mut Coord<f64>) -> Result<(), E>,
) -> Result<(), E> {
    fn line<E>(
        l: &mut LineString<f64>,
        f: &mut impl FnMut(&mut Coord<f64>) -> Result<(), E>,
    ) -> Result<(), E> {
        l.0.iter_mut().try_for_each(f)
    }
    fn polygon<E>(
        p: &mut geo_types::Polygon<f64>,
        f: &mut impl FnMut(&mut Coord<f64>) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut result = Ok(());
        p.exterior_mut(|l| result = line(l, f));
        result?;
        let mut result = Ok(());
        p.interiors_mut(|rings| result = rings.iter_mut().try_for_each(|r| line(r, f)));
        result
    }
    match g {
        Geometry::Rect(r) => {
            *g = Geometry::Polygon(r.to_polygon());
            try_map_coords(g, f)
        }
        Geometry::Triangle(t) => {
            *g = Geometry::Polygon(t.to_polygon());
            try_map_coords(g, f)
        }
        Geometry::Point(p) => f(&mut p.0),
        Geometry::Line(l) => {
            f(&mut l.start)?;
            f(&mut l.end)
        }
        Geometry::LineString(l) => line(l, f),
        Geometry::Polygon(p) => polygon(p, f),
        Geometry::MultiPoint(m) => m.0.iter_mut().try_for_each(|p| f(&mut p.0)),
        Geometry::MultiLineString(m) => m.0.iter_mut().try_for_each(|l| line(l, f)),
        Geometry::MultiPolygon(m) => m.0.iter_mut().try_for_each(|p| polygon(p, f)),
        Geometry::GeometryCollection(c) => c.0.iter_mut().try_for_each(|g| try_map_coords(g, f)),
    }
}

/// Turns every `-0.0` into `0.0`. They are the same place, but `geo`'s `relate` sorts them apart:
/// it can panic or answer differently for (a, b) and (b, a).
pub fn drop_negative_zeros(g: &mut Geometry<f64>) {
    let Ok(()) = try_map_coords(g, &mut |c| {
        *c = positive_zero(*c);
        Ok::<_, std::convert::Infallible>(())
    });
}

/// The same place without `-0.0`.
pub fn positive_zero(c: Coord<f64>) -> Coord<f64> {
    // -0.0 + 0.0 is 0.0; nothing else changes.
    Coord {
        x: c.x + 0.0,
        y: c.y + 0.0,
    }
}

/// Number of vertices, closing vertices included.
pub fn vertex_count(g: &Geometry<f64>) -> usize {
    let mut n = 0;
    for_each_coord(g, &mut |_| n += 1);
    n
}

/// `[min_x, min_y, max_x, max_y]` of some geometries; `None` when they have no vertex.
pub fn bbox<'a>(geoms: impl IntoIterator<Item = &'a Geometry<f64>>) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    for g in geoms {
        for_each_coord(g, &mut |c| {
            let r = b.get_or_insert([c.x, c.y, c.x, c.y]);
            r[0] = r[0].min(c.x);
            r[1] = r[1].min(c.y);
            r[2] = r[2].max(c.x);
            r[3] = r[3].max(c.y);
        });
    }
    b
}

/// True when every vertex lies within longitude ±180 and latitude ±90, so the coordinates
/// could be WGS84 degrees. Used to guess the CRS of files that do not state one.
pub fn looks_geographic(bbox: Option<[f64; 4]>) -> bool {
    bbox.is_some_and(|[x0, y0, x1, y1]| x0 >= -180.0 && x1 <= 180.0 && y0 >= -90.0 && y1 <= 90.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo_types::{Rect, coord, polygon};

    #[test]
    fn bbox_and_count() {
        let p = Geometry::Polygon(polygon![(x: 0., y: 0.), (x: 2., y: 0.), (x: 2., y: 3.)]);
        assert_eq!(vertex_count(&p), 4);
        assert_eq!(bbox([&p]), Some([0., 0., 2., 3.]));
        assert_eq!(bbox(std::iter::empty()), None);
    }

    #[test]
    fn no_negative_zeros() {
        let mut g = Geometry::Polygon(polygon![(x: -0., y: 1.), (x: -2., y: -0.), (x: 2., y: 3.)]);
        drop_negative_zeros(&mut g);
        for_each_coord(&g, &mut |c| {
            assert!(!(c.x == 0. && c.x.is_sign_negative()));
            assert!(!(c.y == 0. && c.y.is_sign_negative()));
        });
        assert_eq!(bbox([&g]), Some([-2., 0., 2., 3.]));
    }

    #[test]
    fn map_turns_rect_into_polygon() {
        let mut g = Geometry::Rect(Rect::new(coord! {x: 0., y: 0.}, coord! {x: 1., y: 1.}));
        try_map_coords::<()>(&mut g, &mut |c| {
            c.x += 10.;
            Ok(())
        })
        .unwrap();
        assert_eq!(type_name(&g), "Polygon");
        assert!(matches!(g, Geometry::Polygon(_)));
        assert_eq!(bbox([&g]), Some([10., 0., 11., 1.]));
    }
}
