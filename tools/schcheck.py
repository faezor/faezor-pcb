#!/usr/bin/env python3
"""Check a generated schematic (root sheet + its sub-sheets) without KiCad.

  schcheck.py boards/<b>                  # project/board.kicad_sch against run/state/circuit_graph.json
  schcheck.py <file.kicad_sch> --graph <circuit_graph.json>

Reads the .kicad_sch files themselves (symbols from their lib_symbols, placed with KiCad's transform) and reports:
  sheet_size    every sheet is A4 landscape
  connectivity  the drawn nets (wires, pins, local / global labels, power symbols) equal the graph pin by pin
  overlaps      symbols, texts, labels, power symbols and notes do not overlap each other
  wire_through  no wire crosses a symbol, a text, a label or a block frame, no pin sits on a wire's middle
  off_grid      wire ends, pins, labels, junctions and no-connects are on the 1.27 mm grid
  page          everything is inside the frame and clear of the title block
  dangling      every label, power symbol and wire end connects to something
SCHCHECK_OK / SCHCHECK_FAIL. tools/schgen.py runs it on every schematic it writes (connectivity must hold).
"""
import argparse, json, os, re, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import sexpr  # noqa: E402
import symgen  # noqa: E402

GRID = 1.27
A4 = (297.0, 210.0)
FRAME = (12.0, 12.0, 285.0, 198.0)  # KiCad's default page layout: inner frame
TITLE = (177.0, 164.0)


def unq(s):
    return s.replace('\\"', '"').replace("\\n", "\n").replace("\\\\", "\\") if isinstance(s, str) else s


def num(v):
    return float(v)


def tf(px, py, rot, mirror=None):
    dx, dy = px, -py
    c, s = {0: (1, 0), 90: (0, 1), 180: (-1, 0), 270: (0, -1)}[int(round(rot)) % 360]
    rx, ry = dx * c + dy * s, -dx * s + dy * c
    if mirror == "x":
        ry = -ry
    elif mirror == "y":
        rx = -rx
    return rx, ry


def hidden(node):
    eff = sexpr.get(node, "effects") or []
    if "hide" in node or "hide" in eff:
        return True
    h = sexpr.get(eff, "hide")
    if h and len(h) > 1 and h[1] == "yes":
        return True
    h = sexpr.get(node, "hide")
    return bool(h and len(h) > 1 and h[1] == "yes")


def font_size(node, default=1.27):
    eff = sexpr.get(node, "effects") or []
    f = sexpr.get(eff, "font") or []
    sz = sexpr.get(f, "size")
    return num(sz[1]) if sz else default


def justify(node):
    eff = sexpr.get(node, "effects") or []
    j = sexpr.get(eff, "justify")
    return set(j[1:]) if j else set()


def text_box(x, y, text, size, just, angle=0):
    """box of a KiCad text anchored at (x, y)"""
    lines = str(text).split("\n")
    w = max(symgen.text_width(ln, size) for ln in lines) if lines else 0
    h = size + (len(lines) - 1) * size * 1.62
    if "left" in just:
        x0, x1 = x, x + w
    elif "right" in just:
        x0, x1 = x - w, x
    else:
        x0, x1 = x - w / 2, x + w / 2
    if "top" in just:
        y0, y1 = y, y + h
    elif "bottom" in just:
        y0, y1 = y - h, y
    else:
        y0, y1 = y - h / 2, y + h / 2
    if int(round(angle)) % 180 == 90:  # vertical text: rotate the box about the anchor
        return (x + (y0 - y), y - (x1 - x), x + (y1 - y), y - (x0 - x))
    return (x0, y0, x1, y1)


