#!/usr/bin/env python3
"""Declarative pre-router: routes.yaml -> copper, replayable on every rebuild.

Replaces hand-typed segment coordinates in build scripts. Two kinds of entry:

  routes:
    # 1. search: grid A* on both layers with clearance-inflated obstacles,
    #    vias allowed, result snapped to 45-degree segments.
    - {net: MISO, from: U1.1, to: J1.4, width: 0.2, layers: [B.Cu, F.Cu], lock: true}
    - {net: SCLK}                           # connect every island of the net
    # 2. fixed: exact copper captured from a hand-finished board
    - {net: CS, lock: true, segments: [[B.Cu, 0.2, x1, y1, x2, y2], ...], vias: [[x, y, 0.45, 0.25]]}

  grid: 0.05          # mm search resolution
  clearance: null     # mm; default = board default netclass clearance
  via: {diameter: null, drill: null, cost: 1.0}   # cost in mm of extra length per via
  prefer: {B.Cu: 1.0, F.Cu: 1.0}                  # per-layer length multiplier

Run inside the KiCad image, after placement and before Freerouting (which
keeps locked copper):
  bin/kicad boards/x python3 /workspace/wb/router.py                 # apply run/routes.yaml
  bin/kicad boards/x python3 /workspace/wb/router.py --capture CS MISO   # write fixed entries
  bin/kicad boards/x python3 /workspace/wb/router.py --only MISO --png /workspace/run/out/r.png
"""
import argparse, fnmatch, heapq, json, math, os, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np  # noqa: E402
import pcbnew  # noqa: E402
import yaml  # noqa: E402
from PIL import Image, ImageDraw  # noqa: E402
import pcbgeom as G  # noqa: E402
import diffpair  # noqa: E402

BOARD = os.path.join(G.WS, "project", "board.kicad_pcb")
SPEC = os.path.join(G.WS, "run", "routes.yaml")
LNAMES = ["F.Cu", "B.Cu"]
DIRS = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)]


# ---------------------------------------------------------------- rasterising
class Raster:
    def __init__(self, board, res, bbox=None):
        self.b = board
        x0, y0, x1, y1 = bbox or G.bbox(board)
        self.x0, self.y0, self.res = x0, y0, res
        self.W = int(math.ceil((x1 - x0) / res)) + 1
        self.H = int(math.ceil((y1 - y0) / res)) + 1

    def ij(self, x, y):
        return int(round((x - self.x0) / self.res)), int(round((y - self.y0) / self.res))

    def xy(self, i, j):
        return self.x0 + i * self.res, self.y0 + j * self.res

    def blank(self, fill=0):
        return Image.new("1", (self.W, self.H), fill)

    def pts(self, poly):
        return [((x - self.x0) / self.res, (y - self.y0) / self.res) for x, y in poly]

    def fill_polys(self, img, polys, val=1):
        d = ImageDraw.Draw(img)
        for p in polys:
            if len(p) >= 3:
                d.polygon(self.pts(p), fill=val, outline=val)

    @staticmethod
    def arr(img):
        return np.array(img, dtype=bool)


def items_of(board):
    """(item, net, layers) for every copper object."""
    out = []
    for fp, p in G.pads(board):
        out.append((p, p.GetNetname(), [l for l in LNAMES if p.IsOnLayer(G.LAYERS[l])]))
    for t in board.GetTracks():
        ls = LNAMES if t.GetClass() == "PCB_VIA" else [l for l in LNAMES if t.IsOnLayer(G.LAYERS[l])]
        out.append((t, t.GetNetname(), ls))
    return out


def build_masks(r, board, net, halo_track, halo_via, edge_clear):
    """Blocked-cell masks for a track centreline and a via centre, per layer."""
    tmask = {l: r.blank() for l in LNAMES}
    vmask = {l: r.blank() for l in LNAMES}
    own = {l: r.blank() for l in LNAMES}
    for it, n, ls in items_of(board):
        for l in ls:
            lid = G.LAYERS[l]
            if n == net and n:
                r.fill_polys(own[l], G.item_polys(it, lid))
                continue
            r.fill_polys(tmask[l], G.item_polys(it, lid, halo_track))
            r.fill_polys(vmask[l], G.item_polys(it, lid, halo_via))
        if isinstance(it, pcbnew.PAD) and it.HasHole() and n != net:
            hx, hy = G.mm(it.GetPosition().x), G.mm(it.GetPosition().y)
            hr = G.mm(max(it.GetDrillSize().x, it.GetDrillSize().y)) / 2
            for l in LNAMES:
                for m, h in ((tmask, halo_track), (vmask, halo_via)):
                    ImageDraw.Draw(m[l]).ellipse(_circle(r, hx, hy, hr + h), fill=1)
    for z in board.Zones():
        if not z.GetIsRuleArea():
            continue
        for l in LNAMES:
            if z.IsOnLayer(G.LAYERS[l]):
                ol = G.sps_outlines(z.Outline().CloneDropTriangulation() if hasattr(z.Outline(), "CloneDropTriangulation") else z.Outline())
                if z.GetDoNotAllowTracks():
                    r.fill_polys(tmask[l], ol)
                if z.GetDoNotAllowVias():
                    r.fill_polys(vmask[l], ol)
    # outside the board or within edge clearance
    inside = r.blank()
    outline = G.board_outline(board)
    r.fill_polys(inside, outline)
    d = ImageDraw.Draw(inside)
    for ol in outline:
        pts = r.pts(ol + ol[:1])
        for w, key in ((edge_clear + halo_track, "t"),):
            d.line(pts, fill=0, width=max(1, int(2 * w / r.res)))
    inside_v = inside.copy()
    ImageDraw.Draw(inside_v).line(r.pts(outline[0] + outline[0][:1]), fill=0,
                                  width=max(1, int(2 * (edge_clear + halo_via) / r.res)))
    ins, insv = r.arr(inside), r.arr(inside_v)
    T = np.stack([~ins | r.arr(tmask[l]) for l in LNAMES])
    V = np.stack([~insv | r.arr(vmask[l]) for l in LNAMES]).any(axis=0)
    O = np.stack([r.arr(own[l]) for l in LNAMES])
    T &= ~O  # own-net copper is always enterable
    return T, V, O


def _circle_poly(x, y, rad, n=12):
    return [(x + rad * math.cos(2 * math.pi * k / n), y + rad * math.sin(2 * math.pi * k / n)) for k in range(n)]


def _circle(r, x, y, rad):
    (i, j), k = r.ij(x, y), rad / r.res
    return [i - k, j - k, i + k, j + k]


# ---------------------------------------------------------------- islands
class NetIndex:
    """pads and tracks by net of one board while it does not change (the export of route_rs): islands() and _holes()
    otherwise walk the whole board once per net - 30 of the 40 s of a whole-board export"""
    def __init__(self, board):
        self.board, self.pads, self.tracks = board, {}, {}
        self.n = len(board.Tracks())  # Tracks(): the container (GetTracks() copies it into a list)
        for fp, p in G.pads(board):
            self.pads.setdefault(p.GetNetname(), []).append(p)
        for t in board.GetTracks():
            self.tracks.setdefault(t.GetNetname(), []).append(t)


_IDX = None  # the active NetIndex (route_rs sets it for its export only)


def _indexed(board):
    return _IDX is not None and _IDX.board is board and _IDX.n == len(board.Tracks())


def _net_pads(board, net):
    if _indexed(board):
        return _IDX.pads.get(net, [])
    return [p for fp, p in G.pads(board) if p.GetNetname() == net]


def _net_tracks(board, net):
    if _indexed(board):
        return _IDX.tracks.get(net, [])
    return [t for t in board.GetTracks() if t.GetNetname() == net]


def islands(board, net):
    """Union-find the net's copper into connected islands: [[items...], ...]. Connectivity counts on every copper
    layer (a 4-layer pass must see a net joined through In3/In4 copper of a 6-layer pass as routed); the items keep
    only their routing layers (what gets rasterised)."""
    ALL_CU = G.copper_layers(board)
    its = []
    for p in _net_pads(board, net):
        its.append((p, [l for l in ALL_CU if p.IsOnLayer(G.LAYERS[l])]))
    for t in _net_tracks(board, net):
        its.append((t, ALL_CU if t.GetClass() == "PCB_VIA" else [l for l in ALL_CU if t.IsOnLayer(G.LAYERS[l])]))
    parent = list(range(len(its)))

    def find(a):
        while parent[a] != a:
            parent[a] = parent[parent[a]]; a = parent[a]
        return a
    for i in range(len(its)):
        for j in range(i + 1, len(its)):
            common = set(its[i][1]) & set(its[j][1])
            for l in common:
                lid = G.LAYERS[l]
                if its[i][0].GetEffectiveShape(lid).Collide(its[j][0].GetEffectiveShape(lid), 0):
                    parent[find(i)] = find(j); break
    groups = {}
    for i in range(len(its)):
        groups.setdefault(find(i), []).append((its[i][0], [l for l in its[i][1] if l in LNAMES]))
    return list(groups.values())


