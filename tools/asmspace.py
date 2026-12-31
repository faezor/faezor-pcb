#!/usr/bin/env python3
"""Parts too close to each other for the assembler: JLC's minimum spacing between SMD parts, pair by pair.

  bin/kicad boards/x python3 /workspace/wb/asmspace.py          -> ASM_OK / ASM_WARN, run/out/asm_spacing.md
  python3 tools/asmspace.py <board.kicad_pcb> [--out report.md] [--erc erc.yaml] [--fail]   (KiCad's python)

KiCad's DRC and place_check stop overlapping courtyards and touching copper; neither knows what the assembler asks
between two packages. JLC publishes it as a table by package pair ("Minimum Spacing Requirements for SMD Components",
jlcpcb.com/help/article/minimum-spacing-for-smd-components, PCBA Technical Guidelines, "Last updated on Sep 09, 2026":
"JLCPCB's recommended minimum spacing requirements", "Unit: mm[mil]"), e.g. chip 0402 to chip 0402 0.15, a chip part to
a QFN 1, to a BGA 1.0, BGA to BGA 2.0. TABLE below is that table, cell for cell.

What is measured: the page's picture "SMD Component Spacing Measurement Method" draws the distance between the two
parts' outer edges - the ends of the pads where they stand out, the body where it reaches further. Here: the shortest
distance between part A's pads + body and part B's pads + body, on one face. The body is the largest closed outline
of the footprint's Fab-layer drawing (body_outline: open strokes there - a pin-1 mark, silkscreen moved to the Fab
layer - are no body; a footprint without a closed outline is measured by its pads alone and named). The page does
not speak of faces; a part on the other face is not beside this one, so only parts on the same face are pairs.

Which row a part gets (package()): a two-terminal chip part by the size code in its footprint's name (0201 .. 1206);
QFN (also DFN, SON), QFP, SOP / SOIC, SOT (also SC-70) by name; BGA by name or by its pads (a grid of round pads).
Parts the table has no row for (connectors, coils of other shapes, crystals, 1210 and larger, LGA ...) are not judged;
the report counts them and lists their nearest neighbours for the reader. Parts marked "do not populate" are not
placed by the assembler and are left out.

Every pair below its cell is named with both distances (run/out/asm_spacing.md, by package pair too). JLC calls the
table its "recommended minimum", and a regulator's input capacitor belongs nearer to a QFN than 1 mm, so the gate
step warns (ASM_WARN, exit 0) and leaves the decision with the owner; --fail makes it a failure (ASM_FAIL, exit 1).
A pair that is decided is waived in erc.yaml: "waive: [{id: "ASM:<ref>:<ref>", why: ...}]", or "ASM:<ref>" for
every pair of that part.

A board that places its parts by this table says so in erc.yaml: "part_spacing: jlc_table" (part_spacing()). The table
is then the judge of every pair it has a cell for: the gate step fails as with --fail, and tools/place_check.py takes
two such parts with overlapping courtyards as no collision when they stand at the table's distance or more.
"""
import math
import os
import re
import sys

SOURCE = ('JLCPCB, "Minimum Spacing Requirements for SMD Components" (PCBA Technical Guidelines, last updated '
          'Sep 09, 2026)')
KINDS = ("0201", "0402", "0603", "0805", "1206", "QFN", "QFP", "SOP", "SOT", "BGA")
# the table's upper triangle, row by row (mm); the page leaves the lower one empty
_ROWS = {"0201": (0.15, 0.15, 0.18, 0.18, 0.25, 1.0, 0.5, 0.4, 0.2, 1.0),
         "0402": (0.15, 0.18, 0.18, 0.25, 1.0, 0.5, 0.4, 0.2, 1.0),
         "0603": (0.18, 0.18, 0.25, 1.0, 0.5, 0.4, 0.2, 1.0),
         "0805": (0.18, 0.25, 1.0, 0.5, 0.4, 0.2, 1.0),
         "1206": (0.35, 1.0, 0.5, 0.4, 0.2, 1.0),
         "QFN": (1.0, 1.0, 1.0, 1.0, 1.5),
         "QFP": (1.25, 1.25, 1.0, 1.5),
         "SOP": (0.5, 0.4, 1.0),
         "SOT": (0.4, 1.0),
         "BGA": (2.0,)}
