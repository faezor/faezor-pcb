#!/usr/bin/env python3
"""Score the current placement against the derived placement rules (run inside the KiCad image).

  bin/kicad boards/x python3 /workspace/wb/place_check.py

Same rules the placer optimises (derive_rules.py -> place_rules.json), evaluated by
`pcbplace --eval`. Violations are warnings: a hand placement may have reasons the
rules don't know; the report shows which rule, by how much, and why it exists. Rail-cap
rules measure pad edge to pad edge ("edge" in the report), the others pad centres.

Collisions are hard failures (PLACE_FAIL), each named: two parts' courtyards overlapping on a
side, copper of two parts touching on a layer, or a part inside a mounting hole's screw-head
keep-out (pcbgeom.mounting_hole: both sides). A deliberate one (a part under a display that
stands on spacers) is waived in erc.yaml: `waive: [{id: "PLACE:<ref>:<ref>", why: ...}]`, or
`"PLACE:<ref>"` for every collision of that part.
A board that places its parts by the assembler's own table says so in erc.yaml (`part_spacing: jlc_table`). Two parts
whose courtyards overlap and that both have a row in JLC's table (tools/asmspace.py) are then judged by that table,
outer edges as JLC measures them: at the table's distance or more they are no collision (counted, and listed in the
report with both numbers), nearer they are one, named with both numbers. A pair the table has no cell for (a
connector, a through-hole part, a part that is not populated) is judged by courtyards as before. Without the key
nothing changes: courtyards judge every pair. Before, such a board waived each pair by hand, and the list went stale
with every placement change (a board had 21 pairs at JLC's spacing that no waiver named). KiCad's own DRC still
reports such a pair (courtyards_overlap): the board's build writes the exclusion with the measured distance.
Writes run/out/place_check.md.
"""
import json, math, os, subprocess, sys
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

W = WS
BIN = os.environ.get("PCBPLACE", WS + "/pbin/pcbplace")


