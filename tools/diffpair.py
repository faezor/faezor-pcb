"""Differential pairs for tools/router.py (Rust engine).

A pair is routed as ONE fat net: its centreline carries width 2*w + gap (the widest over its layers), and a layer
change reserves a disk of via_pitch + via_d (the two vias side by side). The P and N copper that already exists
(pads, fan-out stubs) is labelled with the fat net's code, so the centreline may run over it. Each end of the pair
becomes one small virtual island at the midpoint of the P and N attachment points.

After the search the centreline is offset by +-(w + gap)/2 per layer into the P and N tracks, a via pair is placed
across the path at every layer change, and short fan stubs join the offsets to the real P/N attachment points.
Returns per-pair lengths so the caller can report intra-pair skew.

Spec (routes.yaml):
  diffpairs:
    classes:
      pcie85: {gap: 0.11, via_pitch: 0.5, max_skew: 0.1, width: {F.Cu: 0.1, In2.Cu: 0.09, In5.Cu: 0.09, B.Cu: 0.1}}
    pairs:
      - {p: CM_PCIE_RX_P, n: CM_PCIE_RX_N, class: pcie85, layers: [F.Cu, In5.Cu, B.Cu]}
"""
import math

import pcbnew
import pcbgeom as G


def entries(spec, lnames):
    dp = spec.get("diffpairs") or {}
    cls = dp.get("classes") or {}
    out = []
    for p in dp.get("pairs") or []:
        c = dict(cls[p["class"]], **{k: v for k, v in p.items() if k not in ("p", "n", "class")})
        layers = c.get("layers", lnames)
        wl = {l: float(c["width"][l] if isinstance(c["width"], dict) else c["width"]) for l in layers}
        gl = {l: float(c["gap"][l] if isinstance(c["gap"], dict) else c["gap"]) for l in layers}
        nk = c.get("neck")
        out.append({"net": p["p"], "lock": True, "layers": layers,
                    "neck_width": 2 * nk["w"] + nk["gap"] if nk else 0.0, "neck_len": nk["len"] if nk else 0.0,
                    # + margin: offset corners and the via-pair joints reach a little past the plain 2w + gap
                    "width": max(2 * wl[l] + gl[l] for l in layers) + 2 * float(c.get("margin", 0.03)),
                    "pair": {"n": p["n"], "w": wl, "gap": gl, "via_pitch": float(c.get("via_pitch", 0.5)),
                             "max_skew": float(c.get("max_skew", 0.1)), "class": p["class"], "neck": nk,
                             "after": p.get("after")}})
    return out


def _points(group, lnames):
    """candidate attachment points of an island: track ends, pad centres, via centres -> (x, y, layer, dir, reach)
    dir: outward direction (track: along its end, pad: away from its footprint centre, via: None); reach: how far
    the copper extends from the point along dir (half width / pad extent / via radius)"""
    pts = []
    for it, ls in group:
        cl = it.GetClass()
        if cl == "PCB_TRACK":
            a, b = (G.mm(it.GetStart().x), G.mm(it.GetStart().y)), (G.mm(it.GetEnd().x), G.mm(it.GetEnd().y))
            for q, o in ((a, b), (b, a)):
                L = math.dist(q, o) or 1e-9
                pts.append((q[0], q[1], it.GetLayerName(), ((q[0] - o[0]) / L, (q[1] - o[1]) / L), G.mm(it.GetWidth()) / 2))
        elif cl == "PCB_VIA":  # through via: reachable on every layer
            pts.append((G.mm(it.GetPosition().x), G.mm(it.GetPosition().y), "*", None, G.mm(it.GetWidth(pcbnew.F_Cu)) / 2))
        else:  # pad
            lay = next((l for l in lnames if l in ls), None)
            if lay:
                c = (G.mm(it.GetPosition().x), G.mm(it.GetPosition().y))
                f = it.GetParentFootprint().GetPosition()
                v = (c[0] - G.mm(f.x), c[1] - G.mm(f.y))
                L = math.hypot(*v) or 1e-9
                d = (v[0] / L, v[1] / L)
                bb = it.GetBoundingBox()
                hw, hh = G.mm(bb.GetWidth()) / 2, G.mm(bb.GetHeight()) / 2
                pts.append((c[0], c[1], lay, d, abs(d[0]) * hw + abs(d[1]) * hh))
    return pts


