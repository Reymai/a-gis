#!/usr/bin/env python3
"""Checks the results of tools/agent_exam.sh against the references in testdata/.

    tools/grade_exam.py OUT_DIR [SCENARIO...]

For each scenario: the files the agent had to write, the numbers its final answer had to
contain, and that it drew a map with the engine. Whether the map shows the right thing is
judged by looking at it (docs/agent-exam.md); this script prints where the maps are.
"""
import csv
import json
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
REF = REPO / "testdata" / "reference"


FILE_TOOLS = {"Read": ("file_path",), "Glob": ("path", "pattern"), "Grep": ("path", "glob")}


def transcript(out, n):
    """The final answer, the names of the tools called and the paths given to file tools."""
    answer, tools, paths = "", [], []
    path = out / f"s{n}.jsonl"
    if not path.exists():
        return answer, tools, paths
    for line in path.read_text().splitlines():
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if ev.get("type") == "result":
            answer = ev.get("result") or ""
        if ev.get("type") == "assistant":
            for c in ev.get("message", {}).get("content", []):
                if c.get("type") == "tool_use":
                    name = c.get("name", "")
                    tools.append(name)
                    args = c.get("input") or {}
                    for key in FILE_TOOLS.get(name, ()):
                        if args.get(key):
                            paths.append(str(args[key]))
    return answer, tools, paths


def stays_inside(d, paths):
    """Whether every path given to Read, Glob or Grep is inside the scenario folder `d`. The
    references are in the repository, so an agent that reads them fails here."""
    root = d.resolve()
    for p in paths:
        full = (d / p).resolve() if not Path(p).is_absolute() else Path(p).resolve()
        if ".." in Path(p).parts or (full != root and root not in full.parents):
            return False
        if "reference" in p:
            return False
    return True


def rows(path):
    with open(path, newline="", encoding="utf-8") as f:
        return list(csv.DictReader(f))


def has(text, *words):
    """Every word is in `text`; numbers match whole, with thousands separators ignored, so
    "152" does not match "1520" and "1,650" matches "1650" (a plain space is not taken as a
    thousands separator, since it also separates numbers in a list)."""
    plain = re.sub(r"(?<![\d.,])\d{1,3}(?:[,\u00a0\u202f]\d{3})+(?![\d])",
                   lambda m: re.sub(r"\D", "", m.group(0)), text)
    for w in words:
        if w.isdigit():
            if not re.search(rf"(?<![\d.]){w}(?!\d|\.\d)", plain):
                return False
        elif w not in plain:
            return False
    return True


def check(n, d, answer, tools, paths):
    checks = [("file tools stayed in the scenario folder", stays_inside(d, paths))]
    maps = sorted(p.name for p in d.glob("*.png"))
    if n != 5:
        checks.append(("drew a map with `render`", any(t in tools for t in ("mcp__agis__render", "mcp__plugin_a-gis_agis__render")) and bool(maps)))
    if n == 1:
        f = d / "address_zone.csv"
        ok = f.exists()
        counts = {}
        if ok:
            got = rows(f)
            ok = len(got) == 3000
            for r in got:
                depot = r.get("depot") or next((v for k, v in r.items() if "depot" in k), "")
                counts[depot] = counts.get(depot, 0) + 1
        ref = {r["depot"]: int(r["n"]) for r in rows(REF / "s1_zone_counts.csv")}
        checks.append(("address_zone.csv: 3000 rows with the reference depot counts",
                       ok and all(counts.get(k) == v for k, v in ref.items())))
        checks.append(("answer gives 1650 / 849 / 501", has(answer, "1650", "849", "501")))
    if n == 2:
        checks.append(("answer names the three largest: Kleisti, Trīsciems, Mangaļsala",
                       has(answer, "Kleisti", "Trīsciems", "Mangaļsala")))
    if n == 3:
        f = d / "parcels_near_river.csv"
        ref = {r["parcel_id"] for r in rows(REF / "s3_parcel_ids.csv")}
        got = set()
        if f.exists():
            for r in rows(f):
                got.add(r.get("parcel_id", ""))
        checks.append(("parcels_near_river.csv: the 152 reference parcels", got == ref))
        checks.append(("answer gives 152", has(answer, "152")))
    if n == 4:
        svgs = [p.read_text(encoding="utf-8") for p in d.glob("*.svg")]
        # The legend heading is "layer: field", followed by one swatch row per class.
        legend = re.compile(r": population</text>(\s*<rect [^>]*/>\s*<text [^>]*>[^<]+<tspan)")
        checks.append(("a map coloured by population, with a legend of classes",
                       any(len(re.findall(legend, s)) >= 1 and s.count("<tspan") >= 3
                           for s in svgs)))
        checks.append(("answer names Purvciems, Ķengarags, Imanta",
                       has(answer, "Purvciems", "Ķengarags", "Imanta")))
    if n == 5:
        f = d / "apkaimes_wgs84.geojson"
        ok = False
        if f.exists():
            got = json.loads(f.read_text(encoding="utf-8"))
            ref = json.loads((REF / "s5_apkaimes_wgs84.geojson").read_text(encoding="utf-8"))
            if len(got["features"]) == 58:
                def coords(fc):
                    """Every vertex of every feature, in order."""
                    out = []

                    def walk(g):
                        if isinstance(g[0], (int, float)):
                            out.append(g)
                        else:
                            for x in g:
                                walk(x)
                    for ft in fc["features"]:
                        walk(ft["geometry"]["coordinates"])
                    return out
                a_all, b_all = coords(got), coords(ref)
                ok = len(a_all) == len(b_all) and all(
                    abs(a[0] - b[0]) < 1e-6 and abs(a[1] - b[1]) < 1e-6
                    for a, b in zip(a_all, b_all))
        checks.append(("apkaimes_wgs84.geojson: 58 features matching ogr2ogr within 1e-6°", ok))
    return checks, maps


def main():
    out = Path(sys.argv[1])
    scenarios = [int(s) for s in sys.argv[2:]] or [1, 2, 3, 4, 5]
    passed = 0
    for n in scenarios:
        answer, tools, paths = transcript(out, n)
        checks, maps = check(n, out / f"s{n}", answer, tools, paths)
        ok = all(c for _, c in checks)
        passed += ok
        print(f"scenario {n}: {'PASS' if ok else 'FAIL'} ({len(tools)} tool calls)")
        for what, c in checks:
            print(f"  [{'x' if c else ' '}] {what}")
        if maps:
            print(f"  maps: {', '.join(str(out / f's{n}' / m) for m in maps)}")
    print(f"{passed} of {len(scenarios)} scenarios pass the automatic checks")


if __name__ == "__main__":
    main()