def main():
    for step in ([sys.executable, f"{W}/wb/place_export.py"], [sys.executable, f"{W}/wb/derive_rules.py", W]):
        r = subprocess.run(step, capture_output=True, text=True)
        if r.returncode:
            print(r.stdout[-800:], r.stderr[-800:]); print("PLACE_FAIL: rule derivation failed"); return 1
    out = f"{W}/run/state/place_eval.json"
    if not os.path.isfile(BIN):
        # a verdict, not a traceback: a gate run in a tree without the placer ended this step with FileNotFoundError
        print(f"PLACE_FAIL: the placer binary is missing ({BIN}) - build it (cargo build --release in placer/) or set "
              "PCBPLACE to one")
        return 1
    r = subprocess.run([BIN, f"{W}/run/state/place_problem.json", f"{W}/run/state/place_rules.json", out, "--eval"],
                       capture_output=True, text=True)
    if r.returncode:
        print(r.stderr[-800:]); print("PLACE_FAIL: pcbplace --eval failed"); return 1
    cur = json.load(open(out))["current"]
    # a pcbplace built before edge rules ignores `edge` and applies the (smaller) edge limits to pad centres - every
    # rail cap would look too far: refuse instead of reporting nonsense
    rules = json.load(open(f"{W}/run/state/place_rules.json"))
    if any(r.get("edge") for r in rules) and cur["rules"] and not all("edge" in x for x in cur["rules"]):
        print(f"PLACE_FAIL: {BIN} is older than this checkout (it does not measure edge rules): "
              "cd router-rs && cargo build --release")
        return 1
    review = json.load(open(f"{W}/run/state/place_rules_review.json"))
    pos = anchors_png(cur)
    hits, tabled = collisions()
    inside = inside_spec(cur["rules"], rules, pos)
    bad = sorted((x for x in cur["rules"] if not x["ok"] and "inside" not in x), key=lambda x: -x["penalty"])
    L = ["# Placement rule check", ""]
    if hits:
        L += [f"## {len(hits)} collision(s) - fix before routing", ""] + [f"- {h}" for h in hits] + [""]
    if tabled:
        L += [f"## {len(tabled)} pair(s) with overlapping courtyards at JLC's spacing or more", "",
              "erc.yaml `part_spacing: jlc_table`: a pair with a cell in JLC's table is judged by that table "
              "(tools/asmspace.py, outer edges), not by courtyards. Not collisions.", "",
              "| pair | side | outer edges mm | JLC asks |", "|---|---|---|---|"]
        L += [f"| {t['a']} / {t['b']} | {t['side']} | {t['mm']:.3f}"
              f"{'' if t['body'] else ' (pads only: a footprint without a body outline)'} | {t['limit']} |"
              for t in tabled] + [""]
    L += [f"{len(bad)} of {len(cur['rules'])} rules outside their limits"
          + (f", {len(inside)} more inside the reach their part's spec gives them (at the end) " if inside else " ") +
          f"(airwire crossings {cur['cost']['crossings']}, courtyard overlap {cur['cost']['overlap_mm2']:.2f} mm²)", "",
          "| rule | value | limit | penalty |", "|---|---|---|---|"]
    for x in bad:
        L.append(f"| {x['why']} | {x['value']} | {x['limit']}{' (edge)' if x.get('edge') else ''} | {x['penalty']} |")
    if inside:
        L += ["", f"## {len(inside)} capacitors over their limit by value, inside the reach their part's spec gives them", "",
              "Not counted above: the part's own rule decides (pad centres, from the nearest pin of its group).", "",
              "| rule | value | limit by value | spec: mm of the reach |", "|---|---|---|---|"]
        for x in sorted(inside, key=lambda x: -x["inside"][0] / x["inside"][1]):
            L.append(f"| {x['why']} | {x['value']} | {x['limit']}{' (edge)' if x.get('edge') else ''} | "
                     f"{x['inside'][0]} of {x['inside'][1]:g} |")
    open(f"{W}/run/out/place_check.md", "w").write("\n".join(L) + "\n")
    for f in review:
        print(f"{f['sev']:5} {f['code']:<14} {f['msg']}")
    for x in bad[:15]:
        print(f"WARN  {x['type']:<6} {x['why']}: {x['value']} (limit {x['limit']}{', pad edge to edge' if x.get('edge') else ''})")
    if len(bad) > 15:
        print(f"  ... {len(bad) - 15} more in run/out/place_check.md")
    for h in hits[:25]:
        print(f"FAIL  {h}")
    if len(hits) > 25:
        print(f"  ... {len(hits) - 25} more in run/out/place_check.md")
    if hits:
        print(f"PLACE_FAIL: {len(hits)} collision(s) - overlapping courtyards, touching copper or parts in a screw "
              "keep-out; fix the placement before routing (run/out/place_check.md)")
        return 1
    if any(f["sev"] == "ERROR" for f in review):
        print("PLACE_FAIL: rule review found a regulator without its caps")
        return 1
    print(f"PLACE_OK: {len(bad)} of {len(cur['rules'])} placement rules outside limits, "
          + (f"{len(inside)} more inside their part's spec, " if inside else "")
          + (f"{len(tabled)} courtyard overlap(s) at JLC's spacing or more (least room {tabled[0]['a']} / "
             f"{tabled[0]['b']}: {tabled[0]['mm']:.2f} mm, {tabled[0]['limit']} asked), " if tabled else "")
          + f"{len(review)} review finding(s) (warnings); anchors: run/out/place_anchors.png")
    return 0


def table_verdict(pa, pc, side):
    """Two parts as tools/asmspace.py's read() gives them (or None) whose courtyards overlap on `side` ("F" / "B") ->
    (outer edges mm, JLC's cell mm, met) when both stand on that face, both are populated and JLC's table has a cell
    for the pair; None otherwise - courtyards judge (a part without a row, a through-hole part, a part on the other
    face whose courtyard reaches this one, a part the assembler does not place)."""
    import asmspace
    if not pa or not pc or pa.get("dnp") or pc.get("dnp") or not pa["outlines"] or not pc["outlines"]:
        return None
    face = "top" if side == "F" else "bottom"
    if pa["face"] != face or pc["face"] != face:
        return None
    lim = asmspace.limit(pa["kind"], pc["kind"])
    if lim is None:
        return None
    d = asmspace.part_dist(pa["outlines"], pc["outlines"])
    return d, lim, d >= lim - asmspace.TOL


def inside_spec(evals, rules, pos):
    """A capacitor over its limit by value whose part's own spec gives it a reach (derive_rules.spec_reach: its rule
    carries it as `spec: {within, pins}`) is judged by that rule, as tools/speccheck.py measures it - pad centres, from
    the nearest pin of the rule's group. Marks each such evaluation that is inside the reach with
    `inside: (mm, the reach)` and returns them: they are listed apart, not as rules outside their limits.
    evals: pcbplace's results, the non-fixed rules in file order; pos: {"C3.1": (x, y)}"""
    out = []
    for x, r in zip(evals, [r for r in rules if r["type"] != "fixed"]):
        sp = r.get("spec")
        if x["ok"] or not sp or r["a"] not in pos:
            continue
        ds = [math.dist(pos[r["a"]], pos[p]) for p in sp["pins"] if p in pos]
        if ds and min(ds) <= sp["within"] + 1e-6:
            x["inside"] = (round(min(ds), 2), sp["within"])
            out.append(x)
    return out