def port(end, other, fat, clr, extra=0.05, free=None):
    """Where the fat centreline attaches: just clear of both members' copper, in front of the pins (away from
    the part) or beside a via pair (the side facing the other end), so the coupled middle never runs over
    either member's pins or vias. The member breakouts port -> pin are routed as ordinary nets.
    free(x, y, layer) -> bool: when given, the nearest free spot along the preferred directions is taken."""
    lay, m, ap, an = end
    to = (other[0] - m[0], other[1] - m[1])
    if ap[3] is None or an[3] is None:  # via pair: perpendicular to the via axis
        L = math.dist(ap[:2], an[:2]) or 1e-9
        ax = ((ap[0] - an[0]) / L, (ap[1] - an[1]) / L)
        nrm = (-ax[1], ax[0])
        d = nrm if nrm[0] * to[0] + nrm[1] * to[1] >= 0 else (-nrm[0], -nrm[1])
        dirs = [d, (-d[0], -d[1])]
    else:
        d = (ap[3][0] + an[3][0], ap[3][1] + an[3][1])
        L = math.hypot(*d) or 1e-9
        d = (d[0] / L, d[1] / L)
        dirs = [d]
    reach = max(ap[4], an[4])
    r0 = reach + clr + fat / 2 + extra
    if free is None:
        return (m[0] + d[0] * r0, m[1] + d[1] * r0)
    for r in [r0 + 0.05 * k for k in range(30)]:  # further out, then turned by up to 90 degrees
        for dd in dirs:
            for ang in (0, 20, -20, 45, -45, 70, -70, 90, -90):
                c, s_ = math.cos(math.radians(ang)), math.sin(math.radians(ang))
                q = (m[0] + (dd[0] * c - dd[1] * s_) * r, m[1] + (dd[0] * s_ + dd[1] * c) * r)
                if free(q[0], q[1], lay):
                    return q
    return (m[0] + d[0] * r0, m[1] + d[1] * r0)


def _ends2(groups):
    """a member's two ends: a via-only island (a breakout site, tools/breakout.py --sites) stands in for the pin
    island nearest to it (the fan-out pin -> site is routed with the members)"""
    if len(groups) <= 2:
        return groups
    sites = [g for g in groups if all(q[2] == "*" for q in g)]
    pins = [g for g in groups if g not in sites]
    for st in sites:
        if len(pins) + len(sites) <= 2 or not pins:
            break
        near = min(pins, key=lambda g: min(math.dist(a[:2], b[:2]) for a in g for b in st))
        pins.remove(near)
    return pins + sites


def ends(board, p, n, islands_fn, lnames):
    """[(layer, (mx, my), aP, aN)] for the two ends of the pair (P/N islands matched by proximity). An end that is
    broken out already (a via on both members, tools/breakout.py) attaches at the vias, layer "*" (any)."""
    gp = _ends2([_points(g, lnames) for g in islands_fn(board, p)])
    gn = _ends2([_points(g, lnames) for g in islands_fn(board, n)])
    if len(gp) != 2 or len(gn) != 2:
        raise ValueError(f"pair {p}/{n}: expected 2 islands per net, got {len(gp)}/{len(gn)}")
    dist = lambda A, B: min(math.dist(a[:2], b[:2]) for a in A for b in B)  # noqa: E731
    match = [(0, 0), (1, 1)] if dist(gp[0], gn[0]) + dist(gp[1], gn[1]) <= dist(gp[0], gn[1]) + dist(gp[1], gn[0]) \
        else [(0, 1), (1, 0)]
    out = []
    for k, (i, j) in enumerate(match):
        oi, oj = match[1 - k]
        other = gp[oi] + gn[oj]
        tx, ty = sum(q[0] for q in other) / len(other), sum(q[1] for q in other) / len(other)
        vp = [q for q in gp[i] if q[2] == "*"]
        vn = [q for q in gn[j] if q[2] == "*"]
        cp, cn = (vp, vn) if vp and vn else (gp[i], gn[j])
        ap = min(cp, key=lambda q: math.hypot(q[0] - tx, q[1] - ty))
        an = min(cn, key=lambda q: math.hypot(q[0] - tx, q[1] - ty))
        out.append((ap[2] if ap[2] == "*" or an[2] != "*" else an[2], ((ap[0] + an[0]) / 2, (ap[1] + an[1]) / 2), ap, an))
    return out


