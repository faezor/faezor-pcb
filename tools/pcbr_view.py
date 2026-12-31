#!/usr/bin/env python3
"""Render a pcbr model + solution (host python, PIL): fixed copper grey, new tracks per layer colour, conflicts red.

  python3 tools/pcbr_view.py <model.json> <solution.json> <out.png> [--box x0 y0 x1 y1] [--scale px/mm] [--layers F.Cu,In2.Cu]
"""
import argparse, json

from PIL import Image, ImageDraw

COL = {"F.Cu": (220, 60, 60), "In2.Cu": (230, 160, 40), "In3.Cu": (200, 200, 60), "In6.Cu": (60, 200, 90),
       "In7.Cu": (60, 180, 220), "B.Cu": (90, 110, 240), "In4.Cu": (200, 90, 200), "In5.Cu": (150, 90, 200)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("model"); ap.add_argument("solution"); ap.add_argument("out")
    ap.add_argument("--box", nargs=4, type=float)
    ap.add_argument("--scale", type=float, default=20.0)
    ap.add_argument("--layers")
    ap.add_argument("--nets", nargs="+")
    a = ap.parse_args()
    m = json.load(open(a.model))
    sol = json.load(open(a.solution)) if a.solution != "-" else {"nets": []}
    L = m["layers"]
    show = set(a.layers.split(",")) if a.layers else set(COL)
    xs = [q[0] for p in m["outline"] for q in p]; ys = [q[1] for p in m["outline"] for q in p]
    x0, y0, x1, y1 = a.box or (min(xs), min(ys), max(xs), max(ys))
    s = a.scale
    W, H = int((x1 - x0) * s) + 1, int((y1 - y0) * s) + 1
    img = Image.new("RGB", (W, H), (12, 14, 18))
    d = ImageDraw.Draw(img, "RGBA")
    P = lambda x, y: ((x - x0) * s, (y - y0) * s)  # noqa: E731
    for p in m["outline"]:
        d.line([P(*q) for q in p + p[:1]], fill=(200, 200, 90), width=1)
    fixed = (110, 110, 110, 150)
    for z in m["zones"]:
        for k, polys in z["filled"].items():
            if L[int(k)] in show and L[int(k)] in ("F.Cu", "B.Cu", "In2.Cu", "In3.Cu", "In6.Cu", "In7.Cu"):
                for poly in polys:
                    if len(poly) > 2:
                        d.polygon([P(*q) for q in poly], fill=(70, 70, 70, 90))
    for p in m["pads"]:
        for ls, polys in p["polys"]:
            if any(L[i] in show for i in ls):
                for poly in polys:
                    if len(poly) > 2:
                        d.polygon([P(*q) for q in poly], fill=(150, 150, 150, 170) if p["net"] else (90, 90, 90, 150))
    for net, l, xa, ya, xb, yb, w in m["tracks"]:
        if L[l] in show:
            c = COL.get(L[l], (150, 150, 150))
            d.line([P(xa, ya), P(xb, yb)], fill=c[:3] + (90,), width=max(1, int(w * s)))
    for net, x, y, dv, dr, lt, lb in m["vias"]:
        r = dv / 2 * s
        d.ellipse([P(x, y)[0] - r, P(x, y)[1] - r, P(x, y)[0] + r, P(x, y)[1] + r], fill=(140, 140, 140, 150))
    for n in sol["nets"]:
        if a.nets and n["name"] not in a.nets:
            continue
        for l, xa, ya, xb, yb, w in n["segments"]:
            if L[l] in show:
                d.line([P(xa, ya), P(xb, yb)], fill=COL.get(L[l], (255, 255, 255)) + (230,), width=max(1, int(w * s)))
        vd = sol.get("via", {}).get("d", 0.35)
        for x, y in n["vias"]:
            r = vd / 2 * s
            d.ellipse([P(x, y)[0] - r, P(x, y)[1] - r, P(x, y)[0] + r, P(x, y)[1] + r], outline=(255, 255, 255, 220))
        for l, x, y in n.get("conf", []):
            if L[l] in show:
                q = P(x, y)
                d.rectangle([q[0] - 1, q[1] - 1, q[0] + 1, q[1] + 1], fill=(255, 0, 0, 255))
    img.save(a.out)
    print(f"VIEW_OK {W}x{H} -> {a.out}")


if __name__ == "__main__":
    main()
