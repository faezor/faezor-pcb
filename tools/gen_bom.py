#!/usr/bin/env python3
"""BOM from circuit_graph.json (host tool).

  python3 tools/gen_bom.py boards/<b>

run/out/bom_jlc.csv  (Comment, Designator, Footprint, LCSC Part #) - what JLC assembles; parts without
                     an LCSC number stay in with an empty code so the stock gate reports them
                     (consigned / not stocked) instead of silently dropping them.
run/out/bom_full.csv (+ MPN, Manufacturer) for sourcing.
Not assembled: test pads, mounting holes, fiducials, and components with "dnp": true.
"""
import csv, os, re, sys
from collections import defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import graphlib  # noqa: E402

SKIP_FP = re.compile(r"(TestPoint|MountingHole|Fiducial)", re.I)


def main():
    b = sys.argv[1]
    g = graphlib.load(os.path.join(b, "run/state/circuit_graph.json"))
    groups = defaultdict(list)
    for c in g["components"]:
        if c["ref"].startswith("#") or c.get("dnp") or SKIP_FP.search(c.get("footprint", "")):
            continue
        key = (c.get("value", ""), c.get("footprint", "").split(":")[-1], c.get("lcsc", ""), c.get("mpn", ""), c.get("manufacturer", ""))
        groups[key].append(c["ref"])
    nat = lambda r: [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", r)]  # noqa: E731
    out = os.path.join(b, "run/out")
    os.makedirs(out, exist_ok=True)
    rows = sorted(groups.items(), key=lambda kv: nat(sorted(kv[1], key=nat)[0]))
    with open(os.path.join(out, "bom_jlc.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Comment", "Designator", "Footprint", "LCSC Part #"])
        for (v, fp, lc, mpn, man), refs in rows:
            w.writerow([mpn or v, ",".join(sorted(refs, key=nat)), fp, lc])
    with open(os.path.join(out, "bom_full.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Qty", "Value", "Designator", "Footprint", "LCSC Part #", "MPN", "Manufacturer"])
        for (v, fp, lc, mpn, man), refs in rows:
            w.writerow([len(refs), v, ",".join(sorted(refs, key=nat)), fp, lc, mpn, man])
    n = sum(len(r) for r in groups.values())
    missing = [(k[3] or k[0]) for k, r in groups.items() if not k[2]]
    print(f"BOM: {len(groups)} lines, {n} parts; without LCSC (consign or source elsewhere): {missing}")


if __name__ == "__main__":
    main()