TABLE = {}
for _i, _a in enumerate(KINDS):
    for _b, _v in zip(KINDS[_i:], _ROWS[_a]):
        TABLE[(_a, _b)] = TABLE[(_b, _a)] = _v
REACH = max(TABLE.values())
TOL = 0.002           # mm: pad outlines are polygons drawn up to this much outside the true arc
NEAR = 0.15           # mm: a part without a row is listed with neighbours nearer than the table's smallest cell
JOIN = 0.02           # mm: two line ends this near are one corner of a Fab outline

_CHIP = re.compile(r"(?<!\d)(0201|0402|0603|0805|1206)(?!\d)")
_NAMES = (("BGA", re.compile(r"BGA|WLCSP|(?<![A-Z])CSP(?![A-Z])")),
          ("QFN", re.compile(r"(?<![A-Z])[A-Z]{0,2}(?:QFN|DFN|SON)[A-Z]?(?![A-Z])")),
          ("QFP", re.compile(r"QFP")),
          ("SOP", re.compile(r"SOP|SOIC|(?<![A-Z])SO-\d")),
          ("SOT", re.compile(r"SOT|(?<![A-Z])SC-?70")))


def limit(a, b):
    """JLC's cell for two rows (mm), None when either part has no row"""
    return TABLE.get((a, b))


def part_spacing(erc_path):
    """erc.yaml's top-level `part_spacing:` value ("jlc_table": the board places its parts by JLC's table), None
    without the key or the file. Read as text: KiCad's python on some machines has no PyYAML."""
    try:
        with open(erc_path, encoding="utf-8") as f:
            text = f.read()
    except OSError:
        return None
    m = re.search(r"^part_spacing:[ \t]*[\"']?([A-Za-z0-9_]+)", text, re.M)
    return m.group(1) if m else None


def hard(argv, erc_path):
    """the gate step fails on a pair under its cell (else it warns): --fail, or a board that places by the table"""
    return "--fail" in argv or bool(erc_path) and part_spacing(erc_path) == "jlc_table"


def package(name, terminals, grid=False):
    """the table's row for a footprint: its name (library prefix or not), the number of its different pad numbers,
    grid = its pads are a grid of round pads (ball_grid). None: no row."""
    n = name.split(":")[-1].upper()
    for kind, rx in _NAMES:
        if rx.search(n):
            return kind
    if grid:
        return "BGA"
    m = _CHIP.search(n)
    if m and terminals == 2:
        return m.group(1)
    return None


def ball_grid(pads):
    """pads [(x, y, round)] in the part's own frame: at least 16, nine in ten round, in four rows and four columns
    or more - a ball grid whatever its footprint is called (a vendor's own package name says nothing)"""
    if len(pads) < 16 or sum(1 for p in pads if p[2]) < 0.9 * len(pads):
        return False
    return len({round(p[0], 2) for p in pads}) >= 4 and len({round(p[1], 2) for p in pads}) >= 4


def hull(points):
    """convex hull, counter-clockwise (Andrew's chain); fewer than three different points: those points"""
    pts = sorted(set((round(x, 6), round(y, 6)) for x, y in points))
    if len(pts) < 3:
        return pts

    def half(seq):
        out = []
        for p in seq:
            while len(out) >= 2 and ((out[-1][0] - out[-2][0]) * (p[1] - out[-2][1])
                                     - (out[-1][1] - out[-2][1]) * (p[0] - out[-2][0])) <= 0:
                out.pop()
            out.append(p)
        return out[:-1]
    return half(pts) + half(reversed(pts))