def stitch_groups(board, net, loose_pads):
    """Plane-net pads that reach no plane: [plane-connected copper (vias, TH pads) of the net] + one island per
    loose pad (the pad and whatever touches it), so the search joins each pad to the nearest plane access."""
    its = [(it, n, ls) for it, n, ls in items_of(board) if n == net]
    conn = [(it, ls) for it, n, ls in its if it.GetClass() == "PCB_VIA" or (isinstance(it, pcbnew.PAD) and it.HasHole())]
    out = []
    for pad in loose_pads:
        grp, todo = [], [pad]
        seen = {id(pad)}
        while todo:
            a = todo.pop()
            ls_a = [l for l in LNAMES if a.IsOnLayer(G.LAYERS[l])] if a.GetClass() != "PCB_VIA" else LNAMES
            grp.append((a, ls_a))
            bb = a.GetBoundingBox()
            for it, n, ls in its:
                if id(it) in seen or not bb.Intersects(it.GetBoundingBox()):
                    continue
                if any(it.GetEffectiveShape(G.LAYERS[l]).Collide(a.GetEffectiveShape(G.LAYERS[l]), 0)
                       for l in set(ls) & set(ls_a)):
                    seen.add(id(it)); todo.append(it)
        if not any(it.GetClass() == "PCB_VIA" for it, _ in grp):
            out.append(grp)
    return [conn] + out if out and conn else []


def island_cells(r, group):
    img = {l: r.blank() for l in LNAMES}
    for it, ls in group:
        for l in ls:
            r.fill_polys(img[l], G.item_polys(it, G.LAYERS[l]))
    return np.stack([r.arr(img[l]) for l in LNAMES])


def item_label(it):
    if isinstance(it, pcbnew.PAD):
        return f"{it.GetParentFootprint().GetReference()}.{it.GetNumber()}"
    return it.GetClass()


# ---------------------------------------------------------------- search
def astar(T, V, src, dst, window, via_cost_cells, prefer, P=None, PV=None):
    """Multi-source/multi-target A* on (layer, j, i). src/dst: bool arrays [2,H,W].
    P [2,H,W] / PV [H,W]: optional soft congestion cost added on entering a cell / placing a via."""
    (i0, j0, i1, j1) = window
    Tw, Vw = T[:, j0:j1, i0:i1], V[j0:j1, i0:i1]
    Pw = P[:, j0:j1, i0:i1] if P is not None else None
    PVw = PV[j0:j1, i0:i1] if PV is not None else None
    S, D = src[:, j0:j1, i0:i1], dst[:, j0:j1, i0:i1]
    L, H, W = Tw.shape
    dy, dx = np.nonzero(D.any(axis=0))
    if not len(dx):
        return None
    tx0, tx1, ty0, ty1 = dx.min(), dx.max(), dy.min(), dy.max()

    def h(i, j):
        ddx = max(tx0 - i, 0, i - tx1); ddy = max(ty0 - j, 0, j - ty1)
        return max(ddx, ddy) + (math.sqrt(2) - 1) * min(ddx, ddy)
    g = np.full((L, H, W), np.inf, dtype=np.float32)
    came = {}
    pq = []
    for l, j, i in zip(*np.nonzero(S)):
        g[l, j, i] = 0
        heapq.heappush(pq, (h(i, j), 0.0, int(l), int(j), int(i)))
    cost = [prefer.get(n, 1.0) for n in LNAMES]
    expanded = 0
    while pq:
        f, gc, l, j, i = heapq.heappop(pq)
        if gc > g[l, j, i]:
            continue
        expanded += 1
        if D[l, j, i]:
            path = [(l, j, i)]
            while (l, j, i) in came:
                l, j, i = came[(l, j, i)]
                path.append((l, j, i))
            path.reverse()
            return [(int(pl), int(pj + j0), int(pi + i0)) for pl, pj, pi in path], expanded
        for ddx, ddy in DIRS:
            ni, nj = i + ddx, j + ddy
            if not (0 <= ni < W and 0 <= nj < H) or Tw[l, nj, ni]:
                continue
            ng = gc + cost[l] * (1.41421356 if ddx and ddy else 1.0)
            if Pw is not None:
                ng += Pw[l, nj, ni]
            if ng < g[l, nj, ni]:
                g[l, nj, ni] = ng; came[(l, nj, ni)] = (l, j, i)
                heapq.heappush(pq, (ng + h(ni, nj) * 1.0001, ng, l, nj, ni))
        if not Vw[j, i]:
            ol = 1 - l
            if not Tw[ol, j, i]:
                ng = gc + via_cost_cells + (PVw[j, i] if PVw is not None else 0.0)
                if ng < g[ol, j, i]:
                    g[ol, j, i] = ng; came[(ol, j, i)] = (l, j, i)
                    heapq.heappush(pq, (ng + h(i, j), ng, ol, j, i))
    return None


def los(T, l, a, b):
    """Octilinear line of sight between grid points a=(j,i), b on layer l."""
    (j0, i0), (j1, i1) = a, b
    dj, di = j1 - j0, i1 - i0
    if not (dj == 0 or di == 0 or abs(dj) == abs(di)):
        return False
    n = max(abs(dj), abs(di))
    sj, si = (dj > 0) - (dj < 0), (di > 0) - (di < 0)
    return not any(T[l, j0 + k * sj, i0 + k * si] for k in range(n + 1))


def simplify(T, path):
    """Split at layer changes, then greedy farthest octilinear line of sight."""
    runs, cur = [], [path[0]]
    for p in path[1:]:
        if p[0] != cur[-1][0]:
            runs.append(cur); cur = [p]
        else:
            cur.append(p)
    runs.append(cur)
    out = []
    for run in runs:
        l = run[0][0]
        pts = [(p[1], p[2]) for p in run]
        k, keep = 0, [pts[0]]
        while k < len(pts) - 1:
            nxt = k + 1
            for m in range(len(pts) - 1, k, -1):
                if los(T, l, pts[k], pts[m]):
                    nxt = m; break
            keep.append(pts[nxt]); k = nxt
        # merge collinear
        merged = [keep[0]]
        for q in keep[1:]:
            if len(merged) >= 2:
                (a, b), (c, d) = merged[-2], merged[-1]
                if (c - a) * (q[1] - b) == (d - b) * (q[0] - a):
                    merged[-1] = q; continue
            merged.append(q)
        out.append((l, merged))
    return out


# ---------------------------------------------------------------- copper
def add_track(board, net, layer, w, a, b, lock):
    t = pcbnew.PCB_TRACK(board)
    t.SetStart(pcbnew.VECTOR2I(pcbnew.FromMM(a[0]), pcbnew.FromMM(a[1])))
    t.SetEnd(pcbnew.VECTOR2I(pcbnew.FromMM(b[0]), pcbnew.FromMM(b[1])))
    t.SetWidth(pcbnew.FromMM(w)); t.SetLayer(G.LAYERS[layer]); t.SetNet(net); t.SetLocked(lock)
    board.Add(t)


def add_via(board, net, xy, d, drill, lock):
    v = pcbnew.PCB_VIA(board)
    v.SetPosition(pcbnew.VECTOR2I(pcbnew.FromMM(xy[0]), pcbnew.FromMM(xy[1])))
    # (layer, width): PADSTACK.ALL_LAYERS sets every copper layer of a normal via; the 1-argument form printed a
    # "SetWidth called without a layer argument" assert per via under KiCad 9
    v.SetWidth(getattr(pcbnew.PADSTACK, "ALL_LAYERS", pcbnew.F_Cu), pcbnew.FromMM(d))
    v.SetDrill(pcbnew.FromMM(drill)); v.SetNet(net); v.SetLocked(lock)
    board.Add(v)


def pad_group(board, spec):
    ref, num = spec.split(".", 1)
    fp, p = G.find_pad(board, ref, num)
    return p


