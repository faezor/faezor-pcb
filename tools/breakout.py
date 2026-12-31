#!/usr/bin/env python3
"""Differential-pair breakouts: a via pair right next to each end of a pair, joined to the two pins by short
parallel stubs, placed by exact copper geometry (run inside the KiCad image, before router.py --pairs).

  bin/kicad boards/<b> python3 /workspace/wb/breakout.py --spec /workspace/run/routes.yaml [--only GLOB..] [--gate]

Why: the grid router reserves a disk of via_pitch + via_d around a pair's layer change, which rarely fits between
fine-pitch pins, bottom-side parts and escapes, so pairs stayed on the crowded outer layers. With the via pairs
placed here the router only has to lay the coupled middle between them, on the inner (stripline) layers.

Per pair end: candidate via-pair centres on a 0.05 mm grid within --radius of the pin midpoint, the via axis
parallel to the N->P pin vector (so the stubs never cross), nearest first; a candidate is taken when both vias
(all copper layers, hole-to-hole) and both stubs (pin layer) keep the clearance to every other net's copper and
to each other, and the vias keep the board-edge clearance. Ends that are vias already are left alone; pairs whose
two ends are close on one layer (SoC fan-out -> AC caps) need no breakout. With --gate the result is DRC-checked
and pairs that add violations are taken out again (router.drc_gate).
"""
import argparse, fnmatch, math, os, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbnew  # noqa: E402
import yaml  # noqa: E402
import pcbgeom as G  # noqa: E402
import diffpair  # noqa: E402
import router  # noqa: E402

CU = ["F.Cu"] + [f"In{i}.Cu" for i in range(1, 9)] + ["B.Cu"]  # up to 10 layers (absent layers: nothing on them)
V = lambda x, y: pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y))  # noqa: E731


def seg_dist(p, a, b):
    ax, ay = b[0] - a[0], b[1] - a[1]
    L = ax * ax + ay * ay
    t = 0.0 if L == 0 else max(0.0, min(1.0, ((p[0] - a[0]) * ax + (p[1] - a[1]) * ay) / L))
    return math.dist(p, (a[0] + t * ax, a[1] + t * ay))


class Obstacles:
    """other nets' copper near a point, with per-layer shapes"""

    def __init__(self, board, nets, centre, radius, only=None):
        cx, cy = centre
        self.items = []
        box = (cx - radius, cy - radius, cx + radius, cy + radius)
        cand = [p for fp, p in G.pads(board)] + list(board.GetTracks())
        for it in cand:
            if (it.GetNetname() in nets and it.GetNetname()) or (only is not None and it.GetNetname() != only):
                continue
            bb = it.GetBoundingBox()
            if G.mm(bb.GetRight()) < box[0] or G.mm(bb.GetLeft()) > box[2] or G.mm(bb.GetBottom()) < box[1] or G.mm(bb.GetTop()) > box[3]:
                continue
            ls = [l for l in CU if it.IsOnLayer(G.LAYERS[l])]
            hole = None
            if it.GetClass() == "PCB_VIA":
                hole = (G.mm(it.GetPosition().x), G.mm(it.GetPosition().y), G.mm(it.GetDrill()) / 2)
            elif isinstance(it, pcbnew.PAD) and it.HasHole():
                hole = (G.mm(it.GetPosition().x), G.mm(it.GetPosition().y), G.mm(max(it.GetDrillSize().x, it.GetDrillSize().y)) / 2)
            self.items.append((it, ls, {l: it.GetEffectiveShape(G.LAYERS[l]) for l in ls}, hole))

    def hits(self, shape, layers, clr):
        c = pcbnew.FromMM(clr)
        for it, ls, sh, _ in self.items:
            for l in layers:
                if l in sh and sh[l].Collide(shape, c):
                    return True
        return False

    def hole_hit(self, x, y, r, gap):
        return any(h and math.dist((x, y), h[:2]) < r + h[2] + gap for _, _, _, h in self.items)


