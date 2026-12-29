//! Coverage simplification: polygons that share borders (neighbourhoods, parcels) keep sharing
//! them after simplification, with no gaps or overlaps (research 02 §10).
//!
//! The rings are cut into arcs at the vertices where the set of rings that pass through them
//! changes (the nodes). A border shared by two polygons becomes one arc, which is simplified
//! once, with the topology-preserving simplifier over all arcs together (so arcs do not cross),
//! and given back to both polygons. Nodes are arc ends, so they never move.

use crate::simplify::simplify_lines_keeping;
use agis_core::geo_types::{Coord, Geometry, LineString, MultiPolygon, Polygon};
use rstar::{AABB, RTree, RTreeObject};
use std::collections::{HashMap, HashSet};

type Key = (u64, u64);

fn key(c: Coord<f64>) -> Key {
    // +0.0 and -0.0 are the same place.
    ((c.x + 0.0).to_bits(), (c.y + 0.0).to_bits())
}

/// Polygons as `MultiPolygon`s, or `None` when some feature has another kind of geometry.
fn polygons(geoms: &[Option<&Geometry<f64>>]) -> Option<Vec<Option<MultiPolygon<f64>>>> {
    geoms
        .iter()
        .map(|g| match g {
            None => Some(None),
            Some(Geometry::Polygon(p)) => Some(Some(MultiPolygon(vec![p.clone()]))),
            Some(Geometry::MultiPolygon(m)) => Some(Some(m.clone())),
            Some(_) => None,
        })
        .collect()
}

/// The open ring (no closing vertex, no repeated vertices in a row).
fn open_ring(r: &LineString<f64>) -> Vec<Coord<f64>> {
    let mut v: Vec<Coord<f64>> = vec![];
    for c in &r.0 {
        if v.last().is_none_or(|l| key(*l) != key(*c)) {
            v.push(*c);
        }
    }
    if v.len() > 1 && key(v[0]) == key(v[v.len() - 1]) {
        v.pop();
    }
    v
}

/// Whether polygons of different features share an edge (two consecutive vertices), as the
/// parts of a coverage do. A single shared vertex (parcels touching at a corner, overlapping
/// buffers) is not enough.
pub(crate) fn shares_borders(geoms: &[Option<&Geometry<f64>>]) -> bool {
    let Some(polys) = polygons(geoms) else {
        return false;
    };
    let mut owner: HashMap<(Key, Key), usize> = HashMap::new();
    for (i, mp) in polys.iter().enumerate() {
        let Some(mp) = mp else { continue };
        for p in &mp.0 {
            for r in std::iter::once(p.exterior()).chain(p.interiors()) {
                for w in r.0.windows(2) {
                    let (a, b) = (key(w[0]), key(w[1]));
                    if a == b {
                        continue;
                    }
                    match owner.insert((a.min(b), a.max(b)), i) {
                        Some(j) if j != i => return true,
                        _ => {}
                    }
                }
            }
        }
    }
    false
}

/// A piece of a ring between two nodes, or a whole ring without nodes.
struct ArcUse {
    arc: usize,
    reversed: bool,
}