def route_search(board, e, cfg, log):
    netname = e["net"]
    net = board.FindNet(netname)
    if net is None:
        raise KeyError(f"no net {netname}")
    res = float(e.get("grid", cfg["grid"]))
    w = float(e.get("width", cfg["width"]))
    clr = float(e.get("clearance", cfg["clearance"]))
    vd, vdr = float(cfg["via"]["diameter"]), float(cfg["via"]["drill"])
    layers = e.get("layers", LNAMES)
    prefer = dict(cfg.get("prefer") or {}, **(e.get("prefer") or {}))
    lock = bool(e.get("lock", True))
    r = Raster(board, res)
    done, last_n = 0, 10 ** 9
    for attempt in range(64):
        q = res * 0.75  # grid quantisation: centreline may sit up to ~res/sqrt(2) off the exact path
        T, V, O = build_masks(r, board, netname, clr + w / 2 + q, clr + vd / 2 + q, cfg["edge_clearance"] + q)
        for li, ln in enumerate(LNAMES):
            if ln not in layers:
                T[li] = True
        if "via" in e and not e["via"]:
            V[:] = True
        groups = islands(board, netname)
        if attempt and len(groups) >= last_n:
            log(f"  {netname}: routing did not reduce islands ({len(groups)}) - aborting")
            return False
        last_n = len(groups)
        if "from" in e:
            pa, pb = pad_group(board, e["from"]), pad_group(board, e["to"])
            ga = next(g for g in groups if any(it is pa or (isinstance(it, pcbnew.PAD) and it.GetParentFootprint().GetReference() == pa.GetParentFootprint().GetReference() and it.GetNumber() == pa.GetNumber()) for it, _ in g))
            gb = next(g for g in groups if any(isinstance(it, pcbnew.PAD) and it.GetParentFootprint().GetReference() == pb.GetParentFootprint().GetReference() and it.GetNumber() == pb.GetNumber() for it, _ in g))
            if ga is gb:
                log(f"  {netname}: {e['from']} and {e['to']} already connected"); return True
            pairs = [(ga, gb)]
        else:
            if len(groups) <= 1:
                log(f"  {netname}: connected ({done} connection(s) routed)"); return True
            groups.sort(key=len, reverse=True)
            pairs = [(groups[0], [x for g in groups[1:] for x in g])]
        src, dst = island_cells(r, pairs[0][0]), island_cells(r, pairs[0][1])
        # confine the targets/sources to allowed layers
        for li, ln in enumerate(LNAMES):
            if ln not in layers:
                src[li] = False; dst[li] = False
        ys, xs = np.nonzero((src | dst).any(axis=0))
        margin = int(e.get("margin", 6.0) / res)
        found = None
        for grow in (1, 2, 4, 100):
            win = (max(0, xs.min() - margin * grow), max(0, ys.min() - margin * grow),
                   min(r.W, xs.max() + margin * grow + 1), min(r.H, ys.max() + margin * grow + 1))
            t0 = time.time()
            found = astar(T, V, src, dst, win, float(cfg["via"]["cost"]) / res, prefer)
            if found:
                break
        if not found:
            log(f"  {netname}: NO PATH (try other layers, a larger clearance budget, or move parts)")
            return False
        path, n = found
        runs = simplify(T, path)
        segs = 0
        prev_end = None
        for li, pts in runs:
            xy = [r.xy(i, j) for j, i in pts]
            if prev_end is not None:
                add_via(board, net, xy[0], vd, vdr, lock)
            for a, b in zip(xy, xy[1:]):
                add_track(board, net, LNAMES[li], w, a, b, lock); segs += 1
            prev_end = xy[-1]
        done += 1
        length = sum(math.dist(r.xy(a[2], a[1]), r.xy(b[2], b[1])) for a, b in zip(path, path[1:]) if a[0] == b[0])
        log(f"  {netname}: routed {length:.1f} mm, {segs} segment(s), {len(runs) - 1} via(s), "
            f"{n} cells expanded in {time.time() - t0:.1f}s")
        if "from" in e:
            return True
    return False


def disk(res, radius):
    k = int(math.ceil(radius / res))
    yy, xx = np.mgrid[-k:k + 1, -k:k + 1]
    return (xx * xx + yy * yy) * res * res <= radius * radius


def dilate(mask2d, kern):
    """Binary dilation of a [H,W] bool array by a small disk kernel (numpy only)."""
    k = kern.shape[0] // 2
    H, W = mask2d.shape
    out = np.zeros_like(mask2d)
    ys, xs = np.nonzero(kern)
    pad = np.pad(mask2d, k)
    for dy, dx in zip(ys, xs):
        out |= pad[dy:dy + H, dx:dx + W]
    return out


def path_footprint(shape, path, res, keep_away, via_keep, via_via=0.0):
    """Cells another net's centreline must avoid: path dilated by keep_away (tracks)
    and via_keep (vias, both layers)."""
    L, H, W = shape
    cl = np.zeros(shape, dtype=bool)
    vias = np.zeros((H, W), dtype=bool)
    for (l, j, i), (l2, j2, i2) in zip(path, path[1:] + path[-1:]):
        cl[l, j, i] = True
        if l2 != l:
            vias[j, i] = True
    kt, kv = disk(res, keep_away), disk(res, via_keep)
    fp = np.stack([dilate(cl[l], kt) for l in range(L)])
    vfp = np.zeros((H, W), dtype=bool)
    if vias.any():
        fp |= dilate(vias, kv)[None]
        vfp = dilate(vias, disk(res, via_via))  # where another net's via centre may not go
    return fp, cl, vias, vfp


def negotiate(board, entries, cfg, log, max_iter=40):
    """PathFinder-style negotiated congestion over all search entries at once.

    Nets may temporarily overlap; overlaps cost pres_fac (growing each round) plus
    a history term on cells that stayed contested, so nets that have alternatives
    move away and the one that needs the corridor keeps it."""
    res = float(cfg["grid"])
    q = res * 0.75
    vd, vdr = float(cfg["via"]["diameter"]), float(cfg["via"]["drill"])
    r = Raster(board, res)
    nets = []
    for e in entries:
        netname = e["net"]
        w = float(e.get("width", cfg["width"])); clr = float(e.get("clearance", cfg["clearance"]))
        T, V, O = build_masks(r, board, netname, clr + w / 2 + q, clr + vd / 2 + q, cfg["edge_clearance"] + q)
        layers = e.get("layers", LNAMES)
        for li, ln in enumerate(LNAMES):
            if ln not in layers:
                T[li] = True
        if "via" in e and not e["via"]:
            V[:] = True
        groups = islands(board, netname)
        if "from" in e:
            want = {e["from"], e["to"]}
            groups = [g for g in groups if any(isinstance(it, pcbnew.PAD) and
                      f"{it.GetParentFootprint().GetReference()}.{it.GetNumber()}" in want for it, _ in g)]
        cells = [island_cells(r, g) for g in groups]
        for c in cells:
            for li, ln in enumerate(LNAMES):
                if ln not in layers:
                    c[li] = False
        nets.append(dict(e=e, name=netname, w=w, clr=clr, T=T, V=V, islands=cells,
                         prefer=dict(cfg.get("prefer") or {}, **(e.get("prefer") or {})), path=[]))
        log(f"  {netname}: {len(cells)} island(s) to join")
    shape = nets[0]["T"].shape
    hist = np.zeros(shape, dtype=np.float32)
    pres = 0.5
    for it in range(max_iter):
        for n in nets:
            others = [m for m in nets if m is not n and m["path"]]
            occ = np.zeros(shape, dtype=np.float32)
            occv = np.zeros(shape[1:], dtype=np.float32)
            for m in others:
                occ += m["fp"]
            for m in others:
                occv += m["fp"].any(axis=0) | m["vfp"]
            P = pres * occ + hist
            PV = pres * occv * 4 + hist.max(axis=0)
            n["path"], n["segs"] = [], []
            if len(n["islands"]) < 2:
                continue
            src = n["islands"][0].copy()
            pending = n["islands"][1:]
            ok = True
            while pending:
                dst = np.zeros(shape, dtype=bool)
                for c in pending:
                    dst |= c
                ys, xs = np.nonzero((src | dst).any(axis=0))
                margin = int(n["e"].get("margin", 6.0) / res)
                found = None
                for grow in (1, 3, 100):
                    win = (max(0, xs.min() - margin * grow), max(0, ys.min() - margin * grow),
                           min(r.W, xs.max() + margin * grow + 1), min(r.H, ys.max() + margin * grow + 1))
                    found = astar(n["T"], n["V"], src, dst, win, float(cfg["via"]["cost"]) / res,
                                  n["prefer"], P, PV)
                    if found:
                        break
                if not found:
                    ok = False; break
                path, _ = found
                n["segs"].append(path)
                n["path"] += path
                l, j, i = path[-1]
                hit = [c for c in pending if c[l, j, i]]
                pending = [c for c in pending if not c[l, j, i]]
                for c in hit:
                    src |= c
                for (pl, pj, pi) in path:
                    src[pl, pj, pi] = True
            if not ok:
                log(f"  {n['name']}: NO PATH even ignoring congestion"); return False
            keep = n["w"] / 2 + n["clr"] + max(m["w"] for m in nets) / 2 + q
            n["fp"], n["cl"], n["vias"], n["vfp"] = path_footprint(
                shape, n["path"], res, keep, keep + (vd - n["w"]) / 2, vd + n["clr"] + q)
        # conflicts: a centreline (or via) inside another net's keep-away
        conflict = np.zeros(shape, dtype=bool)
        for n in nets:
            if not n["path"]:
                continue
            others = np.zeros(shape, dtype=bool)
            ovia = np.zeros(shape[1:], dtype=bool)
            for m in nets:
                if m is not n and m["path"]:
                    others |= m["fp"]; ovia |= m["vfp"]
            conflict |= n["cl"] & others
            conflict |= (n["vias"][None] & others)
            conflict |= (n["vias"] & ovia)[None]
        nconf = int(conflict.sum())
        log(f"  negotiation round {it + 1}: {nconf} contested cell(s), pres {pres:.2f}")
        if nconf == 0:
            break
        hist += conflict.astype(np.float32) * 1.0
        pres *= 1.6
    else:
        log("  negotiation did not converge"); return False
    # commit: simplify each connection against hard obstacles + other nets' final copper
    for n in nets:
        net = board.FindNet(n["name"])
        others = np.zeros(shape, dtype=bool)
        for m in nets:
            if m is not n and m["path"]:
                others |= m["fp"]
        Th = n["T"] | others
        lock = bool(n["e"].get("lock", True))
        tot_len, tot_via = 0.0, 0
        for path in n["segs"]:
            runs = simplify(Th, path)
            prev = None
            for li, pts in runs:
                xy = [r.xy(i, j) for j, i in pts]
                if prev is not None:
                    add_via(board, net, xy[0], vd, vdr, lock); tot_via += 1
                for a, b in zip(xy, xy[1:]):
                    add_track(board, net, LNAMES[li], n["w"], a, b, lock)
                    tot_len += math.dist(a, b)
                prev = xy[-1]
        log(f"  {n['name']}: {tot_len:.1f} mm, {tot_via} via(s), {len(n['segs'])} connection(s)")
    return True


