#!/usr/bin/env python3
"""Stage 0 risk check: geo (i_overlay) vs GEOS, proj4rs vs PROJ.

Run from the repository root with a Python that has the GDAL bindings: python3 tools/risk_check.py
Needs GDAL Python bindings (GEOS and PROJ inside) and cargo. Writes docs/risk-check-results.md.
"""
import json, os, subprocess, tempfile, time
from osgeo import ogr, osr
ogr.UseExceptions(); osr.UseExceptions()

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
TD = os.path.join(ROOT, "testdata")
tmp = tempfile.mkdtemp(prefix="agis-risk-")
IN, OUT = os.path.join(tmp, "in"), os.path.join(tmp, "out")
os.makedirs(IN); os.makedirs(OUT)

def sh(*a, **k): return subprocess.run(a, check=True, capture_output=True, text=True, **k).stdout
def gj(dst, src, *extra): sh("ogr2ogr", "-f", "GeoJSON", "-lco", "RFC7946=NO", os.path.join(IN, dst), src, *extra)

# ---------- inputs in metric CRS, so the probe tests geometry only ----------
gj("apkaimes_lks92.geojson", f"{TD}/riga/apkaimes_lks92.shp")
gj("competitors_lks92.geojson", f"{TD}/riga/competitors_synthetic.csv", "-oo", "GEOM_POSSIBLE_NAMES=wkt", "-oo", "KEEP_GEOM_COLUMNS=NO", "-s_srs", "EPSG:4326", "-t_srs", "EPSG:3059")
gj("river_lks92.geojson", f"{TD}/riga/daugava_ne10m.geojson", "-t_srs", "EPSG:3059")
gj("zones_lks92.geojson", f"{TD}/riga/delivery_zones_synthetic.geojson", "-t_srs", "EPSG:3059")
gj("countries_3035.geojson", f"{TD}/stress/ne10m_countries_nordic_baltic.geojson", "-t_srs", "EPSG:3035")

sh("cargo", "build", "--release", "-q", "-p", "agis-ops", "--example", "risk_probe", cwd=ROOT)
probe = os.path.join(ROOT, "target", "release", "examples", "risk_probe")
subprocess.run([probe, "geom", IN, OUT], check=True)
georep = json.load(open(os.path.join(OUT, "geo_report.json")))

def load(name):
    ds = ogr.Open(os.path.join(IN, name))
    return [(f.items(), f.GetGeometryRef().Clone()) for f in ds.GetLayer()]

apk, comp, river = load("apkaimes_lks92.geojson"), load("competitors_lks92.geojson"), load("river_lks92.geojson")
zones, countries = load("zones_lks92.geojson"), load("countries_3035.geojson")
Q = 8  # geo's default round join is 0.2 rad, close to GEOS's 8 segments per quarter circle

def union_all(gs):
    m = ogr.Geometry(ogr.wkbMultiPolygon)
    for g in gs:
        for i in range(g.GetGeometryCount()) if g.GetGeometryType() in (ogr.wkbMultiPolygon,) else [None]:
            m.AddGeometry(g if i is None else g.GetGeometryRef(i))
    return m.UnionCascaded()

def geos_ops():
    by = lambda rows, k: {str(p[k]): g for p, g in rows}
    C = by(countries, "ADMIN")
    yield "buf_apk_p1000", {str(p["gid"]): g.Buffer(1000, Q) for p, g in apk}
    yield "buf_apk_m200", {str(p["gid"]): g.Buffer(-200, Q) for p, g in apk}
    cb = union_all([g.Buffer(1000, Q) for _, g in comp])
    yield "buf_comp_1000_union", {"all": cb}
    yield "buf_river_200", {"river": river[0][1].Buffer(200, Q)}
    yield "buf_countries_p5000", {k: g.Buffer(5000, Q) for k, g in C.items()}
    yield "buf_countries_m2000", {k: g.Buffer(-2000, Q) for k, g in C.items()}
    yield "diff_apk_minus_comp", {str(p["gid"]): g.Difference(cb) for p, g in apk}
    yield "dissolve_apk", {"all": union_all([g for _, g in apk])}
    ix = {}
    for pa, a in apk:
        for pz, z in zones:
            r = a.Intersection(z)
            if r is not None and not r.IsEmpty() and r.GetArea() > 0:
                ix[f"{pa['gid']}|{pz['depot']}"] = r
    yield "ix_apk_zones", ix
    yield "union_countries_p5000", {"all": union_all([g.Buffer(5000, Q) for g in C.values()])}
    yield "diff_norway_minus_sweden20k", {"Norway": C["Norway"].Difference(C["Sweden"].Buffer(20000, Q))}
    yield "ix_finland_sweden50k", {"Finland": C["Finland"].Intersection(C["Sweden"].Buffer(50000, Q))}

