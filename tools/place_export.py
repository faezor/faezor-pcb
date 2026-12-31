#!/usr/bin/env python3
"""Export placement geometry for pcbplace (run inside the KiCad image).

  bin/kicad boards/x python3 /workspace/wb/place_export.py [--board PATH] [--out run/state/place_problem.json]

Per footprint: position, current orientation, side, and for each of the eight
45-degree orientations (current + 0/45/.../315; the even ones are the right
angles) the pad offsets and courtyard box relative to the footprint anchor, as
KiCad itself computes them. So the Rust side never needs KiCad's rotation /
mirroring conventions. At 45 degrees the box is the bounding box of the turned
courtyard: never smaller than the part (pcbplace --rot-step 90: right angles only).
Pads: offset, bounding box half sizes (hw, hh) and, for a pad turned by an odd angle,
the radius r of its inscribed circle - what `near` rules with `edge` measure (pcbgeom.pad_box).
"""
import argparse, json, math, os, sys
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbnew  # noqa: E402
import pcbgeom as G  # noqa: E402


PAD_MARGIN = 0.15  # half of the copper gap two abutting boxes guarantee between pads


def courtyard_box(fp):
    """World-space bbox: union of the courtyard graphics and every pad + PAD_MARGIN.
    Some imported footprints draw the courtyard around the body only, with pads
    sticking out, so the courtyard alone cannot keep pads of neighbours apart."""
    xs, ys = [], []
    for g in fp.GraphicalItems():
        # by layer id: GetLayerName() is the board's user name ("Top Overlay" on an Altium import)
        if g.GetLayer() in (pcbnew.F_CrtYd, pcbnew.B_CrtYd):
            bb = g.GetBoundingBox()
            xs += [G.mm(bb.GetLeft()), G.mm(bb.GetRight())]
            ys += [G.mm(bb.GetTop()), G.mm(bb.GetBottom())]
    if not xs:
        # no courtyard (common in Altium imports): the body outline on silk / fab - a large can or connector body
        # reaches beyond its pads. NOT the footprint bounding box: it includes the import's assembly drawings on
        # User layers, far bigger than the part (imported footprints, docs/placement.md)
        for g in fp.GraphicalItems():
            if g.GetClass() == "PCB_SHAPE" and g.GetLayer() in (pcbnew.F_SilkS, pcbnew.B_SilkS, pcbnew.F_Fab, pcbnew.B_Fab):
                bb = g.GetBoundingBox()
                xs += [G.mm(bb.GetLeft()), G.mm(bb.GetRight())]
                ys += [G.mm(bb.GetTop()), G.mm(bb.GetBottom())]
    for p in fp.Pads():
        bb = p.GetBoundingBox()
        xs += [G.mm(bb.GetLeft()) - PAD_MARGIN, G.mm(bb.GetRight()) + PAD_MARGIN]
        ys += [G.mm(bb.GetTop()) - PAD_MARGIN, G.mm(bb.GetBottom()) + PAD_MARGIN]
    return min(xs), min(ys), max(xs), max(ys)


def export(board_path):
    b = G.load(board_path)
    zone_nets = {z.GetNetname() for z in b.Zones() if not z.GetIsRuleArea() and z.GetNetname()}
    ds = b.GetDesignSettings()
    parts = []
    for fp in b.Footprints():
        ref = fp.GetReference()
        x0, y0 = G.mm(fp.GetPosition().x), G.mm(fp.GetPosition().y)
        rot0 = fp.GetOrientationDegrees()
        th = any(p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH) for p in fp.Pads())
        side = "both" if th else ("B" if fp.GetLayer() == pcbnew.B_Cu else "F")
        variants = []
        for k in range(8):
            fp.SetOrientationDegrees(rot0 + 45 * k)
            cx0, cy0, cx1, cy1 = courtyard_box(fp)
            pads = []
            for p in fp.Pads():
                pb = p.GetBoundingBox()
                pad = {"num": p.GetNumber(), "net": p.GetNetname(),
                       "dx": round(G.mm(p.GetPosition().x) - x0, 4), "dy": round(G.mm(p.GetPosition().y) - y0, 4),
                       "hw": round(G.mm(pb.GetWidth()) / 2, 4), "hh": round(G.mm(pb.GetHeight()) / 2, 4)}
                r = G.pad_box(p)[4]
                if r:  # turned by an odd angle: edge distances use the inscribed circle (pcbgeom.pad_box)
                    pad["r"] = round(r, 4)
                pads.append(pad)
            variants.append({"rot": (rot0 + 45 * k) % 360, "pads": pads,
                             "crt": [round(cx0 - x0, 4), round(cy0 - y0, 4), round(cx1 - x0, 4), round(cy1 - y0, 4)]})
        fp.SetOrientationDegrees(rot0)
        netted = any(p.GetNetname() for p in fp.Pads())
        part = {"ref": ref, "fpid": fp.GetFPIDAsString(), "x": round(x0, 4), "y": round(y0, 4),
                "side": side, "locked": bool(fp.IsLocked()), "mechanical": not netted, "variants": variants}
        hole = G.mounting_hole(fp)
        if hole:
            # the screw head's keep-out on both sides as the courtyard (a square around the circle): the placer keeps
            # every part out of it, and derive_rules fixes the hole where it is
            hx, hy, r = hole["x"] - x0, hole["y"] - y0, hole["r"]
            for v in variants:
                v["crt"] = [round(hx - r, 4), round(hy - r, 4), round(hx + r, 4), round(hy + r, 4)]
            part["side"] = "both"
            part["hole"] = {k: hole[k] for k in ("drill", "r", "screw")}
        parts.append(part)
    parts += locked_copper_obstacles(b)
    outline = G.board_outline(b)
    return {"outline": outline[0] if outline else [], "edge_clearance": G.mm(ds.m_CopperEdgeClearance),
            "zone_nets": sorted(zone_nets), "parts": parts}