RS_BIN = os.environ.get("PCBROUTE", "/workspace/rbin/pcbroute")
RS_DEFAULTS = {"via_cost": 1.5, "bend45": 0.25, "bend90": 1.0, "layer_pref": [1.0, 1.0],
               "trials": 36, "max_iters": 80, "seed": 1, "time_limit_s": 240.0, "threads": 0}


def _window(board, groups, ends, margin):
    """bbox of the nets' copper (islands, pair ends) + margin, clipped to the board; None = whole board"""
    bx0, by0, bx1, by1 = G.bbox(board)
    xs, ys = [], []
    for gs in groups.values():
        for g in gs:
            for it, _ in g:
                bb = it.GetBoundingBox()
                xs += [G.mm(bb.GetLeft()), G.mm(bb.GetRight())]
                ys += [G.mm(bb.GetTop()), G.mm(bb.GetBottom())]
    for en in ends.values():
        for _, (mx, my), _, _ in en:
            xs.append(mx); ys.append(my)
    if not xs:
        return None
    w = (max(bx0, min(xs) - margin), max(by0, min(ys) - margin), min(bx1, max(xs) + margin), min(by1, max(ys) + margin))
    if (w[2] - w[0]) * (w[3] - w[1]) > 0.8 * (bx1 - bx0) * (by1 - by0):
        return None
    return w


def _cell_box(r, box):
    """mm box -> inclusive raster cell box [x0, y0, x1, y1]"""
    return [int(round((box[0] - r.x0) / r.res)), int(round((box[1] - r.y0) / r.res)),
            int(round((box[2] - r.x0) / r.res)), int(round((box[3] - r.y0) / r.res))]


def _free_fn(board, rad, en):
    """free(x, y, layer): no copper within rad of the point on that layer ("*": on every routing layer)"""
    import breakout
    xs = [q[1][0] for q in en]; ys = [q[1][1] for q in en]
    obs = [breakout.Obstacles(board, set(), (x, y), 3.5) for x, y in zip(xs, ys)]

    outline = G.board_outline(board)
    edge = G.mm(board.GetDesignSettings().m_CopperEdgeClearance)

    def free(x, y, lay):
        if not breakout.edge_ok([(x, y)], outline, edge + rad):
            return False
        o = obs[0] if math.dist((x, y), (xs[0], ys[0])) < math.dist((x, y), (xs[1], ys[1])) else obs[1]
        c = pcbnew.SHAPE_CIRCLE(pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y)), pcbnew.FromMM(0.001))
        return any(not o.hits(c, [l], rad) for l in (LNAMES if lay == "*" else [lay]))  # "*": one free layer is enough
    return free


def _holes(board, name, r):
    """the net's own via / plated-hole centres in raster cells (inside the window)"""
    out = []
    for t in _net_tracks(board, name):
        if t.GetClass() == "PCB_VIA":
            out.append(t.GetPosition())
    for p in _net_pads(board, name):
        if p.HasHole():
            out.append(p.GetPosition())
    cells = [((G.mm(q.x) - r.x0) / r.res, (G.mm(q.y) - r.y0) / r.res) for q in out]
    return [c for c in cells if 0 <= c[0] < r.W and 0 <= c[1] < r.H]


def _seq_prio(e, groups, rank, order=None):
    """sequential routing order (high first): pairs keep the spec order, other nets go small extent first (the
    most constrained ones, which have the fewest alternatives, before the long ones that can detour).
    order "north": the net whose copper reaches furthest north first - a bus that turns north peels off as a
    staircase, each line turning without walling in the ones below it"""
    if e.get("pair") or not groups:
        return rank
    if order == "north":
        return -min(G.mm(it.GetBoundingBox().GetTop()) for g in groups for it, _ in g
                    if isinstance(it, pcbnew.PCB_TRACK) or it.GetClass() == "PCB_TRACK") \
            if any(it.GetClass() == "PCB_TRACK" for g in groups for it, _ in g) else rank
    xs, ys = [], []
    for g in groups:
        for it, _ in g:
            bb = it.GetBoundingBox()
            xs += [G.mm(bb.GetLeft()), G.mm(bb.GetRight())]
            ys += [G.mm(bb.GetTop()), G.mm(bb.GetBottom())]
    return -((max(xs) - min(xs)) + (max(ys) - min(ys)))


