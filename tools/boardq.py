#!/usr/bin/env python3
"""Read a .kicad_pcb (KiCad 9 or 10) without KiCad: parts, nets, copper, a PNG of any region. For agents and scripts
that need answers, not KiCad (the MCP server tools/pcbw_mcp.py is built on it).

  python3 tools/boardq.py boards/<b> summary
  python3 tools/boardq.py boards/<b> parts 'U*' | 'C1[0-9]'          (fnmatch on ref, value or footprint)
  python3 tools/boardq.py boards/<b> nets 'RGMII_*'
  python3 tools/boardq.py boards/<b> net CM_PCIE_RX_P
  python3 tools/boardq.py boards/<b> render out.png [--box x0 y0 x1 y1] [--layers F.Cu In2.Cu] [--nets N..] [--px 1400]
     (the whole board: its outline - every Edge.Cuts shape, the footprints' too - plus 1.5 mm; the site's live preview;
      drawn by tools/copperdraw.py in the look of tools/copper_style.json: anti-aliased, tracks with round caps and
      joins, arcs as arcs, pads in their shapes, zones with their holes, vias as rings)
Output is JSON (except render). Coordinates in mm, KiCad's board frame (y down). The parse is cached per file mtime
(cache/boardq/).
"""
import argparse, fnmatch, hashlib, json, math, os, pickle, re, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np  # noqa: E402
import copperdraw as CD  # noqa: E402
import sexpr  # noqa: E402

WB = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
F = float


def _xy(n):
    return F(n[1]), F(n[2])


def _rot(x, y, deg):
    """KiCad rotation (degrees, counter-clockwise on screen; y points down)"""
    a = math.radians(deg)
    c, s = math.cos(a), math.sin(a)
    return x * c + y * s, -x * s + y * c


def _inset(poly, r):
    """a convex polygon moved in by r on every side (each side's line shifted, neighbours intersected)"""
    n = len(poly)
    area = sum(poly[i][0] * poly[(i + 1) % n][1] - poly[(i + 1) % n][0] * poly[i][1] for i in range(n))
    sgn = 1 if area > 0 else -1
    lines = []
    for i in range(n):
        (ax, ay), (bx, by) = poly[i], poly[(i + 1) % n]
        L = math.hypot(bx - ax, by - ay)
        if L < 1e-9:
            continue
        nx, ny = -(by - ay) / L * sgn, (bx - ax) / L * sgn  # inward normal
        lines.append(((ax + nx * r, ay + ny * r), ((bx - ax) / L, (by - ay) / L)))
    out = []
    for (p, d), (q, e) in zip(lines, lines[1:] + lines[:1]):
        den = d[0] * e[1] - d[1] * e[0]
        if abs(den) < 1e-12:
            out.append(q)
            continue
        t = ((q[0] - p[0]) * e[1] - (q[1] - p[1]) * e[0]) / den
        out.append((p[0] + d[0] * t, p[1] + d[1] * t))
    return out


def _rounded(poly, r):
    """a convex polygon with its corners rounded by r: the polygon moved in by r, plus a capsule of radius r along
    each of its sides (their union is the rounded shape) -> (rings, capsules)"""
    if r <= 1e-9:
        return [poly], []
    inner = _inset(poly, r)
    return [inner], [(a[0], a[1], b[0], b[1], r) for a, b in zip(inner, inner[1:] + inner[:1])]


def _chamfered(w, h, c, corners):
    """a w x h rectangle with the named corners (top_left, top_right, bottom_left, bottom_right) cut by c"""
    hw, hh = w / 2, h / 2
    pts = []
    for name, (x, y), (dx1, dy1), (dx2, dy2) in (
            ("top_left", (-hw, -hh), (0, 1), (1, 0)), ("top_right", (hw, -hh), (-1, 0), (0, 1)),
            ("bottom_right", (hw, hh), (0, -1), (-1, 0)), ("bottom_left", (-hw, hh), (1, 0), (0, -1))):
        if name in corners and c > 0:
            pts += [(x + dx1 * c, y + dy1 * c), (x + dx2 * c, y + dy2 * c)]
        else:
            pts.append((x, y))
    return pts


def _width(g):
    """a graphic's line width: (stroke (width w)) or the old (width w)"""
    st = sexpr.get(g, "stroke")
    w = sexpr.get(st, "width") if st else sexpr.get(g, "width")
    return F(w[1]) if w and len(w) > 1 else 0.0


def _filled(g):
    f = sexpr.get(g, "fill")
    return bool(f) and len(f) > 1 and f[1] in ("yes", "solid", "true")


