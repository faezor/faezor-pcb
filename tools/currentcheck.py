#!/usr/bin/env python3
"""Current paths: can the copper between two parts carry the current the board is specified for?

KiCad's DRC checks clearances, never ampacity, and routing cuts power pours (signal tracks through them on routing
layers, via antipads in the planes), so a 60 A path can end up as a 2 mm neck without any check failing. This
measures each declared path on the routed board and rates it with IPC-2221.

  currentcheck.py boards/<b> [--pcb file.kicad_pcb] [--png out.png]   -> CURRENT_OK / CURRENT_FAIL, exit 1 on fail

Declared in the board's erc.yaml (amps = the continuous current; refs are the parts at each end, several = in parallel):

  current_paths:
    - {net: BAT_MID, from: [Q10, Q11], to: [Q12, Q13], amps: 60, why: "battery current, both switch pairs"}
    - {net: PH_U, from: [Q1], to: [Q4, Q7], amps: 60}
  copper: {outer_um: 70, inner_um: 35, plating_um: 18}   # what the order will say (default 35 / 17.5 / 18)
  current_dt: 20                                          # allowed temperature rise in K (default 20)

Per path and copper layer: the narrowest width of the net's copper (zone fills + tracks) between the two ends, found by
eroding it until the ends disconnect (a layer counts when the ends reach it by their pads or by their vias: the net's
vias within 3 mm of a pad that the pad's own copper joins - in the pad, or on the track or pour it lies in on one of the
pad's layers). Each layer's rating is IPC-2221 (I = k * dT^0.44 * A^0.725, A in mil^2, k 0.048 outer / 0.024 inner) at
that width; the layers carry in parallel. The current that leaves the pads' own layer goes through the vias at each end:
those are rated as IPC-2221 inner conductors with the barrel's cross-section. IPC-2221 is for long conductors, so a
short neck is rated conservatively - widen it anyway, it is where the board gets hot.

A path that changes layer on the way - a link routed on one face, through vias, on the other - joins its ends on no
single layer. It is followed too: on the copper no layer's own row has counted, the widest way from end to end through
the net's vias, the fewest layer changes first. Its rating is the least of its legs' (each leg's narrowest width
between where the way enters and leaves that layer) and of the vias at each change (all the net's vias that join the
two pieces of copper, in parallel); several such ways add up with the layers. A by-pass that leaves and rejoins copper
a layer's row has counted is not added (the rating errs low). Printed as [F 1.2 mm=4.1 A > 2 vias=3.5 A > B ...].

This is a screen: one way per layer, rated at its narrowest width as if it were long. The webs between the ball vias
under a BGA carry in parallel, and a short neck between two wide areas is cooled through its ends - both read "0 A"
here. A board that solves the field of its supply copper (the drop, the current through each neck, its heat) names its
script in erc.yaml, `field_check: <script inside the board folder>`; bin/check runs it on the board file before this
step, and it writes run/out/field_check.json:

  {"board_sha256": "<sha256 of the board file it judged>",
   "paths": [{"net": ..., "from": [...], "to": [...], "amps": ..., "ok": true, "how": "<its numbers, one line>"}]}

A path the screen fails for its copper or its vias is then passed when that file judges the same path (net, from, to,
amps) ok ON THIS VERY BOARD FILE and says how; its line reads "OK ... IPC screen ... - judged by the board's field
solve: <how>". No row, a row without numbers, another current, a file of another board file: the screen's FAIL stands.
A path with no pad of its net at an end is never passed this way.
"""
import argparse
import hashlib
import json
import math
import os
import re
import sys

import yaml
from shapely.geometry import LineString, Point, Polygon
from shapely.ops import unary_union

VIA_REACH = 3.0  # mm: vias this close to an end pad's edge that its own copper joins count as that end's vias (pad_vias)
MIL = 1 / 0.0254  # mil per mm


