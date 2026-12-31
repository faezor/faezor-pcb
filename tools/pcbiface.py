#!/usr/bin/env python3
"""The board as a case sees it: case/pcb-interface.json, the input of the CAD product (faezor.ai's case agent and
cad/casekit). Generated from the board itself, never written by hand - the site regenerates it whenever the board
changes, and a case whose interface fingerprint differs from the board's is out of date.

  pcbiface.py boards/<b> [--out <file>]       -> <board>/case/pcb-interface.json (IFACE_OK <fingerprint>)
  pcbiface.py boards/<b> --print              the JSON on stdout, nothing written

Inputs: project/*.kicad_pcb (outline, thickness, holes, footprints, rule areas) and run/out/parts3d.json (each part's
3D box from the board's GLB; written at release). Without parts3d.json the parts' heights are unknown: the file says so
(heights.known false) and the case checks treat it as a failure, not as zero.

The case frame (millimetres, right-handed, Z up): X = KiCad x - x0, Y = y1 - KiCad y (KiCad's y points down), Z = 0 on
the board's bottom face, the top face at board.z_top. (x0, y1): the outline's left and bottom (screen) edges, so the
outline spans X 0..W, Y 0..H. The board's GLB (run/out/board.glb, metres, y up) maps to it as
X = gx*1000 - x0, Y = y1 - gz*1000, Z = (gy - glb_bottom)*1000 (frame.* below; the site's 3D view uses it).

Connectors: kind and role from the footprint's name (generic families, no board-specific lists). External connectors
(a cable plugs in from outside: USB, barrel jacks, RJ45, SMA, audio, card slots) need an opening in the case that fits
the mating part's envelope (`mating`, a typical overmold size; the case's case.yaml can override it with a reason);
internal ones (pin headers, JST and other wire-to-board connectors, U.FL) do not. An unknown connector within 2 mm of
the board edge is external with its own face as the envelope.
"""
import argparse, hashlib, json, math, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import boardq  # noqa: E402
import sexpr  # noqa: E402

VERSION = 1
EDGE_NEAR = 2.0  # mm: a connector this close to the outline's bounding edge faces that edge
HOLE_MIN = 1.9  # mm: a non-plated or plated hole of a mounting-hole footprint at least this wide

# connector families by footprint name (case-insensitive regex) -> kind, role, mating envelope (w x h mm across the
# insertion direction, typical cable plugs; round: diameter) and what it is. First match wins.
FAMILIES = [
    (r"usb[_-]?c|type[_-]?c", "usb-c", "external", (12.4, 6.6), "USB-C plug overmold (typical cable)"),
    (r"usb[_-]?micro|micro[_-]?usb", "usb-micro", "external", (10.6, 6.6), "Micro-USB plug overmold (typical cable)"),
    (r"usb[_-]?mini", "usb-mini", "external", (11.0, 7.0), "Mini-USB plug overmold (typical cable)"),
    (r"usb[_-]?a\b|usb_a_|usb-a", "usb-a", "external", (16.0, 8.5), "USB-A plug overmold (typical cable)"),
    (r"usb[_-]?b\b|usb_b_", "usb-b", "external", (12.5, 11.5), "USB-B plug overmold (typical cable)"),
    (r"barrel|dc[_-]?jack|powerjack", "barrel", "external", (10.0, 10.0), "DC barrel plug, 10 mm round overmold"),
    (r"rj45|8p8c|rj-45", "rj45", "external", (16.0, 14.5), "RJ45 plug with its latch"),
    (r"rj11|rj12|6p\dc", "rj11", "external", (12.0, 11.0), "RJ11/RJ12 plug with its latch"),
    (r"\bsma\b|sma[_-]|_sma", "sma", "external", (9.0, 9.0), "SMA plug nut (8 mm hex)"),
    (r"u\.?fl|ipex|mhf", "u.fl", "internal", None, "U.FL / IPEX antenna lead (stays inside)"),
    (r"audio|jack_3\.5|3\.5mm|trrs|phone[_-]?jack", "audio", "external", (7.5, 7.5), "3.5 mm audio plug overmold"),
    (r"micro[_-]?sd|microsd|tf[_-]?card", "microsd", "external", (12.0, 2.0), "microSD card"),
    (r"\bsd[_-]?card|sdcard", "sd", "external", (25.0, 3.0), "SD card"),
    (r"sim[_-]?card|nano[_-]?sim", "sim", "external", (13.0, 1.6), "SIM card"),
    (r"hdmi", "hdmi", "external", (21.0, 10.5), "HDMI plug overmold"),
    (r"d[_-]?sub|db9|de9|db25", "dsub", "external", (33.0, 12.5), "D-sub plug shell"),
    (r"m12|m8[_-]", "m-circular", "external", (16.0, 16.0), "circular M8/M12 plug"),
    (r"jst|molex|picoblade|hirose|df13|df14|df40|jwpf|xh|ph_|zh_|sh_|gh_", "wire-to-board", "internal", None,
     "wire-to-board connector (the cable stays inside)"),
    (r"pinheader|pin_header|pinsocket|pin_socket|idc|box[_-]?header|tag[_-]?connect", "header", "internal", None,
     "pin header / socket (inside: programming, expansion)"),
    (r"terminalblock|terminal_block|screw[_-]?terminal|phoenix", "terminal", "internal", None,
     "screw terminal (wires routed in through a gland or slot)"),
    (r"fpc|ffc|zif", "fpc", "internal", None, "FPC/FFC connector (inside)"),
    (r"battery|bat[_-]?holder|coin|cr2032", "battery", "internal", None, "battery holder (inside)"),
]
NOT_CONNECTOR = re.compile(r"antenna|fiducial|testpoint|test_point|mountinghole|mounting_hole|nettie|solderjumper",
                           re.I)
