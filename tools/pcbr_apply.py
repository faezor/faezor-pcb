#!/usr/bin/env python3
"""Apply a pcbr solution to a board: add the routed nets' tracks and vias (only nets marked routed, unless --all).

  $KPY tools/pcbr_apply.py <board.kicad_pcb> <solution.json> [<out.kicad_pcb>] [--all] [--only NET..]
"""
import argparse, json

import pcbnew

# a via's width on every copper layer: (layer, width) with PADSTACK.ALL_LAYERS (the 1-argument SetWidth asserts)
ALL_LAYERS = getattr(pcbnew.PADSTACK, "ALL_LAYERS", pcbnew.F_Cu)

MM = pcbnew.FromMM


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("board"); ap.add_argument("solution"); ap.add_argument("out", nargs="?")
    ap.add_argument("--all", action="store_true", help="also nets with conflicts / partly routed (debug views)")
    ap.add_argument("--only", nargs="+")
    ap.add_argument("--trim", action="store_true", help="remove dangling stub segments of the routed nets")
    ap.add_argument("--planes", nargs="*", default=[], help="nets never trimmed (the board's plane nets: routes.yaml planes)")
    a = ap.parse_args()
    b = pcbnew.LoadBoard(a.board)
    sol = json.load(open(a.solution))
    n = b.GetCopperLayerCount()
    names = ["F.Cu"] + [f"In{i}.Cu" for i in range(1, n - 1)] + ["B.Cu"]
    lids = [b.GetLayerID(x) for x in names]
    vd, vdr = sol["via"]["d"], sol["via"]["drill"]
    nt = nv = nn = 0
    for net in sol["nets"]:
        if not (net["routed"] or a.all) or (a.only and net["name"] not in a.only):
            continue
        ni = b.FindNet(net["name"])
        if ni is None:
            raise SystemExit(f"no net {net['name']}")
        nn += 1
        for l, x1, y1, x2, y2, w in net["segments"]:
            if (x1, y1) == (x2, y2):
                continue
            t = pcbnew.PCB_TRACK(b)
            t.SetStart(pcbnew.VECTOR2I(MM(x1), MM(y1))); t.SetEnd(pcbnew.VECTOR2I(MM(x2), MM(y2)))
            t.SetWidth(MM(w)); t.SetLayer(lids[l]); t.SetNet(ni)
            b.Add(t); nt += 1
        for x, y in net["vias"]:
            v = pcbnew.PCB_VIA(b)
            v.SetPosition(pcbnew.VECTOR2I(MM(x), MM(y)))
            v.SetWidth(ALL_LAYERS, MM(vd)); v.SetDrill(MM(vdr)); v.SetNet(ni)
            v.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
            b.Add(v); nv += 1
        # vias of the other types (blind / buried / micro): their own size and copper layers
        for x, y, t in net.get("tvias", []):
            vt = sol["via_types"][t]
            v = pcbnew.PCB_VIA(b)
            v.SetPosition(pcbnew.VECTOR2I(MM(x), MM(y)))
            v.SetViaType(via_kind(vt["top"], vt["bottom"], len(lids)))
            v.SetLayerPair(lids[vt["top"]], lids[vt["bottom"]])
            v.SetWidth(ALL_LAYERS, MM(vt["d"])); v.SetDrill(MM(vt["drill"])); v.SetNet(ni)
            b.Add(v); nv += 1
    planes = set(a.planes or [])
    # fixed copper pcbr found dangling after its predicted refill (plane nets' stubs and vias) or left unused by the
    # route (an escape via the net did not take): dropped by geometry. Looked up before the trim, which must not count
    # copper that goes as a contact - the stub to a dropped via would stay and dangle
    drops = dropped(b, sol, names, lids)
    dead = trim_dangling(b, {n["name"] for n in sol["nets"] if n["routed"] and n["name"] not in planes},
                         gone=set(drops)) if a.trim else []
    trimmed = len(dead)
    dead += drops
    pcbnew.SaveBoard(a.out or a.board, b)
    if dead:  # delete on the file text: pcbnew's Remove() leaves the board in a broken state (SWIG)
        import re, sys
        sys.path.insert(0, __import__("os").path.dirname(__file__))
        import pcbedit
        path = a.out or a.board
        txt = open(path).read()
        want = set(dead)
        txt, _n = pcbedit.strip(txt, lambda node: any(u in want for u in re.findall(r'\(uuid "([^"]+)"\)', node)))
        open(path, "w").write(txt)
    print(f"APPLY_OK {nn} nets, {nt} tracks, {nv} vias, {trimmed} dangling stub segments trimmed, {len(drops)} dangling fixed items "
          f"dropped -> {a.out or a.board}")
    # a solution the clock or the search budget shaped is not the router's own result: say so where the flow reads it
    if sol.get("time_limit_cuts"):
        print(f"APPLY_WARN TIME_LIMIT_CUT {sol['time_limit_cuts']} negotiation(s) of this solution were ended by the board's "
              f"pcbr time_limit_s, not by the router (max_iters / stall rule): open nets may only need the time")
    if sol.get("rrr_cuts"):
        print(f"APPLY_WARN RRR_CUT {sol['rrr_cuts']} rip-up/reroute step(s) of this solution were ended by the board's pcbr "
              f"rrr_s before every open net had its try (the log's RRR BUDGET lines name them): open nets may only need the time")
    if sol.get("budget_ends"):
        print(f"APPLY_WARN BUDGET_ENDS {sol['budget_ends']} searches ended on max_expand: a 'no path' among them is not proven")