def _area(poly):
    return abs(sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(poly, poly[1:] + poly[:1]))) / 2


def body_outline(lines, loops=()):
    """A footprint's body from its Fab drawing: the hull of the largest closed outline, [] when nothing closes.
    lines [((x, y), (x, y))] are chained by their ends (within JOIN): a chain in which every corner joins an even
    number of ends is an outline; loops are the point lists of shapes closed by themselves (rectangle, polygon,
    circle). What does not close is no body: a pin-1 stroke, a silkscreen line moved to the Fab layer."""
    ends = [p for ln in lines for p in ln]
    group = list(range(len(ends)))

    def find(i):
        while group[i] != i:
            group[i] = group[group[i]]
            i = group[i]
        return i
    for i in range(len(ends)):
        for j in range(i):
            if math.hypot(ends[i][0] - ends[j][0], ends[i][1] - ends[j][1]) <= JOIN:
                group[find(i)] = find(j)
    corner = [find(i) for i in range(len(ends))]     # each end's corner; a line joins its two corners' chains
    chain = {c: c for c in set(corner)}

    def top(c):
        while chain[c] != c:
            chain[c] = chain[chain[c]]
            c = chain[c]
        return c
    for k in range(len(lines)):
        chain[top(corner[2 * k])] = top(corner[2 * k + 1])
    count, members = {}, {}
    for i, c in enumerate(corner):
        count[c] = count.get(c, 0) + 1
        members.setdefault(top(c), []).append(i)
    cands = [hull(pts) for pts in loops]
    for idx in members.values():
        if all(count[corner[i]] % 2 == 0 for i in idx):
            cands.append(hull([ends[i] for i in idx]))
    cands = [c for c in cands if len(c) >= 3]
    return max(cands, key=_area) if cands else []


def _seg_pt(ax, ay, bx, by, px, py):
    dx, dy = bx - ax, by - ay
    t = ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy or 1e-18)
    t = max(0.0, min(1.0, t))
    return math.hypot(ax + t * dx - px, ay + t * dy - py)