def inside(pt, ol):
    x, y, c = pt[0], pt[1], False
    for (x1, y1), (x2, y2) in zip(ol, ol[1:] + ol[:1]):
        if (y1 > y) != (y2 > y) and x < x1 + (y - y1) * (x2 - x1) / (y2 - y1):
            c = not c
    return c


def edge_ok(pts, outline, d):
    """points inside the outline and at least d from its edge"""
    return all(inside(q, outline[0]) and min(seg_dist(q, a, b) for ol in outline for a, b in zip(ol, ol[1:] + ol[:1])) >= d
               for q in pts)


def is_via_end(board, net, pt):
    return any(t.GetClass() == "PCB_VIA" and t.GetNetname() == net and
               math.dist((G.mm(t.GetPosition().x), G.mm(t.GetPosition().y)), pt[:2]) < 0.02 for t in board.GetTracks())


def plan(board, e, end, cfg, outline, radius, log, d=None, target=0.0, stubs=True, exits=()):
    """(stub_p, stub_n, via_p, via_n, layer, width) or None. d, target: travel direction end0 -> end1 and the side
    (sign of cross(d, P - N)) P has at the other end; via pairs with P on that side come first (no crossover)."""
    lay, m, ap, an = end
    pr = e["pair"]
    vd, drill = float(cfg["via"]["diameter"]), float(cfg["via"]["drill"])
    clr = float(cfg["clearance"]) + 0.01
    edge = float(cfg["edge_clearance"])
    h2h = 0.25  # hole to hole (KiCad default rule; JLC 0.2)
    w = (pr.get("neck") or {}).get("w") or pr["w"][lay]
    L = math.dist(ap[:2], an[:2]) or 1e-9
    u = ((ap[0] - an[0]) / L, (ap[1] - an[1]) / L)
    h = pr["via_pitch"] / 2
    obs = Obstacles(board, {e["net"], pr["n"]}, m, radius + 1.0)
    cop = {k: Obstacles(board, set(), m, radius + 1.0, only=k) for k in (e["net"], pr["n"])}  # the members' own copper
    # own pins: a P stub/via must clear the N pin and vice versa
    own = {}
    for fp, p in G.pads(board):
        if p.GetNetname() in (e["net"], pr["n"]):
            q = (G.mm(p.GetPosition().x), G.mm(p.GetPosition().y))
            if min(math.dist(q, ap[:2]), math.dist(q, an[:2])) < 0.05:
                own[p.GetNetname()] = p
    step, cands = 0.05, []
    k = int(radius / step)
    axes = [u, (-u[1], u[0]), (u[1], -u[0])]  # parallel to the pins, or across (P on either side)
    for i in range(-k, k + 1):
        for j in range(-k, k + 1):
            c = (m[0] + i * step, m[1] + j * step)
            if math.dist(c, m) > radius:
                continue
            for ai, ax in enumerate(axes):
                vp = (c[0] + h * ax[0], c[1] + h * ax[1])
                vn = (c[0] - h * ax[0], c[1] - h * ax[1])
                pol = 0.0
                if d and target:
                    sg = d[0] * (vp[1] - vn[1]) - d[1] * (vp[0] - vn[0])
                    pol = 5.0 if sg * target < 0 else 0.0
                cands.append((math.dist(ap[:2], vp) + math.dist(an[:2], vn) + 0.2 * (ai > 0) + pol, vp, vn))
    cands.sort()
    for _, vp, vn in cands:
        if min(math.dist(vp, ap[:2]), math.dist(vn, an[:2])) < vd / 2 + 0.05:
            continue  # not into the pin itself
        if not edge_ok((vp, vn), outline, edge + vd / 2):
            continue
        sp_mid = [((ap[0] + vp[0]) / 2, (ap[1] + vp[1]) / 2), ((an[0] + vn[0]) / 2, (an[1] + vn[1]) / 2)]
        if stubs and not edge_ok(sp_mid, outline, edge + w / 2):
            continue
        if obs.hole_hit(*vp, drill / 2, h2h) or obs.hole_hit(*vn, drill / 2, h2h):
            continue
        shp = {"vp": pcbnew.SHAPE_CIRCLE(V(*vp), pcbnew.FromMM(vd / 2)), "vn": pcbnew.SHAPE_CIRCLE(V(*vn), pcbnew.FromMM(vd / 2)),
               "sp": pcbnew.SHAPE_SEGMENT(V(*ap[:2]), V(*vp), pcbnew.FromMM(w)),
               "sn": pcbnew.SHAPE_SEGMENT(V(*an[:2]), V(*vn), pcbnew.FromMM(w))}
        if obs.hits(shp["vp"], CU, clr) or obs.hits(shp["vn"], CU, clr):
            continue
        c = pcbnew.FromMM(clr)
        if exits and any(min(math.dist(v, q) for q in exits) < vd / 2 + clr + 0.25 for v in (vp, vn)):
            continue  # keep other pairs' pin exits (and their first mm) open
        # a new via against the OTHER member's existing copper (its escape track), on every layer the via spans -
        # also for sites (run 22: an N via 0.2 mm under the P escape end, dropped by the DRC gate)
        if cop[pr["n"]].hits(shp["vp"], CU, clr) or cop[e["net"]].hits(shp["vn"], CU, clr):
            continue
        if not stubs:  # a site only: the members' fan-out to it is routed later
            if any(o.GetEffectiveShape(G.LAYERS[lay]).Collide(shp[k], c) for o in own.values() for k in ("vp", "vn")):
                continue
            return None, None, vp, vn, lay, w
        if obs.hits(shp["sp"], [lay], clr) or obs.hits(shp["sn"], [lay], clr):
            continue
        if shp["sp"].Collide(shp["sn"], c) or shp["sp"].Collide(shp["vn"], c) or shp["sn"].Collide(shp["vp"], c):
            continue
        if cop[pr["n"]].hits(shp["sp"], [lay], clr) or cop[e["net"]].hits(shp["sn"], [lay], clr):
            continue
        L_ = G.LAYERS[lay]
        if pr["n"] in own and (own[pr["n"]].GetEffectiveShape(L_).Collide(shp["sp"], c) or own[pr["n"]].GetEffectiveShape(L_).Collide(shp["vp"], c)):
            continue
        if e["net"] in own and (own[e["net"]].GetEffectiveShape(L_).Collide(shp["sn"], c) or own[e["net"]].GetEffectiveShape(L_).Collide(shp["vn"], c)):
            continue
        return (ap[:2], vp), (an[:2], vn), vp, vn, lay, w
    return None


