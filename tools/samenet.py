#!/usr/bin/env python3
"""Same-net track spacing on a routed board: SAMENET_OK / SAMENET_FAIL (bin/check step when run/routes.yaml sets
`same_net_spacing`).

A fab's "same-net track spacing" is the narrowest gap it etches between copper of ONE net - the slot between two
legs of a length bump, a track that comes back beside itself, the wedge of an acute bend. KiCad's DRC judges
clearance between different nets only; nothing sees this. Here, per net and copper layer: closing the union of the
net's tracks by half the limit (grow, then shrink) fills every gap narrower than the limit between two tracks; what
the closing adds, less the net's other copper there (a via's pad or a pad in the wedge between two tracks), is the
gap. Two pads of one net side by side, or a track beside its own pad, are not track spacing and are not judged. The inner corner of every bend and T fills
too, with a small fillet: a finding is a filled piece at least `--min-len` long (default: the limit + 0.05 mm - a
right-angle corner's fillet is 0.71 x the limit / 2 across, a 45-degree turn's far less; an acute bend's wedge is
longer and is found: it is the acid trap fabs warn of).

  python3 tools/samenet.py <model.json from tools/board_export.py> [--limit 0.25] [--md report.md] [--json]
  --limit: mm, else run/routes.yaml's same_net_spacing next to the model's board (--routes), else 0.25
Needs shapely (the workbench's Python; KiCad's own has none - export the model first)."""
import argparse, collections, json, math, os, sys


def gap_rect(g, tie=0.02):
    """(across, along), the short side first - the smallest rectangle round a piece, as a gap's length and width: of
    the rectangles that lie along an edge of its hull the one of smallest area, and where several are as small (within
    `tie`) the LONGEST of them. That happens: round a three-cornered wedge every rectangle along one of its sides has
    the same area, twice the wedge's - shapely's minimum_rotated_rectangle then returns whichever its arithmetic
    favours, and the length of one and the same wedge is 0.28 or 0.305 mm (a wedge beside a capacitor pad on one
    board: a finding by one measure, none by the other). Worked out here so that the answer does not hang on the
    GEOS in use; the router's fill measures the same way. None for a piece without area."""
    h = g.convex_hull
    if h.geom_type != "Polygon":
        return None
    pts = list(h.exterior.coords)[:-1]
    rects = []
    for i in range(len(pts)):
        (x0, y0), (x1, y1) = pts[i], pts[(i + 1) % len(pts)]
        ln = math.hypot(x1 - x0, y1 - y0)
        if ln < 1e-12:
            continue
        ex, ey = (x1 - x0) / ln, (y1 - y0) / ln
        al = [(x - x0) * ex + (y - y0) * ey for x, y in pts]
        ac = [(y - y0) * ex - (x - x0) * ey for x, y in pts]
        a, b = sorted((max(al) - min(al), max(ac) - min(ac)))
        rects.append((a * b, a, b))
    if not rects:
        return None
    least = min(r[0] for r in rects)
    _, a, b = max((r for r in rects if r[0] <= least * (1 + tie) + 1e-15), key=lambda r: r[2])
    return a, b


