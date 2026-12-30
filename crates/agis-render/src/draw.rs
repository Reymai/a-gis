//! The SVG generator: layout, features, labels, legend, scale bar.

use crate::spec::{DEFAULT_WIDTH, Extent, MAX_SIDE, MIN_SIDE, MapSpec};
use crate::style::{self, CATEGORY, Coloring, Rgb};
use crate::{FONT_FAMILY, LabelCount, LayerInfo, MAX_LABELS, MapInfo, bbox_of, invalid, px, xml};
use agis_core::geo_types::{Coord, Geometry, LineString, Polygon};
use agis_core::{Crs, Layer, Result, geom};
use std::fmt::Write as _;

const PAD: f64 = 16.0;
const TITLE_H: f64 = 44.0;
const FOOTER_H: f64 = 22.0;
const LEGEND_ROW: f64 = 20.0;
const LEGEND_HEAD: f64 = 24.0;
const LEGEND_GAP: f64 = 12.0;
/// Average advance of Noto Sans, as a share of the font size, to size boxes for text.
const CHAR_W: f64 = 0.56;
/// Characters of a legend line that fit in the widest legend (340 px at 12 px).
const LEGEND_CHARS: usize = 42;

/// `s` cut to `n` characters, with an ellipsis when cut.
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        s.chars().take(n.saturating_sub(1)).chain(['…']).collect()
    } else {
        s.to_string()
    }
}
/// Vertices closer than this to the previous one (in pixels) are not written.
const MIN_STEP: f64 = 0.5;
const TEXT: &str = "#222222";
const MUTED: &str = "#666666";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Polygon,
    Line,
    Point,
}

fn kind_of(layer: &Layer) -> Kind {
    let mut counts = [0usize; 3];
    for g in layer.features.iter().filter_map(|f| f.geometry.as_ref()) {
        let k = match geom::type_name(g) {
            "Polygon" | "MultiPolygon" => 0,
            "LineString" | "MultiLineString" => 1,
            "Point" | "MultiPoint" => 2,
            _ => continue,
        };
        counts[k] += 1;
    }
    // Most common kind; ties go to polygons, then lines.
    match (0..3).max_by_key(|i| (counts[*i], 2 - i)).unwrap_or(0) {
        0 => Kind::Polygon,
        1 => Kind::Line,
        _ => Kind::Point,
    }
}

/// World to pixel.
struct View {
    x0: f64,
    y1: f64,
    /// Pixels per map unit, vertically.
    s: f64,
    /// Horizontal stretch: cos(latitude) for maps in degrees, 1 otherwise.
    kx: f64,
    ox: f64,
    oy: f64,
}

impl View {
    fn at(&self, c: Coord<f64>) -> (f64, f64) {
        (
            self.ox + (c.x - self.x0) * self.kx * self.s,
            self.oy + (self.y1 - c.y) * self.s,
        )
    }
}

/// Fill and stroke of one layer, after defaults.
struct Paint {
    fill: Option<Rgb>,
    stroke: Option<Rgb>,
    stroke_width: f64,
    opacity: f64,
    radius: f64,
}