class Lib:
    def __init__(self, node):
        self.name = node[1]
        self.power = bool(sexpr.find(node, "power"))
        self.units = {}  # unit -> {"pins": [(num, x, y, rot, len, type, hidden)], "gfx": [boxes]}
        for sub in sexpr.find(node, "symbol"):
            m = re.match(r".*_(\d+)_(\d+)$", sub[1])
            u = int(m.group(1)) if m else 0
            d = self.units.setdefault(u, {"pins": [], "gfx": []})
            for it in sub[2:]:
                if not isinstance(it, list):
                    continue
                if it[0] == "pin":
                    at = sexpr.get(it, "at")
                    ln = sexpr.get(it, "length")
                    nm = sexpr.get(it, "number")
                    d["pins"].append((nm[1], num(at[1]), num(at[2]), num(at[3]) if len(at) > 3 else 0,
                                      num(ln[1]) if ln else 2.54, it[1], hidden(it)))
                elif it[0] == "rectangle":
                    s, e = sexpr.get(it, "start"), sexpr.get(it, "end")
                    d["gfx"].append((num(s[1]), num(s[2]), num(e[1]), num(e[2])))
                elif it[0] == "polyline":
                    pts = [(num(p[1]), num(p[2])) for p in sexpr.find(sexpr.get(it, "pts"), "xy")]
                    if pts:
                        xs, ys = [p[0] for p in pts], [p[1] for p in pts]
                        d["gfx"].append((min(xs), min(ys), max(xs), max(ys)))
                elif it[0] == "circle":
                    c, r = sexpr.get(it, "center"), num(sexpr.get(it, "radius")[1])
                    d["gfx"].append((num(c[1]) - r, num(c[2]) - r, num(c[1]) + r, num(c[2]) + r))
                elif it[0] == "arc":
                    pts = [sexpr.get(it, k) for k in ("start", "mid", "end")]
                    xs, ys = [num(p[1]) for p in pts], [num(p[2]) for p in pts]
                    d["gfx"].append((min(xs), min(ys), max(xs), max(ys)))

    def unit(self, u):
        d = {"pins": list(self.units.get(0, {}).get("pins", [])), "gfx": list(self.units.get(0, {}).get("gfx", []))}
        x = self.units.get(u, {})
        d["pins"] += x.get("pins", [])
        d["gfx"] += x.get("gfx", [])
        return d


OUTV = {0: (1, 0), 90: (0, 1), 180: (-1, 0), 270: (0, -1)}  # pin direction from its point into the body (Y up)


def load(path):
    """the root file and its sub-sheets -> [sheet dict]"""
    out = []

    def rec(p, inst_path, page):
        t = sexpr.parse(open(p).read())
        sh = {"file": p, "tree": t, "path": inst_path, "page": page, "sheets": []}
        out.append(sh)
        uid = sexpr.get(t, "uuid")[1]
        if not inst_path:
            sh["path"] = inst_path = "/" + uid
        for s in sexpr.find(t, "sheet"):
            props = {pr[1]: unq(pr[2]) for pr in sexpr.find(s, "property")}
            su = sexpr.get(s, "uuid")[1]
            pg = None
            for inst in sexpr.find(s, "instances"):
                for prj in sexpr.find(inst, "project"):
                    for pth in sexpr.find(prj, "path"):
                        pgn = sexpr.get(pth, "page")
                        pg = pgn[1] if pgn else None
            at, size = sexpr.get(s, "at"), sexpr.get(s, "size")
            sh["sheets"].append((num(at[1]), num(at[2]), num(at[1]) + num(size[1]), num(at[2]) + num(size[2])))
            rec(os.path.join(os.path.dirname(p), props["Sheetfile"]), inst_path + "/" + su, pg)
    rec(path, "", "1")
    return out