BUTTON = re.compile(r"^(SW|S|BTN|KEY)\d", re.I)
LED = re.compile(r"^(D|LED)\d", re.I)


def _r(v, n=3):
    return round(float(v), n)


def _sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def board_file(board):
    d = os.path.join(board, "project")
    pcbs = sorted(f for f in os.listdir(d) if f.endswith(".kicad_pcb")) if os.path.isdir(d) else []
    if not pcbs:
        raise SystemExit(f"IFACE_FAIL {board}: no project/*.kicad_pcb")
    return os.path.join(d, "board.kicad_pcb" if "board.kicad_pcb" in pcbs else pcbs[0])


def _area(poly):
    return 0.5 * sum(poly[i][0] * poly[(i + 1) % len(poly)][1] - poly[(i + 1) % len(poly)][0] * poly[i][1]
                     for i in range(len(poly)))


def _simplify(poly, tol=1e-3):
    out = []
    for p in poly:
        if not out or math.dist(out[-1], p) > tol:
            out.append(p)
    if len(out) > 2 and math.dist(out[0], out[-1]) <= tol:
        out.pop()
    return out


def _footprints(tree):
    """footprint nodes with their reference, library name, position and side (KiCad 10 and 9 both)"""
    out = []
    for fp in sexpr.find(tree, "footprint"):
        at = sexpr.get(fp, "at")
        props = {p[1]: p[2] for p in sexpr.find(fp, "property") if len(p) > 2}
        ref = props.get("Reference", "")
        if not ref:
            for t in sexpr.find(fp, "fp_text"):
                if len(t) > 2 and t[1] == "reference":
                    ref = t[2]
        side = "bottom" if (sexpr.get(fp, "layer") or [None, "F.Cu"])[1] == "B.Cu" else "top"
        out.append({"node": fp, "ref": ref, "lib": fp[1], "x": float(at[1]), "y": float(at[2]),
                    "rot": float(at[3]) if len(at) > 3 else 0.0, "side": side, "value": props.get("Value", "")})
    return out


def _rule_areas(tree):
    """rule areas (KiCad keep-outs) as (name, layers, kinds not allowed, polygon in KiCad mm)"""
    out = []
    for z in sexpr.find(tree, "zone"):
        ko = sexpr.get(z, "keepout")
        if not ko:
            continue
        lays = sexpr.get(z, "layers") or sexpr.get(z, "layer") or ["layers"]
        name = (sexpr.get(z, "name") or [None, ""])[1]
        banned = [k[0] for k in ko[1:] if isinstance(k, list) and len(k) > 1 and k[1] == "not_allowed"]
        poly = sexpr.get(z, "polygon")
        pts = sexpr.get(poly, "pts") if poly else None
        xy = [(float(p[1]), float(p[2])) for p in (pts or [])[1:] if isinstance(p, list) and p[0] == "xy"]
        if len(xy) >= 3:
            out.append((name, list(lays[1:]), banned, xy))
    return out


def _classify(lib, ref):
    name = lib.split(":")[-1]
    for pat, kind, role, mating, what in FAMILIES:
        if re.search(pat, name, re.I):
            return kind, role, mating, what
    return None