def _graphic(g, filled_default=False):
    """a graphic shape on copper (gr_* / fp_* / a custom pad's primitive) in its own frame -> (rings, capsules): its
    fill as polygons, its line (width > 0) as capsules along it"""
    kind = g[0].split("_", 1)[1]
    w = _width(g)
    rings, caps = [], []
    if kind == "bbox":
        return rings, caps
    if kind == "circle" and (_filled(g) or (filled_default and w == 0)):  # a disc (+ half the line all round)
        c, e = _xy(sexpr.get(g, "center")), _xy(sexpr.get(g, "end"))
        return [], [(c[0], c[1], c[0], c[1], math.dist(c, e) + w / 2)]
    for pts, closed in _shape(g):
        if closed and (_filled(g) or (filled_default and w == 0)) and len(pts) > 2:
            rings.append(pts)
        if w > 0 and len(pts) > 1:
            q = pts + pts[:1] if closed else pts
            caps += [(a[0], a[1], b[0], b[1], w / 2) for a, b in zip(q, q[1:])]
    return rings, caps


def _pad_shape(p, shape, w, h):
    """a pad's copper in its own frame (centred on its shape, unrotated) -> (rings, capsules)"""
    if shape == "circle":
        return [], [(0.0, 0.0, 0.0, 0.0, w / 2)]
    if shape == "oval":  # a stadium: one capsule along the longer side
        r, d = min(w, h) / 2, abs(w - h) / 2
        return [], [(-d, 0.0, d, 0.0, r) if w >= h else (0.0, -d, 0.0, d, r)]
    if shape == "trapezoid":  # KiCad's PAD::BuildEffectiveShapes: rect_delta narrows one pair of sides
        dx, dy = (F(v) / 2 for v in (sexpr.get(p, "rect_delta") or [0, 0, 0])[1:3])
        hw, hh = w / 2, h / 2
        return [[(-hw - dy, hh + dx), (hw + dy, hh - dx), (hw - dy, -hh + dx), (-hw + dy, -hh - dx)]], []
    if shape == "custom":  # the anchor (rect or circle) plus the primitives
        opt = sexpr.get(p, "options") or []
        anchor = (sexpr.get(opt, "anchor") or [0, "circle"])[1]
        rings, caps = ([], [(0.0, 0.0, 0.0, 0.0, w / 2)]) if anchor == "circle" else (
            [[(-w / 2, -h / 2), (w / 2, -h / 2), (w / 2, h / 2), (-w / 2, h / 2)]], [])
        for g in (sexpr.get(p, "primitives") or [])[1:]:
            if isinstance(g, list) and g and g[0].startswith("gr_"):
                r2, c2 = _graphic(g, filled_default=True)
                rings += r2
                caps += c2
        return rings, caps
    # rect, roundrect, chamfered rect
    cr = F((sexpr.get(p, "chamfer_ratio") or [0, 0])[1])
    corners = set((sexpr.get(p, "chamfer") or [0])[1:]) if cr > 0 else set()
    poly = _chamfered(w, h, cr * min(w, h), corners) if corners else \
        [(-w / 2, -h / 2), (w / 2, -h / 2), (w / 2, h / 2), (-w / 2, h / 2)]
    rr = F((sexpr.get(p, "roundrect_rratio") or [0, 0])[1]) if shape == "roundrect" else 0.0
    return _rounded(poly, min(rr, 0.5) * min(w, h))