def items(sh):
    """geometry of one sheet"""
    t = sh["tree"]
    libs = {}
    ls = sexpr.get(t, "lib_symbols") or []
    for node in sexpr.find(ls, "symbol"):
        libs[node[1]] = Lib(node)
    syms, boxes, wires, labels, ncs, juncs, texts, frames = [], [], [], [], [], [], [], []
    for s in sexpr.find(t, "symbol"):
        lib = libs[unq(sexpr.get(s, "lib_id")[1])]
        at = sexpr.get(s, "at")
        x, y, rot = num(at[1]), num(at[2]), num(at[3]) if len(at) > 3 else 0
        mir = sexpr.get(s, "mirror")
        mir = mir[1] if mir else None
        unit = int(sexpr.get(s, "unit")[1]) if sexpr.get(s, "unit") else 1
        props = {pr[1]: pr for pr in sexpr.find(s, "property")}
        ref = unq(props["Reference"][2]) if "Reference" in props else "?"
        for inst in sexpr.find(s, "instances"):
            for prj in sexpr.find(inst, "project"):
                for pth in sexpr.find(prj, "path"):
                    r = sexpr.get(pth, "reference")
                    if r and pth[1] == sh["path"]:
                        ref = unq(r[1])
        value = unq(props["Value"][2]) if "Value" in props else ""
        u = lib.unit(unit)
        pins = []
        pts = []
        for pnum, px, py, prot, ln, ptype, phid in u["pins"]:
            dx, dy = tf(px, py, rot, mir)
            vx, vy = OUTV[int(round(prot)) % 360]
            ex, ey = tf(px + vx * ln, py + vy * ln, rot, mir)
            pins.append({"num": pnum, "x": round(x + dx, 4), "y": round(y + dy, 4), "type": ptype, "hidden": phid})
            pts += [(dx, dy), (ex, ey)]
        gb = []
        for a, b, c, d in u["gfx"]:
            p1, p2 = tf(a, b, rot, mir), tf(c, d, rot, mir)
            gb.append((min(p1[0], p2[0]), min(p1[1], p2[1]), max(p1[0], p2[0]), max(p1[1], p2[1])))
        allx = [p[0] for p in pts] + [g[0] for g in gb] + [g[2] for g in gb]
        ally = [p[1] for p in pts] + [g[1] for g in gb] + [g[3] for g in gb]
        occ = (x + min(allx), y + min(ally), x + max(allx), y + max(ally)) if allx else (x, y, x, y)
        sym = {"ref": ref, "value": value, "lib": lib, "x": x, "y": y, "pins": pins, "occ": occ, "power": lib.power}
        syms.append(sym)
        boxes.append(("pwr" if lib.power else "sym", ref, occ))
        for k, pr in props.items():
            if hidden(pr) or not str(pr[2]):
                continue
            pat = sexpr.get(pr, "at")
            txt = unq(pr[2])
            if k == "Reference" and len(lib.units) > 2:
                txt += "A"
            boxes.append(("text", f"{ref}.{k}", text_box(num(pat[1]), num(pat[2]), txt, font_size(pr), justify(pr))))
    for w in sexpr.find(t, "wire"):
        pts = [(num(p[1]), num(p[2])) for p in sexpr.find(sexpr.get(w, "pts"), "xy")]
        wires.append((pts[0][0], pts[0][1], pts[1][0], pts[1][1]))
    for kind in ("label", "global_label", "hierarchical_label"):
        for lb in sexpr.find(t, kind):
            at = sexpr.get(lb, "at")
            x, y, a = num(at[1]), num(at[2]), int(round(num(at[3]))) if len(at) > 3 else 0
            name = unq(lb[1])
            labels.append({"name": name, "x": x, "y": y, "global": kind != "label", "angle": a})
            w = symgen.text_width(name, font_size(lb)) + (0.3 if kind == "label" else 2.9)
            if kind == "label":
                bx = {0: (x, y - 1.8, x + w, y - 0.45), 180: (x - w, y - 1.8, x, y - 0.45),
                      90: (x - 1.8, y - w, x - 0.45, y), 270: (x - 1.8, y, x - 0.45, y + w)}[a % 360]
            else:
                bx = {0: (x, y - 1.2, x + w, y + 1.2), 180: (x - w, y - 1.2, x, y + 1.2),
                      90: (x - 1.2, y - w, x + 1.2, y), 270: (x - 1.2, y, x + 1.2, y + w)}[a % 360]
            boxes.append(("label", name, bx))
    for n in sexpr.find(t, "no_connect"):
        at = sexpr.get(n, "at")
        ncs.append((num(at[1]), num(at[2])))
        boxes.append(("nc", "", (num(at[1]) - 0.7, num(at[2]) - 0.7, num(at[1]) + 0.7, num(at[2]) + 0.7)))
    for j in sexpr.find(t, "junction"):
        at = sexpr.get(j, "at")
        juncs.append((num(at[1]), num(at[2])))
    for tx in sexpr.find(t, "text"):
        at = sexpr.get(tx, "at")
        txt = unq(tx[1])
        boxes.append(("note", txt[:30], text_box(num(at[1]), num(at[2]), txt, font_size(tx), justify(tx))))
    for r in sexpr.find(t, "rectangle"):
        s_, e = sexpr.get(r, "start"), sexpr.get(r, "end")
        frames.append((num(s_[1]), num(s_[2]), num(e[1]), num(e[2])))
    for b in sh["sheets"]:
        boxes.append(("sheet", "", b))
    paper = sexpr.get(t, "paper")
    return {"syms": syms, "boxes": boxes, "wires": wires, "labels": labels, "ncs": ncs, "juncs": juncs,
            "frames": frames, "paper": paper[1:] if paper else []}