/// Simplifies a polygon coverage with `tolerance`. Returns `None` when the geometries are not
/// all polygons; otherwise the new geometries and the number of rings that would have collapsed
/// and were kept as they were, together with the borders they share.
pub(crate) fn simplify(
    geoms: &[Option<&Geometry<f64>>],
    tolerance: f64,
) -> Option<(Vec<Option<Geometry<f64>>>, usize)> {
    let polys = polygons(geoms)?;
    // Every ring, open, with its place: (feature, polygon, ring).
    let mut rings: Vec<Vec<Coord<f64>>> = vec![];
    let mut shape: Vec<Option<Vec<Vec<usize>>>> = vec![];
    for mp in &polys {
        shape.push(mp.as_ref().map(|mp| {
            mp.0.iter()
                .map(|p| {
                    std::iter::once(p.exterior())
                        .chain(p.interiors())
                        .map(|r| {
                            rings.push(open_ring(r));
                            rings.len() - 1
                        })
                        .collect()
                })
                .collect()
        }));
    }
    snap(&mut rings);
    // The rings through each vertex.
    let mut through: HashMap<Key, Vec<usize>> = HashMap::new();
    for (ri, r) in rings.iter().enumerate() {
        for c in r {
            let v = through.entry(key(*c)).or_default();
            if !v.contains(&ri) {
                v.push(ri);
            }
        }
    }
    for v in through.values_mut() {
        v.sort_unstable();
    }
    let mut arcs: Vec<(Vec<Coord<f64>>, bool)> = vec![];
    let mut index: HashMap<Vec<Key>, usize> = HashMap::new();
    let mut add = |coords: Vec<Coord<f64>>, closed: bool| -> ArcUse {
        let fwd: Vec<Key> = coords.iter().map(|c| key(*c)).collect();
        let mut back = coords.clone();
        back.reverse();
        let mut bwd: Vec<Key> = back.iter().map(|c| key(*c)).collect();
        if closed {
            // A ring without nodes: start both directions at the smallest vertex, so that the
            // same ring in another polygon (an island in a hole) is the same arc.
            let rot = |k: &mut Vec<Key>, c: &mut Vec<Coord<f64>>| {
                let m = (0..k.len()).min_by_key(|&i| k[i]).unwrap_or(0);
                k.rotate_left(m);
                c.rotate_left(m);
            };
            let (mut fk, mut fc) = (fwd, coords);
            rot(&mut fk, &mut fc);
            rot(&mut bwd, &mut back);
            let reversed = bwd < fk;
            let (k, mut c) = if reversed { (bwd, back) } else { (fk, fc) };
            let n = *index.entry(k).or_insert_with(|| {
                c.push(c[0]);
                arcs.push((c, true));
                arcs.len() - 1
            });
            return ArcUse { arc: n, reversed };
        }
        let reversed = bwd < fwd;
        let (k, c) = if reversed { (bwd, back) } else { (fwd, coords) };
        let n = *index.entry(k).or_insert_with(|| {
            arcs.push((c, false));
            arcs.len() - 1
        });
        ArcUse { arc: n, reversed }
    };
    // Nodes, for all rings at once: a vertex where, along any ring, the set of rings changes,
    // or that a ring passes twice. Splitting every ring through it at the same vertex keeps a
    // border that one side digitised with an extra vertex as matching arcs on both sides.
    let mut nodes: HashSet<Key> = HashSet::new();
    for r in &rings {
        let n = r.len();
        if n < 3 {
            continue;
        }
        let set = |i: usize| &through[&key(r[i % n])];
        let mut seen: HashMap<Key, usize> = HashMap::new();
        for (i, c) in r.iter().enumerate() {
            *seen.entry(key(*c)).or_default() += 1;
            let here = set(i);
            if here != set(i + n - 1) || here != set(i + 1) {
                nodes.insert(key(*c));
            }
        }
        nodes.extend(seen.into_iter().filter(|(_, k)| *k > 1).map(|(c, _)| c));
    }
    let mut ring_arcs: Vec<Vec<ArcUse>> = vec![];
    for r in &rings {
        let n = r.len();
        if n < 3 {
            ring_arcs.push(vec![]);
            continue;
        }
        let at: Vec<usize> = (0..n).filter(|&i| nodes.contains(&key(r[i]))).collect();
        if at.is_empty() {
            ring_arcs.push(vec![add(r.clone(), true)]);
            continue;
        }
        let mut uses = vec![];
        for (k, &a) in at.iter().enumerate() {
            let b = at.get(k + 1).copied().unwrap_or(at[0] + n);
            let piece: Vec<Coord<f64>> = (a..=b).map(|i| r[i % n]).collect();
            uses.push(add(piece, false));
        }
        ring_arcs.push(uses);
    }
    // A ring that would collapse keeps all its arcs as they are, and so do the neighbours that
    // share them: both sides of a border stay equal. Keeping arcs changes what the simplifier
    // may do with the arcs around them, so repeat until no other ring collapses. A ring whose
    // arcs are all kept is its own (snapped) input, so this ends.
    let mut keep: HashSet<usize> = HashSet::new();
    let mut kept_rings: HashSet<usize> = HashSet::new();
    let built = loop {
        let simplified = simplify_lines_keeping(arcs.clone(), tolerance, &keep);
        let built: Vec<Vec<Coord<f64>>> = (0..rings.len())
            .map(|ri| {
                let mut out: Vec<Coord<f64>> = vec![];
                for u in &ring_arcs[ri] {
                    let mut a = simplified[u.arc].clone();
                    if u.reversed {
                        a.reverse();
                    }
                    if !out.is_empty() {
                        a.remove(0);
                    }
                    out.extend(a);
                }
                if out.first().map(|c| key(*c)) != out.last().map(|c| key(*c))
                    && let Some(f) = out.first().copied()
                {
                    out.push(f);
                }
                out
            })
            .collect();
        let mut more = false;
        for (ri, out) in built.iter().enumerate() {
            if ring_arcs[ri].is_empty() || out.len() >= 4 {
                continue;
            }
            kept_rings.insert(ri);
            for u in &ring_arcs[ri] {
                more |= keep.insert(u.arc);
            }
        }
        if !more {
            break built;
        }
    };
    let ring_out = |ri: usize| -> LineString<f64> {
        if ring_arcs[ri].is_empty() {
            // Empty or degenerate (fewer than 3 vertices): nothing to simplify.
            let mut r = rings[ri].clone();
            if let Some(f) = r.first().copied() {
                r.push(f);
            }
            return LineString(r);
        }
        LineString(built[ri].clone())
    };
    let out = shape
        .iter()
        .map(|s| {
            s.as_ref().map(|parts| {
                let polys: Vec<Polygon<f64>> = parts
                    .iter()
                    .map(|rs| {
                        let ext = ring_out(rs[0]);
                        let holes = rs[1..].iter().map(|&h| ring_out(h)).collect();
                        Polygon::new(ext, holes)
                    })
                    .collect();
                if polys.len() == 1 {
                    Geometry::Polygon(polys.into_iter().next().expect("one"))
                } else {
                    Geometry::MultiPolygon(MultiPolygon(polys))
                }
            })
        })
        .collect();
    Some((out, kept_rings.len()))
}