def _pad(p, fx, fy, frot):
    """a pad -> (position, its copper as rings + capsules in board mm, its hole as capsules, its outline points)"""
    pat = sexpr.get(p, "at")
    px, py = _xy(pat)
    prot = F(pat[3]) if len(pat) > 3 else 0.0  # pad angle in the file is absolute (includes the footprint's)
    ax, ay = _rot(px, py, frot)
    cx, cy = fx + ax, fy + ay
    size = sexpr.get(p, "size") or [0, 0, 0]
    w, h = F(size[1]), F(size[2] if len(size) > 2 else size[1])
    drill = sexpr.get(p, "drill")
    off = sexpr.get(drill, "offset") if drill else None
    ox, oy = (F(off[1]), F(off[2])) if off else (0.0, 0.0)

    def T(q):  # pad frame (centred on the shape) -> board
        rx, ry = _rot(q[0] + ox, q[1] + oy, prot)
        return (cx + rx, cy + ry)
    rings, caps = ([], []) if p[2] == "np_thru_hole" else _pad_shape(p, p[3], w, h)
    rings = [[T(q) for q in r] for r in rings]
    caps = [T((c[0], c[1])) + T((c[2], c[3])) + (c[4],) for c in caps]
    hole = []
    if drill:
        a = [x for x in drill[1:] if not isinstance(x, list)]
        if a and a[0] == "oval":
            dw, dh = F(a[1]), F(a[2] if len(a) > 2 else a[1])
        elif a:
            dw = dh = F(a[0])
        else:
            dw = dh = 0.0
        if dw > 0:
            r, d = min(dw, dh) / 2, abs(dw - dh) / 2
            e = [(-d, 0.0), (d, 0.0)] if dw >= dh else [(0.0, -d), (0.0, d)]
            (x1, y1), (x2, y2) = ((cx + q[0], cy + q[1]) for q in (_rot(*e[0], prot), _rot(*e[1], prot)))
            hole = [(x1, y1, x2, y2, r)]
    outline = [q for r in rings for q in r] + [(c[i] + sx * c[4], c[i + 1] + sy * c[4]) for c in caps + hole
                                              for i in (0, 2) for sx in (-1, 1) for sy in (-1, 1)]
    return (cx, cy), {"rings": rings, "caps": caps}, hole, outline or [(cx, cy)]


ARC_TOL = 0.005  # mm: largest gap between an arc or circle and the chords that stand for it


def _layer(g):
    return sexpr.get(g, "layer", [0, ""])[1]


def _arc_pts(c, r, a0, sweep, tol=ARC_TOL):
    """points along the arc around c with radius r from angle a0 over `sweep` (radians, signed): chords within tol of
    the arc, and the arc's points furthest left / right / up / down, so its extent is exact"""
    if r <= tol or not sweep:
        return [c]
    n = max(2, min(720, math.ceil(abs(sweep) / (2 * math.acos(1 - tol / r)))))
    ts = {k / n for k in range(n + 1)}
    for q in range(-8, 9):  # the axis extremes inside the sweep
        t = (q * math.pi / 2 - a0) / sweep
        if 0 < t < 1:
            ts.add(t)
    return [(c[0] + r * math.cos(a0 + t * sweep), c[1] + r * math.sin(a0 + t * sweep)) for t in sorted(ts)]


def _arc3(p0, pm, p1):
    """a KiCad arc (start, mid, end) as points"""
    ax, ay = pm[0] - p0[0], pm[1] - p0[1]
    bx, by = p1[0] - p0[0], p1[1] - p0[1]
    d = 2 * (ax * by - ay * bx)
    if abs(d) < 1e-12:  # straight
        return [p0, p1]
    ux = (by * (ax * ax + ay * ay) - ay * (bx * bx + by * by)) / d
    uy = (ax * (bx * bx + by * by) - bx * (ax * ax + ay * ay)) / d
    c = (p0[0] + ux, p0[1] + uy)
    a0, am, a1 = (math.atan2(p[1] - c[1], p[0] - c[0]) for p in (p0, pm, p1))
    tau = 2 * math.pi
    sweep = (a1 - a0) % tau if (am - a0) % tau < (a1 - a0) % tau else -((a0 - a1) % tau)
    pts = _arc_pts(c, math.hypot(ux, uy), a0, sweep)
    return [p0] + pts[1:-1] + [p1]  # the file's end points exactly (they chain to the next shape)


def _bezier(p, n=32):
    """a cubic Bezier curve (4 control points) as n chords"""
    w = [((1 - t) ** 3, 3 * (1 - t) ** 2 * t, 3 * (1 - t) * t * t, t ** 3) for t in (k / n for k in range(n + 1))]
    return [(sum(a * q[0] for a, q in zip(c, p)), sum(a * q[1] for a, q in zip(c, p))) for c in w]


def _pts(node):
    """a (pts ...) list: xy points and arcs"""
    out = []
    for q in (node or [])[1:]:
        if q[0] == "xy":
            out.append(_xy(q))
        elif q[0] == "arc":
            a = _arc3(*(_xy(sexpr.get(q, k)) for k in ("start", "mid", "end")))
            out += a[1:] if out and math.dist(out[-1], a[0]) < 1e-6 else a
    return out