def blocks(s, tag, start=0, end=None):
    """the s-expressions `(tag ...)` in s[start:end] (any depth), as (start, end) offsets"""
    end = len(s) if end is None else end
    pat = re.compile(r"\(" + re.escape(tag) + r"[\s)]")
    i = start
    while True:
        m = pat.search(s, i, end)
        if not m:
            return
        j, d = m.start(), 0
        while True:
            c = s[j]
            if c == "(":
                d += 1
            elif c == ")":
                d -= 1
                if d == 0:
                    break
            elif c == '"':
                j = s.index('"', j + 1)
            j += 1
        yield m.start(), j + 1
        i = j + 1


def net_of(b, names):
    m = re.search(r'\(net (?:(\d+) )?"([^"]*)"\)', b)
    if m:
        return m.group(2)
    m = re.search(r"\(net (\d+)\)", b)
    return names.get(m.group(1), "") if m else ""


def load(path):
    return load_text(open(path, encoding="utf-8").read())


def load_text(s):
    names = {m.group(1): m.group(2) for m in re.finditer(r'^\t\(net (\d+) "([^"]*)"\)', s, re.M)}
    order = [m.group(1) for m in re.finditer(r'\(\d+ "([^"]+\.Cu)" (?:signal|power|mixed|jumper)', s)]
    geo, vias, pads, fps, padgeo = {}, [], {}, [], {}
    for a, b in blocks(s, "footprint"):
        fps.append((a, b))
    for a, b in blocks(s, "zone"):
        z = s[a:b]
        if "(keepout" in z or "(rule_area" in z:
            continue
        zn = re.search(r'\(net_name "([^"]*)"\)', z)
        net = zn.group(1) if zn else net_of(z, names)
        for fa, fb in blocks(z, "filled_polygon"):
            f = z[fa:fb]
            ly = re.search(r'\(layer "([^"]+)"\)', f).group(1)
            pts = [(float(x), float(y)) for x, y in re.findall(r"\(xy ([-\d.e]+) ([-\d.e]+)\)", f)]
            if len(pts) > 2:
                geo.setdefault((net, ly), []).append(Polygon(pts).buffer(0))
    for tag in ("segment", "arc"):
        for a, b in blocks(s, tag):
            if any(fa < a < fb for fa, fb in fps):
                continue
            t = s[a:b]
            pts = [re.search(r"\(" + k + r" ([-\d.e]+) ([-\d.e]+)\)", t) for k in ("start", "mid", "end")]
            pts = [(float(m.group(1)), float(m.group(2))) for m in pts if m]
            w, ly = re.search(r"\(width ([\d.e]+)\)", t), re.search(r'\(layer "([^"]+)"\)', t)
            if not w or not ly or len(pts) < 2:
                continue
            w, ly = float(w.group(1)), ly.group(1)
            geo.setdefault((net_of(t, names), ly), []).append(LineString(pts).buffer(w / 2))
    for a, b in blocks(s, "via"):
        if any(fa < a < fb for fa, fb in fps):
            continue
        v = s[a:b]
        at = re.search(r"\(at ([-\d.e]+) ([-\d.e]+)", v)
        span = re.search(r'\(layers "([^"]+\.Cu)" "([^"]+\.Cu)"\)', v)
        vias.append({"net": net_of(v, names), "x": float(at.group(1)), "y": float(at.group(2)),
                     "size": float(re.search(r"\(size ([\d.e]+)", v).group(1)),
                     "drill": float(re.search(r"\(drill ([\d.e]+)", v).group(1)),
                     "layers": (span.group(1), span.group(2)) if span else None})
    for fa, fb in fps:
        f = s[fa:fb]
        ref = re.search(r'\(property "Reference" "([^"]+)"', f) or re.search(r"\(fp_text reference \"?([^\s\"]+)", f)
        at = re.search(r"^\t\t\(at ([-\d.e]+) ([-\d.e]+)(?: ([-\d.e]+))?\)", f, re.M)
        X, Y, R = float(at.group(1)), float(at.group(2)), math.radians(float(at.group(3) or 0))
        for pa, pb in blocks(f, "pad"):
            p = f[pa:pb]
            pat = re.search(r"\(at ([-\d.e]+) ([-\d.e]+)", p)
            sz = re.search(r"\(size ([\d.e]+) ([\d.e]+)\)", p)
            ls = re.search(r"\(layers ([^)]*)\)", p).group(1)
            lays = set(order) if '"*.Cu"' in ls or "*.Cu" in ls.split() else set(re.findall(r'"?([^"\s]+\.Cu)"?', ls))
            x, y = float(pat.group(1)), float(pat.group(2))
            pa = re.match(r"\(at [-\d.e]+ [-\d.e]+ ([-\d.e]+)\)", p[pat.start():])
            q = {"net": net_of(p, names), "layers": lays, "r": max(float(sz.group(1)), float(sz.group(2))) / 2,
                 "x": X + x * math.cos(R) + y * math.sin(R), "y": Y - x * math.sin(R) + y * math.cos(R)}
            pads.setdefault(ref.group(1), []).append(q)
            # the pad is copper too: tracks that meet in a part's pad on the way are joined by it. Its box (size, turned
            # by the angle the file gives the pad, which includes the footprint's)
            if q["net"]:
                hx, hy = float(sz.group(1)) / 2, float(sz.group(2)) / 2
                t = math.radians(float(pa.group(1)) if pa else 0.0)
                box = Polygon([(q["x"] + u * math.cos(t) + v * math.sin(t), q["y"] - u * math.sin(t) + v * math.cos(t))
                               for u, v in ((-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy))])
                for ly in lays:
                    padgeo.setdefault((q["net"], ly), []).append(box)
    return {"geo": geo, "vias": vias, "pads": pads, "layers": order, "padgeo": padgeo}


