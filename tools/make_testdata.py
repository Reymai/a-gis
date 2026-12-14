#!/usr/bin/env python3
"""Builds the test inputs in testdata/riga from testdata/source and real open data extracts.

Run with a Python that has the GDAL bindings:

    python3 tools/make_testdata.py RAW_DIR [--apkaimes]

--apkaimes also rewrites apkaimes_lks92.shp/.zip from source/. Leave it out to keep the committed
files: rebuilt on another CPU they can differ in the last bit of a few coordinates.

RAW_DIR holds the downloads listed in testdata/README.md (not committed, they are large):
  aw_eka.csv              VZD address register, building addresses
  0001000_kk_shp.zip      VZD cadastre, Riga
  latvia-latest.osm.pbf   OpenStreetMap, Geofabrik extract of Latvia
  rig010_01.csv           CSP population by neighbourhood (RIG010)

Everything is deterministic (fixed seed, sorted inputs, fixed .dbf date and zip timestamps), so
re-running on the same downloads gives the same bytes on the same machine.
"""
import csv, os, random, re, shutil, subprocess, sys, tempfile, zipfile
from osgeo import gdal, ogr, osr

gdal.UseExceptions(); ogr.UseExceptions(); osr.UseExceptions()
args = sys.argv[1:]
APKAIMES = "--apkaimes" in args
args = [a for a in args if a != "--apkaimes"]
if len(args) != 1:
    sys.exit(__doc__)
RAW = args[0]
ROOT = os.path.join(os.path.dirname(__file__), "..", "testdata")
SRC = os.path.join(ROOT, "source", "riga_apkaimes_wgs84.geojson")
OUT = os.path.join(ROOT, "riga")
rng = random.Random(42)

def run(*a): subprocess.run(a, check=True)

def srs(epsg):
    s = osr.SpatialReference(); s.ImportFromEPSG(epsg)
    s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
    return s

def point(x, y):
    p = ogr.Geometry(ogr.wkbPoint); p.AddPoint_2D(x, y); return p

# 1. Scenario 5 input: the neighbourhoods as a Shapefile in the national grid LKS-92 (EPSG:3059), plus a zip.
# Only with --apkaimes: the committed files are from stage 0.
if APKAIMES:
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

# Riga outline (union of neighbourhoods) in WGS84, used to keep only points inside Riga.
ds = ogr.Open(SRC); lyr = ds.GetLayer()
names, union = [], None
for f in lyr:
    g = f.GetGeometryRef().Clone()
    names.append(f.GetField("apkaime"))
    union = g if union is None else union.Union(g)
minx, maxx, miny, maxy = union.GetEnvelope()

def in_riga(x, y):
    return minx <= x <= maxx and miny <= y <= maxy and union.Contains(point(x, y))

# 2. Scenario 1: 3000 real building addresses in Riga from the VZD address register, lat/lon columns.
# Existing addresses only (STATUSS=EKS, no end date), with coordinates, inside the neighbourhoods.
cands = []
with open(os.path.join(RAW, "aw_eka.csv"), encoding="utf-8-sig", newline="") as fh:
    for r in csv.DictReader(fh):
        if r["STATUSS"] != "EKS" or r["DAT_BEIG"] or not r["DD_N"] or not r["DD_E"]:
            continue
        lat, lon = float(r["DD_N"]), float(r["DD_E"])
        if in_riga(lon, lat):
            cands.append((int(r["KODS"]), r["DD_N"], r["DD_E"]))