def collisions():
    """Named hard failures of the placed board: ["D11.1 overlaps H4.1 by 1.60 mm (copper, F.Cu)", ...], worst first.
    KiCad's own polygons (the host's KiCad has no shapely): courtyards, pad copper on the outer layers.
    -> (hits, tabled): tabled = the pairs with overlapping courtyards that erc.yaml's `part_spacing: jlc_table` gives
    to JLC's table and that meet it (table_verdict), [{"a", "b", "side", "mm", "limit", "body"}], least room first."""
    sys.path.insert(0, f"{W}/wb")
    import math
    import pcbnew
    import yaml
    import pcbgeom as G
    from place_export import courtyard_box
    try:
        waive = {str(w.get("id", "")) for w in (yaml.safe_load(open(f"{W}/erc.yaml")) or {}).get("waive") or []}
    except FileNotFoundError:
        waive = set()

    def waived(a, b):
        return bool({f"PLACE:{a}", f"PLACE:{b}", f"PLACE:{a}:{b}", f"PLACE:{b}:{a}"} & waive)

    def rect(x0, y0, x1, y1):
        s = pcbnew.SHAPE_POLY_SET()
        s.NewOutline()
        for x, y in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
            s.Append(pcbnew.FromMM(x), pcbnew.FromMM(y))
        return s

    def inter(a, b):
        """(area mm², smaller side of the overlap's bounding box mm) of two SHAPE_POLY_SETs"""
        c = pcbnew.SHAPE_POLY_SET(a)
        c.BooleanIntersection(b)
        if not c.OutlineCount():
            return 0.0, 0.0
        bb = c.BBox()
        return c.Area() / 1e12, min(G.mm(bb.GetWidth()), G.mm(bb.GetHeight()))

    def dist(sps, x, y):
        """point to polygon set, mm (0 inside)"""
        if sps.Contains(pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y))):
            return 0.0
        best = math.inf
        for ol in G.sps_outlines(pcbnew.SHAPE_POLY_SET(sps)):
            for (ax, ay), (bx, by) in zip(ol, ol[1:] + ol[:1]):
                dx, dy = bx - ax, by - ay
                t = max(0.0, min(1.0, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy or 1e-12)))
                best = min(best, math.hypot(ax + t * dx - x, ay + t * dy - y))
        return best

    b = G.load()
    import asmspace
    table = ({p["ref"]: p for p in asmspace.read(b)}
             if asmspace.part_spacing(f"{W}/erc.yaml") == "jlc_table" else {})
    tabled = {}
    parts = []
    for fp in b.Footprints():
        # courtyards on the side they are drawn on (KiCad's rule: a through-hole part's pins on the far side are
        # copper, checked below); without one: pads + body outline on the part's side
        crt = {}
        for side, lay in (("F", pcbnew.F_CrtYd), ("B", pcbnew.B_CrtYd)):
            cy = pcbnew.SHAPE_POLY_SET(fp.GetCourtyard(lay))
            if cy.OutlineCount():
                crt[side] = cy
        if not crt:
            crt["B" if fp.IsFlipped() else "F"] = rect(*courtyard_box(fp))
        cu = {}
        for p in fp.Pads():
            for name in ("F.Cu", "B.Cu"):
                if p.IsOnLayer(G.LAYERS[name]):
                    s = pcbnew.SHAPE_POLY_SET()
                    p.TransformShapeToPolygon(s, G.LAYERS[name], 0, G.MAXERR, pcbnew.ERROR_OUTSIDE)
                    cu.setdefault(name, []).append((p.GetNumber(), s))
        body = pcbnew.SHAPE_POLY_SET()
        for cy in crt.values():
            body.BooleanAdd(cy)
        for lay in cu.values():
            for _, s in lay:
                body.BooleanAdd(s)
        bb = body.BBox()
        parts.append({"ref": fp.GetReference(), "crt": crt, "cu": cu, "body": body, "hole": G.mounting_hole(fp),
                      "box": (G.mm(bb.GetLeft()), G.mm(bb.GetTop()), G.mm(bb.GetRight()), G.mm(bb.GetBottom()))})
    hits = {}

    def hit(key, depth, text):  # one entry per pair of pads / parts: the worst (a hole's ring has several pads "1")
        if key not in hits or hits[key][0] < depth:
            hits[key] = (depth, text)
    for i, a in enumerate(parts):
        for c in parts[i + 1:]:
            near = max((h["hole"] or {}).get("r", 0) for h in (a, c))
            if (a["box"][0] > c["box"][2] + near or c["box"][0] > a["box"][2] + near or
                    a["box"][1] > c["box"][3] + near or c["box"][1] > a["box"][3] + near or waived(a["ref"], c["ref"])):
                continue
            # copper of two parts touching (any net: two parts' pads never share copper)
            for lay in set(a["cu"]) & set(c["cu"]):
                for na, pa in a["cu"][lay]:
                    for nc, pc in c["cu"][lay]:
                        area, depth = inter(pa, pc)
                        if area > 1e-4:
                            hit((a["ref"], na, c["ref"], nc, lay), depth,
                                f"{a['ref']}.{na} overlaps {c['ref']}.{nc} by {depth:.2f} mm (copper, {lay})")
            # courtyards on a shared side (a mounting hole: its screw keep-out below instead)
            for side in set(a["crt"]) & set(c["crt"]) if not (a["hole"] or c["hole"]) else ():
                area, depth = inter(a["crt"][side], c["crt"][side])
                if area > 0.01:
                    where = "top" if side == "F" else "bottom"
                    v = table_verdict(table.get(a["ref"]), table.get(c["ref"]), side)
                    if v and v[2]:      # at JLC's distance or more: the assembler's table judges this pair
                        tabled[(a["ref"], c["ref"], side)] = {
                            "a": a["ref"], "b": c["ref"], "side": where, "mm": v[0], "limit": v[1],
                            "body": bool(table[a["ref"]].get("body") and table[c["ref"]].get("body"))}
                        continue
                    hit((a["ref"], c["ref"], side), depth, f"{a['ref']} overlaps {c['ref']} by {depth:.2f} mm "
                        f"({area:.2f} mm² of courtyard, {where})"
                        + (f"; outer edges {v[0]:.3f} mm, JLC's table asks {v[1]}" if v else ""))
            # a part in a mounting hole's screw-head keep-out, either side
            for h, o in ((a, c), (c, a)):
                k = h["hole"]
                if k:
                    d = dist(o["body"], k["x"], k["y"])
                    if d < k["r"] - 0.01:
                        hit((o["ref"], h["ref"], "keepout"), k["r"] - d, f"{o['ref']} overlaps {h['ref']} by "
                            f"{k['r'] - d:.2f} mm ({k['screw']} screw keep-out: {k['r']} mm around the hole, both sides)")
    return ([t for _, t in sorted(hits.values(), key=lambda x: -x[0])],
            sorted(tabled.values(), key=lambda t: (t["mm"] - t["limit"], t["a"], t["b"])))