fn paint(st: &crate::LayerStyle, kind: Kind, index: usize, colored: bool) -> Result<Paint> {
    let base = CATEGORY[index % CATEGORY.len()];
    let given = |c: &Option<String>, what: &str| -> Result<Option<Option<Rgb>>> {
        c.as_deref()
            .map(|c| style::parse_color(c, &format!("layer `{}`: `{what}`", st.layer)))
            .transpose()
    };
    let fill = given(&st.fill, "fill")?;
    let stroke = given(&st.stroke, "stroke")?;
    Ok(match kind {
        Kind::Polygon => Paint {
            fill: fill.unwrap_or(Some(base)),
            stroke: stroke.unwrap_or(Some(if colored {
                Rgb(0x55, 0x55, 0x55)
            } else {
                base.darker()
            })),
            stroke_width: st.stroke_width.unwrap_or(if colored { 0.6 } else { 1.0 }),
            opacity: st.opacity.unwrap_or(if colored { 0.9 } else { 0.35 }),
            radius: st.point_size.unwrap_or(3.5),
        },
        Kind::Line => Paint {
            fill: fill.unwrap_or(Some(base)),
            stroke: stroke.unwrap_or(Some(base)),
            stroke_width: st.stroke_width.unwrap_or(2.0),
            opacity: st.opacity.unwrap_or(0.9),
            radius: st.point_size.unwrap_or(3.5),
        },
        Kind::Point => Paint {
            fill: fill.unwrap_or(Some(base)),
            stroke: stroke.unwrap_or(Some(Rgb(0xff, 0xff, 0xff))),
            stroke_width: st.stroke_width.unwrap_or(0.8),
            opacity: st.opacity.unwrap_or(0.9),
            radius: st.point_size.unwrap_or(3.5),
        },
    })
}

fn color_attr(c: Option<Rgb>) -> String {
    c.map_or("none".into(), Rgb::hex)
}

/// Pixel coordinates of a ring or line, without vertices closer than `MIN_STEP` to the
/// previous one; the last vertex is always kept.
fn screen_points(line: &LineString<f64>, v: &View) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(line.0.len());
    let n = line.0.len();
    for (i, c) in line.0.iter().enumerate() {
        let p = v.at(*c);
        if let Some(last) = out.last()
            && i + 1 < n
            && (p.0 - last.0).hypot(p.1 - last.1) < MIN_STEP
        {
            continue;
        }
        out.push(p);
    }
    out
}

fn path_data(d: &mut String, pts: &[(f64, f64)], close: bool) {
    for (i, (x, y)) in pts.iter().enumerate() {
        let _ = write!(d, "{}{} {}", if i == 0 { "M" } else { "L" }, px(*x), px(*y));
    }
    if close {
        d.push('Z');
    }
}

fn polygon_data(d: &mut String, p: &Polygon<f64>, v: &View) {
    for ring in std::iter::once(p.exterior()).chain(p.interiors()) {
        let pts = screen_points(ring, v);
        if pts.len() >= 3 {
            path_data(d, &pts, true);
        }
    }
}

/// Shapes of one layer, grouped by kind so that each group carries the shared attributes.
#[derive(Default)]
struct Shapes {
    polygons: String,
    lines: String,
    points: String,
}

fn fill_attr(c: Option<Rgb>) -> String {
    c.map(|c| format!(" fill=\"{}\"", c.hex()))
        .unwrap_or_default()
}

fn stroke_attr(c: Option<Rgb>) -> String {
    c.map(|c| format!(" stroke=\"{}\"", c.hex()))
        .unwrap_or_default()
}

fn add_geometry(out: &mut Shapes, g: &Geometry<f64>, v: &View, color: Option<Rgb>, r: f64) {
    match g {
        Geometry::Polygon(p) => {
            let mut d = String::new();
            polygon_data(&mut d, p, v);
            if !d.is_empty() {
                let _ = writeln!(out.polygons, "<path d=\"{d}\"{}/>", fill_attr(color));
            }
        }
        Geometry::MultiPolygon(m) => {
            let mut d = String::new();
            m.0.iter().for_each(|p| polygon_data(&mut d, p, v));
            if !d.is_empty() {
                let _ = writeln!(out.polygons, "<path d=\"{d}\"{}/>", fill_attr(color));
            }
        }
        Geometry::LineString(l) => {
            let pts = screen_points(l, v);
            if pts.len() >= 2 {
                let mut d = String::new();
                path_data(&mut d, &pts, false);
                let _ = writeln!(out.lines, "<path d=\"{d}\"{}/>", stroke_attr(color));
            }
        }
        Geometry::MultiLineString(m) => {
            let mut d = String::new();
            for l in &m.0 {
                let pts = screen_points(l, v);
                if pts.len() >= 2 {
                    path_data(&mut d, &pts, false);
                }
            }
            if !d.is_empty() {
                let _ = writeln!(out.lines, "<path d=\"{d}\"{}/>", stroke_attr(color));
            }
        }
        Geometry::Point(p) => {
            let (x, y) = v.at(p.0);
            let _ = writeln!(
                out.points,
                "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"{}/>",
                px(x),
                px(y),
                px(r),
                fill_attr(color)
            );
        }
        Geometry::MultiPoint(m) => {
            for p in &m.0 {
                add_geometry(out, &Geometry::Point(*p), v, color, r);
            }
        }
        Geometry::Line(l) => add_geometry(
            out,
            &Geometry::LineString(LineString::from(vec![l.start, l.end])),
            v,
            color,
            r,
        ),
        Geometry::Rect(rect) => {
            add_geometry(out, &Geometry::Polygon(rect.to_polygon()), v, color, r)
        }
        Geometry::Triangle(t) => add_geometry(out, &Geometry::Polygon(t.to_polygon()), v, color, r),
        Geometry::GeometryCollection(c) => {
            c.0.iter().for_each(|g| add_geometry(out, g, v, color, r));
        }
    }
}