def ipc2221(width_mm, thick_um, dt, outer):
    area = width_mm * MIL * thick_um / 25.4  # mil^2 (1 mil = 25.4 um)
    return (0.048 if outer else 0.024) * dt ** 0.44 * area ** 0.725


def via_amps(drill, plating_um, dt):
    barrel = math.pi * (drill * 1000 + plating_um) * plating_um / 25.4 ** 2  # mil^2
    return 0.024 * dt ** 0.44 * barrel ** 0.725


def _z(layer):
    """a copper layer's place in the stack: F.Cu, In1.Cu .. InN.Cu, B.Cu"""
    if layer == "F.Cu":
        return 0
    m = re.match(r"In(\d+)\.Cu", layer)
    return int(m.group(1)) if m else 10 ** 6


def via_on(v, layer):
    """a via reaches the layers between the two it names (a via read without them: every layer)"""
    span = v.get("layers")
    if not span:
        return True
    lo, hi = sorted((_z(span[0]), _z(span[1])))
    return lo <= _z(layer) <= hi


def pieces(g):
    """the separate pieces of copper in g"""
    return [q for q in getattr(g, "geoms", [g]) if not q.is_empty and q.area > 0]


def copper(b, net, layer):
    """the net's copper on one layer: zone fills, tracks and its pads (a pad on the way joins the tracks that end in it)"""
    c = b.setdefault("_copper", {})
    if (net, layer) not in c:
        c[(net, layer)] = unary_union(b["geo"].get((net, layer), []) + b.get("padgeo", {}).get((net, layer), []))
    return c[(net, layer)]