def route_rs(board, entries, cfg, log, workdir="/workspace/run/state/rs"):
    """Rasterise the board into net-labelled grids, run the Rust search, apply the result.

    With cfg["accept"] only clean nets are applied (routed, no cell inside another net's keep-out, pair emitted);
    with cfg["gate"] the saved board is DRC-checked and nets that add violations are taken out again.
    Returns (ok, board): ok = every requested net applied."""
    res = float(cfg["grid"])
    rs = dict(RS_DEFAULTS, **(cfg.get("rs") or {}))
    rs["quant"] = rs.get("quant", res * 1.0)  # covers the res/sqrt2 residual raster error below
    accept_only = bool(cfg.get("accept"))
    appliers = {}  # primary net -> fn(board) -> truthy on success; applied in insertion order
    member = {}  # every net name touched -> primary net
    pre_skews, chan = [], {}  # chan: P net -> residual P-N length of that channel segment
    groups_cache = {}

    def isl(b, name):
        if b is board and name in groups_cache:
            return groups_cache[name]
        g = islands(b, name)
        if b is board:
            groups_cache[name] = g
        return g
    for e in [e for e in entries if e.get("pair")]:  # short pair hops (fan-out -> AC caps): direct, no search
        en = diffpair.ends(board, e["net"], e["pair"]["n"], isl, LNAMES)
        got = diffpair.direct(board, e, en, add_track, log)
        if got:
            entries = [x for x in entries if x is not e]
            pre_skews.append((e["net"], e["pair"]["n"], got[0], got[1], e["pair"]["max_skew"]))
            chan[e["net"]] = got[0] - got[1]
            appliers[e["net"]] = (lambda b, e=e, en=en: diffpair.direct(b, e, en, add_track, log))
            member[e["net"]] = member[e["pair"]["n"]] = e["net"]
            log(f"  pair {e['net']}/{e['pair']['n']} (direct): P {got[0]:.3f} mm, N {got[1]:.3f} mm, skew {abs(got[0] - got[1]):.3f} mm")
    groups_cache.clear()  # the direct pairs added copper
    global _IDX
    _IDX = NetIndex(board)  # the board stays as it is until the search result is applied
    ends_of = {}
    for e in entries:
        if e.get("pair"):  # the fat centreline runs port -> port, clear of both members' copper (diffpair.port)
            en = diffpair.ends(board, e["net"], e["pair"]["n"], isl, LNAMES)
            fat, clr = float(e["width"]), float(e.get("clearance", cfg["clearance"])) + float(rs["quant"])
            free = _free_fn(board, fat / 2 + clr + 0.01, en)
            ends_of[e["net"]] = e["_ends"] = [(lay, diffpair.port(x, en[1 - k][1], fat, clr, free=free), ap_, an_)
                                             for k, x in enumerate(en) for lay, _, ap_, an_ in [x]]
    groups = {e["net"]: (stitch_groups(board, e["net"], e["stitch"]) if e.get("stitch") else isl(board, e["net"]))
              for e in entries if not e.get("pair")}
    for e in entries:  # fan-out: start from the island at the fan-out part only; the target is the zone (a via there)
        if e.get("fanout"):
            refs = e["fanout"]["ref"].split(",")  # one ref or a comma list (globs): the first island with one of them
            groups[e["net"]] = [g for g in groups[e["net"]] if any(isinstance(it, pcbnew.PAD) and any(
                                fnmatch.fnmatch(it.GetParentFootprint().GetReference(), f) for f in refs)
                                for it, _ in g)][:1]
            x0, y0, x1, y1 = e["fanout"]["box"]
            ends_of.setdefault("_fanout_box", [(None, (x0, y0), None, None), (None, (x1, y1), None, None)])
    win = _window(board, groups, ends_of, float(rs.pop("window_margin", 4.0))) if rs.pop("window", True) else None
    ends_of.pop("_fanout_box", None)
    r = Raster(board, res, win)
    W, H = r.W, r.H
    lab = {l: Image.new("I", (W, H), 0) for l in LNAMES}
    isl_img = {l: Image.new("I", (W, H), 0) for l in LNAMES}
    novia = Image.new("L", (W, H), 0)
    dl = {l: ImageDraw.Draw(lab[l]) for l in LNAMES}
    code = lambda it: it.GetNetCode() if it.GetNetCode() > 0 else -1  # noqa: E731
    # PIL fills a cell when its centre is inside the polygon, so an edge can sit up to one
    # cell past the last filled centre (0.07 mm at a corner). Inflating by half a cell
    # bounds that at res/sqrt2, inside the `quant` margin the router adds to every radius.
    grow = 0.5 * res
    for it, n, ls in items_of(board):
        if win:
            bb = it.GetBoundingBox()
            if G.mm(bb.GetRight()) < win[0] - 1 or G.mm(bb.GetLeft()) > win[2] + 1 or \
                    G.mm(bb.GetBottom()) < win[1] - 1 or G.mm(bb.GetTop()) > win[3] + 1:
                continue
        for l in ls:
            for poly in G.item_polys(it, G.LAYERS[l], grow):
                if len(poly) >= 3:
                    dl[l].polygon(r.pts(poly), fill=code(it), outline=code(it))
    # power layers used for routing (spec "plane_routing": {layer: fill net}): the fill may be crossed (it refills
    # around the tracks), every other copper zone there (a reference design's power islands under SoC/DRAM) is a wall
    pr_ = cfg.get("plane_routing") or {}
    for z in board.Zones():
        if z.GetIsRuleArea() or not pr_:
            continue
        for l in LNAMES:
            if l in pr_ and z.IsOnLayer(G.LAYERS[l]) and z.GetNetname() != pr_[l]:
                ol = G.sps_outlines(z.Outline().CloneDropTriangulation() if hasattr(z.Outline(), "CloneDropTriangulation") else z.Outline())
                for poly in ol:  # label -1: foreign copper, the net masks keep the clearance from it
                    dl[l].polygon(r.pts(poly), fill=-1, outline=-1)
    for z in board.Zones():
        if not z.GetIsRuleArea():
            continue
        ol = G.sps_outlines(z.Outline().CloneDropTriangulation() if hasattr(z.Outline(), "CloneDropTriangulation") else z.Outline())
        for l in LNAMES:
            if z.IsOnLayer(G.LAYERS[l]) and z.GetDoNotAllowTracks():
                for poly in ol:
                    dl[l].polygon(r.pts(poly), fill=-1, outline=-1)
        if z.GetDoNotAllowVias():
            for poly in ol:
                ImageDraw.Draw(novia).polygon(r.pts(poly), fill=1, outline=1)
    # outside the board, plus the extra edge clearance beyond the normal clearance
    inside = r.blank()
    outline = G.board_outline(board)
    r.fill_polys(inside, outline)
    extra = max(0.0, float(cfg["edge_clearance"]) - float(cfg["clearance"]))
    if extra > 0:
        dd = ImageDraw.Draw(inside)
        for ol in outline:
            dd.line(r.pts(ol + ol[:1]), fill=0, width=max(1, int(round(2 * extra / res))))
    outside = ~r.arr(inside)
    L = np.stack([np.array(lab[l], dtype=np.int32) for l in LNAMES])
    L[:, outside] = -1
    if win:  # the window's own border: nothing may leave it
        for a in (L[:, 0, :], L[:, -1, :], L[:, :, 0], L[:, :, -1]):
            a[a == 0] = -1
    nets, next_isl = [], 1
    widths = cfg.get("widths") or {}
    for e in entries:
        name = e["net"]
        ni = board.FindNet(name)
        if ni is None:
            raise KeyError(f"no net {name}")
        ids = []
        if e.get("pair"):  # one small island per pair end, at the midpoint of the P and N attachment points
            for lay, (mx, my), _, _ in e["_ends"]:  # "*": broken out to a via pair, start on any layer
                for l in (LNAMES if lay == "*" else [lay]):
                    ImageDraw.Draw(isl_img[l]).polygon(r.pts(_circle_poly(mx, my, 0.06)), fill=next_isl, outline=next_isl)
                ids.append(next_isl); next_isl += 1
        for g in groups.get(name, []):
            d = {l: ImageDraw.Draw(isl_img[l]) for l in LNAMES}
            for it, ls in g:  # targets use the EXACT copper: a track must end inside the real pad
                for l in ls:
                    for poly in G.item_polys(it, G.LAYERS[l]):
                        if len(poly) >= 3:
                            d[l].polygon(r.pts(poly), fill=next_isl, outline=next_isl)
            ids.append(next_isl); next_isl += 1
        w = float(e.get("width", widths.get(name, cfg["width"])))
        neck = 0.0 if e.get("pair") else float(e.get("neck_width", cfg.get("neck_width", 0.0)))
        layers = e.get("layers", LNAMES)
        # a pair's fat net gets an id no copper carries: both members' pins/vias are obstacles to it
        nets.append({"id": 100000 + len(nets) if e.get("pair") else ni.GetNetCode(), "name": name, "width": w,
                     "clearance": float(e.get("clearance", cfg["clearance"])),
                     "via_d": float(cfg["via"]["diameter"]) + (e["pair"]["via_pitch"] if e.get("pair") else 0.0),
                     "via_drill": float(cfg["via"]["drill"]),
                     "layers": [l in layers for l in LNAMES], "islands": ids,
                     "priority": float(e.get("priority", _seq_prio(e, groups.get(name), len(entries) - len(nets),
                                                                  rs.get("order")) if rs.get("sequential") else len(ids))),
                     "neck_width": neck,
                     "neck_len": float(e.get("neck_len", cfg.get("neck_len", 1.0))),
                     # a pair broken out at both ends reaches every layer there: its middle needs no via pair
                     "no_via": bool(e.get("pair")) and all(x[0] == "*" for x in e["_ends"]),
                     "holes": [] if e.get("pair") else _holes(board, name, r), "partial": bool(e.get("stitch")),
                     "fanout": _cell_box(r, e["fanout"]["box"]) if e.get("fanout") else None})
    I = np.stack([np.array(isl_img[l], dtype=np.int32) for l in LNAMES])
    os.makedirs(workdir, exist_ok=True)
    L.astype("<i4").tofile(os.path.join(workdir, "labels.i32"))
    I.astype("<i4").tofile(os.path.join(workdir, "islands.i32"))
    np.array(novia, dtype=np.uint8).tofile(os.path.join(workdir, "novia.u8"))
    import json, subprocess
    rs["layer_pref"] = (list(rs.get("layer_pref", [])) + [1.0] * len(LNAMES))[:len(LNAMES)]
    if rs.get("live", True) is True:  # snapshots for tools/live3d.py (rs.live: false disables)
        rs["live"] = "/workspace/run/out/live.json"
    elif rs.get("live") is False:
        rs.pop("live")
    json.dump({"nl": len(LNAMES), "w": W, "h": H, "res": res, "x0": r.x0, "y0": r.y0, "nets": nets, "params": rs},
              open(os.path.join(workdir, "problem.json"), "w"))
    wtxt = f" window {win[0]:.1f},{win[1]:.1f}..{win[2]:.1f},{win[3]:.1f}" if win else ""
    log(f"  rasterised {W}x{H}x{len(LNAMES)} ({', '.join(LNAMES)}) @ {res} mm{wtxt}, {len(nets)} net(s); running {RS_BIN}")
    _IDX = None
    env = dict(os.environ, **({"PCBROUTE_DIAG": "1"} if cfg.get("diag") else {}))
    pr = subprocess.run([RS_BIN, workdir], stderr=subprocess.PIPE, text=True, env=env)
    if cfg.get("diag"):  # reachability report only (islands walled in by other nets), no routing
        for line in pr.stderr.splitlines():
            log("  " + line.strip())
        return False, board
    for line in pr.stderr.splitlines():
        if line.startswith("pcbroute") or "legalize" in line or "concurrent" in line or "trial" in line and cfg.get("verbose"):
            log("  " + line.strip())
    if pr.returncode == 3:  # pcbroute's fatal errors (e.g. not even one worker fits in memory): stop
        fatal(" / ".join([l for l in pr.stderr.splitlines() if "ERROR" in l] or [pr.stderr[-500:]]))
    if pr.returncode != 0:
        log(pr.stderr[-2000:]); return False, board
    sol = json.load(open(os.path.join(workdir, "solution.json")))
    vd, vdr = float(cfg["via"]["diameter"]), float(cfg["via"]["drill"])
    locks = {e["net"]: bool(e.get("lock", True)) for e in entries}
    xy = lambda i, j: (r.x0 + i * res, r.y0 + j * res)  # noqa: E731
    widths_by = {n["name"]: n["width"] for n in nets}
    necks_by = {n["name"]: n["neck_width"] for n in nets}
    pair_of = {e["net"]: e for e in entries if e.get("pair")}
    skews = list(pre_skews)
    npairs = len(pair_of) + len(pre_skews)
    rejected = []
    for n in sol["nets"]:
        stitch_ = bool(next((e.get("stitch") for e in entries if e["net"] == n["name"]), None))
        clean = (n["routed"] or (stitch_ and n["segments"])) and n.get("conflicts", 0) == 0  # stitching: every pad it joined counts
        if accept_only and not clean:
            rejected.append(n["name"])
            continue
        if n["name"] in pair_of:
            e = pair_of[n["name"]]
            member[e["net"]] = member[e["pair"]["n"]] = e["net"]
            if not n["routed"]:
                log(f"  pair {n['name']}/{e['pair']['n']}: NOT routed")
                rejected.append(n["name"])
                continue
            e["pair"]["upstream_skew"] = chan.get(e["pair"].get("after"), 0.0)
            fn = (lambda b, e=e, n=n: diffpair.emit(b, e, n, xy, LNAMES, add_track, add_via, vd, vdr, e["_ends"], log))
            got = fn(board)
            if not got:
                log(f"  pair {n['name']}/{e['pair']['n']}: NOT emitted")
                rejected.append(n["name"])
                continue
            appliers[n["name"]] = fn
            upk = e["pair"]["upstream_skew"]
            chan[n["name"]] = got[0] - got[1] + upk
            # a channel is judged as a whole: this segment plus what its upstream segment left
            skews.append((n["name"], e["pair"]["n"], got[0] + max(upk, 0), got[1] + max(-upk, 0), e["pair"]["max_skew"]))
            if upk:
                log(f"  pair {n['name']}: upstream segment {e['pair']['after']} left {upk:+.3f} mm, channel skew "
                    f"{abs(got[0] - got[1] + upk):.3f} mm")
            log(f"  pair {n['name']}/{e['pair']['n']}: P {got[0]:.3f} mm, N {got[1]:.3f} mm, skew {abs(got[0] - got[1]):.3f} mm"
                f" (max {e['pair']['max_skew']})")
            continue
        member[n["name"]] = n["name"]

        def put(b, n=n):
            net = b.FindNet(n["name"])
            nk = necks_by[n["name"]]
            for l, x1, y1, x2, y2, narrow in n["segments"]:
                wdt = nk if narrow and nk > 0 else widths_by[n["name"]]
                add_track(b, net, LNAMES[l], wdt, xy(x1, y1), xy(x2, y2), locks[n["name"]])
            for x, y in n["vias"]:
                add_via(b, net, xy(x, y), vd, vdr, locks[n["name"]])
            return True
        put(board)
        appliers[n["name"]] = put
        if not n["routed"]:
            log(f"  {n['name']}: NOT fully routed")
    ups = {e["pair"]["after"] for e in list(pair_of.values()) if e and e["pair"].get("after")}
    # pairs: only the coupled middle is laid here (member breakouts follow as ordinary nets), so skew is judged by
    # lencheck on the finished board, not here
    bad = [x for x in skews if abs(x[2] - x[3]) > x[4] and x[0] not in ups] if not pair_of else []
    for x in bad:
        log(f"  SKEW {x[0]}/{x[1]}: {abs(x[2] - x[3]):.3f} mm > {x[4]} mm")
    if len(skews) < npairs:
        log(f"  pairs: {npairs - len(skews)} of {npairs} not routed")
    log(f"  best: {sol['length_mm']:.1f} mm, {sol['vias']} vias, {sol['bends']} bends, "
        f"{sol['conflicts']} conflicts, {sol['unrouted']} unrouted, {sol['trials']} trials, {sol['seconds']:.1f}s")
    if accept_only:
        log(f"  accepted {len(appliers)} of {len(appliers) + len(rejected)} net(s)"
            + (f"; not clean: {' '.join(sorted(rejected))}" if rejected else ""))
    if cfg.get("gate") and appliers:
        board, dropped = drc_gate(board, cfg["board_path"], appliers, member, log, ignore=cfg.get("gate_ignore", ()))
        rejected += dropped
    if pair_of and not cfg.get("dry_run"):  # which coupled middles exist: router.py --members routes their breakouts
        import json as _j
        f = os.path.join(os.path.dirname(cfg["board_path"]), "..", "run", "state", "pairs_done.json")
        done = set(_j.load(open(f))) if os.path.exists(f) else set()
        done |= {k for k in appliers if k in pair_of and k not in rejected}
        _j.dump(sorted(done), open(f, "w"))
    return (not rejected and not bad and len(skews) == npairs), board