def via_kind(top, bottom, ncu):
    """KiCad's via type for copper layers top..bottom: micro (neighbouring layers, one of them outer), blind (one outer
    layer), buried (inner only); KiCad 9 has one blind/buried type"""
    outer = top == 0 or bottom == ncu - 1
    if bottom - top == 1 and outer and hasattr(pcbnew, "VIATYPE_MICROVIA"):
        return pcbnew.VIATYPE_MICROVIA
    if hasattr(pcbnew, "VIATYPE_BLIND") and hasattr(pcbnew, "VIATYPE_BURIED"):
        return pcbnew.VIATYPE_BLIND if outer else pcbnew.VIATYPE_BURIED
    return pcbnew.VIATYPE_BLIND_BURIED


def dropped(b, sol, names, lids):
    """UUIDs of the fixed tracks / vias the solution lists in drop_tracks / drop_vias (net, layer, ends / position)"""
    tol = 1e-3
    want_t = [(t[0], t[1], t[2], t[3], t[4], t[5]) for t in sol.get("drop_tracks", [])]
    want_v = [(v[0], v[1], v[2]) for v in sol.get("drop_vias", [])]
    if not want_t and not want_v:
        return []
    mm = pcbnew.ToMM
    out = []
    for t in b.GetTracks():
        net = t.GetNetname()
        if t.GetClass() == "PCB_VIA":
            p = t.GetPosition()
            if any(n == net and abs(mm(p.x) - x) < tol and abs(mm(p.y) - y) < tol for n, x, y in want_v):
                out.append(t.m_Uuid.AsString())
        elif t.GetClass() == "PCB_TRACK" and t.GetLayer() in lids:
            l = lids.index(t.GetLayer())
            s_, e = t.GetStart(), t.GetEnd()
            ends = (mm(s_.x), mm(s_.y), mm(e.x), mm(e.y))
            for n, wl, x1, y1, x2, y2 in want_t:
                if n == net and wl == l and (
                        all(abs(u - v) < tol for u, v in zip(ends, (x1, y1, x2, y2)))
                        or all(abs(u - v) < tol for u, v in zip(ends, (x2, y2, x1, y1)))):
                    out.append(t.m_Uuid.AsString())
                    break
    return out