def offset(pts, d):
    """polyline offset by d to the left (mitre joins; the router only makes 0/45/90 degree bends)"""
    def nrm(a, b):
        L = math.dist(a, b) or 1e-9
        return (-(b[1] - a[1]) / L, (b[0] - a[0]) / L)
    ns = [nrm(a, b) for a, b in zip(pts, pts[1:])]
    out = [(pts[0][0] + d * ns[0][0], pts[0][1] + d * ns[0][1])]
    for i in range(1, len(pts) - 1):
        n1, n2 = ns[i - 1], ns[i]
        k = 1 + n1[0] * n2[0] + n1[1] * n2[1]
        m = ((n1[0] + n2[0]) / k, (n1[1] + n2[1]) / k) if k > 1e-6 else n1
        out.append((pts[i][0] + d * m[0], pts[i][1] + d * m[1]))
    out.append((pts[-1][0] + d * ns[-1][0], pts[-1][1] + d * ns[-1][1]))
    return out


def emit(board, e, sol_net, xy, lnames, add_track, add_via, via_d, via_drill, end_info, log):
    """Turn the fat centreline into P/N tracks and via pairs. Returns (len_p, len_n) in mm."""
    pr = e["pair"]
    netp, netn = board.FindNet(e["net"]), board.FindNet(pr["n"])
    paths = sol_net.get("paths") or []
    if len(paths) != 1 or len(paths[0]) < 2:  # one connection between the two end islands, in order
        log(f"  {e['net']}/{pr['n']}: expected one ordered centreline, got {len(paths)} - not emitted")
        return None
    (l0, m0, ap0, an0), (l1, m1, ap1, an1) = end_info
    pts = [(lnames[l], *xy(x, y)) for l, x, y in paths[0]]
    a_, b_ = pts[0][1:], pts[-1][1:]
    if min(math.dist(a_, m0) + math.dist(b_, m1), math.dist(a_, m1) + math.dist(b_, m0)) > 0.3:
        log(f"  {e['net']}/{pr['n']}: centreline does not reach both ends - not emitted")
        return None
    # split into layer runs (a via sits where consecutive points share x/y but not the layer)
    runs, cur = [], [pts[0]]
    for q in pts[1:]:
        if q[0] != cur[-1][0]:
            runs.append(cur)
            cur = [q]
        else:
            cur.append(q)
    runs.append(cur)
    # a via pair needs room: every run between two layer changes at least one via pair long
    short = [ri for ri in range(1, len(runs) - 1)
             if sum(math.dist(a[1:], b[1:]) for a, b in zip(runs[ri], runs[ri][1:])) < via_d + pr["via_pitch"]]
    if short:
        log(f"  {e['net']}/{pr['n']}: {len(short)} layer hop(s) shorter than a via pair - not emitted")
        return None
    first = runs[0][0][1:]
    if math.dist(first, m0) > math.dist(first, m1):  # centreline starts at the far end: swap end info
        (l0, m0, ap0, an0), (l1, m1, ap1, an1) = (l1, m1, ap1, an1), (l0, m0, ap0, an0)

    def unit(a, b):
        d = math.dist(a, b) or 1e-9
        return ((b[0] - a[0]) / d, (b[1] - a[1]) / d)

    def left(u):
        return (-u[1], u[0])

    def cross(u, v):
        return u[0] * v[1] - u[1] * v[0]
    # Only the coupled middle is laid here: the centreline is trimmed back from both end islands and the P/N
    # breakouts to the pads are routed afterwards as ordinary (DRC-checked) connections. So no stubs drawn blind
    # across a 0.4 mm pad row, and no crossover geometry outside the space the router reserved.
    trim = float(pr.get("trim", 0.0))  # the ends are ports clear of the pins already (port())
    runs = [[r[0][0], [q[1:] for q in r]] for r in runs]
    for k, rev in ((0, False), (len(runs) - 1, True)):
        cl = runs[k][1][::-1] if rev else runs[k][1]
        L = sum(math.dist(a, b) for a, b in zip(cl, cl[1:]))
        t = min(trim, 0.4 * L) if len(runs) > 1 else min(trim, 0.3 * L)
        while len(cl) >= 2 and t > 1e-9:
            d = math.dist(cl[0], cl[1])
            if d <= t:
                cl = cl[1:]; t -= d
            else:
                u = unit(cl[0], cl[1]); cl = [(cl[0][0] + u[0] * t, cl[0][1] + u[1] * t)] + cl[1:]; t = 0
        runs[k][1] = cl[::-1] if rev else cl
    c0 = runs[0][1]
    u0 = unit(c0[0], c0[1]) if len(c0) > 1 else unit(m0, m1)
    s = 1.0 if cross(u0, (ap0[0] - m0[0], ap0[1] - m0[1])) > 0 else -1.0  # P on the side of its start pad
    neck = pr.get("neck")  # {"w", "gap", "len"}: tighter geometry near both ends (BGA/QFN breakout)

    def in_neck(q):
        return bool(neck) and min(math.dist(q, m0), math.dist(q, m1)) < neck["len"]

    def geom(lay, q):
        return (neck["w"], neck["gap"]) if in_neck(q) else (pr["w"][lay], pr["gap"][lay])

    def densify(cl, step=0.2):
        out = [cl[0]]
        for a, b in zip(cl, cl[1:]):
            k = max(1, math.ceil(math.dist(a, b) / step))
            out += [(a[0] + (b[0] - a[0]) * i / k, a[1] + (b[1] - a[1]) * i / k) for i in range(1, k + 1)]
        return out
    tracks = {"p": [], "n": []}  # per side: [(layer, [(x, y), ...], [width per segment])]
    vias = []
    prev_via = None  # (pos_p, pos_n)
    for ri, (lay, cl) in enumerate(runs):
        # no near-duplicate centreline points: their offsets make slivers where P and N come too close
        k_ = [cl[0]] if cl else []
        for q in cl[1:]:
            if math.dist(q, k_[-1]) > 0.05:
                k_.append(q)
        if len(cl) > 1 and len(k_) > 1 and math.dist(k_[-1], cl[-1]) > 1e-6:
            k_[-1] = cl[-1]  # keep the true end point (via / port)
        elif len(cl) > 1 and len(k_) == 1:
            k_.append(cl[-1])
        cl = k_
        cl = densify(cl) if len(cl) >= 2 else cl
        for side, sg in (("p", s), ("n", -s)):
            if len(cl) >= 2:
                op = offset_var(cl, [sg * sum(geom(lay, q)) / 2 for q in cl])
                # a segment with either end in the neck is neck-wide: the neck -> normal transition starts at the neck's
                # spacing, a full-width segment there came 0.08 mm from its partner (run 22, CM_PCIE_CLK on F.Cu)
                ws = [neck["w"] if in_neck(a) or in_neck(b) else pr["w"][lay] for a, b in zip(cl, cl[1:])]
            else:
                op, ws = [], []
            if ri > 0:
                op = [prev_via[0] if side == "p" else prev_via[1]] + op
                ws = [geom(lay, cl[0])[0]] + ws
            tracks[side].append([lay, op, ws, sg])
        if ri < len(runs) - 1:  # via pair across the path at the layer change
            v = cl[-1]
            nxt = runs[ri + 1][1]
            uin = unit(cl[-2], cl[-1]) if len(cl) > 1 else unit(v, nxt[1] if len(nxt) > 1 else m1)
            uout = unit(nxt[0], nxt[1]) if len(nxt) > 1 else uin
            um = unit((0, 0), (uin[0] + uout[0], uin[1] + uout[1])) if abs(uin[0] + uout[0]) + abs(uin[1] + uout[1]) > 1e-6 else uin
            nl = left(um)
            h = pr["via_pitch"] / 2
            vp = (v[0] + s * h * nl[0], v[1] + s * h * nl[1])
            vn = (v[0] - s * h * nl[0], v[1] - s * h * nl[1])
            for side, pos in (("p", vp), ("n", vn)):
                tracks[side][-1][1].append(pos)
                tracks[side][-1][2].append(tracks[side][-1][2][-1] if tracks[side][-1][2] else pr["w"][lay])
            vias.append((vp, vn))
            prev_via = (vp, vn)
    # at a via pair each member leaves its offset line only where the line is clear of the via point, then goes
    # straight to its own via (on its own side): no offset corner brushing the partner's via
    R = pr["via_pitch"] / 2 + 0.1
    vpts = [((a[0] + b[0]) / 2, (a[1] + b[1]) / 2) for a, b in vias]
    for side in ("p", "n"):
        for t in tracks[side]:
            op, ws = t[1], t[2]
            keep = [i for i, q in enumerate(op) if i in (0, len(op) - 1) or all(math.dist(q, v) >= R for v in vpts)
                    or not any(math.dist(op[0], v) < 0.3 or math.dist(op[-1], v) < 0.3 for v in vpts)]
            if len(keep) < len(op):
                t[1] = [op[i] for i in keep]
                t[2] = [ws[min(i, len(ws) - 1)] for i in keep[1:]] if ws else []
    for vp, vn in vias:
        add_via(board, netp, vp, via_d, via_drill, True)
        add_via(board, netn, vn, via_d, via_drill, True)
    for side, net in (("p", netp), ("n", netn)):
        for lay, op, ws, _ in tracks[side]:
            pts = [op[0]] if op else []
            wl = []
            for q, w in zip(op[1:], ws):  # merge sub-10 um steps into the next segment
                if math.dist(pts[-1], q) < 0.03:
                    continue
                pts.append(q); wl.append(w)
            for (a, b), w in zip(zip(pts, pts[1:]), wl):
                add_track(board, net, lay, w, a, b, True)

    def tlen(side):
        return sum(math.dist(a, b) for _, op, _, _ in tracks[side] for a, b in zip(op, op[1:]))
    return tlen("p"), tlen("n")