rows = []
t0 = time.perf_counter()
for name, ref in geos_ops():
    t_geos = (time.perf_counter() - t0) * 1000
    ds = ogr.Open(os.path.join(OUT, name + ".geojson"))
    got = {str(f.GetField("key")): f.GetGeometryRef().Clone() for f in ds.GetLayer()}
    a_ref = sum(g.GetArea() for g in ref.values())
    a_got = sum(g.GetArea() for g in got.values())
    sym, worst, missing = 0.0, 0.0, 0
    for k, r in ref.items():
        g = got.get(k)
        if g is None or g.IsEmpty():
            missing += 1 if r.GetArea() > 1 else 0; continue
        gv = g if g.IsValid() else g.MakeValid()
        d = gv.SymDifference(r).GetArea()
        sym += d
        if r.GetArea() > 0: worst = max(worst, d / r.GetArea())
    rows.append(dict(op=name, features=len(got), ref_features=len(ref), invalid=georep[name]["invalid"],
                     area_diff=(a_got - a_ref) / a_ref if a_ref else 0, symdiff=sym / a_ref if a_ref else 0,
                     worst=worst, missing=missing, ms_geo=georep[name]["ms"], ms_geos=t_geos))
    t0 = time.perf_counter()

# ---------- projections: proj4rs vs PROJ ----------
CASES = [  # epsg, lon_min, lat_min, lon_max, lat_max, what it exercises
    (3059, 21.0, 55.7, 28.2, 58.1, "LKS-92 / Latvia TM (tmerc, GRS80)"),
    (3857, -170, -80, 170, 80, "Web Mercator"),
    (3395, -170, -80, 170, 80, "World Mercator (ellipsoidal)"),
    (3035, -10, 35, 30, 70, "ETRS89 LAEA Europe"),
    (4258, -10, 35, 30, 70, "ETRS89 geographic"),
    (32635, 24, 40, 30, 70, "UTM 35N"),
    (25832, 6, 47, 12, 55, "ETRS89 / UTM 32N"),
    (2180, 14.2, 49, 24.1, 54.8, "Poland CS92"),
    (3006, 11, 55.3, 24.2, 69.1, "SWEREF99 TM"),
    (2154, -4.8, 42.3, 8.2, 51.1, "Lambert-93 (lcc)"),
    (3413, -170, 60, 170, 88, "NSIDC polar stereographic north"),
    (2056, 5.9, 45.8, 10.5, 47.8, "CH1903+ / LV95 (somerc, datum shift)"),
    (5514, 12.1, 48.6, 22.6, 51.1, "S-JTSK Krovak (datum shift)"),
    (27700, -7.5, 50, 1.7, 58.6, "OSGB36 British National Grid (datum shift)"),
    (31467, 7.5, 47.3, 10.5, 55, "DHDN GK zone 3 (datum shift)"),
    (2263, -74.3, 40.4, -73.6, 41, "NY Long Island, US survey feet"),
    (3112, 113, -44, 154, -10, "GDA94 Australian Lambert"),
    (2193, 166, -47.5, 179, -34, "NZTM2000"),
]
N = 7
pts = os.path.join(tmp, "pts.csv")
with open(pts, "w") as fh:
    fh.write("epsg,lon,lat\n")
    for e, x0, y0, x1, y1, _ in CASES:
        for i in range(N):
            for j in range(N):
                fh.write(f"{e},{x0 + (x1 - x0) * i / (N - 1):.6f},{y0 + (y1 - y0) * j / (N - 1):.6f}\n")