fn intersects(b: [f64; 4], e: [f64; 4]) -> bool {
    b[0] <= e[2] && b[2] >= e[0] && b[1] <= e[3] && b[3] >= e[1]
}

/// A label waiting for a place.
struct Candidate {
    text: String,
    x: f64,
    y: f64,
    size: f64,
    /// Placed first: larger polygons and longer lines win.
    priority: f64,
    /// Layer index (higher is drawn on top, and its labels are placed first) and feature index.
    order: (usize, usize),
    anchor_start: bool,
    layer: usize,
}

/// Where to write the label of a feature, and how important it is.
fn label_anchor(g: &Geometry<f64>, v: &View) -> Option<((f64, f64), f64, bool)> {
    use geo::{Area, InteriorPoint};
    match g {
        Geometry::Point(p) => Some((v.at(p.0), 0.0, true)),
        Geometry::MultiPoint(m) => m.0.first().map(|p| (v.at(p.0), 0.0, true)),
        Geometry::LineString(_) | Geometry::MultiLineString(_) | Geometry::Line(_) => {
            // Midpoint along the longest line, in pixels.
            let lines: Vec<LineString<f64>> = match g {
                Geometry::LineString(l) => vec![l.clone()],
                Geometry::MultiLineString(m) => m.0.clone(),
                Geometry::Line(l) => vec![LineString::from(vec![l.start, l.end])],
                _ => unreachable!(),
            };
            let best = lines
                .iter()
                .map(|l| screen_points(l, v))
                .map(|pts| {
                    let len: f64 = pts
                        .windows(2)
                        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                        .sum();
                    (pts, len)
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))?;
            let (pts, len) = best;
            let mut left = len / 2.0;
            for w in pts.windows(2) {
                let seg = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                if seg >= left && seg > 0.0 {
                    let t = left / seg;
                    return Some((
                        (
                            w[0].0 + (w[1].0 - w[0].0) * t,
                            w[0].1 + (w[1].1 - w[0].1) * t,
                        ),
                        len,
                        false,
                    ));
                }
                left -= seg;
            }
            pts.first().map(|p| (*p, len, false))
        }
        _ => {
            let p = g.interior_point()?;
            let area = g.unsigned_area() * v.s * v.s * v.kx;
            Some((v.at(p.0), area, false))
        }
    }
}

struct Layout {
    width: f64,
    height: f64,
    /// Map frame: x, y, w, h.
    frame: [f64; 4],
    legend_x: f64,
    top: f64,
}

/// A nice round length near `target` metres: 1, 2 or 5 times a power of ten.
fn nice_length(target: f64) -> f64 {
    let p = 10f64.powf(target.log10().floor());
    let m = target / p;
    p * if m >= 5.0 {
        5.0
    } else if m >= 2.0 {
        2.0
    } else {
        1.0
    }
}