class DRCError(RuntimeError):
    pass


def fatal(msg):
    """stop the run loudly: ROUTER_FATAL on stdout/stderr, run/state/FATAL for route_flow.sh, exit 3"""
    print("ROUTER_FATAL " + msg, flush=True)
    print("ROUTER_FATAL " + msg, file=sys.stderr, flush=True)
    try:
        with open("/workspace/run/state/FATAL", "w") as f:
            f.write(msg + "\n")
    except OSError:
        pass
    sys.exit(3)


def run_drc(path, out="/workspace/run/state/gate_drc.json"):
    """kicad-cli DRC -> Counter of (type, item descriptions) and the violation list"""
    import collections, json, subprocess
    # kicad-cli DRC now and then hangs on a board it checks in seconds otherwise (run 27: 3 x 600 s, then a crash
    # on the missing report): short timeout, more attempts, and a DRCError the gate turns into "pass rejected"
    for attempt in range(5):
        if os.path.exists(out):
            os.remove(out)
        try:
            subprocess.run(["kicad-cli", "pcb", "drc", "--format", "json", "--severity-all", "-o", out, path],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=180)
            if os.path.exists(out):
                break
            print(f"  DRC gate: kicad-cli wrote no report (attempt {attempt + 1}), retrying")
        except subprocess.TimeoutExpired:
            print(f"  DRC gate: kicad-cli DRC timed out (attempt {attempt + 1}), retrying")
    if not os.path.exists(out):
        raise DRCError(f"kicad-cli DRC failed 5 times on {path}")
    v = json.load(open(out))["violations"]
    key = lambda x: (x["type"], tuple(sorted(i["description"] for i in x["items"])))  # noqa: E731
    return collections.Counter(key(x) for x in v), {key(x): x for x in v}