def _shape(g):
    """a graphic shape (gr_* / fp_*: line, arc, circle, rect, poly, curve) as [(points, closed)] in its own frame"""
    kind = g[0][3:]
    if kind == "line":
        return [([_xy(sexpr.get(g, "start")), _xy(sexpr.get(g, "end"))], False)]
    if kind == "arc":
        return [(_arc3(*(_xy(sexpr.get(g, k)) for k in ("start", "mid", "end"))), False)]
    if kind == "circle":
        c, e = _xy(sexpr.get(g, "center")), _xy(sexpr.get(g, "end"))
        pts = _arc_pts(c, math.dist(c, e), 0.0, 2 * math.pi)[:-1]
        return [(pts, True)] if len(pts) > 2 else []
    if kind == "rect":
        (x0, y0), (x1, y1) = _xy(sexpr.get(g, "start")), _xy(sexpr.get(g, "end"))
        x0, x1, y0, y1 = min(x0, x1), max(x0, x1), min(y0, y1), max(y0, y1)
        r = min(F(sexpr.get(g, "radius", [0, 0])[1]), (x1 - x0) / 2, (y1 - y0) / 2)  # KiCad 10: rounded corners
        if r <= 0:
            return [([(x0, y0), (x1, y0), (x1, y1), (x0, y1)], True)]
        h = math.pi / 2
        pts = []
        for cx, cy, a0 in ((x1 - r, y0 + r, -h), (x1 - r, y1 - r, 0.0), (x0 + r, y1 - r, h), (x0 + r, y0 + r, 2 * h)):
            pts += _arc_pts((cx, cy), r, a0, h)
        return [(pts, True)]
    if kind == "poly":
        pts = _pts(sexpr.get(g, "pts"))
        return [(pts, True)] if len(pts) > 2 else []
    if kind == "curve":
        p = _pts(sexpr.get(g, "pts"))
        return [(_bezier(p), False)] if len(p) == 4 else []
    return []


_FPOLY = re.compile(r'\(filled_polygon\s*\(layer\s+"?([^")\s]+)"?\s*\)\s*(?:\(island(?:\s+yes)?\)\s*)?'
                    r'\(pts\s*((?:\(xy\s[^()]*\)\s*)*)\)\s*\)')


def _zone_fills(text):
    """zones' filled polygons (most of a big board's file) read with one regex + numpy instead of the s-expression
    parser: the text with each replaced by (filled_polygon_ref n), and the polygons [(layer, array (n, 2))]"""
    fills = []

    def take(m):
        fills.append((m.group(1), np.array(m.group(2).replace("(xy", " ").replace(")", " ").split(),
                                           dtype=np.float64).reshape(-1, 2)))
        return f"(filled_polygon_ref {len(fills) - 1})"
    return _FPOLY.sub(take, text), fills


_N = r'([-+0-9.eE]+)'
_NET = r'\(net\s+("(?:[^"\\]|\\.)*"|\d+)\)\s*'
_LOCK = r'(?:\(locked(?:\s+yes)?\)\s*)?'
_SEG = re.compile(r'\(segment\s*\(start\s+' + _N + r'\s+' + _N + r'\)\s*\(end\s+' + _N + r'\s+' + _N + r'\)\s*'
                  r'\(width\s+' + _N + r'\)\s*' + _LOCK + r'\(layer\s+"([^"]+)"\)\s*' + _NET + r'\(uuid\s+"[^"]*"\)\s*\)')
_VIA = re.compile(r'\(via\s*\(at\s+' + _N + r'\s+' + _N + r'\)\s*\(size\s+' + _N + r'\)\s*\(drill\s+' + _N + r'\)\s*'
                  r'\(layers\s+"[^"]+"\s+"[^"]+"\)\s*' + _LOCK + _NET + r'\(uuid\s+"[^"]*"\)\s*\)')


def _tracks_vias(text):
    """track segments and vias written the way KiCad 9 / 10 write them (most of what is left of a big board's file),
    read with one regex each: the text without them, the segments (start x y, end x y, width, layer, net) and the
    vias (x, y, size, drill, net) - nets as the file has them (KiCad 10: "name", KiCad 9: number). Anything written
    another way (locked, a padstack, ...) stays in the text for the s-expression parser."""
    segs, vias = _SEG.findall(text), _VIA.findall(text)
    if segs:
        text = _SEG.sub("", text)
    if vias:
        text = _VIA.sub("", text)
    return text, segs, vias


def _arc_len(p0, pm, p1):
    """length of the KiCad arc start / mid / end"""
    pts = _arc3(p0, pm, p1)
    return sum(math.dist(a, c) for a, c in zip(pts, pts[1:]))