/// A segment of a ring, for finding the vertices of other rings that lie on it.
struct Seg {
    ring: usize,
    idx: usize,
    a: Coord<f64>,
    b: Coord<f64>,
}

impl RTreeObject for Seg {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners([self.a.x, self.a.y], [self.b.x, self.b.y])
    }
}

/// Inserts into each ring the vertices of other rings that lie on its segments, so that a
/// border digitised with more vertices on one side than the other is still one arc (a
/// "T-junction" would otherwise let the two sides be simplified apart).
fn snap(rings: &mut [Vec<Coord<f64>>]) {
    let mut b: Option<[f64; 4]> = None;
    for c in rings.iter().flatten() {
        let r = b.get_or_insert([c.x, c.y, c.x, c.y]);
        r[0] = r[0].min(c.x);
        r[1] = r[1].min(c.y);
        r[2] = r[2].max(c.x);
        r[3] = r[3].max(c.y);
    }
    let Some(b) = b else { return };
    // On a segment, up to float noise: a billionth of the extent (30 µm over Riga).
    let eps = 1e-9 * (b[2] - b[0]).hypot(b[3] - b[1]).max(f64::MIN_POSITIVE);
    let segs: Vec<Seg> = rings
        .iter()
        .enumerate()
        .flat_map(|(ring, r)| {
            let n = r.len();
            (0..n).map(move |idx| Seg {
                ring,
                idx,
                a: r[idx],
                b: r[(idx + 1) % n],
            })
        })
        .collect();
    let tree = RTree::bulk_load(segs);
    // (ring, segment, position along it, vertex)
    let mut inserts: Vec<(usize, usize, f64, Coord<f64>)> = vec![];
    for (ri, r) in rings.iter().enumerate() {
        for c in r {
            let env = AABB::from_corners([c.x - eps, c.y - eps], [c.x + eps, c.y + eps]);
            for s in tree.locate_in_envelope_intersecting(env) {
                // A vertex at (or within float noise of) a segment's end is on the neighbouring
                // segment too; inserting it would put it in the ring twice.
                if s.ring == ri
                    || (s.a.x - c.x).hypot(s.a.y - c.y) <= eps
                    || (s.b.x - c.x).hypot(s.b.y - c.y) <= eps
                {
                    continue;
                }
                let (dx, dy) = (s.b.x - s.a.x, s.b.y - s.a.y);
                let len2 = dx * dx + dy * dy;
                if len2 == 0.0 {
                    continue;
                }
                let t = ((c.x - s.a.x) * dx + (c.y - s.a.y) * dy) / len2;
                if t <= 0.0 || t >= 1.0 {
                    continue;
                }
                let (px, py) = (s.a.x + t * dx, s.a.y + t * dy);
                if (px - c.x).hypot(py - c.y) <= eps {
                    inserts.push((s.ring, s.idx, t, *c));
                }
            }
        }
    }
    if inserts.is_empty() {
        return;
    }
    inserts.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
    inserts.dedup_by(|a, b| a.0 == b.0 && key(a.3) == key(b.3));
    let mut by_ring: HashMap<usize, Vec<(usize, Coord<f64>)>> = HashMap::new();
    for (ring, idx, _, c) in inserts {
        by_ring.entry(ring).or_default().push((idx, c));
    }
    for (ring, adds) in by_ring {
        let old = std::mem::take(&mut rings[ring]);
        let mut out = Vec::with_capacity(old.len() + adds.len());
        let mut k = 0;
        for (i, c) in old.into_iter().enumerate() {
            out.push(c);
            while k < adds.len() && adds[k].0 == i {
                if out.last().is_none_or(|l| key(*l) != key(adds[k].1)) {
                    out.push(adds[k].1);
                }
                k += 1;
            }
        }
        rings[ring] = out;
    }
}