def plan_single(board, a, lay, net, cfg, outline, radius, w=0.09):
    """(stub a, via xy, layer) for one attachment point (pin centre or escape end): the nearest via position with a
    straight stub, clear of everything else"""
    vd, drill = float(cfg["via"]["diameter"]), float(cfg["via"]["drill"])
    clr = float(cfg["clearance"]) + 0.01
    edge = float(cfg["edge_clearance"])
    obs = Obstacles(board, {net}, a, radius + 1.0)
    cop = Obstacles(board, set(), a, radius + 1.0, only=net)
    step, cands = 0.05, []
    k = int(radius / step)
    for i in range(-k, k + 1):
        for j in range(-k, k + 1):
            v = (a[0] + i * step, a[1] + j * step)
            if vd / 2 + 0.05 <= math.dist(v, a) <= radius:
                cands.append((math.dist(v, a), v))
    cands.sort()
    c = pcbnew.FromMM(clr)
    # straight stub, or a dog-leg: out of the ball field at 45 degrees between the neighbouring balls first
    bends = [None] + [(a[0] + dx, a[1] + dy) for dx in (-0.25, 0.25, 0.0) for dy in (-0.25, 0.25, 0.0)
                      if (dx, dy) != (0.0, 0.0)] + [(a[0] + dx, a[1] + dy) for dx in (-0.5, 0.5) for dy in (-0.25, 0.25)]
    for _, v in cands:
        if not edge_ok([v], outline, edge + vd / 2) or obs.hole_hit(*v, drill / 2, 0.25) or cop.hole_hit(*v, drill / 2, 0.25):
            continue
        sv = pcbnew.SHAPE_CIRCLE(V(*v), pcbnew.FromMM(vd / 2))
        if obs.hits(sv, CU, clr):
            continue
        for b in bends:
            pts = [a, v] if b is None else [a, b, v]
            if b is not None and math.dist(b, v) < 0.05:
                continue
            segs = [pcbnew.SHAPE_SEGMENT(V(*p0), V(*p1), pcbnew.FromMM(w)) for p0, p1 in zip(pts, pts[1:])]
            if not any(obs.hits(sg, [lay], clr) for sg in segs):
                return pts, v, lay
    return None