def _parse(path):
    with open(path) as f:
        text, fills = _zone_fills(f.read())
    text, segs, vias = _tracks_vias(text)
    tree = sexpr.parse(text)
    netnum = {n[1]: n[2] for n in sexpr.find(tree, "net") if len(n) > 2}  # KiCad 9 header: (net 3 "GND")

    def net_of(node):
        n = sexpr.get(node, "net")
        if not n or len(n) < 2:
            return ""
        return n[-1] if len(n) > 2 or n[1] not in netnum else netnum[n[1]]

    def net_str(s):  # a net as _tracks_vias read it
        return s[1:-1] if s[:1] == '"' else netnum.get(s, "")
    b = {"version": sexpr.get(tree, "generator_version", [None, "?"])[1], "layers": [], "tracks": [], "arcs": [],
         "vias": [], "pads": [], "parts": [], "zones": [], "copper_gfx": [], "outline": [], "edges": []}
    for l in sexpr.get(tree, "layers", [])[1:]:
        if isinstance(l, list) and len(l) > 2 and l[1].endswith(".Cu"):
            b["layers"].append(l[1])
    b["tracks"] = [(net_str(n), L, F(x1), F(y1), F(x2), F(y2), F(w)) for x1, y1, x2, y2, w, L, n in segs]
    b["vias"] = [(net_str(n), F(x), F(y), F(s), F(d)) for x, y, s, d, n in vias]
    for t in sexpr.find(tree, "segment"):
        (x1, y1), (x2, y2) = _xy(sexpr.get(t, "start")), _xy(sexpr.get(t, "end"))
        b["tracks"].append((net_of(t), sexpr.get(t, "layer")[1], x1, y1, x2, y2, F(sexpr.get(t, "width")[1])))
    for t in sexpr.find(tree, "arc"):  # (net, layer, start, mid, end, width, length)
        p = [_xy(sexpr.get(t, k)) for k in ("start", "mid", "end")]
        b["arcs"].append((net_of(t), sexpr.get(t, "layer")[1], *p, F(sexpr.get(t, "width")[1]), _arc_len(*p)))
    for v in sexpr.find(tree, "via"):
        x, y = _xy(sexpr.get(v, "at"))
        b["vias"].append((net_of(v), x, y, F(sexpr.get(v, "size")[1]), F(sexpr.get(v, "drill")[1])))
    for fp in sexpr.find(tree, "footprint"):
        at = sexpr.get(fp, "at")
        fx, fy = _xy(at)
        frot = F(at[3]) if len(at) > 3 else 0.0
        props = {p[1]: p[2] for p in sexpr.find(fp, "property") if len(p) > 2}
        ref = props.get("Reference", "")
        side = "bottom" if sexpr.get(fp, "layer")[1] == "B.Cu" else "top"
        nets = {}
        for p in sexpr.find(fp, "pad"):
            (x, y), copper, hole, pts = _pad(p, fx, fy, frot)
            lays = [l for l in sexpr.get(p, "layers")[1:]]
            net = net_of(p)
            b["pads"].append({"ref": ref, "pad": p[1], "net": net, "x": round(x, 4), "y": round(y, 4),
                              "layers": lays, "th": p[2] == "thru_hole", "poly": pts, "copper": copper,
                              "hole": hole})
            if p[1]:
                nets[p[1]] = net
        b["parts"].append({"ref": ref, "value": props.get("Value", ""), "footprint": fp[1], "x": fx, "y": fy,
                           "rot": frot, "side": side, "pads": nets})
    for z in sexpr.find(tree, "zone"):  # (net, layer, points (n, 2)): outline and holes, joined by zero-width cuts
        net = net_of(z)
        for fpoly in sexpr.find(z, "filled_polygon_ref"):
            b["zones"].append((net, *fills[int(fpoly[1])]))
        for fpoly in sexpr.find(z, "filled_polygon"):  # one the regex did not take (e.g. an arc among its points)
            b["zones"].append((net, sexpr.get(fpoly, "layer")[1], np.array(_pts(sexpr.get(fpoly, "pts")), np.float64)))
    for g in tree:  # the board outline: every Edge.Cuts shape, the board's own and the footprints'; copper graphics
        if isinstance(g, list) and g and g[0].startswith("gr_"):
            if _layer(g) == "Edge.Cuts":
                b["edges"] += _shape(g)
            elif _layer(g).endswith(".Cu"):
                rings, caps = _graphic(g)
                if rings or caps:
                    b["copper_gfx"].append((net_of(g), _layer(g), {"rings": rings, "caps": caps}))
    for part, fp in zip(b["parts"], sexpr.find(tree, "footprint")):
        at = sexpr.get(fp, "at")
        fx, fy, frot = F(at[1]), F(at[2]), F(at[3]) if len(at) > 3 else 0.0

        def T(q):  # footprint coordinates (already mirrored on the back) -> board
            x, y = _rot(*q, frot)
            return (fx + x, fy + y)
        part["courtyard"] = []  # the points of its courtyard shapes (F/B.CrtYd), board mm
        for g in fp:
            if isinstance(g, list) and g and g[0].startswith("fp_"):
                if _layer(g) in ("F.CrtYd", "B.CrtYd"):
                    part["courtyard"] += [T(q) for pts, _ in _shape(g) for q in pts]
                elif _layer(g) == "Edge.Cuts":
                    for pts, closed in _shape(g):
                        b["edges"].append(([T(q) for q in pts], closed))
                elif _layer(g).endswith(".Cu"):
                    rings, caps = _graphic(g)
                    if rings or caps:
                        b["copper_gfx"].append((net_of(g), _layer(g), {
                            "rings": [[T(q) for q in r] for r in rings],
                            "caps": [T(c[:2]) + T(c[2:4]) + (c[4],) for c in caps]}))
    for pts, closed in b["edges"]:
        ring = pts + pts[:1] if closed else pts
        b["outline"] += [(a[0], a[1], c[0], c[1]) for a, c in zip(ring, ring[1:])]
    return b