def _cross(a, b, c, d):
    def side(p, q, r):
        return (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    return side(a, b, c) * side(a, b, d) < 0 and side(c, d, a) * side(c, d, b) < 0


def _inside(p, poly):
    x, y, hit = p[0], p[1], False
    for (ax, ay), (bx, by) in zip(poly, poly[1:] + poly[:1]):
        if (ay > y) != (by > y) and x < ax + (y - ay) * (bx - ax) / (by - ay):
            hit = not hit
    return hit


def _box(poly):
    xs, ys = [p[0] for p in poly], [p[1] for p in poly]
    return min(xs), min(ys), max(xs), max(ys)


def _box_gap(a, b):
    return math.hypot(max(0.0, a[0] - b[2], b[0] - a[2]), max(0.0, a[1] - b[3], b[1] - a[3]))


def poly_dist(p, q):
    """shortest distance between two outlines (lists of points; a polygon is closed, two points are a line, one a
    point), 0 where they touch, cross or one lies in the other"""
    if len(p) >= 3 and _inside(q[0], p) or len(q) >= 3 and _inside(p[0], q):
        return 0.0
    ep = list(zip(p, p[1:] + p[:1])) if len(p) > 2 else [(p[0], p[-1])]
    eq = list(zip(q, q[1:] + q[:1])) if len(q) > 2 else [(q[0], q[-1])]
    best = math.inf
    for a, b in ep:
        for c, d in eq:
            if _cross(a, b, c, d):
                return 0.0
            best = min(best, _seg_pt(a[0], a[1], b[0], b[1], c[0], c[1]), _seg_pt(a[0], a[1], b[0], b[1], d[0], d[1]),
                       _seg_pt(c[0], c[1], d[0], d[1], a[0], a[1]), _seg_pt(c[0], c[1], d[0], d[1], b[0], b[1]))
    return best


def part_dist(a, b, stop=0.0):
    """shortest distance between two parts' outlines (each a list of outlines)"""
    best = math.inf
    pairs = sorted(((_box_gap(_box(p), _box(q)), i, j) for i, p in enumerate(a) for j, q in enumerate(b)))
    for gap, i, j in pairs:
        if gap >= best:
            break
        best = min(best, poly_dist(a[i], b[j]))
        if best <= stop:
            break
    return best


def judge(parts, waive=()):
    """parts [{"ref", "face", "kind", "outlines", "dnp", "body"}] -> (rows, others, left out)
    rows:   every pair of judged parts on one face nearer than REACH with a cell, as
            {"a", "b", "face", "kinds", "mm", "limit", "ok", "waived"}, the pair furthest below its cell first
    others: pairs nearer than NEAR where a part has no row (for the reader, not judged)
    left:   {"dnp": [refs], "no row": [refs], "no body": [refs]}"""
    waive = set(waive)
    live = [p for p in parts if not p.get("dnp") and p["outlines"]]
    for p in live:
        bs = [_box(o) for o in p["outlines"]]
        p["_box"] = (min(b[0] for b in bs), min(b[1] for b in bs), max(b[2] for b in bs), max(b[3] for b in bs))
    rows, others = [], []
    live.sort(key=lambda p: p["_box"][0])
    for i, a in enumerate(live):
        for b in live[i + 1:]:
            if b["_box"][0] - a["_box"][2] > REACH:
                break
            if a["face"] != b["face"] or _box_gap(a["_box"], b["_box"]) > REACH:
                continue
            lim = limit(a["kind"], b["kind"])
            if lim is None:
                if _box_gap(a["_box"], b["_box"]) < NEAR:
                    d = part_dist(a["outlines"], b["outlines"])
                    if d < NEAR:
                        others.append({"a": a["ref"], "b": b["ref"], "face": a["face"], "mm": d,
                                       "kinds": (a["kind"], b["kind"])})
                continue
            d = part_dist(a["outlines"], b["outlines"])
            if d > REACH:
                continue
            x, y = sorted((a["ref"], b["ref"]), key=_refkey)
            rows.append({"a": x, "b": y, "face": a["face"], "kinds": (a["kind"], b["kind"]) if x == a["ref"] else
                         (b["kind"], a["kind"]), "mm": d, "limit": lim, "ok": d >= lim - TOL,
                         "waived": bool({f"ASM:{x}", f"ASM:{y}", f"ASM:{x}:{y}", f"ASM:{y}:{x}"} & waive)})
    rows.sort(key=lambda r: (r["mm"] - r["limit"], _refkey(r["a"]), _refkey(r["b"])))
    others.sort(key=lambda r: (r["mm"], _refkey(r["a"]), _refkey(r["b"])))
    left = {"dnp": sorted((p["ref"] for p in parts if p.get("dnp")), key=_refkey),
            "no row": sorted((p["ref"] for p in live if p["kind"] is None), key=_refkey),
            "no body": sorted((p["ref"] for p in live if p["kind"] and not p.get("body")), key=_refkey)}
    return rows, others, left


def _refkey(r):
    m = re.match(r"([A-Za-z_]*)(\d*)(.*)", r)
    return m.group(1), int(m.group(2) or 0), m.group(3)


def report(rows, others, left, board="", fail=False):
    """(lines of the report, status line, exit code); fail: pairs below their cell fail instead of warning"""
    bad = [r for r in rows if not r["ok"] and not r["waived"]]
    wv = [r for r in rows if not r["ok"] and r["waived"]]
    L = ["# Assembly spacing" + (f" ({board})" if board else ""), "",
         f"{SOURCE}: the outer edges of two parts on one face - pads or body, whichever reaches further - against "
         f"the table's cell for their packages. {len(rows)} pairs within {REACH} mm judged, {len(bad)} below their "
         f"cell, {len(wv)} more waived (erc.yaml).", ""]

    def table(rs, head):
        out = [head, "", "| face | part | part | packages | outer edges mm | JLC mm | short by mm |",
               "|---|---|---|---|---|---|---|"]
        for r in rs:
            out.append(f"| {r['face']} | {r['a']} | {r['b']} | {r['kinds'][0]} / {r['kinds'][1]} | {r['mm']:.3f} | "
                       f"{r['limit']} | {max(0.0, r['limit'] - r['mm']):.3f} |")
        return out + [""]
    if bad:
        L += table(bad, f"## {len(bad)} pair(s) below JLC's spacing")
        cells = {}
        for r in bad:
            cells.setdefault(tuple(sorted(r["kinds"])), []).append(r["mm"])
        L += ["By package pair:", "", "| packages | pairs | nearest mm | JLC mm |", "|---|---|---|---|"]
        L += [f"| {k[0]} / {k[1]} | {len(v)} | {min(v):.3f} | {limit(*k)} |" for k, v in sorted(cells.items())] + [""]
    if wv:
        L += table(wv, f"## {len(wv)} waived pair(s)")
    if others:
        L += [f"## Not judged: {len(others)} pair(s) nearer than {NEAR} mm with a part the table has no row for", "",
              "| face | part | part | packages | outer edges mm |", "|---|---|---|---|---|"]
        L += [f"| {r['face']} | {r['a']} | {r['b']} | {r['kinds'][0] or '-'} / {r['kinds'][1] or '-'} | {r['mm']:.3f} |"
              for r in others] + [""]
    for key, text in (("no row", "Parts the table has no row for (not judged)"),
                      ("no body", "Judged by their pads alone (no Fab-layer drawing in the footprint)"),
                      ("dnp", "Not populated (left out)")):
        if left[key]:
            L += [f"{text}: {len(left[key])} - {' '.join(left[key])}", ""]
    if bad:
        w = bad[0]
        return L, (f"ASM_{'FAIL' if fail else 'WARN'}: {len(bad)} pair(s) of parts nearer than JLC's minimum "
                   f"spacing for assembly (worst {w['a']} / {w['b']}: {w['mm']:.2f} mm, {w['limit']} asked for "
                   f"{w['kinds'][0]} / {w['kinds'][1]}){f'; {len(wv)} waived' if wv else ''} - "
                   f"run/out/asm_spacing.md"), 1 if fail else 0
    near = min(rows, key=lambda r: r["mm"] - r["limit"]) if rows else None
    return L, (f"ASM_OK: {len(rows)} pair(s) of parts within {REACH} mm at JLC's spacing or more"
               + (f" (least room {near['a']} / {near['b']}: {near['mm']:.2f} mm, {near['limit']} asked)" if near and
                  not near["waived"] else "") + (f"; {len(wv)} waived" if wv else "")
               + f"; {len(left['no row'])} part(s) without a row in the table"), 0


def read(board):
    """the board's SMD parts for judge(): KiCad's pad polygons and the Fab drawing's hull, mm"""
    import pcbnew
    mm = pcbnew.ToMM
    err = pcbnew.FromMM(TOL)

    def xy(v):
        return mm(v.x), mm(v.y)
    parts = []
    for fp in board.GetFootprints():
        flip = fp.IsFlipped()
        cu, fab = (pcbnew.B_Cu, pcbnew.B_Fab) if flip else (pcbnew.F_Cu, pcbnew.F_Fab)
        smd = [p for p in fp.Pads() if p.GetAttribute() == pcbnew.PAD_ATTRIB_SMD and p.IsOnLayer(cu)]
        if not smd or any(p.GetAttribute() == pcbnew.PAD_ATTRIB_PTH for p in fp.Pads()) and len(smd) < 2:
            continue
        outlines, grid = [], []
        ang = math.radians(fp.GetOrientationDegrees())
        c, s, o = math.cos(ang), math.sin(ang), fp.GetPosition()
        for p in smd:
            sps = pcbnew.SHAPE_POLY_SET()
            p.TransformShapeToPolygon(sps, cu, 0, err, pcbnew.ERROR_OUTSIDE)
            for k in range(sps.OutlineCount()):
                ol = sps.Outline(k)
                outlines.append([(mm(ol.CPoint(j).x), mm(ol.CPoint(j).y)) for j in range(ol.PointCount())])
            dx, dy = mm(p.GetPosition().x - o.x), mm(p.GetPosition().y - o.y)
            grid.append((dx * c - dy * s, dx * s + dy * c, p.GetShape() == pcbnew.PAD_SHAPE_CIRCLE))
        lines, loops = [], []                # the Fab drawing's centre lines (a stroke's width is no body)
        for g in fp.GraphicalItems():
            if g.GetLayer() != fab or g.GetClass() != "PCB_SHAPE":
                continue
            kind = g.GetShape()
            if kind == pcbnew.SHAPE_T_SEGMENT:
                lines.append((xy(g.GetStart()), xy(g.GetEnd())))
            elif kind == pcbnew.SHAPE_T_ARC:
                lines += [(xy(g.GetStart()), xy(g.GetArcMid())), (xy(g.GetArcMid()), xy(g.GetEnd()))]
            elif kind == pcbnew.SHAPE_T_RECT:
                loops.append([xy(v) for v in g.GetRectCorners()])
            elif kind == pcbnew.SHAPE_T_CIRCLE:
                (cx, cy), r = xy(g.GetCenter()), mm(g.GetRadius())
                loops.append([(cx + r * math.cos(t * math.pi / 12), cy + r * math.sin(t * math.pi / 12))
                              for t in range(24)])
            elif kind == pcbnew.SHAPE_T_POLY:
                ps = g.GetPolyShape()
                for k in range(ps.OutlineCount()):
                    loops.append([xy(ps.Outline(k).CPoint(j)) for j in range(ps.Outline(k).PointCount())])
        body = body_outline(lines, loops)
        if body:
            outlines.append(body)
        name = fp.GetFPIDAsString()
        parts.append({"ref": fp.GetReference(), "face": "bottom" if flip else "top", "name": name.split(":")[-1],
                      "kind": package(name, len({p.GetNumber() for p in smd}), ball_grid(grid)),
                      "outlines": outlines, "body": bool(body),
                      "dnp": bool(fp.IsDNP()) if hasattr(fp, "IsDNP") else False})
    return parts


def main(argv):
    ws = os.environ.get("PCB_WS", "/workspace")
    args = [a for a in argv if not a.startswith("--")]
    opt = {argv[i]: argv[i + 1] for i in range(len(argv) - 1) if argv[i] in ("--out", "--erc")}
    args = [a for a in args if a not in opt.values()]
    path = args[0] if args else f"{ws}/project/board.kicad_pcb"
    out = opt.get("--out") or (None if args else f"{ws}/run/out/asm_spacing.md")
    erc = opt.get("--erc") or (None if args else f"{ws}/erc.yaml")
    fail = hard(argv, erc)
    waive = set()
    if erc and os.path.exists(erc):
        import yaml
        waive = {str(w.get("id", "")) for w in (yaml.safe_load(open(erc)) or {}).get("waive") or []}
    import pcbnew
    rows, others, left = judge(read(pcbnew.LoadBoard(path)), waive)
    lines, status, rc = report(rows, others, left, os.path.basename(path) if args else "", fail)
    if out:
        os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
        with open(out, "w") as f:
            f.write("\n".join(lines) + "\n")
    for r in [r for r in rows if not r["ok"] and not r["waived"]][:25]:
        print(f"{'FAIL' if fail else 'WARN'}  {r['a']} / {r['b']} ({r['kinds'][0]} / {r['kinds'][1]}, {r['face']}): "
              f"outer edges {r['mm']:.3f} mm, JLC {r['limit']}")
    print(status)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