def gaps(model, limit, min_len=None, nets=None):
    """[{net, layer, x, y, len, width, area}] - the gaps narrower than `limit` mm between copper of one net"""
    from shapely.geometry import LineString, Point, Polygon
    from shapely.ops import unary_union
    min_len = limit + 0.05 if min_len is None else min_len
    names = model["layers"]
    cu = collections.defaultdict(list)   # (net, layer index) -> all its copper there: tracks, via pads, pads
    trk = collections.defaultdict(list)  # (net, layer index) -> its tracks
    tracked = set()
    for t in model["tracks"]:
        n, lay, x1, y1, x2, y2, w = t[:7]
        if not n or (nets and n not in nets):
            continue
        g = Point(x1, y1).buffer(w / 2) if (x1, y1) == (x2, y2) else LineString([(x1, y1), (x2, y2)]).buffer(w / 2)
        cu[(n, lay)].append(g)
        trk[(n, lay)].append(g)
        tracked.add((n, lay))
    for v in model["vias"]:
        n, x, y, d, _, top, bot = v[:7]
        for lay in range(min(top, bot), max(top, bot) + 1):
            if (n, lay) in tracked:
                cu[(n, lay)].append(Point(x, y).buffer(d / 2))
    for p in model["pads"]:
        for item in p.get("polys") or []:
            lays, polys = item[0], item[1]
            for lay in lays:
                if (p["net"], lay) in tracked:
                    cu[(p["net"], lay)] += [Polygon(q) for q in polys if len(q) >= 3]
    r = limit / 2 - 1e-4
    out = []
    for (n, lay), shapes in sorted(cu.items()):
        # between TRACKS (the fab's row is track spacing): what closing the tracks alone fills, less all the net's
        # copper there - a via's pad or a pad that fills the wedge between two tracks is no gap, and two pads of one
        # net side by side are not judged. 2 um of tolerance: tracks that overlap by a hair leave no "gap"
        u = unary_union([s if s.is_valid else s.buffer(0) for s in shapes])
        ut = unary_union(trk[(n, lay)])
        add = ut.buffer(r).buffer(-r).difference(u.buffer(0.002))
        for g in getattr(add, "geoms", [add]):
            if g.is_empty or g.area < 1e-5:
                continue
            sides = gap_rect(g)
            if sides is None or sides[1] + 1e-9 < min_len:
                continue
            q = g.representative_point()
            out.append({"net": n, "layer": names[lay] if isinstance(names[lay], str) else str(names[lay]), "x": round(q.x, 3),
                        "y": round(q.y, 3), "len": round(sides[1], 3), "width": round(sides[0], 3), "area": round(g.area, 4)})
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("model")
    ap.add_argument("--limit", type=float)
    ap.add_argument("--routes", help="run/routes.yaml: its same_net_spacing is the limit when --limit is not given")
    ap.add_argument("--min-len", type=float)
    ap.add_argument("--md")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    limit = a.limit
    if limit is None and a.routes and os.path.exists(a.routes):
        import yaml
        limit = (yaml.safe_load(open(a.routes)) or {}).get("same_net_spacing")
    limit = 0.25 if limit is None else float(limit)
    model = json.load(open(a.model))
    try:
        found = gaps(model, limit, a.min_len)
    except ImportError as e:
        # a verdict, not a traceback: the gate records a step's last *_OK / *_FAIL line
        print(f"SAMENET_FAIL: tools/samenet.py needs shapely in the workbench's Python ({e}) - the checkout's .venv "
              "(docs/setup.md) or PCBW_PYTHON")
        sys.exit(1)
    by = collections.Counter(f["net"] for f in found)
    lines = [f"  BAD {f['net']} {f['layer']} at ({f['x']}, {f['y']}): a gap under {limit:g} mm between its own copper, "
             f"{f['len']} mm long, {f['width']} across" for f in sorted(found, key=lambda f: -f["len"])]
    if a.md:
        with open(a.md, "w") as fh:
            fh.write(f"# Same-net spacing under {limit:g} mm\n\n{len(found)} gaps in {len(by)} nets\n\n"
                     "| net | layer | x | y | long mm | across mm |\n|---|---|---|---|---|---|\n"
                     + "".join(f"| {f['net']} | {f['layer']} | {f['x']} | {f['y']} | {f['len']} | {f['width']} |\n"
                               for f in sorted(found, key=lambda f: (f["net"], -f["len"]))))
    if a.json:
        print(json.dumps({"limit_mm": limit, "gaps": found, "ok": not found}, indent=1))
    else:
        print("\n".join(lines[:40]) + ("\n" if lines else "") + (f"  ... {len(lines) - 40} more\n" if len(lines) > 40 else ""), end="")
    nn = len({t[0] for t in model["tracks"] if t[0]})
    if found:
        print(f"SAMENET_FAIL: {len(found)} gaps under {limit:g} mm between copper of one net, in {len(by)} of {nn} routed nets "
              f"(worst: {', '.join(f'{n} {c}' for n, c in by.most_common(6))})")
        return 1
    print(f"SAMENET_OK {nn} routed nets: no gap under {limit:g} mm between copper of one net")
    return 0


if __name__ == "__main__":
    sys.exit(main())