def load(board):
    """the parsed board (a board dir or a .kicad_pcb), cached per path + mtime"""
    path = board if board.endswith(".kicad_pcb") else os.path.join(board, "project", "board.kicad_pcb")
    st = os.stat(path)
    key = hashlib.sha1(f"{os.path.abspath(path)}|{st.st_mtime_ns}|{st.st_size}|6".encode()).hexdigest()[:16]
    cdir = os.path.join(WB, "cache", "boardq")
    cp = os.path.join(cdir, key + ".pkl")
    if os.path.exists(cp):
        with open(cp, "rb") as f:
            return pickle.load(f)
    b = _parse(path)
    os.makedirs(cdir, exist_ok=True)
    tmp = f"{cp}.{os.getpid()}.tmp"
    with open(tmp, "wb") as f:
        pickle.dump(b, f, protocol=pickle.HIGHEST_PROTOCOL)
    os.replace(tmp, cp)  # another process never reads half a cache file
    return b


def bbox(b):
    """the board's extent: its outline (Edge.Cuts), or without one everything on it (pads, tracks, vias, zones, parts)"""
    pts = [q for pts, _ in b["edges"] for q in pts]
    if not pts:
        pts = ([q for p in b["pads"] for q in p["poly"]] + [t[2:4] for t in b["tracks"]] + [t[4:6] for t in b["tracks"]]
               + [q for a in b["arcs"] for q in a[2:5]] + [v[1:3] for v in b["vias"]]
               + [(p["x"], p["y"]) for p in b["parts"]])
        for z in b["zones"]:
            if len(z[2]):
                zp = np.asarray(z[2])
                pts += [tuple(zp.min(axis=0)), tuple(zp.max(axis=0))]
    if not pts:
        return (0, 0, 100, 100)
    xs, ys = [q[0] for q in pts], [q[1] for q in pts]
    return (min(xs), min(ys), max(xs), max(ys))


MARGIN = 1.5  # mm around the board in a picture of all of it (boardview / loopcheck use it too)


def frame(box, margin=MARGIN):
    """the view of a whole board: its extent (x0, y0, x1, y1) plus `margin` on every side"""
    x0, y0, x1, y1 = box
    return (x0 - margin, y0 - margin, x1 + margin, y1 + margin)


def outline_loops(b, tol=0.02):
    """the outline as closed loops of points: closed shapes as they are, lines / arcs / curves chained end to end
    (within tol mm); a chain that does not close is left out (drawn, not filled)"""
    loops = [list(p) for p, closed in b["edges"] if closed and len(p) > 2]
    rest = [list(p) for p, closed in b["edges"] if not closed and len(p) > 1]
    while rest:
        cur = rest.pop()
        while True:
            if len(cur) > 2 and math.dist(cur[0], cur[-1]) <= tol:
                loops.append(cur[:-1])
                break
            j = next((i for i, p in enumerate(rest) if min(math.dist(cur[-1], p[0]), math.dist(cur[-1], p[-1])) <= tol),
                     None)
            if j is None:
                break
            p = rest.pop(j)
            cur += p[1:] if math.dist(cur[-1], p[0]) <= tol else p[-2::-1]
    return loops


