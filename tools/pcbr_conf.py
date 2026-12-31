#!/usr/bin/env python3
"""Where do the nets of a negotiated (not legalized) pcbr solution still clash? Clusters of conflict cells with the
nets involved and whether a cluster sits at a pin (near fixed copper of the net).

  python3 tools/pcbr_conf.py <model.json> <solution.json> [--radius mm]
"""
import argparse, json, math
from collections import defaultdict


def seg_d(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    l2 = dx * dx + dy * dy
    t = 0.0 if l2 == 0 else max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / l2))
    return math.hypot(ax + t * dx - px, ay + t * dy - py)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("model"); ap.add_argument("solution"); ap.add_argument("--radius", type=float, default=0.5)
    a = ap.parse_args()
    m = json.load(open(a.model)); s = json.load(open(a.solution))
    L = m["layers"]
    segs = defaultdict(list)  # layer -> (net, seg)
    for n in s["nets"]:
        for l, x1, y1, x2, y2, w in n["segments"]:
            segs[l].append((n["name"], x1, y1, x2, y2, w))
        for x, y in n["vias"]:
            for l in range(len(L)):
                segs[l].append((n["name"], x, y, x, y, s["via"]["d"]))
    pts = [(n["name"], l, x, y) for n in s["nets"] for l, x, y in n.get("conf", [])]
    # cluster by proximity (same layer)
    cl = []
    for p in pts:
        for c in cl:
            if c["l"] == p[1] and math.hypot(c["x"] - p[2], c["y"] - p[3]) < a.radius:
                c["pts"].append(p); break
        else:
            cl.append({"l": p[1], "x": p[2], "y": p[3], "pts": [p]})
    out = []
    for c in cl:
        nets = sorted({p[0] for p in c["pts"]})
        near = set()
        for p in c["pts"][:50]:
            for (nn, x1, y1, x2, y2, w) in segs[p[1]]:
                if nn != p[0] and seg_d(p[2], p[3], x1, y1, x2, y2) < w / 2 + 0.25:
                    near.add(nn)
        out.append((len(c["pts"]), L[c["l"]], round(c["x"], 2), round(c["y"], 2), nets, sorted(near - set(nets))))
    out.sort(reverse=True)
    print(f"{len(pts)} conflict cells in {len(out)} clusters")
    for o in out[:60]:
        print(f"  {o[0]:5d} cells {o[1]:7s} @ {o[2]:7.2f},{o[3]:7.2f}  nets {o[4][:6]}  others near {o[5][:6]}")


if __name__ == "__main__":
    main()
