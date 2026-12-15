#!/usr/bin/env python3
"""Checks the results of tools/agent_exam.sh against the references in testdata/.

    tools/grade_exam.py OUT_DIR [SCENARIO...]

For each scenario: the files the agent had to write, the numbers its final answer had to
contain, and that it drew a map with the engine. Whether the map shows the right thing is
judged by looking at it (docs/agent-exam.md); this script prints where the maps are.
"""
import csv
import json
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
REF = REPO / "testdata" / "reference"


def transcript(out, n):
    """The final answer and the names of the tools called."""
    answer, tools = "", []
    path = out / f"s{n}.jsonl"
    if not path.exists():
        return answer, tools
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
                    tools.append(c.get("name", ""))
    return answer, tools


def rows(path):
    with open(path, newline="", encoding="utf-8") as f:
        return list(csv.DictReader(f))


def has(text, *words):
    plain = text.replace(",", "").replace(" ", "").replace(" ", "")
    return all(w.replace(" ", "") in plain for w in words)


def check(n, d, answer, tools):
    checks = []
    maps = sorted(p.name for p in d.glob("*.png"))
    if n != 5:
        checks.append(("drew a map with `render`", "mcp__agis__render" in tools and bool(maps)))
    if n == 1:
        f = d / "address_zone.csv"
        ok = f.exists()
        counts = {}
        if ok:
            for r in rows(f):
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
        checks.append(("a map coloured by population, with a legend",
                       any("population" in s for s in svgs)))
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
                    out = []
                    for ft in fc["features"]:
                        g = ft["geometry"]["coordinates"]
                        while isinstance(g[0][0], list):
                            g = g[0]
                        out.append(g[0])
                    return out
                ok = all(abs(a[0] - b[0]) < 1e-6 and abs(a[1] - b[1]) < 1e-6
                         for a, b in zip(coords(got), coords(ref)))
        checks.append(("apkaimes_wgs84.geojson: 58 features matching ogr2ogr within 1e-6°", ok))
    return checks, maps


def main():
    out = Path(sys.argv[1])
    scenarios = [int(s) for s in sys.argv[2:]] or [1, 2, 3, 4, 5]
    passed = 0
    for n in scenarios:
        answer, tools = transcript(out, n)
        checks, maps = check(n, out / f"s{n}", answer, tools)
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