res = sh(probe, "proj", pts).strip().splitlines()[1:]
p4 = {int(l.split(",", 1)[0]): l.split(",", 1)[1] for l in sh(probe, "defs", *[str(c[0]) for c in CASES]).strip().splitlines()}

def tr(src, dst):
    s, d = osr.SpatialReference(), osr.SpatialReference()
    s.ImportFromEPSG(4326); s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    (d.ImportFromEPSG(dst) if isinstance(dst, int) else d.ImportFromProj4(dst)); d.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    return osr.CoordinateTransformation(s, d)

stats = {}
for line in res:
    e, lon, lat, x, y = line.split(",")
    e = int(e); lon, lat = float(lon), float(lat)
    st = stats.setdefault(e, dict(n=0, err=0, proj_err=0, same=0.0, best=0.0, errmsg=""))
    st["n"] += 1
    if x == "err":
        st["err"] += 1; st["errmsg"] = y; continue
    x, y = float(x), float(y)
    try:
        bx, by, _ = tr(4326, e).TransformPoint(lon, lat)
        sx, sy, _ = tr(4326, p4[e]).TransformPoint(lon, lat)
    except Exception:
        st["proj_err"] += 1  # PROJ itself failed: count it, never drop it silently
        continue
    geo = e in (4258,)
    k = 111320.0 if geo else 1.0  # degrees -> metres, roughly
    st["same"] = max(st["same"], ((x - sx) ** 2 + (y - sy) ** 2) ** 0.5 * k)
    st["best"] = max(st["best"], ((x - bx) ** 2 + (y - by) ** 2) ** 0.5 * k)

# ---------- report ----------
md = ["# Risk check results (generated)", "",
      "Generated by `tools/risk_check.py`. GEOS 3.12.1 and PROJ 9.4.0 (no datum grids installed) through GDAL 3.8.4.", "",
      "## geo 0.34 vs GEOS", "",
      "`area` is the relative difference of total area, `symdiff` the area where the results disagree divided by the GEOS area, `worst` the largest symdiff of one feature.", "",
      "| operation | features (geo / GEOS) | invalid in geo | area | symdiff | worst | missing | geo, ms | GEOS, ms |",
      "|---|---|---|---|---|---|---|---|---|"]
for r in rows:
    md.append(f"| `{r['op']}` | {r['features']} / {r['ref_features']} | {r['invalid']} | {r['area_diff']:+.4%} | {r['symdiff']:.4%} | {r['worst']:.4%} | {r['missing']} | {r['ms_geo']:.0f} | {r['ms_geos']:.0f} |")
md += ["", "Near-coincident edges (every pair of touching neighbourhoods, one shifted by eps metres, union + intersection + difference):", "",
       "| eps, m | pairs | panics | invalid outputs | ms |", "|---|---|---|---|---|"]
for k, v in georep["near_coincident"].items():
    md.append(f"| {k} | {v['pairs']} | {v['panics']} | {v['invalid']} | {v['ms']:.0f} |")
md += ["", "## proj4rs 0.3.1 vs PROJ 9.4", "",
       f"{N}×{N} grid of points over the area of use of each CRS, from WGS84. `same definition`: PROJ given the very same proj4 string (implementation error). `EPSG best`: PROJ's own pick from the EPSG database (definition error, mostly datum shifts). Maximum error, metres.", "",
       "| EPSG | CRS | points | failed in proj4rs | failed in PROJ | same definition, m | EPSG best, m |", "|---|---|---|---|---|---|---|"]
for e, *_, what in CASES:
    s = stats[e]
    fail = f"{s['err']} ({s['errmsg'][:60]})" if s["err"] else "0"
    md.append(f"| {e} | {what} | {s['n']} | {fail} | {s['proj_err']} | {s['same']:.6f} | {s['best']:.3f} |")
os.makedirs(os.path.join(ROOT, "docs"), exist_ok=True)
open(os.path.join(ROOT, "docs", "risk-check-results.md"), "w").write("\n".join(md) + "\n")
print("\n".join(md))
