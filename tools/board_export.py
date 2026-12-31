#!/usr/bin/env python3
"""Export a board's copper geometry as one JSON model for the pcbr router (no rasters: pcbr rasterises itself).

  $KPY tools/board_export.py <board.kicad_pcb> <out.json>

Everything in mm, board coordinates (y down). Layers are indices into "layers" (all copper layers, stack order).
  pads:   {ref, num, net, pos, layers, polys: [[layer idxs], poly], drill: [dx, dy] | null, side, plated,
           zone_conn: thermal | solid | none | tht_thermal | null (inherited from the zone),
           slot: [x1, y1, x2, y2, w] - only for an oval hole / a slot: its middle line and width on the board
           (drill is in the pad's own frame, before its rotation)}
  tracks: [net, layer, x1, y1, x2, y2, w]        (arcs are split into segments)
  vias:   [net, x, y, d, drill, l_top, l_bot]
  zones:  {net, layers, priority, name, keepout: {...} | null, outline: [poly], filled: {layer idx: [poly..]},
           clearance, min_width, islands: always | never | area, min_island_area (mm2), thermal_gap, spoke_width,
           pad_conn: thermal | solid | none | tht_thermal}
          solder-mask openings drawn as shapes come as keep-outs (tracks) on their outer layer, name "mask_opening"
  footprint / board copper graphics come as pads with num "" (net-tie bridges: net "", foreign to every net)
  fps:    {ref, value, pos, rot, side, crtyd: [x0, y0, x1, y1]}
  stackup: {thickness, dielectric: [mm between neighbouring copper layers] | []}
Polygons are fractured outlines ([[x, y], ...], holes merged), approximation error <= 0.005 mm, ERROR_OUTSIDE.
"""
import json, math, sys

import pcbnew

MAXERR = pcbnew.FromMM(0.005)
mm = pcbnew.ToMM


def outlines(sps, fracture=True):
    if fracture:
        try:
            sps.Fracture()
        except TypeError:
            sps.Fracture(pcbnew.SHAPE_POLY_SET.PM_FAST)
    out = []
    for i in range(sps.OutlineCount()):
        ol = sps.Outline(i)
        out.append([[round(mm(ol.CPoint(j).x), 5), round(mm(ol.CPoint(j).y), 5)] for j in range(ol.PointCount())])
    return out


def item_polys(item, lid):
    sps = pcbnew.SHAPE_POLY_SET()
    item.TransformShapeToPolygon(sps, lid, 0, MAXERR, pcbnew.ERROR_OUTSIDE)
    return outlines(sps)