def pad_vias(b, net, p):
    """The vias of pad p's end: the net's vias within VIA_REACH of its edge that the pad's own copper joins - the piece
    of the net's copper the pad lies in, on one of the pad's layers, touches the via (a via in the pad, or one its track
    or pour reaches). A via near the pad that only other copper reaches is not the pad's: until 2026-12-09 every via in
    reach was, and a pad -> via -> 0.2 mm inner track -> via -> pad way, its second via 3.5 mm from the first pad, read as
    the 1.1 mm of copper that via stands in on the pad's own layer (2026-12-09, an eFuse's output on a four-layer board:
    "carries 3.8 A" for a way of 0.3 A that only the board's field solve found)"""
    c = b.setdefault("_pad_vias", {})
    key = (net, p["x"], p["y"], tuple(sorted(p["layers"])))
    if key not in c:
        near = [v for v in b["vias"] if v["net"] == net and math.hypot(v["x"] - p["x"], v["y"] - p["y"]) <= p["r"] + VIA_REACH]
        at = Point(p["x"], p["y"])
        own = [(ly, q) for ly in p["layers"] for q in pieces(copper(b, net, ly)) if near and q.distance(at) <= 1e-6]
        c[key] = [v for v in near if any(via_on(v, ly) and q.distance(Point(v["x"], v["y"])) <= v["size"] / 2 for ly, q in own)]
    return c[key]


def end_points(b, net, refs, layer):
    """an end on one layer: its pads there, and their vias (pad_vias) on the layers they reach"""
    pts, missing = [], []
    for r in refs:
        ps = [p for p in b["pads"].get(r, []) if p["net"] == net]
        if not ps:
            missing.append(r)
        for p in ps:
            if layer in p["layers"]:
                pts.append((p["x"], p["y"], p["r"]))
            for v in pad_vias(b, net, p):
                if via_on(v, layer):
                    pts.append((v["x"], v["y"], v["size"] / 2))
    return pts, missing


def end_vias(b, net, refs):
    """the vias of an end's pads (pad_vias), each once"""
    out = {}
    for r in refs:
        for p in b["pads"].get(r, []):
            if p["net"] == net:
                for v in pad_vias(b, net, p):
                    out[id(v)] = v
    return list(out.values())


def neck(g, A, B):
    """the narrowest width (mm) of copper g between end points A and B; 0 if they do not connect"""
    def joined(r):
        e = g.buffer(-r)
        if e.is_empty:
            return False
        parts = list(getattr(e, "geoms", [e]))

        def touch(P):
            return {i for i, c in enumerate(parts) for (x, y, pr) in P if c.distance(Point(x, y)) <= r + pr}
        return bool(touch(A) & touch(B))
    if not A or not B or not joined(0.02):
        return 0.0
    lo, hi = 0.02, 40.0
    while hi - lo > 0.005:  # the width to 0.01 mm: 0.1 mm is a third of a 0.3 mm track
        m = (lo + hi) / 2
        lo, hi = (m, hi) if joined(m) else (lo, m)
    return 2 * lo