def generate(board):
    pcb = board_file(board)
    b = boardq._parse(pcb)
    tree = sexpr.parse(open(pcb).read())
    gen = sexpr.get(tree, "general") or []
    thickness = float((sexpr.get(gen, "thickness") or [None, "1.6"])[1])
    loops = [_simplify([(float(x), float(y)) for x, y in lp]) for lp in boardq.outline_loops(b)]
    loops = [lp for lp in loops if len(lp) >= 3]
    if not loops:
        raise SystemExit(f"IFACE_FAIL {board}: the board has no closed outline on Edge.Cuts")
    loops.sort(key=lambda lp: -abs(_area(lp)))
    outer = loops[0]
    x0 = min(p[0] for p in outer)
    x1 = max(p[0] for p in outer)
    y0 = min(p[1] for p in outer)
    y1 = max(p[1] for p in outer)
    W, H = x1 - x0, y1 - y0

    def P(x, y):  # KiCad mm -> case frame (X, Y)
        return (_r(x - x0), _r(y1 - y))

    def ccw(poly):
        pts = [P(*p) for p in poly]
        return pts if _area(pts) > 0 else pts[::-1]

    # the parts' 3D boxes (parts3d.json: GLB metres, x = KiCad x, z = KiCad y, y up)
    p3path = os.path.join(board, "run", "out", "parts3d.json")
    p3 = None
    if os.path.exists(p3path):
        with open(p3path) as f:
            p3 = json.load(f)
    known = bool(p3 and p3.get("parts"))
    glb_bottom = float(p3["board"]["bottom"]) if known else 0.0
    z_top = _r((float(p3["board"]["top"]) - glb_bottom) * 1000) if known else _r(thickness)
    refs_count = {}
    for p in (p3 or {}).get("parts", []):
        refs_count[p.get("ref")] = refs_count.get(p.get("ref"), 0) + 1

    def box3(g):  # GLB box [x0, y0, z0, x1, y1, z1] m -> case [X0, Y0, Z0, X1, Y1, Z1] mm
        X0, X1 = g[0] * 1000 - x0, g[3] * 1000 - x0
        Ya, Yb = y1 - g[5] * 1000, y1 - g[2] * 1000
        Z0, Z1 = (g[1] - glb_bottom) * 1000, (g[4] - glb_bottom) * 1000
        return [_r(X0), _r(Ya), _r(Z0), _r(X1), _r(Yb), _r(Z1)]

    fps = _footprints(tree)
    # boardq's parts come in the file's footprint order (refs can repeat: four holes all called "H")
    crts = [p.get("courtyard") or [] for p in b["parts"]]
    parts, holes, connectors, controls, indicators = [], [], [], [], []
    p3by = {p["ref"]: p for p in (p3 or {}).get("parts", []) if refs_count.get(p["ref"]) == 1 and p.get("box")}
    antennas = []
    for i, fp in enumerate(fps):
        ref, lib = fp["ref"], fp["lib"]
        crt = crts[i] if i < len(crts) else []
        name = lib.split(":")[-1]
        cx, cy = P(fp["x"], fp["y"])
        # mounting holes: a mounting-hole footprint, or a big hole without a net in a part named H / MH
        mh = re.search(r"mountinghole|mounting_hole", lib, re.I) or re.match(r"^(H|MH)\d*$", ref or "")
        if mh:
            for q in sexpr.find(fp["node"], "pad"):
                drill = sexpr.get(q, "drill")
                if not drill or len(drill) < 2:
                    continue
                try:
                    d = float(drill[1] if drill[1] != "oval" else drill[2])
                except ValueError:
                    continue
                if d < HOLE_MIN:
                    continue
                size = sexpr.get(q, "size") or [None, d, d]
                at = sexpr.get(q, "at") or [None, "0", "0"]
                px, py = boardq._rot(float(at[1]), float(at[2]), fp["rot"])
                hx, hy = P(fp["x"] + px, fp["y"] + py)
                # the clear ring around the hole (its courtyard: where a boss or a screw head may sit)
                clear = max((math.dist((fp["x"], fp["y"]), c) for c in crt), default=0.0)
                holes.append({"ref": ref, "x": hx, "y": hy, "drill": _r(d), "pad": _r(max(float(size[1]), d)),
                              "clear": _r(max(clear, float(size[1]) / 2, d / 2 + 0.5) * 2),
                              "plated": q[2] == "thru_hole"})
            continue
        box = box3(p3by[ref]["box"]) if ref in p3by else None
        if box is None and crt:
            xs = [P(*q)[0] for q in crt]
            ys = [P(*q)[1] for q in crt]
            box = [min(xs), min(ys), _r(z_top) if fp["side"] == "top" else 0.0, max(xs), max(ys),
                   _r(z_top) if fp["side"] == "top" else 0.0]
        part = {"ref": ref, "side": fp["side"], "x": cx, "y": cy, "rot": _r(fp["rot"], 1), "footprint": name,
                "box": box, "box_from": "3d" if ref in p3by else ("courtyard" if box else None)}
        if ref:
            parts.append(part)
        kind_p3 = (p3by.get(ref) or {}).get("kind", "")
        is_ant = re.match(r"^(E|ANT|AE)\d", ref or "", re.I) or re.search(r"antenna", lib + " " + kind_p3, re.I)
        is_conn = (re.match(r"^(J|P|CN|X|USB|CON)\d", ref or "", re.I) or re.search(r"^connector", lib, re.I)) \
            and not NOT_CONNECTOR.search(lib) and not is_ant
        if is_ant and box:
            antennas.append({"ref": ref, "side": fp["side"], "x": cx, "y": cy, "box": box, "footprint": name})
        elif is_conn and box:
            connectors.append(_connector(part, lib, W, H, z_top))
        elif BUTTON.match(ref or "") and box:
            controls.append({"ref": ref, "kind": "button", "side": fp["side"], "x": cx, "y": cy, "box": box,
                             "footprint": name})
        elif LED.match(ref or "") and box and (kind_p3 in ("LED", "") or re.search(r"led", lib, re.I)):
            if re.search(r"led", lib + " " + kind_p3, re.I):
                indicators.append({"ref": ref, "kind": "led", "side": fp["side"], "x": cx, "y": cy, "box": box})
    # heights above the top face and below the bottom face (every part's box: through-hole pins stick out below)
    heights = {"known": known}
    if known:
        top = max(parts, key=lambda q: (q["box"] or [0] * 6)[5], default=None)
        bot = min(parts, key=lambda q: (q["box"] or [0] * 6)[2], default=None)
        heights["top"] = {"max": _r(max(0.0, (top["box"][5] if top and top["box"] else z_top) - z_top)),
                          "ref": top["ref"] if top else None}
        heights["bottom"] = {"max": _r(max(0.0, -(bot["box"][2] if bot and bot["box"] else 0.0))),
                             "ref": bot["ref"] if bot else None}
    else:
        heights["why"] = ("run/out/parts3d.json is missing (the board has not been released yet): the parts' heights "
                          "are unknown")
    keepouts = [{"name": n or "keep-out", "layers": lays, "not_allowed": banned, "polygon": ccw(poly),
                 "rf": bool(re.search(r"antenna|rf|gps|wifi|ble|lora", n or "", re.I))}
                for n, lays, banned, poly in _rule_areas(tree)]
    glb = os.path.join(board, "run", "out", "board.glb")
    geo = {
        "board": {"thickness": _r(thickness), "z_top": z_top, "size": [_r(W), _r(H)], "outline": ccw(outer),
                  "cutouts": [ccw(lp) for lp in loops[1:]]},
        "mounting_holes": sorted(holes, key=lambda h: (h["y"], h["x"])),
        "connectors": sorted(connectors, key=lambda c: c["ref"]),
        "controls": sorted(controls, key=lambda c: c["ref"]),
        "indicators": sorted(indicators, key=lambda c: c["ref"]),
        "heights": heights,
        "keepouts": keepouts,
        "antennas": sorted(antennas, key=lambda c: c["ref"]),
        "parts": sorted(parts, key=lambda q: q["ref"]),
    }
    fingerprint = hashlib.sha256(json.dumps(geo, sort_keys=True).encode()).hexdigest()
    rel = os.path.relpath(pcb, board)
    return {
        "version": VERSION,
        "generated_by": "tools/pcbiface.py (faezor.ai): do not edit - regenerated whenever the board changes",
        "fingerprint": fingerprint,
        "units": "mm",
        "frame": {
            "doc": "X = KiCad x - kicad_x0, Y = kicad_y1 - KiCad y, Z = 0 on the board's bottom face (Z up). The GLB "
                   "(metres, y up): X = gx*1000 - kicad_x0, Y = kicad_y1 - gz*1000, Z = (gy - glb_bottom)*1000",
            "kicad_x0": _r(x0), "kicad_y1": _r(y1), "glb_bottom": glb_bottom, "glb_scale": 0.001,
        },
        "source": {
            "board_file": rel, "board_sha256": _sha(pcb),
            "parts3d": "run/out/parts3d.json" if known else None, "parts3d_sha256": _sha(p3path) if known else None,
            "glb": "run/out/board.glb" if os.path.exists(glb) else None,
        },
        **geo,
    }