def main():
    src, dst = sys.argv[1], sys.argv[2]
    b = pcbnew.LoadBoard(src)
    n = b.GetCopperLayerCount()
    names = ["F.Cu"] + [f"In{i}.Cu" for i in range(1, n - 1)] + ["B.Cu"]
    lids = [b.GetLayerID(x) for x in names]
    idx = {lid: i for i, lid in enumerate(lids)}
    ds = b.GetDesignSettings()
    rules = {"clearance": mm(ds.m_MinClearance), "edge_clearance": mm(ds.m_CopperEdgeClearance),
             "hole_to_hole": mm(ds.m_HoleToHoleMin), "hole_clearance": mm(ds.m_HoleClearance),
             "min_width": mm(ds.m_TrackMinWidth), "min_via_d": mm(ds.m_ViasMinSize),
             "min_drill": mm(ds.m_MinThroughDrill), "min_annular": mm(ds.m_ViasMinAnnularWidth)}
    try:
        nc = ds.m_NetSettings.GetDefaultNetclass()
        rules["netclass_clearance"] = mm(nc.GetClearance())
    except Exception:
        pass
    edge = pcbnew.SHAPE_POLY_SET()
    try:
        b.GetBoardPolygonOutlines(edge)
    except TypeError:  # KiCad 10
        b.GetBoardPolygonOutlines(edge, False)
    model = {"source": src, "kicad": pcbnew.Version(), "layers": names, "rules": rules,
             "outline": outlines(edge, fracture=False), "pads": [], "tracks": [], "vias": [], "zones": [], "fps": []}
    # board thickness and the dielectric between neighbouring copper layers (the thermal simulation; pcbr ignores it)
    stack = {"thickness": mm(ds.GetBoardThickness()), "dielectric": []}
    try:
        cur = None
        for it in ds.GetStackupDescriptor().GetList():
            if it.GetType() == pcbnew.BS_ITEM_TYPE_COPPER:
                if cur is not None:
                    stack["dielectric"].append(round(cur, 4))
                cur = 0.0
            elif it.GetType() == pcbnew.BS_ITEM_TYPE_DIELECTRIC and cur is not None:
                cur += sum(mm(it.GetThickness(k)) for k in range(it.GetSublayersCount()))
    except Exception:
        stack["dielectric"] = []
    if len(stack["dielectric"]) != len(names) - 1:
        stack["dielectric"] = []
    model["stackup"] = stack
    for fp in b.Footprints():
        side = "bottom" if fp.IsFlipped() else "top"
        cy = fp.GetCourtyard(pcbnew.B_CrtYd if side == "bottom" else pcbnew.F_CrtYd)
        bb = cy.BBox() if cy.OutlineCount() else fp.GetBoundingBox(False)
        pos = fp.GetPosition()
        model["fps"].append({"ref": fp.GetReference(), "value": fp.GetValue(), "pos": [mm(pos.x), mm(pos.y)],
                             "rot": fp.GetOrientationDegrees(), "side": side,
                             "crtyd": [mm(bb.GetLeft()), mm(bb.GetTop()), mm(bb.GetRight()), mm(bb.GetBottom())]})
        for p in fp.Pads():
            ls = [i for i, lid in enumerate(lids) if p.IsOnLayer(lid)]
            polys, seen = [], {}
            for i in ls:
                pl = item_polys(p, lids[i])
                key = json.dumps(pl)
                if key in seen:
                    polys[seen[key]][0].append(i)
                else:
                    seen[key] = len(polys)
                    polys.append([[i], pl])
            pp = p.GetPosition()
            drill = slot = None
            if p.HasHole():
                d = p.GetDrillSize()
                drill = [mm(d.x), mm(d.y)]
                if d.x != d.y:
                    # an oval hole / a slot: drill is in the pad's own frame - its middle line and width on the board
                    hs = p.GetEffectiveHoleShape()
                    sg = hs.GetSeg()
                    slot = [mm(sg.A.x), mm(sg.A.y), mm(sg.B.x), mm(sg.B.y), mm(hs.GetWidth())]
            model["pads"].append({"ref": fp.GetReference(), "num": p.GetNumber(), "net": p.GetNetname(),
                                  "pos": [mm(pp.x), mm(pp.y)], "layers": ls, "polys": polys, "drill": drill,
                                  "side": side, "plated": p.GetAttribute() != pcbnew.PAD_ATTRIB_NPTH,
                                  "zone_conn": _zone_conn(p, "GetLocalZoneConnection", "GetZoneConnection"),
                                  **({"slot": slot} if slot else {})})
        # copper graphics of a footprint (net-tie bridges, ...): fixed copper; net of the shape if it has one
        for g in fp.GraphicalItems():
            if g.GetClass() != "PCB_SHAPE":
                continue
            ls = [i for i, lid in enumerate(lids) if g.IsOnLayer(lid)]
            if ls:
                pp = g.GetPosition()
                model["pads"].append({"ref": fp.GetReference(), "num": "", "net": g.GetNetname() if hasattr(g, "GetNetname") else "",
                                      "pos": [mm(pp.x), mm(pp.y)], "layers": ls,
                                      "polys": [[[i], item_polys(g, lids[i])] for i in ls], "drill": None, "side": side})
    for g in b.GetDrawings():
        if g.GetClass() != "PCB_SHAPE":
            continue
        ls = [i for i, lid in enumerate(lids) if g.IsOnLayer(lid)]
        if ls:              # board-level copper graphics
            pp = g.GetPosition()
            model["pads"].append({"ref": "", "num": "", "net": g.GetNetname() if hasattr(g, "GetNetname") else "",
                                  "pos": [mm(pp.x), mm(pp.y)], "layers": ls,
                                  "polys": [[[i], item_polys(g, lids[i])] for i in ls], "drill": None, "side": "top"})
    # board-level solder-mask openings drawn as shapes: copper under an opening is exposed (a mask bridge with
    # anything of another net), so they are keep-outs for new tracks on the outer layer they expose and for new
    # vias. (A footprint's own mask shapes expose its own pads - routes must still reach those.)
    for g in b.GetDrawings():
        if g.GetClass() != "PCB_SHAPE" or g.GetLayer() not in (pcbnew.F_Mask, pcbnew.B_Mask):
            continue
        sps = pcbnew.SHAPE_POLY_SET()
        g.TransformShapeToPolygon(sps, g.GetLayer(), 0, MAXERR, pcbnew.ERROR_OUTSIDE)
        if not sps.OutlineCount():
            continue
        cu = 0 if g.GetLayer() == pcbnew.F_Mask else len(lids) - 1
        model["zones"].append({"net": "", "layers": [cu], "priority": 0, "name": "mask_opening",
                               "keepout": {"tracks": True, "vias": True, "pads": False, "pours": False, "fps": False,
                                           "mask_opening": True},
                               "outline": outlines(sps), "filled": {}, "clearance": None, "min_width": 0})
    for t in b.GetTracks():
        cls = t.GetClass()
        net = t.GetNetname()
        if cls == "PCB_VIA":
            v = pcbnew.Cast_to_PCB_VIA(t) if hasattr(pcbnew, "Cast_to_PCB_VIA") else t
            p = v.GetPosition()
            top, bot = v.TopLayer(), v.BottomLayer()
            model["vias"].append([net, mm(p.x), mm(p.y), mm(v.GetWidth(pcbnew.F_Cu)) if v.GetWidth.__doc__ and "aLayer" in v.GetWidth.__doc__ else mm(v.GetWidth()),
                                  mm(v.GetDrillValue()), idx.get(top, 0), idx.get(bot, n - 1)])
        elif cls == "PCB_ARC":
            a = t.Cast() if hasattr(t, "Cast") else t
            s, m, e = a.GetStart(), a.GetMid(), a.GetEnd()
            # three points -> polyline of chords (sagitta <= 0.002 mm)
            pts = _arc_points((mm(s.x), mm(s.y)), (mm(m.x), mm(m.y)), (mm(e.x), mm(e.y)))
            for (x1, y1), (x2, y2) in zip(pts, pts[1:]):
                model["tracks"].append([net, idx[t.GetLayer()], x1, y1, x2, y2, mm(t.GetWidth())])
        else:
            s, e = t.GetStart(), t.GetEnd()
            model["tracks"].append([net, idx[t.GetLayer()], mm(s.x), mm(s.y), mm(e.x), mm(e.y), mm(t.GetWidth())])
    # board zones and the footprints' own (rule areas inside a footprint: an IC's keep-out was routed through)
    fp_zones = [z for f in b.Footprints() for z in (f.Zones() if hasattr(f, "Zones") else [])]
    for z in list(b.Zones()) + fp_zones:
        zl = [i for i, lid in enumerate(lids) if z.IsOnLayer(lid)]
        ko = None
        if z.GetIsRuleArea():
            ko = {"tracks": z.GetDoNotAllowTracks(), "vias": z.GetDoNotAllowVias(), "pads": z.GetDoNotAllowPads(),
                  "pours": z.GetDoNotAllowZoneFills() if hasattr(z, "GetDoNotAllowZoneFills") else z.GetDoNotAllowCopperPour(),
                  "fps": z.GetDoNotAllowFootprints()}
        filled = {}
        if not z.GetIsRuleArea():
            for i in zl:
                if z.HasFilledPolysForLayer(lids[i]):
                    fp_ = z.GetFilledPolysList(lids[i])
                    filled[str(i)] = outlines(fp_.CloneDropTriangulation() if hasattr(fp_, "CloneDropTriangulation") else fp_)
        ol = z.Outline()
        model["zones"].append({"net": z.GetNetname(), "layers": zl, "priority": z.GetAssignedPriority(),
                               "name": z.GetZoneName(), "keepout": ko,
                               "outline": outlines(ol.CloneDropTriangulation() if hasattr(ol, "CloneDropTriangulation") else ol),
                               "filled": filled, "clearance": mm(z.GetLocalClearance() or 0) if hasattr(z, "GetLocalClearance") and not isinstance(z.GetLocalClearance(), type(None)) else None,
                               "min_width": mm(z.GetMinThickness()),
                               # what the zone filler needs (pcbr predicts the refill: fill.rs)
                               "islands": {0: "always", 1: "never", 2: "area"}.get(int(z.GetIslandRemovalMode()), "always"),
                               "min_island_area": mm(mm(z.GetMinIslandArea())),
                               "thermal_gap": mm(z.GetThermalReliefGap()), "spoke_width": mm(z.GetThermalReliefSpokeWidth()),
                               "pad_conn": _zone_conn(z, "GetPadConnection") or "thermal"})
    # KiCad lists a board's items by their random ids: the same board built again came in another order, and the router's
    # result for one seed depends on the order. Listed by what they are, a rebuilt board gives the same model.
    model["fps"].sort(key=lambda f: (f["ref"], f["side"], f["pos"], f["rot"]))
    model["pads"].sort(key=lambda p: (p["ref"], p["num"], p["net"], p["pos"], json.dumps(p["polys"])))
    model["tracks"].sort()
    model["vias"].sort()
    model["zones"].sort(key=lambda z: json.dumps(z, sort_keys=True))
    json.dump(model, open(dst, "w"), separators=(",", ":"))
    print(f"EXPORT_OK {len(model['pads'])} pads, {len(model['tracks'])} tracks, {len(model['vias'])} vias, "
          f"{len(model['zones'])} zones, {len(model['fps'])} footprints -> {dst}")