def anchors_png(cur):
    """Every near-rule as a line from the part's pad to its anchor pin: green = within the
    limit, orange = over it, red = weak (proximity-only) anchor. A mis-anchored part shows
    up as a long or oddly directed line."""
    sys.path.insert(0, f"{W}/wb")
    import pcbgeom as G
    import boardview
    rules = json.load(open(f"{W}/run/state/place_rules.json"))
    b = G.load()
    pos = {}
    for fp, p in G.pads(b):
        pos[f"{fp.GetReference()}.{p.GetNumber()}"] = (G.mm(p.GetPosition().x), G.mm(p.GetPosition().y))
    status = {}
    k = 0
    for r in rules:  # pcbplace reports non-fixed rules in file order
        if r["type"] == "fixed":
            continue
        status[k] = cur["rules"][k]["ok"] if k < len(cur["rules"]) else True
        r["_i"] = k
        k += 1
    ov = []
    for r in rules:
        if r["type"] != "near" or r["a"] not in pos or r["b"] not in pos:
            continue
        col = [255, 40, 40, 235] if r.get("weak") else ([0, 230, 120, 220] if status.get(r["_i"], True) else [255, 160, 0, 235])
        ov.append({"type": "line", "pts": [pos[r["a"]], pos[r["b"]]], "color": col, "width": 3})
        ov.append({"type": "circle", "c": pos[r["b"]], "r": 0.25, "color": col, "width": 2})
    img = boardview.render(b, "both", 24, overlay=ov, zones=False)
    img.convert("RGB").save(f"{W}/run/out/place_anchors.png")
    return pos


if __name__ == "__main__":
    sys.exit(main())
