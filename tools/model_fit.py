#!/usr/bin/env python3
"""Does a 3D model fit a footprint? Checks a stand-in or a JLC model before it goes into run/models3d.yaml or
specs/models3d.yaml.

  model_fit.py <Lib:Footprint> [<model path>] [--offset x,y,z] [--rotate x,y,z]
  model_fit.py --ref <REF> [--board <board.kicad_pcb>] [<model path>] [--offset ...] [--rotate ...]
      (default model: the footprint's own; --ref: the board's own footprint of that part, default board
       $PCB_WS/project/board.kicad_pcb; --offset (mm) / --rotate (degrees): KiCad's model settings, as in
       run/models3d.yaml; --render <prefix>: KiCad's renders of the part alone, <prefix>_top.png / _iso.png)
      -> per pad: how far the model's terminal sits off the pad centre across the pad ("off"; holes: from the drill
         centre) and how far it reaches beyond the pad ("over"); pads without a terminal, terminals on no pad; the
         model's body size against the footprint's F.Fab outline; where its lowest point sits against the board
         surface ("bottom": a surface-mount part floats above it or sinks into it). Last line FIT_OK / FIT_WARN
         (exit 0) / FIT_FAIL (exit 1).
      FIT_FAIL: a terminal more than 0.25 mm off its pad centre and sticking out of it (> 0.10 mm), or more than
      0.30 mm beyond its pad, terminals on no pad while
      pads have none (turned or shifted), no pad reached by a terminal at all, or (surface-mount) the bottom more
      than 0.15 mm above / below the board.
      FIT_WARN: off or over > 0.10 mm, bottom > 0.05 mm away, pads without a terminal (fine for terminals under the
      body: crystals, QFN), a terminal on no pad (a shell detail touching the board), no terminal found (by colour).

Run it where KiCad runs (the job container: python3 has pcbnew; bin/kicad boards/<b> python3 /workspace/wb/model_fit.py
...): it puts the footprint alone on a scratch board, sets the model as tools/models3d.py would, exports the parts to
GLB with kicad-cli and measures the triangles (numpy). Models are often one fused solid with per-face colours, so
terminals are found by colour: KiCad's metal grey / gold; a model without such a colour at the board (JLC's SOT-89
has white leads) by its light colours - its parts within 0.1 mm of the board surface are the feet, everything
0.2-0.6 mm below it the legs and pegs in holes.
Calibration: every KiCad model on its own footprint measures off 0.000 (2026-10-09, KiCad 10.0.6).
"""
import json, math, os, re, struct, subprocess, sys, tempfile

import numpy as np
import pcbnew

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from set_models import set_in  # noqa: E402
from models3d import model_dir, resolve  # noqa: E402

FP_DIRS = [os.environ.get("KICAD10_FOOTPRINT_DIR"), "/usr/share/kicad/footprints", "/app/extensions/Library/footprints",
           "/Applications/KiCad/KiCad.app/Contents/SharedSupport/footprints"]
Z0 = 1.595          # mm: where a model's z = 0 lands in kicad-cli's GLB (board top surface, 1.6 mm board)
OFF_WARN = 0.10     # mm: a terminal this far off its pad centre (across the pad) looks wrong
OVER_WARN = 0.10    # mm: ... or this far beyond its pad
OFF_FAIL = 0.25     # mm: ... and this far off while it also sticks out of its pad, it is wrong (shifted, turned)
OVER_FAIL = 0.30    # mm: a terminal this far beyond its pad is wrong (a terminal wholly on a wide pad, off its
                    # centre, is a land pattern: JST PH SMD hold-down tabs sit 0.28 mm off their 1.5 mm pads)
BOTTOM_WARN = 0.05  # mm: a surface-mount model's lowest point this far above / below the board surface
BOTTOM_FAIL = 0.15  # mm: ... floats / sinks


# ---------------------------------------------------------------- GLB triangles with their colours
CT = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
NC = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


def _acc(g, binc, i):
    a = g["accessors"][i]
    bv = g["bufferViews"][a["bufferView"]]
    dt, n = np.dtype(CT[a["componentType"]]), NC[a["type"]]
    off = bv.get("byteOffset", 0) + a.get("byteOffset", 0)
    stride = bv.get("byteStride", 0)
    if stride and stride != dt.itemsize * n:
        raw = np.frombuffer(binc, np.uint8, count=stride * a["count"], offset=off).reshape(a["count"], stride)
        return raw[:, :dt.itemsize * n].copy().view(dt).reshape(a["count"], n)
    arr = np.frombuffer(binc, dt, count=a["count"] * n, offset=off)
    return arr.reshape(a["count"], n) if n > 1 else arr