def _lengths(b):
    """(net, layer, mm) of every track segment and arc"""
    for t in b["tracks"]:
        yield t[0], t[1], math.dist(t[2:4], t[4:6])
    for a in b["arcs"]:
        yield a[0], a[1], a[6]


def summary(b):
    x0, y0, x1, y1 = bbox(b)
    nets = {p["net"] for p in b["pads"] if p["net"]}
    return {"kicad": b["version"], "copper_layers": b["layers"], "size_mm": [round(x1 - x0, 2), round(y1 - y0, 2)],
            "bbox": [round(v, 3) for v in (x0, y0, x1, y1)], "parts": len(b["parts"]),
            "parts_bottom": sum(1 for p in b["parts"] if p["side"] == "bottom"), "nets": len(nets),
            "track_segments": len(b["tracks"]) + len(b["arcs"]), "vias": len(b["vias"]),
            "zones": len({(z[0], z[1]) for z in b["zones"]}), "track_length_mm": round(sum(t[2] for t in _lengths(b)), 1)}


def parts(b, pattern="*"):
    out = []
    for p in b["parts"]:
        if any(fnmatch.fnmatchcase(s, pattern) for s in (p["ref"], p["value"], p["footprint"])):
            out.append({k: p[k] for k in ("ref", "value", "footprint", "x", "y", "rot", "side", "pads")})
    return sorted(out, key=lambda p: (p["ref"].rstrip("0123456789"), int("0" + "".join(c for c in p["ref"] if c.isdigit()))))


def nets(b, pattern="*"):
    cnt, length = {}, {}
    for p in b["pads"]:
        if p["net"]:
            cnt[p["net"]] = cnt.get(p["net"], 0) + 1
    for n, _, mm in _lengths(b):
        length[n] = length.get(n, 0.0) + mm
    return [{"net": n, "pads": cnt[n], "track_mm": round(length.get(n, 0.0), 3)}
            for n in sorted(cnt) if fnmatch.fnmatchcase(n, pattern)]


def net(b, name):
    pads = [{k: p[k] for k in ("ref", "pad", "x", "y", "layers")} for p in b["pads"] if p["net"] == name]
    per = {}
    for n, L, mm in _lengths(b):
        if n == name:
            per[L] = per.get(L, 0.0) + mm
    vias = [(round(v[1], 3), round(v[2], 3)) for v in b["vias"] if v[0] == name]
    zl = sorted({z[1] for z in b["zones"] if z[0] == name})
    if not pads and not per and not vias:
        return {"net": name, "error": "no such net on this board"}
    return {"net": name, "pads": pads, "track_mm_per_layer": {k: round(v, 3) for k, v in sorted(per.items())},
            "track_mm": round(sum(per.values()), 3), "vias": len(vias), "via_xy": vias[:200], "zone_layers": zl}


BG, BOARD, EDGE = CD.BG, CD.BOARD, CD.EDGE  # background, board, outline (tools/copper_style.json; boardview's too)


def _pad_layer(p, show):
    """the copper layer a pad is drawn with (None: not shown) and whether it is on both sides: pads on '*.Cu' or on
    both outer layers are drawn once, with the top-most shown layer"""
    cu = [l for l in p["layers"] if l.endswith(".Cu")]
    if not cu or not (p["copper"]["rings"] or p["copper"]["caps"]):
        return None, False
    if "*.Cu" in cu or "F&B.Cu" in cu or ("F.Cu" in cu and "B.Cu" in cu):
        return (show[-1] if show else None), True
    on = [l for l in show if l in cu]
    return (on[-1] if on else None), False


