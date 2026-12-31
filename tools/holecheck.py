#!/usr/bin/env python3
"""Drilled holes by their real shape against the fab's drilling rows: HOLES_OK / HOLES_FAIL (bin/check step for a
board with an oval hole or a slot).

KiCad's hole-to-hole check judges round holes only: with kicad-cli 10 a test board with unplated holes 0.30 mm apart,
edge to edge, under a 0.45 mm rule got a finding for round - round and none for round - oval or oval - oval, in one
footprint or two. A connector with slots for its shield and an oval hole for a peg is then never judged - on a
ten-layer board such a part stood with 0.448 mm between a peg hole and a slot where the fab asks 0.45, and its
0.65 mm wide unplated oval hole under the fab's minimum for unplated slots, with every step passing.

From the model tools/board_export.py writes (a slot comes with its middle line and width on the board):
  - hole to hole, edge to edge, for every pair with an oval hole or a slot in it (round - round is KiCad's):
    a pad's hole to any hole >= the pad hole-to-hole distance; two vias >= the board's hole-to-hole rule
  - the fab's rows for the holes themselves: width of a plated slot, its length against its width, width of an
    unplated slot, diameter of an unplated round hole

  python3 tools/holecheck.py <model.json> [--routes run/routes.yaml] [--pad-hole-to-hole mm] [--md report.md] [--json]
  the pad hole-to-hole distance: --pad-hole-to-hole, else run/routes.yaml's pad_hole_to_hole (the router keeps the
  same), else the fab's; never under the board's own hole-to-hole rule
  --all-pairs: round - round pairs too. --fab none: only the distances, no rows of a fab
Plain Python (no KiCad, no shapely)."""
import argparse, collections, json, math, sys

# JLCPCB, PCB capabilities, section "Drilling" (read 2026-12-05). The row "Min. Plated Slots Width" prints
# "2-layer: 0.5mm" / "Multi-layer: 0.35mm" and remarks "The minimum plated slot width is 0.5mm, which is drawn with a
# pad." and "The length of the slot should be at least 2 times of the width." - the larger of its two figures is taken
FABS = {
    "jlc": {"name": "JLCPCB",
            "pad_hole_to_hole": (0.45, 'Pad Hole-to-Hole Spacing "0.45mm"'),
            "plated_slot_width": (0.5, 'Min. Plated Slots Width: "The minimum plated slot width is 0.5mm"'),
            "plated_slot_ratio": (2.0, '"The length of the slot should be at least 2 times of the width."'),
            "nonplated_slot_width": (1.0, 'Min. Non-Plated Slots "1.0mm"'),
            "nonplated_hole": (0.5, 'Min. Non-plated holes "0.50mm"')},
    "none": {"name": "no fab"},
}


def _pt_seg(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    l2 = dx * dx + dy * dy
    t = 0.0 if l2 == 0 else max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / l2))
    return math.hypot(px - ax - t * dx, py - ay - t * dy)