def _k(x, y):
    return (round(x, 3), round(y, 3))


def _on_seg(px, py, w, interior=True):
    x0, y0, x1, y1 = w
    e = 1e-3
    if abs(x0 - x1) < e:
        if abs(px - x0) > e:
            return False
        lo, hi = sorted((y0, y1))
        return lo + e < py < hi - e if interior else lo - e <= py <= hi + e
    if abs(py - y0) > e:
        return False
    lo, hi = sorted((x0, x1))
    return lo + e < px < hi - e if interior else lo - e <= px <= hi + e


def _seg_hits_box(w, b, shrink=0.12):
    x0, y0, x1, y1 = w
    bx0, by0, bx1, by1 = b[0] + shrink, b[1] + shrink, b[2] - shrink, b[3] - shrink
    if bx0 >= bx1 or by0 >= by1:
        return False
    sx0, sx1 = sorted((x0, x1))
    sy0, sy1 = sorted((y0, y1))
    return sx0 < bx1 and sx1 > bx0 and sy0 < by1 and sy1 > by0


def _overlap(a, b, tol=0.1):
    return a[0] + tol < b[2] and b[0] + tol < a[2] and a[1] + tol < b[3] and b[1] + tol < a[3]


def check(path, graph):
    sheets = load(path)
    rep = {"sheet_size": [], "connectivity": [], "overlaps": [], "wire_through": [], "off_grid": [], "page": [],
           "dangling": [],
           "pages": len(sheets), "files": [os.path.basename(s["file"]) for s in sheets]}
    parent = {}

    def find(a):
        parent.setdefault(a, a)
        while parent[a] != a:
            parent[a] = parent[parent[a]]
            a = parent[a]
        return a

    def union(a, b):
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[ra] = rb
    pin_key = {}
    names = {}
    for si, sh in enumerate(sheets):
        it = items(sh)
        tag = os.path.basename(sh["file"])
        if [p for p in it["paper"]] != ["A4"]:
            rep["sheet_size"].append(f"{tag}: paper {it['paper']} (A4 landscape expected)")
        wires = it["wires"]
        pts_of = lambda x, y: ("p", si) + _k(x, y)  # noqa: E731
        for w in wires:
            union(pts_of(w[0], w[1]), pts_of(w[2], w[3]))
        # wire ends on another wire's middle connect (KiCad does)
        ends = [(w[0], w[1]) for w in wires] + [(w[2], w[3]) for w in wires]
        for x, y in ends:
            for w in wires:
                if _on_seg(x, y, w):
                    union(pts_of(x, y), pts_of(w[0], w[1]))
        for s in it["syms"]:
            for p in s["pins"]:
                k = pts_of(p["x"], p["y"])
                find(k)
                if s["power"]:
                    if p["type"] == "power_in":
                        union(k, ("pwr", s["value"]))
                        names.setdefault(("pwr", s["value"]), s["value"])
                else:
                    if (s["ref"], p["num"]) in pin_key:  # one pin number drawn twice: one pad
                        union(pin_key[(s["ref"], p["num"])], k)
                    pin_key[(s["ref"], p["num"])] = k
                for w in wires:
                    if _on_seg(p["x"], p["y"], w):
                        rep["wire_through"].append(f"{tag}: pin {s['ref']}.{p['num']} sits on the middle of a wire")
                        union(k, pts_of(w[0], w[1]))
        for lb in it["labels"]:
            k = pts_of(lb["x"], lb["y"])
            key = ("glb", lb["name"]) if lb["global"] else ("lbl", si, lb["name"])
            union(k, key)
            names.setdefault(key, lb["name"])
            for w in wires:
                if _on_seg(lb["x"], lb["y"], w):
                    union(k, pts_of(w[0], w[1]))
        # dangling: a wire end, label or power pin must meet another item
        cnt = {}
        for w in wires:
            for p_ in (_k(w[0], w[1]), _k(w[2], w[3])):
                cnt[p_] = cnt.get(p_, 0) + 1
        for s_ in it["syms"]:
            for p_ in s_["pins"]:
                k_ = _k(p_["x"], p_["y"])
                cnt[k_] = cnt.get(k_, 0) + 1
        on_mid = lambda x, y: any(_on_seg(x, y, w) for w in wires)  # noqa: E731
        ncset = {_k(*n) for n in it["ncs"]}
        lbset = {_k(lb["x"], lb["y"]) for lb in it["labels"]}
        for w in wires:
            for x, y in ((w[0], w[1]), (w[2], w[3])):
                if cnt[_k(x, y)] < 2 and _k(x, y) not in lbset and not on_mid(x, y):
                    rep["dangling"].append(f"{tag}: wire end ({x:.2f}, {y:.2f}) connects to nothing")
        for lb in it["labels"]:
            if cnt.get(_k(lb["x"], lb["y"]), 0) < 1 and not on_mid(lb["x"], lb["y"]):
                rep["dangling"].append(f"{tag}: label {lb['name']!r} at ({lb['x']:.2f}, {lb['y']:.2f}) is on no wire or pin")
        for s_ in it["syms"]:
            for p_ in s_["pins"]:
                k_ = _k(p_["x"], p_["y"])
                if cnt.get(k_, 0) < 2 and k_ not in ncset and k_ not in lbset and not on_mid(p_["x"], p_["y"]):
                    if s_["power"] or not p_["hidden"]:
                        what = f"power symbol {s_['value']!r}" if s_["power"] else f"pin {s_['ref']}.{p_['num']}"
                        rep["dangling"].append(f"{tag}: {what} at ({p_['x']:.2f}, {p_['y']:.2f}) connects to nothing")
        # geometry checks
        bx = it["boxes"]
        for i in range(len(bx)):
            for j in range(i + 1, len(bx)):
                if {bx[i][0], bx[j][0]} == {"nc", "sym"}:
                    continue  # a no-connect flag sits on its pin's end
                if {bx[i][0], bx[j][0]} == {"note", "sheet"}:
                    a, b_ = (bx[i][2], bx[j][2]) if bx[i][0] == "note" else (bx[j][2], bx[i][2])
                    if a[0] >= b_[0] and a[1] >= b_[1] and a[2] <= b_[2] and a[3] <= b_[3]:
                        continue  # the overview's text inside a sheet symbol
                if _overlap(bx[i][2], bx[j][2]):
                    rep["overlaps"].append(f"{tag}: {bx[i][0]} {bx[i][1]!r} overlaps {bx[j][0]} {bx[j][1]!r}")
        for w in wires:
            for kind, name, b in bx:
                if kind in ("sym", "pwr", "text", "label", "note", "sheet") and _seg_hits_box(w, b):
                    rep["wire_through"].append(f"{tag}: wire {tuple(round(v, 2) for v in w)} crosses {kind} {name!r}")
            for fr in it["frames"]:
                x0, y0, x1, y1 = fr
                inside = [x0 < v < x1 for v in (w[0], w[2])] + [y0 < v < y1 for v in (w[1], w[3])]
                a_in = x0 < w[0] < x1 and y0 < w[1] < y1
                b_in = x0 < w[2] < x1 and y0 < w[3] < y1
                if a_in != b_in:
                    rep["wire_through"].append(f"{tag}: wire {tuple(round(v, 2) for v in w)} crosses a block frame")
        for fr in it["frames"]:
            x0, y0, x1, y1 = fr
            for kind, name, b in bx:
                inside = b[0] >= x0 - 0.05 and b[2] <= x1 + 0.05 and b[1] >= y0 - 0.05 and b[3] <= y1 + 0.05
                outside = b[2] <= x0 + 0.05 or b[0] >= x1 - 0.05 or b[3] <= y0 + 0.05 or b[1] >= y1 - 0.05
                if not inside and not outside:
                    rep["overlaps"].append(f"{tag}: {kind} {name!r} crosses a block frame")
        grid_pts = [(w[0], w[1]) for w in wires] + [(w[2], w[3]) for w in wires] + \
            [(p["x"], p["y"]) for s in it["syms"] for p in s["pins"]] + \
            [(lb["x"], lb["y"]) for lb in it["labels"]] + it["juncs"] + it["ncs"]
        for x, y in grid_pts:
            if abs(x / GRID - round(x / GRID)) > 1e-3 or abs(y / GRID - round(y / GRID)) > 1e-3:
                rep["off_grid"].append(f"{tag}: ({x:.3f}, {y:.3f}) is off the 1.27 mm grid")
        for kind, name, b in bx + [("frame", "", f) for f in it["frames"]]:
            if b[0] < FRAME[0] or b[1] < FRAME[1] or b[2] > FRAME[2] or b[3] > FRAME[3]:
                rep["page"].append(f"{tag}: {kind} {name!r} is outside the frame")
            elif b[2] > TITLE[0] and b[3] > TITLE[1]:
                rep["page"].append(f"{tag}: {kind} {name!r} is over the title block")
    rep["dangling"] = sorted(set(rep["dangling"]))
    rep["overlaps"] = sorted(set(rep["overlaps"]))
    rep["wire_through"] = sorted(set(rep["wire_through"]))
    rep["off_grid"] = sorted(set(rep["off_grid"]))
    # connectivity against the graph
    groups = {}
    for pk, k in pin_key.items():
        groups.setdefault(find(k), set()).add(pk)
    gnet = {}
    for n in graph["nets"]:
        for p in n["pins"]:
            ref, pn = p.split(".", 1)
            gnet[(ref, pn)] = n["name"]
    label_names = {}
    for key, nm in names.items():
        label_names.setdefault(find(key), set()).add(nm)
    by_net = {}
    for (ref, pn), net in gnet.items():
        by_net.setdefault(net, set()).add((ref, pn))
    for net, pins in sorted(by_net.items()):
        missing = sorted(f"{r}.{p}" for r, p in pins if (r, p) not in pin_key)
        if missing:
            rep["connectivity"].append(f"net {net}: pins not drawn {missing[:6]}")
            continue
        roots = {find(pin_key[p]) for p in pins}
        if len(roots) > 1:
            rep["connectivity"].append(f"net {net} is split into {len(roots)} pieces")
            continue
        root = roots.pop()
        extra = sorted(f"{r}.{p}" for r, p in groups.get(root, set()) - pins)
        if extra:
            rep["connectivity"].append(f"net {net} also connects {extra[:6]}")
        nm = label_names.get(root, set())
        if nm and nm != {net}:
            rep["connectivity"].append(f"net {net} is labelled {sorted(nm)}")
    for pk in pin_key:  # a pin on no net: alone, or stacked with other such pins (KiCad: unconnected-...)
        if pk not in gnet and pk[0] in {c["ref"] for c in graph["components"]}:
            root = find(pin_key[pk])
            if root in label_names:
                rep["connectivity"].append(f"pin {pk[0]}.{pk[1]} is on no net but on label(s) {sorted(label_names[root])}")
    return rep


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("target", help="board folder or a .kicad_sch")
    ap.add_argument("--graph")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    if os.path.isdir(a.target):
        sch = os.path.join(a.target, "project", "board.kicad_sch")
        gp = a.graph or os.path.join(a.target, "run", "state", "circuit_graph.json")
    else:
        sch, gp = a.target, a.graph
    rep = check(sch, json.load(open(gp)))
    if a.json:
        print(json.dumps(rep, indent=1))
    bad = {k: v for k, v in rep.items() if isinstance(v, list) and v and k != "files"}
    for k, v in bad.items():
        print(f"{k}: {len(v)}")
        for m in v[:12]:
            print("   ", m)
    print(f"{rep['pages']} sheet(s): {', '.join(rep['files'])}")
    print("SCHCHECK_FAIL" if bad else "SCHCHECK_OK")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