def over_layers(b, net, a, z, left, cu, dt):
    """The widest way between the two ends that changes layer on the way, on the copper `left` ({layer: what no
    layer's own row has counted}). The ends are their pads and the vias at them (end_points); every via of the net
    joins the layers it reaches. -> None, or {"legs": [(layer, narrowest width, amps)], "changes": [(vias, amps)],
    "rating": the least of them, "copper": [(layer, the piece of copper the leg runs on)]}"""
    lays = [ly for ly in b["layers"] if ly in left and not left[ly].is_empty]
    vias = [(v["x"], v["y"], v["size"] / 2, v) for v in b["vias"] if v["net"] == net]
    if not lays or not vias:
        return None
    A = {ly: end_points(b, net, a, ly)[0] for ly in lays}
    B = {ly: end_points(b, net, z, ly)[0] for ly in lays}

    def way(r):
        """the copper eroded by r: its pieces per layer, joined by the vias that touch them; -> (the pieces from end to
        end, all pieces), or None"""
        parts = {ly: pieces(left[ly].buffer(-r)) for ly in lays}

        def touch(ly, P):
            return {(ly, i) for i, c in enumerate(parts[ly]) for (x, y, pr) in P if c.distance(Point(x, y)) <= r + pr}
        start = set().union(*(touch(ly, A[ly]) for ly in lays))
        goal = set().union(*(touch(ly, B[ly]) for ly in lays))
        if not start or not goal:
            return None
        link = {}
        for x, y, vr, v in vias:
            on = sorted(set().union(*(touch(ly, [(x, y, vr)]) for ly in lays if via_on(v, ly))))
            for n in on:
                link.setdefault(n, set()).update(m for m in on if m[0] != n[0])
        prev, queue = {n: None for n in start}, sorted(start)
        while queue:  # breadth first: the fewest layer changes
            n = queue.pop(0)
            if n in goal and prev[n] is not None:  # (a layer that joins the ends by itself has its own row)
                nodes = [n]
                while prev[nodes[-1]] is not None:
                    nodes.append(prev[nodes[-1]])
                return nodes[::-1], parts
            for m in sorted(link.get(n, ())):
                if m not in prev:
                    prev[m] = n
                    queue.append(m)
        return None
    if not way(0.02):
        return None
    lo, hi = 0.02, 40.0
    while hi - lo > 0.05:
        m = (lo + hi) / 2
        lo, hi = (m, hi) if way(m) else (lo, m)
    nodes, parts = way(lo)
    solid = [next(q for q in pieces(left[ly]) if q.intersects(parts[ly][i])) for ly, i in nodes]

    def between(k):
        """the net's vias that join leg k's copper to leg k + 1's"""
        return [(x, y, vr, v) for x, y, vr, v in vias if via_on(v, nodes[k][0]) and via_on(v, nodes[k + 1][0])
                and solid[k].distance(Point(x, y)) <= vr and solid[k + 1].distance(Point(x, y)) <= vr]
    outer = {"F.Cu", "B.Cu"}
    legs, changes = [], []
    for k, (ly, _) in enumerate(nodes):
        ent = A[ly] if k == 0 else [q[:3] for q in between(k - 1)]
        ext = B[ly] if k == len(nodes) - 1 else [q[:3] for q in between(k)]
        w, o = neck(solid[k], ent, ext), ly in outer
        legs.append((ly, w, ipc2221(w, cu["outer_um"] if o else cu["inner_um"], dt, o) if w > 0 else 0.0))
        if k < len(nodes) - 1:
            vs = between(k)
            changes.append((len(vs), sum(via_amps(q[3]["drill"], cu["plating_um"], dt) for q in vs)))
    return {"legs": legs, "changes": changes, "rating": min([i for _, _, i in legs] + [c for _, c in changes]),
            "copper": [(ly, solid[k]) for k, (ly, _) in enumerate(nodes)]}


def check_path(b, p, cu, dt):
    net, a, z, amps = p["net"], list(p["from"]), list(p["to"]), float(p["amps"])
    outer = {"F.Cu", "B.Cu"}
    rows, total, missing = [], 0.0, set()
    left = {}  # the copper no layer's row counts: where a way over several layers is looked for
    for ly in b["layers"]:
        if unary_union(b["geo"].get((net, ly), [])).is_empty:
            continue
        # with the net's pads on the layer: a pad on the way joins the tracks that end in it
        g = copper(b, net, ly)
        A, ma = end_points(b, net, a, ly)
        B, mb = end_points(b, net, z, ly)
        missing |= set(ma) | set(mb)
        w = neck(g, A, B)
        if w <= 0:
            left[ly] = g
            continue
        o = ly in outer
        i = ipc2221(w, cu["outer_um"] if o else cu["inner_um"], dt, o)
        rows.append((ly, w, i))
        total += i

        def at(q, P):
            return any(q.distance(Point(x, y)) <= pr + 0.02 for x, y, pr in P)
        rest = [q for q in pieces(g) if not (at(q, A) and at(q, B))]
        if rest:
            left[ly] = unary_union(rest)
    routes = []
    while len(routes) < 8:
        rt = over_layers(b, net, a, z, left, cu, dt)
        if not rt:
            break
        routes.append(rt)
        total += rt["rating"]
        for ly, piece in rt["copper"]:
            left[ly] = left[ly].difference(piece.buffer(1e-4))
    ends = []
    for side, refs in (("from", a), ("to", z)):
        pad_layers = {ly for r in refs for q in b["pads"].get(r, []) if q["net"] == net for ly in q["layers"]}
        off = sum(i for ly, _, i in rows if ly not in pad_layers)
        share = amps * off / total if total else 0.0
        vs = end_vias(b, net, refs)
        cap = sum(via_amps(v["drill"], cu["plating_um"], dt) for v in vs)
        ends.append((side, "+".join(refs), len(vs), cap, share))
    ok = total >= amps and all(cap >= share - 1e-9 for *_, cap, share in ends) and not missing
    return {"net": net, "from": a, "to": z, "amps": amps, "layers": rows, "routes": routes, "rating": total,
            "ends": ends, "missing": sorted(missing), "ok": ok}