def _zone_conn(obj, *getters):
    """a pad's / zone's zone connection as thermal | solid | none | tht_thermal (None: inherited)"""
    for g in getters:
        if hasattr(obj, g):
            v = int(getattr(obj, g)())
            return {0: "none", 1: "thermal", 2: "solid", 3: "tht_thermal"}.get(v)
    return None


def _arc_points(s, m, e, sag=0.002):
    ax, ay = s; bx, by = m; cx, cy = e
    d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
    if abs(d) < 1e-12:
        return [s, e]
    ux = ((ax * ax + ay * ay) * (by - cy) + (bx * bx + by * by) * (cy - ay) + (cx * cx + cy * cy) * (ay - by)) / d
    uy = ((ax * ax + ay * ay) * (cx - bx) + (bx * bx + by * by) * (ax - cx) + (cx * cx + cy * cy) * (bx - ax)) / d
    r = math.hypot(ax - ux, ay - uy)
    a0, am, a1 = (math.atan2(p[1] - uy, p[0] - ux) for p in (s, m, e))
    # direction through the mid point
    def norm(a):
        while a < 0:
            a += 2 * math.pi
        return a
    sweep = norm(a1 - a0)
    if norm(am - a0) > sweep:
        sweep -= 2 * math.pi
    step = 2 * math.acos(max(-1.0, 1 - sag / r)) if r > sag else math.pi / 8
    k = max(1, int(math.ceil(abs(sweep) / max(step, 1e-3))))
    return [(ux + r * math.cos(a0 + sweep * i / k), uy + r * math.sin(a0 + sweep * i / k)) for i in range(k + 1)]


if __name__ == "__main__":
    main()