def trim_dangling(b, nets, gone=()):
    """the unused part of a reference design's escape stub past where the route attached: a track end that touches none of the
    net's other copper is pulled back to the farthest point where other copper touches the segment (SetEnd - no
    deletion), or the segment is dropped when nothing touches it; repeated until nothing changes. Returns the UUIDs
    to delete (on the file text: pcbnew's Remove() leaves broken bindings behind). gone: UUIDs of tracks / vias the
    caller deletes anyway - they are no contact for a stub"""
    import math
    by = {}
    for t in b.GetTracks():
        if t.m_Uuid.AsString() in gone:
            continue
        by.setdefault(t.GetNetname(), []).append(t)
    pads = {}
    for fp in b.Footprints():
        for p in fp.Pads():
            pads.setdefault(p.GetNetname(), []).append(p)
    zones = {}
    for z in b.Zones():
        if not z.GetIsRuleArea():
            zones.setdefault(z.GetNetname(), []).append(z)
    removed = []
    for net in nets:
        if net not in by:
            continue
        items = list(by[net])
        for _ in range(200):
            tracks = [t for t in items if t.GetClass() in ("PCB_TRACK", "PCB_ARC")]
            vias = [t for t in items if t.GetClass() == "PCB_VIA"]
            changed = False
            for t in tracks:
                lay = t.GetLayer()
                for ei, end in enumerate((t.GetStart(), t.GetEnd())):
                    probe = pcbnew.SHAPE_CIRCLE(end, max(1, t.GetWidth() // 4))
                    others = [o for o in tracks if o is not t and o.GetLayer() == lay]
                    hit = any(o.GetEffectiveShape(lay).Collide(probe, 0) for o in others) \
                        or any(v.GetEffectiveShape(lay).Collide(probe, 0) for v in vias) \
                        or any(p.IsOnLayer(lay) and p.GetEffectiveShape(lay).Collide(probe, 0) for p in pads.get(net, [])) \
                        or any(z.IsOnLayer(lay) and z.HitTestFilledArea(lay, end) for z in zones.get(net, []))
                    if hit:
                        continue
                    # contacts along the segment: other tracks' ends / vias / pads touching it
                    a, e = (t.GetEnd(), t.GetStart()) if ei == 0 else (t.GetStart(), t.GetEnd())  # a: kept end
                    ax, ay, ex, ey = a.x, a.y, e.x, e.y
                    L2 = float((ex - ax) ** 2 + (ey - ay) ** 2) or 1.0
                    best = None
                    pts = [q for o in others for q in (o.GetStart(), o.GetEnd())] + [v.GetPosition() for v in vias]
                    for q in pts:
                        tt = ((q.x - ax) * (ex - ax) + (q.y - ay) * (ey - ay)) / L2
                        if tt <= 0.0 or tt >= 1.0:
                            continue
                        px, py = ax + tt * (ex - ax), ay + tt * (ey - ay)
                        if math.hypot(q.x - px, q.y - py) <= t.GetWidth() / 2:
                            best = tt if best is None else max(best, tt)
                    if t.GetClass() == "PCB_TRACK" and best is not None and best * math.sqrt(L2) < pcbnew.FromMM(0.02):
                        # pulled back to (almost) its kept end: a sliver KiCad would flag - dropped
                        items.remove(t)
                        removed.append(t.m_Uuid.AsString())
                    elif t.GetClass() == "PCB_TRACK" and best is not None:
                        nq = pcbnew.VECTOR2I(int(ax + best * (ex - ax)), int(ay + best * (ey - ay)))
                        if ei == 0:
                            t.SetStart(nq)
                        else:
                            t.SetEnd(nq)
                    elif best is None:
                        # nothing along it either: a dead stub (one from a pad included - its other end joins nothing,
                        # so the pad keeps whatever else connects it)
                        items.remove(t)
                        removed.append(t.m_Uuid.AsString())
                    else:
                        continue
                    changed = True
                    break
                if changed:
                    break
            if not changed:
                break
    return removed


if __name__ == "__main__":
    main()