def path_key(net, a, z):
    return (net, tuple(sorted(a)), tuple(sorted(z)))


def field_rows(cfg, board_dir, pcb):
    """({(net, from, to): row}, note) of the board's own field solve (erc.yaml field_check, run/out/field_check.json).
    The rows count only for the very board file judged here; the note says why none count"""
    if not cfg.get("field_check"):
        return {}, ""
    f = os.path.join(board_dir, "run", "out", "field_check.json")
    stand = "the screen's verdicts stand"
    if not os.path.isfile(f):
        return {}, f"field_check ({cfg['field_check']}): no run/out/field_check.json - {stand}"
    try:
        with open(f) as fh:
            d = json.load(fh)
    except ValueError as e:
        return {}, f"field_check: run/out/field_check.json is no JSON ({e}) - {stand}"
    with open(pcb, "rb") as fh:
        sha = hashlib.sha256(fh.read()).hexdigest()
    if not isinstance(d, dict) or d.get("board_sha256") != sha:
        return {}, f"field_check: run/out/field_check.json judged another board file (board_sha256) - {stand}"
    rows = {}
    for r in d.get("paths") or []:
        try:
            rows[path_key(r["net"], r["from"], r["to"])] = r
        except (KeyError, TypeError):
            continue
    return rows, ""