def offset_var(pts, ds):
    """offset with a per-vertex distance (neck/normal transitions become short slanted segments)"""
    def nrm(a, b):
        L = math.dist(a, b) or 1e-9
        return (-(b[1] - a[1]) / L, (b[0] - a[0]) / L)
    ns = [nrm(a, b) for a, b in zip(pts, pts[1:])]
    out = []
    for i, q in enumerate(pts):
        if i == 0:
            m = ns[0]
        elif i == len(pts) - 1:
            m = ns[-1]
        else:
            n1, n2 = ns[i - 1], ns[i]
            k = 1 + n1[0] * n2[0] + n1[1] * n2[1]
            m = ((n1[0] + n2[0]) / k, (n1[1] + n2[1]) / k) if k > 1e-6 else n1
        out.append((q[0] + ds[i] * m[0], q[1] + ds[i] * m[1]))
    return out


def add_bumps(member, delta, pr, log, name, hmax=0.3):
    """Lengthen one member by `delta` mm with trapezoid bumps (45-degree legs; height h adds 0.828*h) spread over
    its straight runs (never the end stubs), bulging away from the partner. Edits `member` in place."""
    runs = []
    for ti, (lay, op, ws, _) in enumerate(member):
        cur = None
        for si in range(len(op) - 1):
            if (ti == 0 and si == 0) or (ti == len(member) - 1 and si == len(op) - 2):
                cur = None
                continue
            L = math.dist(op[si], op[si + 1])
            if L < 1e-6:
                continue
            u = ((op[si + 1][0] - op[si][0]) / L, (op[si + 1][1] - op[si][1]) / L)
            if cur and abs(cur[4][0] * u[1] - cur[4][1] * u[0]) < 1e-6 and cur[4][0] * u[0] + cur[4][1] * u[1] > 0 \
                    and cur[3] == si:
                cur[0] += L
                cur[3] = si + 1
            else:
                cur = [L, ti, si, si + 1, u]
                runs.append(cur)
    h = min(hmax, delta / 0.828)
    nb = max(1, math.ceil(delta / (0.828 * h) - 1e-9))
    h = delta / (0.828 * nb)
    top = max(2 * h, 0.2)
    gap = max(2 * h, 0.2)
    pitch = 2 * h + top + gap
    alloc, left_ = [], nb
    for r in sorted(runs, key=lambda r: -r[0]):
        k = min(left_, int((r[0] - 0.2) // pitch))
        if k > 0:
            alloc.append((r, k))
            left_ -= k
        if not left_:
            break
    if left_:
        log(f"  {name}: skew {delta:.3f} mm needs {nb} bump(s) of {h:.3f} mm, room for {nb - left_}")
        if not alloc:
            return False
    for (L, ti, s0, s1, u), k in sorted(alloc, key=lambda a: (-a[0][1], -a[0][2])):  # back to front: indices stay valid
        lay, op, ws, outward = member[ti]  # bulge to the member's own side: away from the partner
        a, b = op[s0], op[s1]
        w = ws[s0]
        o = (-u[1] * outward, u[0] * outward)
        x = (L - k * pitch) / 2 + gap / 2
        pts = [a]
        for _ in range(k):
            p1 = (a[0] + u[0] * x, a[1] + u[1] * x)
            p2 = (p1[0] + h * (u[0] + o[0]), p1[1] + h * (u[1] + o[1]))
            p3 = (p2[0] + top * u[0], p2[1] + top * u[1])
            p4 = (p3[0] + h * (u[0] - o[0]), p3[1] + h * (u[1] - o[1]))
            pts += [p1, p2, p3, p4]
            x += pitch
        pts.append(b)
        member[ti] = [lay, op[:s0] + pts + op[s1 + 1:], ws[:s0] + [w] * (len(pts) - 1) + ws[s1:], outward]
    return not left_

SHORT = 6.0  # pair hops on one layer shorter than this are routed as two ordinary nets (uncoupled)


def direct_ok(m0, m1, l0, l1, near=0.0):
    # off: the straight fan-out -> AC cap hop was drawn blind and crossed itself once the caps moved; short hops are
    # routed with the members (router.py --members), which checks clearance
    return math.dist(m0, m1) < near and l0 == l1


def direct(board, e, end_info, add_track, log, near=2.0, lead=0.3):
    """Pairs whose ends are closer than `near` mm (SoC fan-out -> AC caps just below it): no search, each member
    goes `lead` mm straight on from its attachment point, then straight onto its far attachment point.
    Returns (len_p, len_n) of the whole nets, or None if the ends are not that close."""
    (l0, m0, ap0, an0), (l1, m1, ap1, an1) = end_info
    if math.dist(m0, m1) >= near or l0 != l1:
        return None
    pr = e["pair"]
    w = (pr.get("neck") or {}).get("w", pr["w"][l0])
    u = ((m1[0] - m0[0]) / math.dist(m0, m1), (m1[1] - m0[1]) / math.dist(m0, m1))
    lens = []
    for net, a, b in ((e["net"], ap0, ap1), (pr["n"], an0, an1)):
        nb = board.FindNet(net)
        k = (a[0] + lead * u[0], a[1] + lead * u[1])
        pre = sum(G.mm((t.GetEnd() - t.GetStart()).EuclideanNorm()) for t in board.GetTracks()
                  if t.GetClass() == "PCB_TRACK" and t.GetNetname() == net)
        add_track(board, nb, l0, w, a[:2], k, True)
        add_track(board, nb, l0, w, k, b[:2], True)
        lens.append(pre + lead + math.dist(k, b[:2]))
    return lens[0], lens[1]