def refill(path):
    import subprocess
    subprocess.run([sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), "refill_zones.py"), path],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=900)


def drc_gate(board, path, appliers, member, log, rounds=4, ignore=()):
    """Save, refill, DRC; nets of this pass that appear in NEW violations are dropped: the pass is re-applied onto
    the board as it was before (reloaded from disk) without them, until the DRC adds nothing that involves them."""
    import re, shutil
    base = os.path.join(os.path.dirname(path), "stage_base.kicad_pcb")  # DRC runs on `path` (next to its .kicad_pro)
    shutil.copy(path, base)  # the board before this pass (the caller has not saved yet)
    try:
        return _drc_gate(board, path, appliers, member, log, rounds, ignore, base)
    except DRCError as e:  # no verdict: restore the board and stop loudly (no silent "pass rejected")
        shutil.copy(base, path)
        os.remove(base)
        fatal(f"DRC gate: {e} - board restored to the state before this pass")


def _drc_gate(board, path, appliers, member, log, rounds, ignore, base):
    import re, shutil
    refill(path)
    before, _ = run_drc(path)
    shutil.copy(path, base)
    drop = set()
    def fresh():  # load via the real path: a board loaded elsewhere has no project and saving it resets the rules
        shutil.copy(base, path)
        return G.load(path)
    for rnd in range(rounds):
        b = fresh()
        for k, fn in appliers.items():
            if k not in drop:
                fn(b)
        pcbnew.SaveBoard(path, b)
        refill(path)
        after, info = run_drc(path)
        new = after - before
        for k in [k for k in new if k[0] in ignore]:
            del new[k]
        hit = set()
        for k in new:
            for d in k[1]:
                for nm in re.findall(r"\[([^\]]+)\]", d):
                    if nm in member and member[nm] in appliers and member[nm] not in drop:
                        hit.add(member[nm])
        other = sum(c for k, c in new.items() if not any(member.get(nm) in appliers for d in k[1] for nm in re.findall(r"\[([^\]]+)\]", d)))
        log(f"  DRC gate round {rnd + 1}: {sum(new.values())} new violation(s), nets dropped: {' '.join(sorted(hit)) or '-'}"
            + (f" ({other} not attributable to this pass)" if other else ""))
        shown = {}
        for k in new:  # a few examples per dropped net
            nets = {member.get(nm) for d in k[1] for nm in re.findall(r"\[([^\]]+)\]", d)} & hit
            for n_ in nets:
                if shown.get(n_, 0) < 3:
                    shown[n_] = shown.get(n_, 0) + 1
                    x = info[k]
                    log(f"    {x['type']}: {' | '.join(i['description'] for i in x['items'])} @ "
                        f"{x['items'][0]['pos']['x']:.3f},{x['items'][0]['pos']['y']:.3f}")
        if not hit:
            os.remove(base)
            return G.load(path), sorted(drop)
        drop |= hit
    b = fresh()  # out of rounds: keep the pass without everything dropped so far
    for k, fn in appliers.items():
        if k not in drop:
            fn(b)
    pcbnew.SaveBoard(path, b)
    refill(path)
    log(f"  DRC gate: out of rounds, saved without {len(drop)} dropped net(s) (re-check the DRC)")
    os.remove(base)
    return G.load(path), sorted(drop)


def place_fixed(board, e, log):
    net = board.FindNet(e["net"])
    lock = bool(e.get("lock", True))
    for layer, w, x1, y1, x2, y2 in e.get("segments", []):
        add_track(board, net, layer, w, (x1, y1), (x2, y2), lock)
    for x, y, d, drill in e.get("vias", []):
        add_via(board, net, (x, y), d, drill, lock)
    log(f"  {e['net']}: placed {len(e.get('segments', []))} fixed segment(s), {len(e.get('vias', []))} via(s)")
    return True


def defaults(board, spec):
    ds = board.GetDesignSettings()
    nc = ds.m_NetSettings.GetDefaultNetclass()
    cfg = {"grid": 0.05, "width": G.mm(nc.GetTrackWidth()), "clearance": G.mm(nc.GetClearance()),
           "neck_width": max(0.15, G.mm(ds.m_TrackMinWidth)),
           "edge_clearance": G.mm(ds.m_CopperEdgeClearance),
           "via": {"diameter": G.mm(nc.GetViaDiameter()), "drill": G.mm(nc.GetViaDrill()), "cost": 1.0},
           "prefer": {}}
    for k, v in (spec or {}).items():
        if k in ("routes", "diffpairs", "plane_routing") or v is None:
            continue
        if k == "via":
            cfg["via"].update({a: b for a, b in v.items() if b is not None})
        else:
            cfg[k] = v
    return cfg