def _connector(part, lib, W, H, z_top):
    """a connector's role, facing and opening (case frame)"""
    b = part["box"]
    fam = _classify(lib, part["ref"])
    dist = {"-X": b[0], "+X": W - b[3], "-Y": b[1], "+Y": H - b[4]}
    edge, d = min(dist.items(), key=lambda kv: kv[1])
    near = d <= EDGE_NEAR
    kind, role, mating, what = fam if fam else ("unknown", "external" if near else "internal", None,
                                                "connector of an unknown family")
    vertical = kind in ("header", "wire-to-board", "terminal", "fpc", "battery", "u.fl") or not near
    if vertical:
        facing = [0, 0, 1] if part["side"] == "top" else [0, 0, -1]
        cz = b[5] if part["side"] == "top" else b[2]
        center = [_r((b[0] + b[3]) / 2), _r((b[1] + b[4]) / 2), _r(cz)]
        face = [_r(b[3] - b[0]), _r(b[4] - b[1])]
    else:
        facing = {"-X": [-1, 0, 0], "+X": [1, 0, 0], "-Y": [0, -1, 0], "+Y": [0, 1, 0]}[edge]
        # the mating face: the box's side toward the edge; its height above the board (pins and pegs below it do not
        # count for a top-side part, and the other way round)
        zlo, zhi = (max(b[2], z_top), b[5]) if part["side"] == "top" else (b[2], min(b[5], 0.0))
        if zhi - zlo < 0.3:
            zlo, zhi = b[2], b[5]
        if edge in ("-X", "+X"):
            fx = b[0] if edge == "-X" else b[3]
            center = [_r(fx), _r((b[1] + b[4]) / 2), _r((zlo + zhi) / 2)]
            face = [_r(b[4] - b[1]), _r(zhi - zlo)]
        else:
            fy = b[1] if edge == "-Y" else b[4]
            center = [_r((b[0] + b[3]) / 2), _r(fy), _r((zlo + zhi) / 2)]
            face = [_r(b[3] - b[0]), _r(zhi - zlo)]
    if role == "external" and not mating:
        mating = (face[0] + 2.0, face[1] + 2.0)
        what = f"{what}: its own face plus 1 mm all round"
    out = {"ref": part["ref"], "kind": kind, "role": role, "what": what, "side": part["side"],
           "footprint": part["footprint"], "box": b, "facing": facing, "edge": None if vertical else edge,
           "edge_distance": _r(d), "face": {"center": center, "size": face}}
    if role == "external":
        out["mating"] = {"size": [_r(mating[0]), _r(mating[1])], "what": what}
    if role == "external" and vertical and kind not in ("unknown",):
        out["note"] = "an external connector away from the board edge: the cable comes in through the lid"
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--out", help="the file to write (default <board>/case/pcb-interface.json)")
    ap.add_argument("--print", action="store_true", help="print the JSON instead of writing it")
    a = ap.parse_args()
    data = generate(a.board)
    text = json.dumps(data, indent=1) + "\n"
    if a.print:
        sys.stdout.write(text)
        return
    out = a.out or os.path.join(a.board, "case", "pcb-interface.json")
    os.makedirs(os.path.dirname(out) or ".", exist_ok=True)
    tmp = f"{out}.{os.getpid()}.tmp"
    with open(tmp, "w") as f:
        f.write(text)
    os.replace(tmp, out)
    n = data
    print(f"IFACE_OK {data['fingerprint'][:16]} {out}: board {n['board']['size'][0]} x {n['board']['size'][1]} mm, "
          f"{len(n['mounting_holes'])} mounting hole(s), {len(n['connectors'])} connector(s) "
          f"({sum(1 for c in n['connectors'] if c['role'] == 'external')} external), heights "
          + (f"top {n['heights']['top']['max']} / bottom {n['heights']['bottom']['max']} mm"
             if n["heights"]["known"] else "UNKNOWN (no parts3d.json)"))


if __name__ == "__main__":
    main()