def singles(board, a, cfg, outline):
    """--singles REF..: a via breakout for every signal pin of those parts that is not connected yet"""
    import fnmatch
    spec = yaml.safe_load(open(a.spec))
    paired = {q for p in (spec.get("diffpairs") or {}).get("pairs") or [] for q in (p["p"], p["n"])}
    planes = {"GND", "VDD_SOC", "VDD_ARM", "VDDQ_DDR", "VDD2_DDR", "VDD_0V8", "VDD_1V8", "VDD_3V3"}
    plans, member = {}, {}
    def has_track(pad):
        n = pad.GetNetname()
        return any(t.GetClass() == "PCB_TRACK" and t.GetNetname() == n and
                   min(math.dist((G.mm(q.x), G.mm(q.y)), (G.mm(pad.GetPosition().x), G.mm(pad.GetPosition().y)))
                       for q in (t.GetStart(), t.GetEnd())) < 0.2 for t in board.GetTracks())
    order = sorted(G.pads(board), key=lambda fp_p: (fp_p[0].GetReference() not in a.singles, has_track(fp_p[1])
                                                    if fp_p[0].GetReference() in a.singles and fp_p[1].GetNetname() else True))
    for fp, pad in order:
        n = pad.GetNetname()
        if fp.GetReference() not in a.singles or not n or n in planes or n in paired:
            continue
        if a.only and not any(fnmatch.fnmatchcase(n, q) for q in a.only):
            continue
        grp = [g for g in router.islands(board, n) if any(it is pad or (isinstance(it, pcbnew.PAD) and
               it.GetParentFootprint().GetReference() == fp.GetReference() and it.GetNumber() == pad.GetNumber()) for it, _ in g)]
        if len(router.islands(board, n)) <= 1 or (grp and any(it.GetClass() == "PCB_VIA" for it, _ in grp[0])):
            continue  # connected, or broken out already
        # attach at the escape end if the pin has one (the track end farthest from the part), else at the pin
        c = (G.mm(fp.GetPosition().x), G.mm(fp.GetPosition().y))
        att, lay_ = (G.mm(pad.GetPosition().x), G.mm(pad.GetPosition().y)), next(l for l in CU if pad.IsOnLayer(G.LAYERS[l]))
        best = -1.0
        for it, _ in (grp[0] if grp else []):
            if it.GetClass() == "PCB_TRACK":
                for q in (it.GetStart(), it.GetEnd()):
                    qq = (G.mm(q.x), G.mm(q.y))
                    if math.dist(qq, c) > best and math.dist(qq, c) > math.dist(att, c):
                        best, att, lay_ = math.dist(qq, c), qq, it.GetLayerName()
        got = plan_single(board, att, lay_, n, cfg, outline, a.radius)
        if not got:
            print(f"  {fp.GetReference()}.{pad.GetNumber()} {n}: no room for a via within {a.radius} mm")
            continue
        pts, v, lay = got
        for p0, p1 in zip(pts, pts[1:]):
            router.add_track(board, board.FindNet(n), lay, 0.09, p0, p1, True)
        router.add_via(board, board.FindNet(n), v, cfg["via"]["diameter"], cfg["via"]["drill"], True)
        plans[n] = (n, lay, pts, v)
        member[n] = n

    def fn_of(n, lay, pts, v):
        def fn(b):
            for p0, p1 in zip(pts, pts[1:]):
                router.add_track(b, b.FindNet(n), lay, 0.09, p0, p1, True)
            router.add_via(b, b.FindNet(n), v, cfg["via"]["diameter"], cfg["via"]["drill"], True)
            return True
        return fn
    appliers = {n: fn_of(*p) for n, p in plans.items()}
    print(f"  {len(appliers)} single breakout(s) planned")
    if appliers and not a.dry_run:
        _, dropped = router.drc_gate(board, a.board, appliers, member, print, ignore=("track_dangling", "via_dangling"))
        print(f"BREAKOUT_OK ({len(appliers) - len(dropped)} single breakouts, dropped {len(dropped)})")
    return 0


