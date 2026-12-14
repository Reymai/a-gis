#!/usr/bin/env python3
"""Builds the derived and synthetic test inputs in testdata/riga from testdata/source.

Run with a Python that has the GDAL bindings: python3 tools/make_testdata.py
Everything is deterministic (fixed seed), so re-running gives the same files.
"""
import csv, os, random, subprocess, zipfile
from osgeo import ogr, osr

ogr.UseExceptions(); osr.UseExceptions()
ROOT = os.path.join(os.path.dirname(__file__), "..", "testdata")
SRC = os.path.join(ROOT, "source", "riga_apkaimes_wgs84.geojson")
OUT = os.path.join(ROOT, "riga")
rng = random.Random(42)

def run(*a): subprocess.run(a, check=True)

# 1. Scenario 5 input: the neighbourhoods as a Shapefile in the national grid LKS-92 (EPSG:3059), plus a zip.
shp = os.path.join(OUT, "apkaimes_lks92.shp")
run("ogr2ogr", "-overwrite", "-t_srs", "EPSG:3059", "-lco", "ENCODING=UTF-8", shp, SRC)
# The .dbf header stores the date it was written (bytes 1-3: year-1900, month, day).
# Fix it, so a re-run on another day gives the same bytes.
with open(shp[:-3] + "dbf", "r+b") as fh:
    fh.seek(1); fh.write(bytes([126, 1, 1]))  # 2026-01-01
# Fixed timestamps in the zip, for the same reason.
with zipfile.ZipFile(os.path.join(OUT, "apkaimes_lks92.zip"), "w", zipfile.ZIP_DEFLATED) as z:
    for ext in ("shp", "shx", "dbf", "prj", "cpg"):
        p = shp[:-3] + ext
        if os.path.exists(p):
            info = zipfile.ZipInfo(os.path.basename(p), date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, open(p, "rb").read())

# Riga outline (union of neighbourhoods) in WGS84, used for sampling.
ds = ogr.Open(SRC); lyr = ds.GetLayer()
names, union = [], None
for f in lyr:
    g = f.GetGeometryRef().Clone()
    names.append(f.GetField("apkaime"))
    union = g if union is None else union.Union(g)
minx, maxx, miny, maxy = union.GetEnvelope()

def sample(n):
    pts = []
    while len(pts) < n:
        x, y = rng.uniform(minx, maxx), rng.uniform(miny, maxy)
        p = ogr.Geometry(ogr.wkbPoint); p.AddPoint_2D(x, y)
        if union.Contains(p):
            pts.append((round(x, 6), round(y, 6)))
    return pts

# 2. Scenario 1: 3000 synthetic delivery addresses (lat/lon columns) and 3 depots.
with open(os.path.join(OUT, "addresses_synthetic.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["id", "lat", "lon"])
    for i, (x, y) in enumerate(sample(3000), 1):
        w.writerow([i, y, x])
depots = [("North", 24.115, 57.020), ("Centre", 24.110, 56.950), ("East", 24.240, 56.945)]
with open(os.path.join(OUT, "depots_synthetic.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["depot", "lat", "lon"])
    for n, x, y in depots:
        w.writerow([n, y, x])

# Delivery zones: Voronoi cells of the depots, clipped to Riga.
def halfplane(p, q, r=10.0):
    """Polygon of the points closer to p than to q (a large square on p's side of the bisector)."""
    mx, my = (p[0] + q[0]) / 2, (p[1] + q[1]) / 2
    dx, dy = q[0] - p[0], q[1] - p[1]; n = (dx * dx + dy * dy) ** 0.5; dx, dy = dx / n, dy / n
    px, py = -dy, dx
    c = [(mx + r * px, my + r * py), (mx - r * px, my - r * py),
         (mx - r * px - r * dx, my - r * py - r * dy), (mx + r * px - r * dx, my + r * py - r * dy)]
    return ogr.CreateGeometryFromWkt("POLYGON((" + ",".join(f"{x} {y}" for x, y in c + c[:1]) + "))")

cells = []
for n, x, y in depots:
    cell = union.Clone()
    for m, x2, y2 in depots:
        if m != n:
            cell = cell.Intersection(halfplane((x, y), (x2, y2)))
    cells.append((n, cell))
drv = ogr.GetDriverByName("GeoJSON")
zp = os.path.join(OUT, "delivery_zones_synthetic.geojson")
if os.path.exists(zp): os.remove(zp)
zds = drv.CreateDataSource(zp); wgs = osr.SpatialReference(); wgs.ImportFromEPSG(4326); wgs.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
zl = zds.CreateLayer("delivery_zones", wgs, ogr.wkbPolygon, ["COORDINATE_PRECISION=7", "RFC7946=YES"])
zl.CreateField(ogr.FieldDefn("depot", ogr.OFTString))
for n, c in cells:
    f = ogr.Feature(zl.GetLayerDefn()); f.SetField("depot", n)
    f.SetGeometry(c); zl.CreateFeature(f)
zds = None

# 3. Scenario 2: 60 synthetic competitor shops, geometry as a WKT column.
with open(os.path.join(OUT, "competitors_synthetic.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["id", "brand", "wkt"])
    for i, (x, y) in enumerate(sample(60), 1):
        w.writerow([i, rng.choice(["A", "B", "C"]), f"POINT ({x} {y})"])

# 4. Scenario 4: an indicator per neighbourhood, keyed by name.
with open(os.path.join(OUT, "apkaimes_indicator_synthetic.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["apkaime", "value"])
    for n in sorted(names):
        w.writerow([n, rng.randint(500, 40000)])

# 5. Scenario 3: synthetic land parcels, a 250 m grid in LKS-92 around the Daugava in central Riga.
pp = os.path.join(OUT, "parcels_synthetic.geojson")
if os.path.exists(pp): os.remove(pp)
lks = osr.SpatialReference(); lks.ImportFromEPSG(3059)
pds = drv.CreateDataSource(pp)
pl = pds.CreateLayer("parcels", lks, ogr.wkbPolygon, ["COORDINATE_PRECISION=3", "RFC7946=NO"])
pl.CreateField(ogr.FieldDefn("parcel_id", ogr.OFTInteger))
x0, y0, step, k = 502000, 308000, 250, 0  # LKS-92 metres, around Old Riga
for i in range(24):
    for j in range(24):
        x, y = x0 + i * step, y0 + j * step
        g = ogr.CreateGeometryFromWkt(f"POLYGON(({x} {y},{x+step} {y},{x+step} {y+step},{x} {y+step},{x} {y}))")
        k += 1; f = ogr.Feature(pl.GetLayerDefn()); f.SetField("parcel_id", k); f.SetGeometry(g); pl.CreateFeature(f)
pds = None
print("ok")