fn length_label(m: f64) -> String {
    if m >= 1000.0 {
        format!("{} km", style::format_number(m / 1000.0, 3))
    } else {
        format!("{} m", style::format_number(m, 3))
    }
}

/// Ground metres per pixel at the middle of the map, measured on the WGS84 ellipsoid
/// (so Web Mercator is right too); `None` when the CRS is unknown.
fn metres_per_px(crs: Option<Crs>, view: &View, middle: Coord<f64>) -> Option<f64> {
    use geo::{Distance, Geodesic, Point};
    let crs = crs?;
    let step = 100.0 / (view.s * view.kx);
    let pts = [
        middle,
        Coord {
            x: middle.x + step,
            y: middle.y,
        },
    ];
    let wgs: Vec<Coord<f64>> = if crs == Crs::WGS84 {
        pts.to_vec()
    } else {
        let layer = Layer {
            id: "scale".into(),
            crs: Some(crs),
            features: pts
                .iter()
                .map(|c| agis_core::Feature {
                    geometry: Some(Geometry::Point((*c).into())),
                    properties: Default::default(),
                })
                .collect(),
        };
        let out = agis_io::reproject(&layer, Crs::WGS84).ok()?;
        out.features
            .iter()
            .map(|f| match &f.geometry {
                Some(Geometry::Point(p)) => Some(p.0),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?
    };
    let d = Geodesic.distance(Point::from(wgs[0]), Point::from(wgs[1]));
    (d.is_finite() && d > 0.0).then_some(d / 100.0)
}

pub(crate) fn draw(
    spec: &MapSpec,
    layers: &[&Layer],
    crs: Option<Crs>,
    mut warnings: Vec<String>,
) -> Result<(String, MapInfo)> {
    let styles: Vec<crate::LayerStyle> = spec.layers.iter().map(|l| l.style()).collect();
    let geographic = match crs {
        Some(c) => agis_io::crs::is_geographic(c)?,
        None => geom::looks_geographic(bbox_of(layers)),
    };
    let fitted =
        match &spec.extent {
            Some(Extent::Box(e)) => Some(*e),
            Some(Extent::Layer(id)) => {
                let i = styles
                    .iter()
                    .position(|s| &s.layer == id)
                    .expect("checked by MapSpec::check");
                Some(bbox_of(&layers[i..=i]).ok_or_else(|| {
                    invalid(format!("render: `extent` layer `{id}` has no geometry"))
                })?)
            }
            None => None,
        };
    let given_box = matches!(spec.extent, Some(Extent::Box(_)));
    let [mut x0, mut y0, mut x1, mut y1] = match fitted {
        Some(e) => e,
        None => bbox_of(layers).ok_or_else(|| {
            invalid("render: nothing to draw: the layers have no geometry".to_string())
        })?,
    };
    // A margin around the data, and some size for a single point.
    if !given_box {
        let (w, h) = (x1 - x0, y1 - y0);
        let min = if geographic { 0.005 } else { 500.0 };
        let mx = (w.max(h) * 0.04).max(if w == 0.0 && h == 0.0 { min } else { 0.0 });
        x0 -= mx;
        x1 += mx;
        y0 -= mx;
        y1 += mx;
    }
    let extent = [x0, y0, x1, y1];
    let kx = if geographic {
        ((y0 + y1) / 2.0).to_radians().cos().max(0.05)
    } else {
        1.0
    };

    // Classify first: the legend's size sets the layout.
    let mut colorings = vec![];
    let mut kinds = vec![];
    for (st, layer) in styles.iter().zip(layers) {
        colorings.push(style::coloring(st, layer, &mut warnings)?);
        kinds.push(kind_of(layer));
        if let Some(f) = &st.label
            && !layer.fields().iter().any(|fi| &fi.name == f)
        {
            return Err(invalid(format!(
                "render: layer `{}` has no field `{f}` to label with; fields: {}",
                layer.id,
                layer
                    .fields()
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    }
    let show_legend = spec.legend.unwrap_or(true);
    let mut legend_rows = 0usize;
    let mut legend_chars = 0usize;
    if show_legend {
        for (st, c) in styles.iter().zip(&colorings) {
            let name = st.name.clone().unwrap_or_else(|| st.layer.clone());
            let entries = c.legend();
            if entries.is_empty() {
                legend_rows += 1;
                legend_chars = legend_chars.max(name.chars().count().min(LEGEND_CHARS));
            } else {
                let head = format!("{name}: {}", c.field().unwrap_or_default());
                legend_chars = legend_chars.max(head.chars().count().min(LEGEND_CHARS));
                legend_rows += entries.len();
                for e in &entries {
                    legend_chars = legend_chars.max(
                        (e.label.chars().count() + e.count.to_string().len() + 3).min(LEGEND_CHARS),
                    );
                }
            }
        }
    }
    let legend_heads = styles
        .iter()
        .zip(&colorings)
        .filter(|(_, c)| !c.legend().is_empty())
        .count();
    let legend_w = if show_legend {
        (legend_chars as f64 * 12.0 * CHAR_W + 44.0).clamp(150.0, 340.0)
    } else {
        0.0
    };
    let legend_h = if show_legend {
        legend_rows as f64 * LEGEND_ROW
            + legend_heads as f64 * LEGEND_HEAD
            + (styles.len().saturating_sub(1)) as f64 * LEGEND_GAP
            + 16.0
    } else {
        0.0
    };

    let width = f64::from(spec.width.unwrap_or(DEFAULT_WIDTH));
    let top = PAD + if spec.title.is_some() { TITLE_H } else { 0.0 };
    let map_w = width - 2.0 * PAD - if show_legend { legend_w + PAD } else { 0.0 };
    if map_w < 100.0 {
        return Err(invalid(format!(
            "render: `width` {width} leaves no room for the map next to the legend; make it \
             wider or set \"legend\": false"
        )));
    }
    let world_w = (x1 - x0) * kx;
    let world_h = y1 - y0;
    let (map_h, height) = match spec.height {
        Some(h) => {
            let h = f64::from(h);
            let map_h = h - top - PAD - FOOTER_H;
            if map_h < 100.0 {
                return Err(invalid(format!(
                    "render: `height` {h} leaves no room for the map; make it taller"
                )));
            }
            (map_h, h)
        }
        None => {
            let max_h = f64::from(MAX_SIDE) - top - PAD - FOOTER_H;
            let map_h = (map_w * world_h / world_w).clamp(150.0, max_h);
            let h = (top + map_h.max(legend_h) + FOOTER_H + PAD)
                .clamp(f64::from(MIN_SIDE), f64::from(MAX_SIDE));
            (map_h, h.round())
        }
    };
    let layout = Layout {
        width,
        height,
        frame: [PAD, top, map_w, map_h],
        legend_x: PAD + map_w + PAD,
        top,
    };
    let s = (map_w / world_w).min(map_h / world_h);
    let view = View {
        x0,
        y1,
        s,
        kx,
        ox: PAD + (map_w - world_w * s) / 2.0,
        oy: top + (map_h - world_h * s) / 2.0,
    };

    let mut svg = String::new();
    let bg = match &spec.background {
        Some(b) => style::parse_color(b, "background")?,
        None => Some(Rgb(0xff, 0xff, 0xff)),
    };
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"{FONT_FAMILY}, sans-serif\">",
        w = layout.width,
        h = layout.height
    );
    let _ = writeln!(
        svg,
        "<rect width=\"100%\" height=\"100%\" fill=\"{}\"/>",
        color_attr(bg)
    );
    let [fx, fy, fw, fh] = layout.frame;
    let _ = writeln!(
        svg,
        "<defs><clipPath id=\"frame\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath></defs>",
        px(fx),
        px(fy),
        px(fw),
        px(fh)
    );
    if let Some(t) = &spec.title {
        let _ = writeln!(
            svg,
            "<text x=\"{}\" y=\"{}\" font-size=\"22\" fill=\"{TEXT}\">{}</text>",
            px(PAD),
            px(PAD + 26.0),
            xml(t)
        );
    }

    let mut infos = vec![];
    let mut candidates: Vec<Candidate> = vec![];
    let _ = writeln!(svg, "<g clip-path=\"url(#frame)\">");
    for (i, ((st, layer), coloring)) in styles.iter().zip(layers).zip(&colorings).enumerate() {
        let kind = kinds[i];
        let colored = !matches!(coloring, Coloring::Single);
        let p = paint(st, kind, i, colored)?;
        let mut shapes = Shapes::default();
        let mut drawn = 0usize;
        for (fi, f) in layer.features.iter().enumerate() {
            let Some(g) = &f.geometry else { continue };
            match geom::bbox([g]) {
                Some(b) if intersects(b, extent) => {}
                _ => continue,
            }
            drawn += 1;
            let color = coloring.color(&f.properties);
            add_geometry(&mut shapes, g, &view, color, p.radius);
            if let Some(field) = &st.label
                && let Some(text) = f.properties.get(field).and_then(style::label_text)
                && let Some(((x, y), priority, start)) = label_anchor(g, &view)
            {
                let text: String = if text.chars().count() > 40 {
                    text.chars().take(39).chain(['…']).collect()
                } else {
                    text
                };
                if !text.trim().is_empty() {
                    candidates.push(Candidate {
                        text,
                        x,
                        y,
                        size: st.label_size.unwrap_or(11.0),
                        priority,
                        order: (i, fi),
                        anchor_start: start,
                        layer: i,
                    });
                }
            }
        }
        let _ = writeln!(svg, "<g id=\"layer-{}\">", xml(&layer.id));
        if !shapes.polygons.is_empty() {
            let _ = writeln!(
                svg,
                "<g fill=\"{}\" fill-opacity=\"{}\" fill-rule=\"evenodd\" stroke=\"{}\" stroke-width=\"{}\" stroke-linejoin=\"round\">\n{}</g>",
                color_attr(p.fill),
                style::format_number(p.opacity, 2),
                color_attr(p.stroke),
                style::format_number(p.stroke_width, 2),
                shapes.polygons
            );
        }
        if !shapes.lines.is_empty() {
            let _ = writeln!(
                svg,
                "<g fill=\"none\" stroke=\"{}\" stroke-opacity=\"{}\" stroke-width=\"{}\" stroke-linejoin=\"round\" stroke-linecap=\"round\">\n{}</g>",
                color_attr(p.stroke),
                style::format_number(p.opacity, 2),
                style::format_number(p.stroke_width, 2),
                shapes.lines
            );
        }
        if !shapes.points.is_empty() {
            let _ = writeln!(
                svg,
                "<g fill=\"{}\" fill-opacity=\"{}\" stroke=\"{}\" stroke-width=\"{}\">\n{}</g>",
                color_attr(p.fill),
                style::format_number(p.opacity, 2),
                color_attr(p.stroke),
                style::format_number(p.stroke_width, 2),
                shapes.points
            );
        }
        let _ = writeln!(svg, "</g>");
        if drawn == 0 && !layer.features.is_empty() {
            warnings.push(format!(
                "layer `{}`: no feature is inside the extent",
                layer.id
            ));
        }
        infos.push(LayerInfo {
            layer: layer.id.clone(),
            drawn,
            color_by: coloring.field().map(str::to_string),
            classes: coloring.legend(),
            labels: st.label.as_ref().map(|f| LabelCount {
                field: f.clone(),
                placed: 0,
                skipped: 0,
            }),
        });
    }

    // Labels on top of every layer, greedily, without overlaps: the labels of the top layer
    // first (points over the polygons they stand in), then larger features, then input order.
    candidates.sort_by(|a, b| {
        b.order
            .0
            .cmp(&a.order.0)
            .then(b.priority.total_cmp(&a.priority))
            .then(a.order.1.cmp(&b.order.1))
    });
    let mut placed: Vec<[f64; 4]> = vec![];
    let mut label_svg = String::new();
    for c in &candidates {
        let count = infos[c.layer].labels.as_mut().expect("labelled layer");
        if placed.len() >= MAX_LABELS {
            count.skipped += 1;
            continue;
        }
        let w = c.text.chars().count() as f64 * c.size * CHAR_W;
        let h = c.size * 1.25;
        let (x, y) = if c.anchor_start {
            (c.x + 5.0, c.y + c.size * 0.35)
        } else {
            (c.x, c.y + c.size * 0.35)
        };
        let left = if c.anchor_start { x } else { x - w / 2.0 };
        let b = [left - 2.0, y - c.size, left + w + 2.0, y - c.size + h];
        let inside = b[0] >= fx && b[2] <= fx + fw && b[1] >= fy && b[3] <= fy + fh;
        let free = !placed.iter().any(|p| intersects(*p, b));
        if inside && free {
            placed.push(b);
            count.placed += 1;
            let _ = writeln!(
                label_svg,
                "<text x=\"{}\" y=\"{}\" font-size=\"{}\"{}>{}</text>",
                px(x),
                px(y),
                style::format_number(c.size, 1),
                if c.anchor_start {
                    " text-anchor=\"start\""
                } else {
                    ""
                },
                xml(&c.text)
            );
        } else {
            count.skipped += 1;
        }
    }
    if !label_svg.is_empty() {
        let _ = writeln!(
            svg,
            "<g fill=\"{TEXT}\" stroke=\"#ffffff\" stroke-width=\"3\" stroke-linejoin=\"round\" paint-order=\"stroke\" text-anchor=\"middle\">\n{label_svg}</g>"
        );
    }
    let _ = writeln!(svg, "</g>");
    let _ = writeln!(
        svg,
        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#bbbbbb\" stroke-width=\"1\"/>",
        px(fx),
        px(fy),
        px(fw),
        px(fh)
    );

    // Scale bar, bottom left inside the frame.
    let mut scale = None;
    if spec.scale_bar.unwrap_or(true) {
        let middle = Coord {
            x: (x0 + x1) / 2.0,
            y: (y0 + y1) / 2.0,
        };
        if let Some(mpp) = metres_per_px(crs, &view, middle) {
            let len = nice_length(mpp * 120.0);
            let bar = len / mpp;
            let label = length_label(len);
            let (bx, by) = (fx + 12.0, fy + fh - 14.0);
            let _ = writeln!(
                svg,
                "<g><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"30\" fill=\"#ffffff\" fill-opacity=\"0.8\"/>\
<path d=\"M{} {}V{}H{}V{}\" fill=\"none\" stroke=\"{TEXT}\" stroke-width=\"1.5\"/>\
<text x=\"{}\" y=\"{}\" font-size=\"11\" fill=\"{TEXT}\" text-anchor=\"middle\">{}</text></g>",
                px(bx - 6.0),
                px(by - 22.0),
                px(bar + 12.0),
                px(bx),
                px(by - 4.0),
                px(by),
                px(bx + bar),
                px(by - 4.0),
                px(bx + bar / 2.0),
                px(by - 8.0),
                xml(&label)
            );
            scale = Some(label);
        }
    }

    // Legend, top layer first.
    if show_legend {
        let lx = layout.legend_x;
        let mut y = layout.top + 8.0;
        for (n, i) in (0..styles.len()).rev().enumerate() {
            if n > 0 {
                y += LEGEND_GAP;
            }
            let st = &styles[i];
            let colored = !matches!(colorings[i], Coloring::Single);
            let p = paint(st, kinds[i], i, colored)?;
            let name = st.name.clone().unwrap_or_else(|| st.layer.clone());
            let entries = colorings[i].legend();
            let swatch = |svg: &mut String, y: f64, fill: Option<Rgb>| {
                let fill = fill.or(p.fill);
                match kinds[i] {
                    Kind::Polygon => {
                        let _ = writeln!(
                            svg,
                            "<rect x=\"{}\" y=\"{}\" width=\"16\" height=\"12\" fill=\"{}\" fill-opacity=\"{}\" stroke=\"{}\" stroke-width=\"0.8\"/>",
                            px(lx),
                            px(y - 10.0),
                            color_attr(fill),
                            style::format_number(p.opacity.max(0.25), 2),
                            color_attr(p.stroke)
                        );
                    }
                    Kind::Line => {
                        let c = if colored { fill } else { p.stroke };
                        let _ = writeln!(
                            svg,
                            "<path d=\"M{} {}H{}\" stroke=\"{}\" stroke-width=\"{}\" stroke-linecap=\"round\"/>",
                            px(lx),
                            px(y - 4.0),
                            px(lx + 16.0),
                            color_attr(c),
                            style::format_number(p.stroke_width.clamp(1.0, 6.0), 2)
                        );
                    }
                    Kind::Point => {
                        let _ = writeln!(
                            svg,
                            "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{}\" stroke=\"#555555\" stroke-width=\"0.5\"/>",
                            px(lx + 8.0),
                            px(y - 4.0),
                            px(p.radius.clamp(2.0, 7.0)),
                            color_attr(fill)
                        );
                    }
                }
            };
            if entries.is_empty() {
                y += LEGEND_ROW;
                swatch(&mut svg, y, None);
                let _ = writeln!(
                    svg,
                    "<text x=\"{}\" y=\"{}\" font-size=\"12\" fill=\"{TEXT}\">{}</text>",
                    px(lx + 24.0),
                    px(y),
                    xml(&clip(&name, LEGEND_CHARS - 3))
                );
            } else {
                y += LEGEND_HEAD;
                let _ = writeln!(
                    svg,
                    "<text x=\"{}\" y=\"{}\" font-size=\"13\" fill=\"{TEXT}\">{}</text>",
                    px(lx),
                    px(y - 4.0),
                    xml(&clip(
                        &format!("{name}: {}", colorings[i].field().unwrap_or_default()),
                        LEGEND_CHARS - 3
                    ))
                );
                for e in &entries {
                    y += LEGEND_ROW;
                    swatch(&mut svg, y, Some(e.rgb));
                    let _ = writeln!(
                        svg,
                        "<text x=\"{}\" y=\"{}\" font-size=\"12\" fill=\"{TEXT}\">{} <tspan fill=\"{MUTED}\">({})</tspan></text>",
                        px(lx + 24.0),
                        px(y),
                        xml(&clip(
                            &e.label,
                            LEGEND_CHARS.saturating_sub(e.count.to_string().len() + 6)
                        )),
                        e.count
                    );
                }
            }
        }
    }

    // Footer: the CRS.
    let crs_text = match crs {
        Some(c) => match agis_io::crs::info(c) {
            Ok(i) => format!("{c} · {}", i.name),
            Err(_) => c.to_string(),
        },
        None => "no CRS".into(),
    };
    let _ = writeln!(
        svg,
        "<text x=\"{}\" y=\"{}\" font-size=\"10\" fill=\"{MUTED}\" text-anchor=\"end\">{}</text>",
        px(fx + fw),
        px(fy + fh + 15.0),
        xml(&crs_text)
    );
    svg.push_str("</svg>\n");

    let round = |v: f64| (v * 1e4).round() / 1e4;
    Ok((
        svg,
        MapInfo {
            width: layout.width as u32,
            height: layout.height as u32,
            crs: crs.map(|c| c.epsg),
            extent: extent.map(round),
            layers: infos,
            scale_bar: scale,
            warnings,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_lengths() {
        assert_eq!(nice_length(130.0), 100.0);
        assert_eq!(nice_length(260.0), 200.0);
        assert_eq!(nice_length(7300.0), 5000.0);
        assert_eq!(length_label(5000.0), "5 km");
        assert_eq!(length_label(200.0), "200 m");
    }
}