def main():
    ap_ = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap_.add_argument("--board", default=router.BOARD)
    ap_.add_argument("--spec", default=router.SPEC)
    ap_.add_argument("--only", nargs="+", help="P nets (globs)")
    ap_.add_argument("--radius", type=float, default=3.0, help="search radius around the pin midpoint (mm)")
    ap_.add_argument("--short", type=float, default=diffpair.SHORT, help="no breakout for pairs whose ends are closer, same layer (mm)")
    ap_.add_argument("--sites", type=float, default=0.0, metavar="MM",
                    help="where no straight-stub breakout fits: place a via-pair site within MM (members fan out to it later)")
    ap_.add_argument("--singles", nargs="+", metavar="REF", help="via breakouts for the unconnected signal pins of these parts")
    ap_.add_argument("--gate", action="store_true")
    ap_.add_argument("--dry-run", action="store_true")
    a = ap_.parse_args()
    board = G.load(a.board)
    spec = yaml.safe_load(open(a.spec))
    router.LNAMES = list(spec.get("layers") or router.LNAMES)
    cfg = router.defaults(board, spec)
    outline = G.board_outline(board)
    if a.singles:
        return singles(board, a, cfg, outline)
    plans, member, failed = {}, {}, []
    exit_pts = {}  # every pair's pin attachments and 0.5 / 1.0 mm along their exit direction
    for e in diffpair.entries(spec, router.LNAMES):
        try:
            for _, _, apt, ant in diffpair.ends(board, e["net"], e["pair"]["n"], router.islands, router.LNAMES):
                for q in (apt, ant):
                    pts = [q[:2]]
                    if q[3]:
                        pts += [(q[0] + q[3][0] * t, q[1] + q[3][1] * t) for t in (0.5, 1.0)]
                    exit_pts.setdefault(e["net"], []).extend(pts)
        except ValueError:
            pass
    for e in diffpair.entries(spec, router.LNAMES):
        if a.only and not any(fnmatch.fnmatchcase(e["net"], q) for q in a.only):
            continue
        try:
            ends = diffpair.ends(board, e["net"], e["pair"]["n"], router.islands, router.LNAMES)
        except ValueError as err:
            print(f"  {e['net']}: {err}")
            continue
        (l0, m0, *_), (l1, m1, *_) = ends
        if diffpair.direct_ok(m0, m1, l0, l1):  # fan-out -> AC caps hop: lay it now, the breakouts must see it
            if diffpair.direct(board, e, ends, router.add_track, print):
                plans.setdefault(e["net"], (e, []))[1].append(("direct", ends))
                member[e["net"]] = member[e["pair"]["n"]] = e["net"]
            continue
        if l0 == l1 and math.dist(m0, m1) < a.short:
            print(f"  {e['net']}: ends {math.dist(m0, m1):.1f} mm apart on {l0} - no breakout (routed as members)")
            continue
        d = (m1[0] - m0[0], m1[1] - m0[1])
        pn = [(en[2][0] - en[3][0], en[2][1] - en[3][1]) for en in ends]  # P - N per end (pins or vias)
        for k, end in enumerate(ends):
            lay, m, apt, ant = end
            if is_via_end(board, e["net"], apt) and is_via_end(board, e["pair"]["n"], ant):
                continue
            o = pn[1 - k]
            got = plan(board, e, end, cfg, outline, a.radius, print, d, d[0] * o[1] - d[1] * o[0])
            if not got and a.sites:  # no straight-stub breakout: a via-pair site, the fan-out is routed later
                ex = [q for k2, q in exit_pts.items() if k2 != e["net"] for q in q]
                got = plan(board, e, end, cfg, outline, a.sites, print, d, d[0] * o[1] - d[1] * o[0], stubs=False, exits=ex)
            if got:
                pn[k] = (got[2][0] - got[3][0], got[2][1] - got[3][1])
                sg = d[0] * pn[k][1] - d[1] * pn[k][0]
                if sg * (d[0] * o[1] - d[1] * o[0]) < 0:
                    print(f"  {e['net']}: polarity still crosses at this end (no room for the matching orientation)")
            key = f"{e['net']}@{m[0]:.2f},{m[1]:.2f}"
            if not got:
                failed.append(key)
                print(f"  {key}: no room for a via pair within {a.radius} mm")
                continue
            sp, sn, vp, vn, lay, w = got
            print(f"  {key}: via pair at {vp[0]:.3f},{vp[1]:.3f} / {vn[0]:.3f},{vn[1]:.3f}, "
                  + (f"stubs {math.dist(*sp):.2f} / {math.dist(*sn):.2f} mm on {lay}" if sp else "site (fan-out routed later)"))
            plans.setdefault(e["net"], (e, []))[1].append(got)
            sp, sn, vp, vn, lay, w = got  # on the working board too: the next ends must see it
            if sp:
                router.add_track(board, board.FindNet(e["net"]), lay, w, *sp, True)
                router.add_track(board, board.FindNet(e["pair"]["n"]), lay, w, *sn, True)
            router.add_via(board, board.FindNet(e["net"]), vp, cfg["via"]["diameter"], cfg["via"]["drill"], True)
            router.add_via(board, board.FindNet(e["pair"]["n"]), vn, cfg["via"]["diameter"], cfg["via"]["drill"], True)
            member[e["net"]] = member[e["pair"]["n"]] = e["net"]

    def applier(e, gots):  # all ends of one pair
        def fn(b):
            np_, nn_ = b.FindNet(e["net"]), b.FindNet(e["pair"]["n"])
            for got in gots:
                if got[0] == "direct":
                    diffpair.direct(b, e, got[1], router.add_track, print)
                    continue
                sp, sn, vp, vn, lay, w = got
                if sp:
                    router.add_track(b, np_, lay, w, *sp, True)
                    router.add_track(b, nn_, lay, w, *sn, True)
                router.add_via(b, np_, vp, cfg["via"]["diameter"], cfg["via"]["drill"], True)
                router.add_via(b, nn_, vn, cfg["via"]["diameter"], cfg["via"]["drill"], True)
            return True
        return fn
    appliers = {k: applier(e, gots) for k, (e, gots) in plans.items()}
    if a.dry_run or not appliers:
        print(f"BREAKOUT_{'OK' if not failed else 'FAIL'} ({len(appliers)} placed, {len(failed)} without room, dry run)")
        return 0 if not failed else 1
    if a.gate:
        # several ends per pair: a violation names the net, so drop every end of that pair
        _, dropped = router.drc_gate(board, a.board, appliers, member, print,
                                     ignore=("track_dangling", "via_dangling"))
        failed += dropped
    else:
        pcbnew.SaveBoard(a.board, board)
    print(f"BREAKOUT_{'OK' if not failed else 'FAIL'} ({len(appliers) - len(failed)} placed, failed: {' '.join(failed) or '-'})")
    return 0 if not failed else 1


if __name__ == "__main__":
    sys.exit(main())