def field_how(row, amps):
    """the field solve's one line for a path it judges ok at this current, else None"""
    try:
        if row and row.get("ok") is True and abs(float(row["amps"]) - amps) <= 1e-6 and str(row.get("how") or "").strip():
            return str(row["how"]).strip()
    except (KeyError, TypeError, ValueError):
        pass
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--pcb", help="board file (default project/board.kicad_pcb)")
    ap.add_argument("--png", help="draw each failing path's copper and its narrowest layer here")
    args = ap.parse_args()
    cfg = {}
    erc = os.path.join(args.board, "erc.yaml")
    if os.path.exists(erc):
        cfg = yaml.safe_load(open(erc)) or {}
    paths = cfg.get("current_paths") or []
    if not paths:
        print("CURRENT_OK: no current_paths in erc.yaml (the Thermal tab asks the agent for them)")
        return 0
    cu = {"outer_um": 35.0, "inner_um": 17.5, "plating_um": 18.0, **(cfg.get("copper") or {})}
    dt = float(cfg.get("current_dt", 20))
    pcb = args.pcb or os.path.join(args.board, "project", "board.kicad_pcb")
    b = load(pcb)
    print(f"copper: outer {cu['outer_um']:g} um, inner {cu['inner_um']:g} um, via plating {cu['plating_um']:g} um; "
          f"IPC-2221 at {dt:g} K rise")
    res = [check_path(b, p, cu, dt) for p in paths]
    field, note = field_rows(cfg, args.board, pcb)
    if note:
        print(note)
    for r in res:
        r["field"] = None if r["ok"] or r["missing"] else field_how(field.get(path_key(r["net"], r["from"], r["to"])), r["amps"])
    for r in res:
        lay = [f"{ly.split('.')[0]} {w:.1f} mm={i:.0f} A" for ly, w, i in r["layers"]]
        for rt in r["routes"]:
            steps = []
            for k, (ly, w, i) in enumerate(rt["legs"]):
                steps.append(f"{ly.split('.')[0]} {w:.1f} mm={i:.1f} A")
                if k < len(rt["changes"]):
                    n, cap = rt["changes"][k]
                    steps.append(f"{n} via{'' if n == 1 else 's'}={cap:.1f} A")
            lay.append("[" + " > ".join(steps) + "]")
        lay = "  ".join(lay) or "no copper joins them"
        # (under 10 A with a decimal: a 0.05 A path that carries 0.4 A read "carries 0 A" and OK)
        got = f"{r['rating']:.0f}" if r["rating"] >= 10 or r["rating"] == 0 else f"{r['rating']:.1f}"
        if r["field"]:
            print(f"OK   {r['net']:10} {'+'.join(r['from'])} -> {'+'.join(r['to'])}: IPC screen {got} of {r['amps']:g} A "
                  f"at the narrowest width ({lay}) - judged by the board's field solve: {r['field']}")
            continue
        print(f"{'OK  ' if r['ok'] else 'FAIL'} {r['net']:10} {'+'.join(r['from'])} -> {'+'.join(r['to'])}: "
              f"needs {r['amps']:g} A, carries {got} A ({lay})")
        for side, refs, n, cap, share in r["ends"]:
            if share > 0.05:
                print(f"       vias at {refs}: {n}, carry {cap:.0f} A of the {share:.0f} A that changes layer there"
                      + ("" if cap >= share else "  <- too few"))
        if r["missing"]:
            print(f"       no pad of {r['net']} on {', '.join(r['missing'])}")
    if args.png:
        # the picture is an aid: where it cannot be drawn (no matplotlib here) the findings above and the verdict
        # below still stand - a gate run lost this step's verdict to the import
        try:
            draw(b, [r for r in res if not r["ok"] and not r["field"]], args.png)
        except Exception as e:  # noqa: BLE001
            print(f"currentcheck: no picture ({type(e).__name__}: {e})")
    bad = [r for r in res if not r["ok"] and not r["field"]]
    if bad:
        print("CURRENT_FAIL: " + ", ".join(f"{r['net']} {r['rating']:.0f}/{r['amps']:g} A" for r in bad)
              + " - widen the copper at the neck (more layers, a pour instead of a track, keep-outs that keep signal "
              "tracks and vias out of it) or add vias at the ends")
        return 1
    k = sum(1 for r in res if r["field"])
    print(f"CURRENT_OK: {len(res)} path(s)" + (f", {k} of them by the board's field solve (erc.yaml field_check)" if k else ""))
    return 0


def draw(b, res, out):
    if not res:
        return
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    fig, axs = plt.subplots(1, len(res), figsize=(7 * len(res), 7), squeeze=False)
    for ax, r in zip(axs[0], res):
        rows = r["layers"] + [leg for rt in r["routes"] for leg in rt["legs"]]
        for k, (ly, w, i) in enumerate(sorted(rows, key=lambda x: x[2])[:3]):
            g = unary_union(b["geo"].get((r["net"], ly), []))
            for poly in getattr(g, "geoms", [g]):
                ax.fill(*poly.exterior.xy, alpha=0.3, color=f"C{k}", label=f"{ly} {w:.1f} mm")
        for ref in r["from"] + r["to"]:
            for p in b["pads"].get(ref, []):
                ax.plot(p["x"], p["y"], "k." if p["net"] == r["net"] else "r.", ms=3)
            if b["pads"].get(ref):
                ax.annotate(ref, (b["pads"][ref][0]["x"], b["pads"][ref][0]["y"]))
        ax.set_title(f"{r['net']}: {r['rating']:.0f} of {r['amps']:g} A")
        ax.set_aspect("equal")
        ax.invert_yaxis()
        ax.legend(fontsize=8)
    plt.savefig(out, dpi=90, bbox_inches="tight")


if __name__ == "__main__":
    sys.exit(main())