def _local(nd):
    if "matrix" in nd:
        return np.array(nd["matrix"], float).reshape(4, 4).T
    t = np.array(nd.get("translation", [0, 0, 0]), float)
    s = np.array(nd.get("scale", [1, 1, 1]), float)
    x, y, z, w = nd.get("rotation", [0, 0, 0, 1])
    R = np.array([[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                  [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                  [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]])
    M = np.eye(4)
    M[:3, :3] = R * s
    M[:3, 3] = t
    return M


def glb_triangles(path):
    """[(triangles N x 3 x 3 in world metres, rgba)] of every mesh primitive"""
    d = open(path, "rb").read()
    assert d[:4] == b"glTF", path
    off, g, binc = 12, None, None
    while off < len(d):
        ln, typ = struct.unpack_from("<II", d, off)
        chunk = d[off + 8: off + 8 + ln]
        off += 8 + ln
        if typ == 0x4E4F534A:
            g = json.loads(chunk)
        elif typ == 0x004E4942:
            binc = chunk
    out = []

    def walk(i, M):
        nd = g["nodes"][i]
        W = M @ _local(nd)
        if "mesh" in nd:
            for pr in g["meshes"][nd["mesh"]]["primitives"]:
                P = _acc(g, binc, pr["attributes"]["POSITION"]).astype(float)
                P = (W[:3, :3] @ P.T).T + W[:3, 3]
                idx = _acc(g, binc, pr["indices"]).astype(int) if "indices" in pr else np.arange(len(P))
                mat = g["materials"][pr["material"]] if "material" in pr else {}
                col = mat.get("pbrMetallicRoughness", {}).get("baseColorFactor", [1, 1, 1, 1])
                out.append((P[idx.reshape(-1, 3)], col))
        for c in nd.get("children", []):
            walk(c, W)
    for r in g["scenes"][g.get("scene", 0)]["nodes"]:
        walk(r, np.eye(4))
    return out


def srgb(c):
    return tuple((1.055 * v ** (1 / 2.4) - 0.055) if v > 0.0031308 else 12.92 * v for v in c[:3])


def is_metal(c):
    """KiCad's pin colours (metal grey 0.82/0.82/0.78, gold 0.86/0.74/0.50); GLB colours are linear"""
    r, g, b = srgb(c)
    mx, mn = max(r, g, b), min(r, g, b)
    return (mx - mn < 0.10 and mn > 0.62 and mx < 0.93) or (r > 0.75 and g > 0.55 and b < 0.62 and r - b > 0.25)


def is_light(c):
    """not a dark body colour: the terminals of a model whose leads are white or pale (JLC's SOT-89-5)"""
    return max(srgb(c)) >= 0.45


# ---------------------------------------------------------------- geometry
def clip(poly, lo, hi):
    """a polygon (3-tuples) clipped to lo <= z <= hi"""
    def half(poly, keep, edge):
        out = []
        for i in range(len(poly)):
            a, b = poly[i], poly[(i + 1) % len(poly)]
            if keep(a):
                out.append(a)
            if keep(a) != keep(b):
                p, q = (a, b) if a < b else (b, a)
                t = (edge - p[2]) / (q[2] - p[2])
                out.append(tuple(round(p[j] + t * (q[j] - p[j]), 5) for j in range(3)))
        return out
    poly = half(poly, lambda p: p[2] >= lo, lo)
    if len(poly) >= 3:
        poly = half(poly, lambda p: p[2] <= hi, hi)
    return poly if len(poly) >= 3 else None


def pieces(tris, lo, hi):
    """XY boxes of the connected pieces of the triangles' parts within lo <= height <= hi"""
    polys = []
    for t in tris:
        if t[:, 2].min() > hi or t[:, 2].max() < lo:
            continue
        p = clip([tuple(round(float(v), 5) for v in pt) for pt in t], lo, hi)
        if p:
            polys.append(p)
    parent, key = list(range(len(polys))), {}

    def find(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i
    for i, p in enumerate(polys):
        for v in p:
            k = (round(v[0], 3), round(v[1], 3), round(v[2], 3))
            if k in key:
                parent[find(i)] = find(key[k])
            else:
                key[k] = i
    groups = {}
    for i, p in enumerate(polys):
        groups.setdefault(find(i), []).extend(p)
    out = []
    for pts in groups.values():
        a = np.array(pts)
        if np.ptp(a[:, 0]) >= 1e-3 or np.ptp(a[:, 1]) >= 1e-3:
            out.append({"box": [a[:, 0].min(), a[:, 1].min(), a[:, 0].max(), a[:, 1].max()]})
    return out


def overlap(a, b):
    w, h = min(a[2], b[2]) - max(a[0], b[0]), min(a[3], b[3]) - max(a[1], b[1])
    return max(w, 0) * max(h, 0) if w >= 0 and h >= 0 else 0.0


def touch(a, b):
    return min(a[2], b[2]) >= max(a[0], b[0]) and min(a[3], b[3]) >= max(a[1], b[1])


def match(targets, pcs, kind):
    for p in pcs:
        cands = [t for t in targets if touch(t["box"], p["box"])]
        if cands:
            best = max(cands, key=lambda t: overlap(t["box"], p["box"]))
            best.setdefault("pieces", []).append(p["box"])
            p["on"] = best["name"]
    res = []
    for t in targets:
        bs = t.pop("pieces", None)
        if not bs:
            res.append({"name": t["name"], "kind": kind, "empty": True})
            continue
        u = [min(b[0] for b in bs), min(b[1] for b in bs), max(b[2] for b in bs), max(b[3] for b in bs)]
        tb = t["box"]
        cx, cy = (u[0] + u[2]) / 2 - (tb[0] + tb[2]) / 2, (u[1] + u[3]) / 2 - (tb[1] + tb[3]) / 2
        off = math.hypot(cx, cy) if kind == "hole" else (abs(cx) if tb[2] - tb[0] <= tb[3] - tb[1] else abs(cy))
        over = max(0.0, tb[0] - u[0], u[2] - tb[2], tb[1] - u[1], u[3] - tb[3])
        res.append({"name": t["name"], "kind": kind, "off": round(off, 3), "over": round(over, 3)})
    return res


# ---------------------------------------------------------------- the check
def mm(v):
    return round(pcbnew.ToMM(v), 4)


def load_fp(spec):
    lib, name = spec.split(":", 1)
    d = next((d for d in FP_DIRS if d and os.path.isdir(os.path.join(d, lib + ".pretty"))), None)
    fp = pcbnew.FootprintLoad(os.path.join(d, lib + ".pretty"), name) if d else None
    if fp is None:
        raise SystemExit(f"FIT_FAIL: footprint {spec} not found in KiCad's library")
    fp.SetFPID(pcbnew.LIB_ID(lib, name))
    return fp


def board_fp(pcb, ref):
    """a copy of the board's footprint of part `ref` as its library would have it: top side, orientation 0 (a model's
    settings are footprint-local, the board's placement and side do not change them). pcb: a path or a loaded
    BOARD (whose footprint is turned in memory, never saved)"""
    b = pcbnew.LoadBoard(pcb) if isinstance(pcb, str) else pcb
    fp = b.FindFootprintByReference(ref)
    if fp is None:
        raise SystemExit(f"FIT_FAIL: no part {ref} on the board")
    if fp.IsFlipped():  # flipping needs the parent board (Flip() of a lone footprint segfaults)
        fp.Flip(fp.GetPosition(), getattr(pcbnew, "FLIP_DIRECTION_LEFT_RIGHT", False))
    fp.SetOrientationDegrees(0)
    fp.SetPosition(pcbnew.VECTOR2I(0, 0))
    return pcbnew.FOOTPRINT(fp)


def targets(fp):
    pads, holes, seen = [], [], {}
    for p in fp.Pads():
        pos = p.GetPosition() - fp.GetPosition()
        k = (pos.x, pos.y, p.GetBoundingBox().GetWidth(), p.GetBoundingBox().GetHeight())
        if k in seen:  # stacked pads (USB-C A1 / B12): one terminal serves both
            seen[k]["name"] = seen[k]["name"].replace("@", f"/{p.GetNumber()}@", 1)
            continue
        bb = p.GetBoundingBox()
        o = fp.GetPosition()
        box = [mm(bb.GetLeft() - o.x), mm(bb.GetTop() - o.y), mm(bb.GetRight() - o.x), mm(bb.GetBottom() - o.y)]
        name = f"{p.GetNumber() or 'NPTH'}@{mm(pos.x):.2f},{mm(pos.y):.2f}"
        if p.GetAttribute() != pcbnew.PAD_ATTRIB_NPTH:
            pads.append({"name": name, "box": box})
            seen[k] = pads[-1]
        else:
            seen[k] = {"name": name}
        ds = p.GetDrillSize()
        if ds.x:
            hx, hy = mm(pos.x + p.GetOffset(pcbnew.F_Cu).x), mm(pos.y + p.GetOffset(pcbnew.F_Cu).y)
            dw, dh = mm(ds.x) / 2, mm(ds.y) / 2
            if round(p.GetOrientationDegrees()) % 180 == 90:
                dw, dh = dh, dw
            holes.append({"name": name + " hole", "box": [hx - dw, hy - dh, hx + dw, hy + dh]})
    fab = [g.GetBoundingBox() for g in fp.GraphicalItems() if g.GetLayer() == pcbnew.F_Fab and g.GetClass() == "PCB_SHAPE"]
    o = fp.GetPosition()
    fab = [mm(min(b.GetLeft() for b in fab) - o.x), mm(min(b.GetTop() for b in fab) - o.y),
           mm(max(b.GetRight() for b in fab) - o.x), mm(max(b.GetBottom() for b in fab) - o.y)] if fab else None
    return pads, holes, fab


def xyz(s):
    v = tuple(float(c) for c in s.split(","))
    if len(v) != 3:
        raise ValueError(f"x,y,z expected: {s}")
    return v


def measure(fp, model, offset=None, rotate=None, spec="", kcli=None, render=None):
    """the fit of `model` (a path KiCad resolves; ${KIPRJMOD} is the scratch folder - pass absolute paths) placed with
    KiCad's model offset / rotate on footprint `fp` (not on a board yet). render: a file prefix - KiCad's renders of
    the part alone, <render>_top.png and <render>_iso.png (a close look: pin 1, seating, orientation).
    -> {"verdict": FIT_OK|FIT_WARN|FIT_FAIL, "summary", "lines": per pad, "off", "over", "bottom", "empty", "stray",
    "body", "fab", "height", "terminals", "renders"}"""
    tmp = tempfile.mkdtemp(prefix="model_fit_", dir="/tmp")
    if not resolve(model, tmp, model_dir()):
        return {"verdict": "FIT_FAIL", "summary": f"model file not found: {model}", "lines": []}
    b = pcbnew.BOARD()
    fp.SetReference("U1")
    fp.SetPosition(pcbnew.VECTOR2I(pcbnew.FromMM(100), pcbnew.FromMM(100)))
    b.Add(fp)
    bb = fp.GetBoundingBox(False)
    r = pcbnew.PCB_SHAPE(b)
    r.SetShape(pcbnew.SHAPE_T_RECT)
    r.SetLayer(pcbnew.Edge_Cuts)
    m = pcbnew.FromMM(3)
    r.SetStart(pcbnew.VECTOR2I(bb.GetLeft() - m, bb.GetTop() - m))
    r.SetEnd(pcbnew.VECTOR2I(bb.GetRight() + m, bb.GetBottom() + m))
    b.Add(r)
    pads, holes, fab = targets(fp)
    pcb, out = os.path.join(tmp, "fit.kicad_pcb"), os.path.join(tmp, "fit.glb")
    b.Save(pcb)
    txt = open(pcb).read()
    s = txt.index("(footprint ")
    depth, e = 0, s
    while True:  # the footprint block (quoted strings hold no parentheses that matter here)
        c = txt[e]
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                break
        elif c == '"':
            e = txt.index('"', e + 1)
        e += 1
    txt = txt[:s] + set_in(txt[s:e + 1], model, offset, rotate) + txt[e + 1:]
    open(pcb, "w").write(txt)
    cli = kcli or os.environ.get("KCLI", "kicad-cli")
    p = subprocess.run([cli, "pcb", "export", "glb", "-f", "--user-origin", "100x100mm", "--no-board-body", "-o", out,
                        pcb], capture_output=True, text=True)
    log = [ln for ln in (p.stdout + p.stderr).splitlines() if re.search(r"(?i)warn|error|not found|could not", ln)]
    if p.returncode or not os.path.exists(out):
        return {"verdict": "FIT_FAIL", "summary": "kicad-cli could not export the test board", "lines": log}
    T, C = [], []
    for tris, col in glb_triangles(out):
        t = tris * 1000.0
        T.append(np.stack([t[:, :, 0], t[:, :, 2], t[:, :, 1] - Z0], axis=2))  # x, y (down), height above the board
        C.append((len(t), col))
    if not T:
        return {"verdict": "FIT_FAIL", "summary": "the model exported no geometry (not loaded?)", "lines": log}
    T = np.concatenate(T)
    lo = T[:, :, 2].min(axis=1)
    near = lo <= 0.10  # triangles that reach the band of the feet

    def mask(test):
        return np.concatenate([np.full(n, bool(test(col))) for n, col in C])
    M, rule = mask(is_metal), "metal"
    if not (M & near).any():  # no metal colour at the board: the light colours are the terminals
        M, rule = mask(is_light), "light colours"
    feet, legs = pieces(T[M], -0.02, 0.10), pieces(T, -0.60, -0.20)
    above = T[T[:, :, 2].max(axis=1) > 0.10].reshape(-1, 3)
    above = above[above[:, 2] > 0.10]
    body = [above[:, 0].min(), above[:, 1].min(), above[:, 0].max(), above[:, 1].max()] if len(above) else None
    rs = match(pads, feet, "pad") + match(holes, legs, "hole")
    for q in feet:  # pegs / legs crossing the surface over a hole are not stray
        if "on" not in q and any(touch(h["box"], q["box"]) for h in holes):
            q["on"] = "hole"
    stray = [q for q in feet + legs if "on" not in q]
    good = [x for x in rs if not x.get("empty")]
    empty = [x["name"] for x in rs if x.get("empty")]
    worst_off = max((x["off"] for x in good), default=0.0)
    worst_over = max((x["over"] for x in good), default=0.0)
    lines = [f"  {x['name']:<26} {x['kind']:<4} " + ("NO TERMINAL" if x.get("empty") else
                                                      f"off {x['off']:.3f}  over {x['over']:.3f}") for x in rs]
    for q in stray:
        bx = q["box"]
        lines.append(f"  terminal on no pad / hole at ({(bx[0] + bx[2]) / 2:.2f}, {(bx[1] + bx[3]) / 2:.2f})")
    size = lambda bx: f"{bx[2] - bx[0]:.2f} x {bx[3] - bx[1]:.2f} at ({(bx[0] + bx[2]) / 2:+.2f}, {(bx[1] + bx[3]) / 2:+.2f})"  # noqa: E731
    btxt = f"body {size(body)}" if body else "no body above the board"
    ftxt = f", fab outline {size(fab)}" if fab else ""
    height = float(T[:, :, 2].max())
    smd = not holes
    bottom = float(T[:, :, 2].min())
    ztxt = f"; bottom {bottom:+.3f} mm" + ("" if smd else " (through-hole: legs below the board)")
    summary = (f"worst off {worst_off:.3f} mm, worst over {worst_over:.3f} mm, {len(empty)} pad(s) without a terminal, "
               f"{len(stray)} stray terminal(s) (terminals: {rule}); {btxt}{ftxt}; height {height:.2f} mm{ztxt}")
    fails = []
    if any(x["off"] > OFF_FAIL and x["over"] > OVER_WARN for x in good):
        x = max((x for x in good if x["off"] > OFF_FAIL and x["over"] > OVER_WARN), key=lambda x: x["off"])
        fails.append(f"terminal {x['name']} {x['off']:.2f} mm off its pad centre and {x['over']:.2f} mm beyond it")
    if worst_over > OVER_FAIL:
        fails.append(f"a terminal {worst_over:.2f} mm beyond its pad")
    if stray and empty:  # terminals beside the pads and pads without one: turned or shifted (a lone stray piece
        # with every pad served is a body or shell detail touching the board - the USB4125 shell: a warning)
        fails.append(f"{len(stray)} terminal(s) on no pad while {len(empty)} pad(s) have none")
    if (feet or legs) and pads and not good:
        fails.append("no pad reached by a terminal")
    if smd and bottom > BOTTOM_FAIL:
        fails.append(f"floats {bottom:.2f} mm above the board")
    if smd and bottom < -BOTTOM_FAIL:
        fails.append(f"sinks {-bottom:.2f} mm into the board")
    warn = worst_off > OFF_WARN or worst_over > OVER_WARN or empty or stray or not (feet or legs) or \
        (smd and abs(bottom) > BOTTOM_WARN)
    verdict = "FIT_FAIL" if fails else "FIT_WARN" if warn else "FIT_OK"
    if fails:
        summary = "; ".join(fails) + " - " + summary
    if log:
        lines.append("  kicad-cli: " + " | ".join(log[:4]))
    renders = []
    if render:  # zoomed so that the part fills about two thirds of the picture (the board is 3 mm wider each side)
        part = max(pcbnew.ToMM(bb.GetWidth()), pcbnew.ToMM(bb.GetHeight()), 0.5)
        zoom = f"{min(4.0, max(0.9, (part + 6) / (part * 1.5))):.2f}"
        for view, extra in (("top", ["--side", "top"]), ("iso", ["--rotate", "-50,0,30", "--perspective"])):
            png = f"{render}_{view}.png"
            q = subprocess.run([cli, "pcb", "render", "--width", "900", "--height", "700", "--quality", "basic",
                                "--background", "opaque", "--zoom", zoom] + extra + ["-o", png, pcb],
                               capture_output=True, text=True)
            if q.returncode == 0 and os.path.exists(png):
                renders.append(png)
            else:
                lines.append(f"  render {view} failed: {(q.stdout + q.stderr).strip()[-200:]}")
    return {"verdict": verdict, "renders": renders, "summary": summary, "lines": lines, "off": worst_off, "over": worst_over,
            "bottom": round(bottom, 3), "empty": empty, "stray": len(stray), "body": body, "fab": fab,
            "height": round(height, 2), "terminals": rule, "fails": fails}


def main():
    argv, opts, args = sys.argv[1:], {}, []
    while argv:
        a = argv.pop(0)
        if a in ("--offset", "--rotate", "--ref", "--board", "--render"):
            opts[a[2:]] = argv.pop(0) if argv else ""
        elif a.startswith("--") and "=" in a:
            k, v = a[2:].split("=", 1)
            opts[k] = v
        elif not a.startswith("--"):
            args.append(a)
    if not args and "ref" not in opts:
        print(__doc__)
        return 2
    if "ref" in opts:
        pcb = opts.get("board") or os.path.join(os.environ.get("PCB_WS", "/workspace"), "project", "board.kicad_pcb")
        fp, spec = board_fp(pcb, opts["ref"]), f"{opts['ref']} ({os.path.basename(pcb)})"
        model = args[0] if args else None
    else:
        spec = args[0]
        fp, model = load_fp(spec), args[1] if len(args) > 1 else None
    if model is None:
        model = fp.Models()[0].m_Filename if len(fp.Models()) else None
        if model and "ref" in opts:  # the board's own model: its own placement too (unless given)
            m0 = fp.Models()[0]
            opts.setdefault("offset", f"{m0.m_Offset.x},{m0.m_Offset.y},{m0.m_Offset.z}")
            opts.setdefault("rotate", f"{m0.m_Rotation.x},{m0.m_Rotation.y},{m0.m_Rotation.z}")
            if "${KIPRJMOD}" in model:  # the scratch board lives elsewhere: the board's project folder
                pcb = opts.get("board") or os.path.join(os.environ.get("PCB_WS", "/workspace"), "project", "board.kicad_pcb")
                model = model.replace("${KIPRJMOD}", os.path.dirname(os.path.abspath(pcb)))
    if not model:
        print(f"FIT_FAIL: {spec} has no model of its own; name one")
        return 1
    off = xyz(opts["offset"]) if opts.get("offset") else None
    rot = xyz(opts["rotate"]) if opts.get("rotate") else None
    res = measure(fp, model, off, rot, spec, render=opts.get("render"))
    place = "".join(f" {k} {','.join(f'{v:g}' for v in val)}" for k, val in (("offset", off), ("rotate", rot)) if val)
    print(f"{spec} with {model}{place}")
    print("\n".join(res["lines"]))
    for png in res.get("renders", []):
        print(f"  render: {png}")
    print(f"{res['verdict']}: {res['summary']}")
    return 1 if res["verdict"] == "FIT_FAIL" else 0


if __name__ == "__main__":
    sys.exit(main())