cands.sort()
picked = sorted(rng.sample(cands, 3000))
with open(os.path.join(OUT, "addresses_vzd.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["id", "kods", "lat", "lon"])
    for i, (kods, lat, lon) in enumerate(picked, 1):
        w.writerow([i, kods, lat, lon])
print(f"addresses: {len(picked)} of {len(cands)} in Riga")

# Depots are a scenario parameter (where a company would put them), not a fact to extract:
# 3 hypothetical sites, and their Voronoi zones clipped to Riga.
depots = [("North", 24.115, 57.020), ("Centre", 24.110, 56.950), ("East", 24.240, 56.945)]
with open(os.path.join(OUT, "depots_synthetic.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["depot", "lat", "lon"])
    for n, x, y in depots:
        w.writerow([n, y, x])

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
zds = drv.CreateDataSource(zp)
zl = zds.CreateLayer("delivery_zones", srs(4326), ogr.wkbPolygon, ["COORDINATE_PRECISION=7", "RFC7946=YES"])
zl.CreateField(ogr.FieldDefn("depot", ogr.OFTString))
for n, c in cells:
    f = ogr.Feature(zl.GetLayerDefn()); f.SetField("depot", n)
    f.SetGeometry(c); zl.CreateFeature(f)
zds = None

# 3. Scenario 2: real supermarkets of the three largest chains in Riga from OpenStreetMap,
# geometry as a WKT column. Shops mapped as buildings are reduced to their centroid.
BRANDS = {"Rimi", "Maxima", "Lidl"}
pbf = os.path.join(RAW, "latvia-latest.osm.pbf")
shops = {}
tmp = tempfile.mkdtemp(prefix="agis-osm-")
for layer, where in (("points", "other_tags LIKE '%\"shop\"=>\"supermarket\"%'"),
                     ("multipolygons", "shop = 'supermarket'")):
    # ogr2ogr, because the OSM driver reads the file sequentially and one layer alone overflows.
    out = os.path.join(tmp, layer + ".gpkg")
    run("ogr2ogr", "-q", "-f", "GPKG", out, pbf, layer, "-where", where)
    ds = ogr.Open(out); lyr = ds.GetLayer()
    for f in lyr:
        m = re.search(r'"brand"=>"([^"]*)"', f.GetField("other_tags") or "")
        if not m or m.group(1) not in BRANDS:
            continue
        if layer == "points":
            key = ("node", int(f.GetField("osm_id")))
        elif f.GetField("osm_way_id"):
            key = ("way", int(f.GetField("osm_way_id")))
        else:
            key = ("relation", int(f.GetField("osm_id")))
        c = f.GetGeometryRef().Centroid()
        if in_riga(c.GetX(), c.GetY()):
            shops[key] = (m.group(1), round(c.GetX(), 7), round(c.GetY(), 7))
    ds = None
shutil.rmtree(tmp)
with open(os.path.join(OUT, "supermarkets_osm.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["id", "osm_id", "brand", "wkt"])
    for i, (key, (brand, x, y)) in enumerate(sorted(shops.items()), 1):
        w.writerow([i, f"{key[0]}/{key[1]}", brand, f"POINT ({x} {y})"])
print(f"supermarkets: {len(shops)}")

# 4. Scenario 4: population per neighbourhood at the start of 2026 (CSP, RIG010), keyed by name.
# CSP codes LVRIG01-58, named as in the CSP classifier; three names differ from the 2015 boundaries.
CSP = {"LVRIG01": "Kleisti", "LVRIG02": "Jugla", "LVRIG03": "Mežaparks", "LVRIG04": "Trīsciems",
       "LVRIG05": "Ziepniekkalns", "LVRIG06": "Daugavgrīva", "LVRIG07": "Šķirotava", "LVRIG08": "Spilve",
       "LVRIG09": "Jaunciems", "LVRIG10": "Imanta", "LVRIG11": "Mangaļsala", "LVRIG12": "Bolderāja",
       "LVRIG13": "Mežciems (Rīga)", "LVRIG14": "Sarkandaugava", "LVRIG15": "Latgales apkaime",
       "LVRIG16": "Buļļi", "LVRIG17": "Rumbula", "LVRIG18": "Vecmīlgrāvis", "LVRIG19": "Voleri",
       "LVRIG20": "Kundziņsala", "LVRIG21": "Berģi", "LVRIG22": "Čiekurkalns", "LVRIG23": "Ķengarags",
       "LVRIG24": "Bukulti", "LVRIG25": "Purvciems", "LVRIG26": "Teika", "LVRIG27": "Āgenskalns",
       "LVRIG28": "Dārzciems", "LVRIG29": "Mūkupurvs", "LVRIG30": "Dārziņi", "LVRIG31": "Bieriņi",
       "LVRIG32": "Dreiliņi", "LVRIG33": "Suži", "LVRIG34": "Centrs (Rīga)", "LVRIG35": "Salas (Rīga)",
       "LVRIG36": "Pleskodāle", "LVRIG37": "Mīlgrāvis", "LVRIG38": "Torņakalns", "LVRIG39": "Vecdaugava",
       "LVRIG40": "Pļavnieki", "LVRIG41": "Zolitūde", "LVRIG42": "Pētersala-Andrejsala",
       "LVRIG43": "Dzirciems", "LVRIG44": "Iļģuciems", "LVRIG45": "Vecāķi", "LVRIG46": "Bišumuiža",
       "LVRIG47": "Skanste", "LVRIG48": "Brekši", "LVRIG49": "Ķīpsala", "LVRIG50": "Avoti",
       "LVRIG51": "Brasa", "LVRIG52": "Katlakalns", "LVRIG53": "Grīziņkalns", "LVRIG54": "Šampēteris",
       "LVRIG55": "Beberbeķi", "LVRIG56": "Zasulauks", "LVRIG57": "Vecpilsēta", "LVRIG58": "Atgāzene"}
RENAME = {"Latgales apkaime": "Maskavas forstate",  # renamed in 2023
          "Vecmīlgrāvis": "Vecmilgrāvis"}           # spelled without the macron in the 2015 file
pop = {}
with open(os.path.join(RAW, "rig010_01.csv"), encoding="utf-8-sig", newline="") as fh:
    for r in csv.DictReader(fh, delimiter=";"):
        if (r["AllAreaLV"] in CSP and r["TIME"] == "2026" and r["AgeGroup"] == "TOTAL"
                and r["SEX"] == "T"):
            n = CSP[r["AllAreaLV"]].removesuffix(" (Rīga)")
            pop[RENAME.get(n, n)] = int(r["NUMB"])
assert sorted(pop) == sorted(names), set(pop) ^ set(names)
with open(os.path.join(OUT, "apkaimes_population.csv"), "w", newline="") as fh:
    w = csv.writer(fh); w.writerow(["apkaime", "population"])
    for n in sorted(names):
        w.writerow([n, pop[n]])
print(f"population: {len(pop)} neighbourhoods, {sum(pop.values())} people")

# 5. Scenario 3: real cadastral land parcels (VZD) in a 1 km square across the Daugava in central
# Riga. Whole parcels that touch the square. VZD publishes in LKS-2020 / Latvia TM (EPSG:10306),
# PROJ has only a null transformation to LKS-92 / Latvia TM (EPSG:3059), so the coordinates are
# treated as LKS-92 unchanged. The two frames (ETRF2014, ETRF89) differ by decimetres.
WINDOW = (506300, 311700, 507300, 312700)  # LKS-92 metres
kk = os.path.join(RAW, "0001000_kk_shp.zip")
parcels = {}
for name in sorted(zipfile.ZipFile(kk).namelist()):
    if not name.endswith("/KKParcel.shp"):
        continue
    ds = ogr.Open(f"/vsizip/{kk}/{name}"); lyr = ds.GetLayer()
    lyr.SetSpatialFilterRect(*WINDOW)
    for f in lyr:
        code = f.GetField("CODE")
        assert code not in parcels, f"parcel {code} appears twice in {kk}"
        parcels[code] = f.GetGeometryRef().ExportToWkt()
    ds = None
pp = os.path.join(OUT, "parcels_vzd.geojson")
if os.path.exists(pp): os.remove(pp)
pds = drv.CreateDataSource(pp)
pl = pds.CreateLayer("parcels", srs(3059), ogr.wkbPolygon, ["COORDINATE_PRECISION=3", "RFC7946=NO"])
pl.CreateField(ogr.FieldDefn("parcel_id", ogr.OFTString))
for code in sorted(parcels):
    f = ogr.Feature(pl.GetLayerDefn()); f.SetField("parcel_id", code)
    f.SetGeometry(ogr.CreateGeometryFromWkt(parcels[code])); pl.CreateFeature(f)
pds = None
print(f"parcels: {len(parcels)}")
print("ok")