def seg_seg(a, b):
    """distance between two segments (x1, y1, x2, y2); 0 where they cross"""
    def side(p, q, r):
        return (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    a1, a2, b1, b2 = (a[0], a[1]), (a[2], a[3]), (b[0], b[1]), (b[2], b[3])
    if side(a1, a2, b1) * side(a1, a2, b2) < 0 and side(b1, b2, a1) * side(b1, b2, a2) < 0:
        return 0.0
    return min(_pt_seg(*a1, *b), _pt_seg(*a2, *b), _pt_seg(*b1, *a), _pt_seg(*b2, *a))


def holes(model):
    """every drilled hole: {kind: pad | via, name, net, plated, seg: (x1, y1, x2, y2), w, oval, long}.
    A model whose oval holes come without their segment (an export from before `slot`) is an error"""
    out = []
    seen = collections.Counter((p["ref"], p.get("num") or "") for p in model.get("pads") or [] if p.get("drill") and max(p["drill"]) > 0)
    for p in model.get("pads") or []:
        d = p.get("drill")
        if not d or max(d) <= 0:
            continue
        # a hole without a pad number, or one of several pads of one number (a shield's): told apart by its place
        name = f"{p['ref']}.{p['num']}" if p.get("num") else f"{p['ref']}'s hole"
        if not p.get("num") or seen[(p["ref"], p["num"])] > 1:
            name += f" at ({p['pos'][0]:.2f}, {p['pos'][1]:.2f})"
        if abs(d[0] - d[1]) > 1e-6:
            s = p.get("slot")
            if not s:
                raise ValueError(f"{name}: an oval hole {d[0]:g} x {d[1]:g} mm without its place on the board - "
                                 "export the model again (tools/board_export.py writes `slot`)")
            seg, w = tuple(s[:4]), float(s[4])
            long = math.hypot(s[2] - s[0], s[3] - s[1]) + w
        else:
            seg, w, long = (p["pos"][0], p["pos"][1], p["pos"][0], p["pos"][1]), float(d[0]), float(d[0])
        out.append({"kind": "pad", "name": name, "net": p.get("net", ""), "plated": bool(p.get("plated", True)),
                    "seg": seg, "w": w, "oval": long > w + 1e-6, "long": long})
    for v in model.get("vias") or []:
        out.append({"kind": "via", "name": f"a via of {v[0] or 'no net'} at ({v[1]:.3f}, {v[2]:.3f})", "net": v[0],
                    "plated": True, "seg": (v[1], v[2], v[1], v[2]), "w": float(v[4]), "oval": False, "long": float(v[4])})
    return out


def check(model, pad_min, via_min, fab=None, all_pairs=False):
    """the findings: [{rule, what, mm, min, x, y}]"""
    hs = holes(model)
    out = []
    # hole to hole: a grid of cells as wide as the largest hole and the largest distance asked
    cell = max([h["long"] for h in hs] + [0.1]) + max(pad_min, via_min) + 0.01
    grid = collections.defaultdict(list)
    for i, h in enumerate(hs):
        cx, cy = (h["seg"][0] + h["seg"][2]) / 2, (h["seg"][1] + h["seg"][3]) / 2
        grid[(int(cx // cell), int(cy // cell))].append(i)
    for (gx, gy), mine in grid.items():
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                for j in grid.get((gx + dx, gy + dy), ()):
                    for i in mine:
                        if i >= j:
                            continue
                        a, b = hs[i], hs[j]
                        if not (all_pairs or a["oval"] or b["oval"]):
                            continue
                        if a["seg"] == b["seg"] and abs(a["w"] - b["w"]) < 1e-6:
                            continue   # one hole listed twice (a via under a via of another span)
                        lim = pad_min if "pad" in (a["kind"], b["kind"]) else via_min
                        d = seg_seg(a["seg"], b["seg"]) - (a["w"] + b["w"]) / 2
                        if d < lim - 1e-6:
                            out.append({"rule": "hole_to_hole", "what": f"{a['name']} - {b['name']}", "mm": round(d, 4), "min": lim,
                                        "x": round((a["seg"][0] + a["seg"][2] + b["seg"][0] + b["seg"][2]) / 4, 3),
                                        "y": round((a["seg"][1] + a["seg"][3] + b["seg"][1] + b["seg"][3]) / 4, 3)})
    # the fab's rows for the holes themselves
    f = fab or {}
    for h in hs:
        if h["kind"] != "pad":
            continue
        at = {"x": round((h["seg"][0] + h["seg"][2]) / 2, 3), "y": round((h["seg"][1] + h["seg"][3]) / 2, 3)}
        size = f"{h['w']:g} x {h['long']:g} mm" if h["oval"] else f"{h['w']:g} mm"
        def bad(rule, mm_, extra=""):
            lim, row = f[rule]
            out.append(dict({"rule": rule, "what": f"{h['name']}, {'a plated' if h['plated'] else 'an unplated'} "
                             f"{'slot' if h['oval'] else 'hole'} {size}{extra}", "mm": round(mm_, 4), "min": lim, "row": row}, **at))
        if h["oval"] and h["plated"]:
            if "plated_slot_width" in f and h["w"] < f["plated_slot_width"][0] - 1e-6:
                bad("plated_slot_width", h["w"])
            if "plated_slot_ratio" in f and h["long"] < f["plated_slot_ratio"][0] * h["w"] - 1e-6:
                bad("plated_slot_ratio", h["long"] / h["w"], f": {h['long'] / h['w']:.2f} times its width long")
        elif h["oval"]:
            if "nonplated_slot_width" in f and h["w"] < f["nonplated_slot_width"][0] - 1e-6:
                bad("nonplated_slot_width", h["w"])
        elif not h["plated"]:
            if "nonplated_hole" in f and h["w"] < f["nonplated_hole"][0] - 1e-6:
                bad("nonplated_hole", h["w"])
    out.sort(key=lambda x: (x["rule"], x["mm"], x["what"]))
    return hs, out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("model")
    ap.add_argument("--routes", help="run/routes.yaml: its pad_hole_to_hole is the pad hole-to-hole distance")
    ap.add_argument("--pad-hole-to-hole", type=float)
    ap.add_argument("--fab", default="jlc", choices=sorted(FABS))
    ap.add_argument("--all-pairs", action="store_true")
    ap.add_argument("--md")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    model = json.load(open(a.model))
    fab = FABS[a.fab]
    via_min = float((model.get("rules") or {}).get("hole_to_hole") or 0.0)
    pad_min, src = a.pad_hole_to_hole, "--pad-hole-to-hole"
    if pad_min is None and a.routes:
        import yaml
        try:
            v = (yaml.safe_load(open(a.routes)) or {}).get("pad_hole_to_hole")
        except OSError:
            v = None
        if v is not None:
            pad_min, src = float(v), "run/routes.yaml pad_hole_to_hole"
    if pad_min is None and "pad_hole_to_hole" in fab:
        pad_min, src = fab["pad_hole_to_hole"][0], f"{fab['name']}: {fab['pad_hole_to_hole'][1]}"
    if pad_min is None or pad_min < via_min:
        pad_min, src = via_min, "the board's hole-to-hole rule"
    try:
        hs, found = check(model, pad_min, via_min, fab, a.all_pairs)
    except ValueError as e:
        print(f"HOLES_FAIL: {e}")
        sys.exit(1)
    ovals = [h for h in hs if h["oval"]]
    lines = []
    for x in found:
        if x["rule"] == "hole_to_hole":
            lines.append(f"{x['what']}: {x['mm']:g} mm between the holes' edges, {x['min']:g} asked")
        elif x["rule"] == "plated_slot_ratio":
            lines.append(f"{x['what']}, {x['min']:g} asked ({x['row']})")
        else:
            lines.append(f"{x['what']}: {x['mm']:g} mm, {x['min']:g} asked ({x['row']})")
    if a.md:
        with open(a.md, "w") as fh:
            fh.write(f"# Holes by shape\n\n{len(hs)} holes, {len(ovals)} of them oval holes / slots; pad hole-to-hole "
                     f"{pad_min:g} mm ({src}), via hole-to-hole {via_min:g} mm; rows of {fab['name']}\n\n")
            fh.write("\n".join(f"- {l}" for l in lines) + "\n" if lines else "No finding.\n")
            fh.write("\n| hole | plated | size mm | at |\n|---|---|---|---|\n" + "".join(
                f"| {h['name']} | {'yes' if h['plated'] else 'no'} | {h['w']:g} x {h['long']:g} | "
                f"{(h['seg'][0] + h['seg'][2]) / 2:.3f}, {(h['seg'][1] + h['seg'][3]) / 2:.3f} |\n" for h in ovals))
    if a.json:
        print(json.dumps({"holes": len(hs), "oval": len(ovals), "pad_hole_to_hole": pad_min, "hole_to_hole": via_min, "findings": found}))
    if found:
        for l in lines[:40]:
            print("  BAD " + l)
        by = collections.Counter(x["rule"] for x in found)
        print(f"HOLES_FAIL: {len(found)} findings on {len(ovals)} oval holes / slots of {len(hs)} holes ("
              + ", ".join(f"{k} x{v}" for k, v in sorted(by.items())) + f"); pad hole-to-hole {pad_min:g} mm ({src})")
        sys.exit(1)
    print(f"HOLES_OK {len(hs)} holes, {len(ovals)} oval holes / slots: every pair with one of them >= {pad_min:g} mm apart "
          f"({src}; two vias {via_min:g}), slot and unplated-hole sizes within the rows of {fab['name']}")


if __name__ == "__main__":
    main()