def render(b, out, box=None, layers=None, highlight=(), px=1400):
    """PNG of the whole board (its outline plus MARGIN mm, see frame) or of the region `box` (x0, y0, x1, y1 mm), `px`
    on the longer side, drawn by copperdraw in the look of copper_style.json: the board's shape, then layer by layer
    from the bottom up (B.Cu, inner layers, F.Cu) its zones (filled polygons with their holes), tracks and arcs (round
    caps and joins, each at its width) and pads (their real shapes), then vias as rings, drill holes and the outline;
    `highlight` nets yellow on top. Anti-aliased. Written to a temporary file and renamed, so a reader never sees half a
    picture. Returns the image size."""
    cv = CD.Canvas(box or frame(bbox(b)), px=px)
    show = CD.stack([L for L in b["layers"] if not layers or L in set(layers)])
    hl = set(highlight)
    tol = CD.TOL / cv.s  # mm: arcs as chords within TOL px
    zones = {L: [] for L in show}
    hz = {L: [] for L in show}  # highlighted nets' zones: in their layer's place, under the tracks drawn after them
    tracks = {L: [] for L in show}
    gfx = {L: ([], []) for L in show}
    pads = {L: ([], [], []) for L in show}  # rings, caps of single-layer pads, those of pads through the board
    hrings, hcaps, htracks = [], [], []
    for net, L, pts in b["zones"]:
        if L in zones and len(pts) > 2:
            (hz[L] if net in hl else zones[L]).append(pts)
    for t in b["tracks"]:
        if t[1] in tracks:
            (htracks if t[0] in hl else tracks[t[1]]).append((t[2], t[3], t[4], t[5], t[6] / 2))
    for a in b["arcs"]:
        if a[1] in tracks:
            q = CD.arc_points(a[2], a[3], a[4], tol)
            (htracks if a[0] in hl else tracks[a[1]]).extend((p[0], p[1], c[0], c[1], a[5] / 2) for p, c in zip(q, q[1:]))
    for net, L, g in b["copper_gfx"]:
        if L in gfx:
            rings, caps = (hrings, hcaps) if net in hl else gfx[L]
            rings += g["rings"]
            caps += g["caps"]
    holes = []
    for p in b["pads"]:
        holes += p["hole"]
        L, through = _pad_layer(p, show)
        if L is None:
            continue
        if p["net"] in hl:
            hrings += p["copper"]["rings"]
            hcaps += p["copper"]["caps"]
            continue
        rings, caps, tcaps = pads[L]
        rings += [("t" if through else "", r) for r in p["copper"]["rings"]]
        (tcaps if through else caps).extend(p["copper"]["caps"])
    minr = CD.STYLE["min_track_px"] / 2
    op = CD.STYLE["pad"]["opacity"]
    jobs = [cv.board_job(outline_loops(b))]
    for L in show:
        col = CD.layer_colour(L)
        rings, caps, tcaps = pads[L]
        jobs += [(col, CD.layer_opacity(L, "zone"), dict(rings=[np.asarray(z) for z in zones[L]])),
                 (CD.HIGHLIGHT, CD.STYLE["highlight_zone_opacity"], dict(rings=[np.asarray(z) for z in hz[L]])),
                 (col, CD.layer_opacity(L, "track"), dict(rings=gfx[L][0], caps=gfx[L][1],
                                                         px_caps=cv.caps(tracks[L], minr) if tracks[L] else None)),
                 (CD.pad_colour(L), op, dict(rings=[r for k, r in rings if not k], caps=caps)),
                 (CD.pad_colour("through"), op, dict(rings=[r for k, r in rings if k], caps=tcaps))]
    jobs.append((CD.STYLE["via"]["ring"], CD.STYLE["via"]["opacity"],
                 dict(caps=[(v[1], v[2], v[1], v[2], v[3] / 2) for v in b["vias"] if v[0] not in hl])))
    if hl:
        hcaps += [(v[1], v[2], v[1], v[2], v[3] / 2) for v in b["vias"] if v[0] in hl]
        jobs.append((CD.HIGHLIGHT, 1.0, dict(rings=hrings, caps=hcaps, px_caps=cv.caps(htracks, minr) if htracks else None)))
    holes += [(v[1], v[2], v[1], v[2], v[4] / 2) for v in b["vias"]]
    jobs += [(CD.HOLE, 1.0, dict(caps=holes)), cv.outline_job(b["edges"])]
    cv.fills(jobs)
    cv.save(out)
    return cv.W, cv.H


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("what", choices=["summary", "parts", "nets", "net", "render"])
    ap.add_argument("arg", nargs="?", default="*")
    ap.add_argument("--box", nargs=4, type=float)
    ap.add_argument("--layers", nargs="+")
    ap.add_argument("--nets", nargs="+", default=[])
    ap.add_argument("--px", type=int, default=1400)
    a = ap.parse_args()
    b = load(a.board)
    if a.what == "render":
        print(json.dumps({"png": a.arg, "size": render(b, a.arg, a.box, a.layers, a.nets, a.px)}))
        return
    r = {"summary": lambda: summary(b), "parts": lambda: parts(b, a.arg), "nets": lambda: nets(b, a.arg),
         "net": lambda: net(b, a.arg)}[a.what]()
    print(json.dumps(r, indent=1))


if __name__ == "__main__":
    main()
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(0)  # everything is written and closed; Python's own teardown of numpy and the parse took ~0.1 s