def capture(board, nets, path, locked_only=()):
    spec = yaml.safe_load(open(path)) if os.path.exists(path) else {}
    spec = spec or {}
    routes = [e for e in spec.get("routes", []) if e.get("net") not in nets]
    for n in nets:
        segs, vias = [], []
        for t in board.GetTracks():
            if t.GetNetname() != n or (n in locked_only and not t.IsLocked()):
                continue
            if t.GetClass() == "PCB_VIA":
                vias.append([round(G.mm(t.GetPosition().x), 4), round(G.mm(t.GetPosition().y), 4),
                             round(G.mm(t.GetWidth(pcbnew.F_Cu)), 4), round(G.mm(t.GetDrill()), 4)])
            else:
                segs.append([t.GetLayerName(), round(G.mm(t.GetWidth()), 4),
                             round(G.mm(t.GetStart().x), 4), round(G.mm(t.GetStart().y), 4),
                             round(G.mm(t.GetEnd().x), 4), round(G.mm(t.GetEnd().y), 4)])
        routes.append({"net": n, "lock": True, "captured": time.strftime("%Y-%m-%d"),
                       "segments": segs, "vias": vias})
        print(f"captured {n}: {len(segs)} segments, {len(vias)} vias")
    spec["routes"] = routes
    with open(path, "w") as f:
        f.write("# Pre-routes replayed by tools/router.py before Freerouting (see its docstring).\n")
        yaml.safe_dump(spec, f, sort_keys=False, default_flow_style=None, width=140)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=BOARD)
    ap.add_argument("--spec", default=SPEC)
    ap.add_argument("--capture", nargs="+", metavar="NET", help="write existing copper of NETs as fixed entries")
    ap.add_argument("--locked-only", nargs="+", metavar="NET", help="with --capture: only the locked copper of these nets")
    ap.add_argument("--only", nargs="+", metavar="NET", help="net names or globs (also filters --all)")
    ap.add_argument("--dry-run", action="store_true", help="route but do not save")
    ap.add_argument("--sequential", action="store_true", help="(py engine) greedy net-by-net")
    ap.add_argument("--engine", choices=["rs", "py"], default="rs" if os.path.exists(RS_BIN) else "py",
                    help="rs = Rust parallel search (default when built), py = reference Python PathFinder")
    ap.add_argument("--all", action="store_true",
                    help="route every net that has unconnected islands (whole-board mode)")
    ap.add_argument("--exclude", nargs="*", default=[], help="with --all: nets to leave alone (e.g. pour nets); globs")
    ap.add_argument("--with-pairs", action="store_true", help="with --all: also route diffpair members as single nets")
    ap.add_argument("--members", action="store_true",
                    help="with --all: pair members only where their coupled middle exists (the breakouts port -> pin) or the hop is short")
    ap.add_argument("--png", help="render the result with the routed nets highlighted")
    ap.add_argument("--pairs", action="store_true", help="route only the spec's diffpairs (before --all)")
    ap.add_argument("--accept", action="store_true",
                    help="apply only clean nets (routed, no overlap with another net, pair emitted) and save them")
    ap.add_argument("--gate", action="store_true",
                    help="with --accept: refill + DRC after applying; nets that add violations are dropped again")
    ap.add_argument("--stitch", metavar="DRC_JSON",
                    help="connect the plane-net pads that DRC lists as unconnected to the net's vias (plane access)")
    ap.add_argument("--diag", action="store_true", help="only report pads/islands that cannot reach the rest of their net")
    ap.add_argument("--grid", type=float, help="override the spec grid (mm)")
    ap.add_argument("--time-limit", type=float, help="override rs.time_limit_s")
    ap.add_argument("--rs", nargs="+", default=[], metavar="KEY=VAL", help="override rs params (YAML values), e.g. sequential=true trials=16")
    ap.add_argument("--max-extent", type=float, metavar="MM",
                    help="with --all: only nets whose copper spans at most MM (bbox width + height) - short local nets")
    ap.add_argument("--fanout", nargs=5, metavar=("REF", "X0", "Y0", "X1", "Y1"),
                    help="with --all/--only: route each net from its copper at part REF (or a comma list of refs/globs) to a via inside the box (mm) "
                         "- a fan-out, nothing else (nets whose copper there is on every layer already are skipped)")
    ap.add_argument("--layers", help="routing layers, e.g. F.Cu,In2.Cu,In5.Cu,B.Cu (default: spec 'layers' or F.Cu,B.Cu)")
    a = ap.parse_args()
    board = G.load(a.board)
    if a.capture:
        capture(board, a.capture + (a.locked_only or []), a.spec, set(a.locked_only or []))
        return 0
    if not os.path.exists(a.spec) and not a.all:
        print(f"no {a.spec}: nothing to pre-route"); return 0
    spec = (yaml.safe_load(open(a.spec)) if os.path.exists(a.spec) else {}) or {}
    global LNAMES
    if a.layers or spec.get("layers"):
        LNAMES = a.layers.split(",") if a.layers else list(spec["layers"])
    cfg = defaults(board, spec)
    if a.grid:
        cfg["grid"] = a.grid
    cfg["diag"] = a.diag
    cfg["plane_routing"] = {l: n for l, n in (spec.get("plane_routing") or {}).items() if l in LNAMES}
    cfg["accept"], cfg["gate"], cfg["board_path"], cfg["dry_run"] = a.accept, a.gate and a.accept, a.board, a.dry_run
    # the pair pass lays the coupled middles only: their ends dangle until the member breakouts are routed
    cfg["gate_ignore"] = ("track_dangling", "via_dangling") if a.pairs or a.fanout else ()
    if a.time_limit:
        cfg.setdefault("rs", {})["time_limit_s"] = a.time_limit
    for kv in a.rs:
        k, v = kv.split("=", 1)
        cfg.setdefault("rs", {})[k] = yaml.safe_load(v)
    ok, nets = True, []
    import fnmatch
    match = lambda name, pats: any(fnmatch.fnmatchcase(name, q) for q in pats)  # noqa: E731
    want = lambda name: not a.only or match(name, a.only)  # noqa: E731
    entries = [e for e in spec.get("routes", []) if want(e["net"])]
    if a.pairs:  # pairs that are connected already (both members one island) are left alone
        entries = [e for e in diffpair.entries(spec, LNAMES) if want(e["net"])
                   and not (len(islands(board, e["net"])) <= 1 and len(islands(board, e["pair"]["n"])) <= 1)]
        mf = os.path.join(os.path.dirname(a.board), "..", "run", "state", "pairs_done.json")
        done_ = set(json.load(open(mf))) if os.path.exists(mf) else set()
        entries = [e for e in entries if e["net"] not in done_]  # coupled middle laid in an earlier pass
        keep = []
        for e in entries:  # a short hop on one layer (fan-out -> AC caps) is routed with the members, uncoupled
            try:
                (l0, m0, *_), (l1, m1, *_) = diffpair.ends(board, e["net"], e["pair"]["n"], islands, LNAMES)
            except ValueError as err:
                print(f"  pair {e['net']}: skipped ({err})"); continue
            if l0 == l1 and l0 != "*" and math.dist(m0, m1) < diffpair.SHORT and not diffpair.direct_ok(m0, m1, l0, l1):
                print(f"  pair {e['net']}: {math.dist(m0, m1):.1f} mm hop on {l0} - routed with the members")
                continue
            keep.append(e)
        entries = keep
    if a.all:
        have = {e["net"] for e in entries}
        paired = {q for p in (spec.get("diffpairs") or {}).get("pairs") or [] for q in (p["p"], p["n"])}
        short_hops = set()
        pair_p = {q: p["p"] for p in (spec.get("diffpairs") or {}).get("pairs") or [] for q in (p["p"], p["n"])}
        partner = {**{p["p"]: p["n"] for p in (spec.get("diffpairs") or {}).get("pairs") or []},
                   **{p["n"]: p["p"] for p in (spec.get("diffpairs") or {}).get("pairs") or []}}
        mf = os.path.join(os.path.dirname(a.board), "..", "run", "state", "pairs_done.json")
        middles = set(json.load(open(mf))) if os.path.exists(mf) else set()
        if a.members:  # pair hops short enough to stay uncoupled (see --pairs)
            for e in diffpair.entries(spec, LNAMES):
                try:
                    (l0, m0, *_), (l1, m1, *_) = diffpair.ends(board, e["net"], e["pair"]["n"], islands, LNAMES)
                except ValueError:
                    continue
                if l0 == l1 and l0 != "*" and math.dist(m0, m1) < diffpair.SHORT:
                    short_hops |= {e["net"], e["pair"]["n"]}
        for name in sorted({p.GetNetname() for fp, p in G.pads(board) if p.GetNetname()}):
            if name in have or match(name, a.exclude) or not want(name) or (name in paired and not (a.with_pairs or a.members)):
                continue
            n_isl = len(islands(board, name))
            partner_done = name in paired and len(islands(board, partner.get(name, name))) <= 1  # half-done hop
            if a.members and name in paired and name not in short_hops and pair_p.get(name) not in middles \
                    and not partner_done:
                continue  # no coupled middle laid yet: never route a pair member on its own
            if n_isl > 1 and a.max_extent is not None:
                xs, ys = [], []
                for g in islands(board, name):
                    for it, _ in g:
                        bb = it.GetBoundingBox()
                        xs += [G.mm(bb.GetLeft()), G.mm(bb.GetRight())]
                        ys += [G.mm(bb.GetTop()), G.mm(bb.GetBottom())]
                if (max(xs) - min(xs)) + (max(ys) - min(ys)) > a.max_extent:
                    continue  # a long net: a later pass
            if n_isl > 1:
                entries.append({"net": name, "lock": False})
                if a.fanout:
                    entries[-1]["fanout"] = {"ref": a.fanout[0], "box": [float(v) for v in a.fanout[1:]]}
    if a.stitch:
        import re
        pads_at = {}
        for fp, p in G.pads(board):
            pads_at.setdefault(p.GetNetname(), []).append(p)
        loose = {}
        for u in json.load(open(a.stitch)).get("unconnected_items", []):
            for itm in u["items"]:
                m = re.match(r"Pad (\S+) \[([^\]]+)\] of (\S+)", itm["description"])
                if m and want(m.group(2)):
                    pad = next((p for p in pads_at.get(m.group(2), []) if p.GetNumber() == m.group(1)
                                and p.GetParentFootprint().GetReference() == m.group(3)), None)
                    if pad is not None and all(pad is not q for q in loose.get(m.group(2), [])):
                        loose.setdefault(m.group(2), []).append(pad)
        for net, ps in sorted(loose.items()):
            entries.append({"net": net, "lock": False, "stitch": ps})
            print(f"  stitch {net}: {len(ps)} pad(s)")
    for e in entries:  # fixed copper first: it is an obstacle for the search
        if "segments" in e or "vias" in e:
            nets.append(e["net"]); ok &= place_fixed(board, e, print)
    search = [e for e in entries if not ("segments" in e or "vias" in e)]
    if search:
        nets += [e["net"] for e in search]
        if a.engine == "py" and a.sequential:
            for e in search:
                ok &= route_search(board, e, cfg, print)
        elif a.engine == "py":
            ok &= negotiate(board, search, cfg, print)
        else:
            got, board = route_rs(board, search, cfg, print)
            ok &= got
    if a.dry_run:
        pass
    elif ok or a.accept:  # a failed run is never saved wholesale: --accept keeps its clean nets only
        pcbnew.SaveBoard(a.board, board)
    else:
        print("not saved: the run failed (use --accept to keep only the clean nets)")
    if a.png:
        import boardview
        boardview.render(board, "both", 22, highlight=nets, zones=False).convert("RGB").save(a.png)
        print(a.png)
    print("ROUTER_OK" if ok else "ROUTER_FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