def locked_copper_obstacles(b, cell=1.0):
    """Locked copper on the outer layers (a fixed power cell's pours and tracks, a kept BGA fan-out) as fixed
    obstacles ("_CU_<side>_<n>", mechanical, no pads): a part placed on it would sit on foreign copper. Rasterised in
    `cell` mm cells, runs of cells merged into rectangles; vias block both sides."""
    import math
    occ = {"F": set(), "B": set()}

    def mark(side, x0, y0, x1, y1):
        for i in range(int(math.floor(x0 / cell)), int(math.floor(x1 / cell)) + 1):
            for j in range(int(math.floor(y0 / cell)), int(math.floor(y1 / cell)) + 1):
                occ[side].add((i, j))
    for t in b.GetTracks():
        if not t.IsLocked():
            continue
        bb = t.GetBoundingBox()
        box = (G.mm(bb.GetLeft()), G.mm(bb.GetTop()), G.mm(bb.GetRight()), G.mm(bb.GetBottom()))
        if t.GetClass() == "PCB_VIA":
            mark("F", *box)
            mark("B", *box)
        elif t.GetLayer() == pcbnew.F_Cu:
            mark("F", *box)
        elif t.GetLayer() == pcbnew.B_Cu:
            mark("B", *box)
    for z in b.Zones():
        if z.GetIsRuleArea() or not z.IsLocked():
            continue
        for side, lay in (("F", pcbnew.F_Cu), ("B", pcbnew.B_Cu)):
            if not z.IsOnLayer(lay):
                continue
            o = z.Outline()
            for i in range(o.OutlineCount()):
                ol = o.Outline(i)
                pts = [(G.mm(ol.CPoint(k).x), G.mm(ol.CPoint(k).y)) for k in range(ol.PointCount())]
                xs, ys = [p[0] for p in pts], [p[1] for p in pts]
                for ii in range(int(math.floor(min(xs) / cell)), int(math.floor(max(xs) / cell)) + 1):
                    for jj in range(int(math.floor(min(ys) / cell)), int(math.floor(max(ys) / cell)) + 1):
                        cx, cy = (ii + 0.5) * cell, (jj + 0.5) * cell
                        if o.Contains(pcbnew.VECTOR2I(pcbnew.FromMM(cx), pcbnew.FromMM(cy))):
                            occ[side].add((ii, jj))
    out = []
    for side, cells in occ.items():
        rows = {}
        for i, j in cells:
            rows.setdefault(j, []).append(i)
        for j, xs in rows.items():
            xs.sort()
            start = prev = xs[0]
            for x in xs[1:] + [None]:
                if x is not None and x == prev + 1:
                    prev = x
                    continue
                x0, x1, y0, y1 = start * cell, (prev + 1) * cell, j * cell, (j + 1) * cell
                cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
                v = {"rot": 0, "pads": [], "crt": [x0 - cx, y0 - cy, x1 - cx, y1 - cy]}
                out.append({"ref": f"_CU_{side}_{len(out)}", "fpid": "", "x": cx, "y": cy, "side": side,
                            "locked": True, "mechanical": True, "obstacle": True, "variants": [dict(v) for _ in range(8)]})
                if x is not None:
                    start = prev = x
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=WS + "/project/board.kicad_pcb")
    ap.add_argument("--out", default=WS + "/run/state/place_problem.json")
    a = ap.parse_args()
    d = export(a.board)
    json.dump(d, open(a.out, "w"))
    print(f"exported {len(d['parts'])} footprints -> {a.out}")


if __name__ == "__main__":
    main()
