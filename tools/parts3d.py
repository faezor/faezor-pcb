#!/usr/bin/env python3
"""What the web site's 3D view knows about a board's parts: run/out/parts3d.json, written at release.

  parts3d.py bounds <kicad.glb> <out.json>   each part's box in KiCad's own GLB export (before compression), board too
                                             (stdlib only: tools/export_glb.sh runs it on the raw file)
  parts3d.py boards/<b> [--offline]          run/out/parts3d.json -> PARTS3D_OK / PARTS3D_FAIL

Coordinates are those of board.glb (metres): x = KiCad x, z = KiCad y, y up; the board's bottom surface near 0, its top
near the board thickness (KiCad 10.0.6, also after gltf-transform's optimize - it joins meshes, it does not move them).

parts3d.json:
  board   thickness, top / bottom surface (y), bbox [x0, z0, x1, z1]
  groups  the numbered markers: refs (one side), name, what (plain words), side, anchor [x, y, z] just past the tallest
          part of the group; from run/annotations.yaml (the design agent writes it, schema in tools/annotations.py),
          else generated from the parts (ICs, connectors, crystals, buttons, LEDs; source "generated")
  parts   every footprint: ref, value, mpn, lcsc, maker, footprint, kind (Resistor, ...), desc (JLC's description when
          the parts cache or JLC has it), side, x / y (KiCad mm), dnp, g (its group's index), box [x0, y0, z0, x1, y1,
          z1] (its 3D model's box from glb_parts.json, else its pads 0.3 mm high), crt [[x, z], ...] (courtyard hull, else
          the pads' box), pins [[pad, pin name, net index or -1]]
  nets    [{name, refs (every part on it), pads}]
The viewer picks a clicked part from these boxes and courtyards (no per-part meshes), so the GLB can stay joined.
"""
import argparse, csv, glob, hashlib, json, math, os, re, struct, sys
from concurrent.futures import ThreadPoolExecutor, wait

HERE = os.path.dirname(os.path.abspath(__file__))
WB = os.path.dirname(HERE)
VERSION = 1
LIFT = 0.0008  # m: a marker sits this far past the tallest part of its group
MAX_PINS = 40000  # all parts together; a board past it keeps the first pins of each part (truncated: true)
MAX_GENERATED = 12


# ---------------------------------------------------------------- GLB boxes (stdlib)
def _glb_json(path):
    with open(path, "rb") as f:
        head = f.read(20)
        magic, _, _ = struct.unpack("<III", head[:12])
        n, kind = struct.unpack("<II", head[12:20])
        if magic != 0x46546C67 or kind != 0x4E4F534A:
            raise ValueError(f"{path}: not a binary glTF")
        return json.loads(f.read(n))


def _mul(a, b):  # 4x4 row-major
    return [[sum(a[i][k] * b[k][j] for k in range(4)) for j in range(4)] for i in range(4)]


def _local(node):
    if "matrix" in node:
        m = node["matrix"]  # column-major
        return [[m[c * 4 + r] for c in range(4)] for r in range(4)]
    tx, ty, tz = node.get("translation", [0, 0, 0])
    x, y, z, w = node.get("rotation", [0, 0, 0, 1])
    sx, sy, sz = node.get("scale", [1, 1, 1])
    r = [[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
         [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
         [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]]
    return [[r[0][0] * sx, r[0][1] * sy, r[0][2] * sz, tx], [r[1][0] * sx, r[1][1] * sy, r[1][2] * sz, ty],
            [r[2][0] * sx, r[2][1] * sy, r[2][2] * sz, tz], [0, 0, 0, 1]]


def _grow(box, m, lo, hi):
    for cx in (lo[0], hi[0]):
        for cy in (lo[1], hi[1]):
            for cz in (lo[2], hi[2]):
                p = [m[i][0] * cx + m[i][1] * cy + m[i][2] * cz + m[i][3] for i in range(3)]
                for i in range(3):
                    box[i] = min(box[i], p[i])
                    box[i + 3] = max(box[i + 3], p[i])


def glb_boxes(path):
    """KiCad's GLB -> {"parts": {ref: box}, "board": box, "bbox": box}, box = [x0, y0, z0, x1, y1, z1] in metres. A part
    is a node KiCad named after its reference (its meshes are children named "=>[...]"); the rest is the board."""
    j = _glb_json(path)
    nodes, meshes, acc = j.get("nodes", []), j.get("meshes", []), j.get("accessors", [])
    parts, inf = {}, float("inf")
    board = [inf, inf, inf, -inf, -inf, -inf]
    allb = list(board)

    def visit(i, m, part):
        nd = nodes[i]
        m = _mul(m, _local(nd))
        name = nd.get("name") or ""
        if part is None and name and not name.startswith("=>"):
            part = name
        if "mesh" in nd:
            for prim in meshes[nd["mesh"]].get("primitives", []):
                a = acc[prim["attributes"]["POSITION"]]
                if "min" in a and "max" in a:
                    tgt = board if part is None else parts.setdefault(part, [inf, inf, inf, -inf, -inf, -inf])
                    _grow(tgt, m, a["min"], a["max"])
                    _grow(allb, m, a["min"], a["max"])
        for c in nd.get("children", []):
            visit(c, m, part)
    eye = [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]]
    scene = (j.get("scenes") or [{"nodes": list(range(len(nodes)))}])[j.get("scene", 0)]
    for i in scene.get("nodes", []):
        visit(i, eye, None)
    r6 = lambda b: [round(v, 6) for v in b] if b[0] != inf else None  # noqa: E731
    return {"parts": {k: r6(v) for k, v in parts.items() if v[0] != inf}, "board": r6(board), "bbox": r6(allb)}


# ---------------------------------------------------------------- the board's parts
KINDS = [  # ref prefix -> what it is (the spec's kind, or the footprint's name, refines it below)
    ("LED", "LED"), ("SW", "Switch"), ("BTN", "Button"), ("FB", "Ferrite bead"), ("TP", "Test point"),
    ("MH", "Mounting hole"), ("BT", "Battery holder"), ("CN", "Connector"), ("ANT", "Antenna"), ("AE", "Antenna"),
    ("BZ", "Buzzer"), ("LS", "Speaker"), ("IC", "IC"), ("R", "Resistor"), ("C", "Capacitor"), ("L", "Inductor"),
    ("D", "Diode"), ("Q", "Transistor"), ("U", "IC"), ("J", "Connector"), ("P", "Connector"), ("Y", "Crystal"),
    ("X", "Crystal"), ("F", "Fuse"), ("H", "Mounting hole"), ("K", "Relay"), ("S", "Switch"), ("M", "Motor"),
    ("T", "Transformer"), ("RN", "Resistor network"), ("NT", "Net tie"), ("JP", "Jumper"),
]
SPEC_KIND = {"ldo": "Linear regulator", "buck": "Step-down converter", "boost": "Step-up converter",
             "oscillator": "Oscillator", "crystal": "Crystal", "led": "LED", "bead": "Ferrite bead", "diode": "Diode",
             "connector": "Connector", "ic": "IC"}
POWER = re.compile(r"^(A|D|P|S)?GND|^GND|^V(CC|DD|SS|BUS|IN|BAT|SYS|M)|^\+?\d+V\d*|^V\d+V\d*|^\d+V\d+$|^VM\+?$|"
                   r"^PWR|^VREF|^EARTH|^SHIELD", re.I)


def kind_of(ref, spec, footprint):
    p = re.match(r"[A-Za-z]+", ref)
    p = p.group(0).upper() if p else ""
    k = next((v for pre, v in sorted(KINDS, key=lambda e: -len(e[0])) if p == pre), None)
    if k is None:
        k = next((v for pre, v in sorted(KINDS, key=lambda e: -len(e[0])) if p.startswith(pre)), "Part")
    # the spec refines what the reference letter says (an IC that is a regulator, a diode that is an LED), it does
    # not overrule it (a button's spec may call it a connector)
    sk = SPEC_KIND.get((spec or {}).get("kind"))
    if sk and (k == "Part" or (k == "IC" and sk != "Connector") or (k, sk) in (("Diode", "LED"), ("Crystal", "Oscillator"))):
        k = sk
    fpl = footprint.lower()
    if k in ("Diode", "Part") and "led" in fpl:
        k = "LED"
    if p == "X" and not re.search(r"crystal|xtal|osc|hc-?49", fpl):
        k = "Connector"  # X1 is a connector in IEC 81346 naming, a crystal in the US one
    if "mountinghole" in fpl:
        k = "Mounting hole"
    if "testpoint" in fpl:
        k = "Test point"
    return k


def connector_label(footprint, value):
    f = footprint.lower()
    for pat, lab in ((r"usb_c|type-c|usb-c", "USB-C connector"), (r"micro.?usb", "Micro-USB connector"),
                     (r"usb", "USB connector"), (r"rj45", "Ethernet jack"), (r"sma|u\.fl|ipex", "RF connector"),
                     (r"jst", "JST connector"), (r"molex", "Molex connector"), (r"terminalblock|terminal_block",
                     "Screw terminal"), (r"solderwire|wirepad", "Wire pad"), (r"pinheader", "Pin header"),
                     (r"pinsocket", "Pin socket"), (r"idc|box_header", "Box header"), (r"barrel|dc_jack|jack_dc",
                     "Power jack"), (r"microsd|sd_card|sdcard", "SD card slot"), (r"ftm|samtec|hirose|df40|board.?to",
                     "Board-to-board connector")):
        if re.search(pat, f):
            return lab
    return "Connector"


def natural(s):
    return [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", s)]


def hull(pts):
    """convex hull (Andrew's monotone chain), counter-clockwise, no repeated point"""
    pts = sorted(set((round(x, 4), round(y, 4)) for x, y in pts))
    if len(pts) < 3:
        return pts

    def half(seq):
        h = []
        for p in seq:
            while len(h) >= 2 and (h[-1][0] - h[-2][0]) * (p[1] - h[-2][1]) - (h[-1][1] - h[-2][1]) * (p[0] - h[-2][0]) <= 0:
                h.pop()
            h.append(p)
        return h
    lo, hi = half(pts), half(reversed(pts))
    return lo[:-1] + hi[:-1]


def load_specs(board):
    """spec index (MPN / match key, upper case) -> spec: the workbench's specs/parts, the board's own specs/ on top"""
    sys.path.insert(0, HERE)
    import verc
    index = {}
    for d in (os.path.join(WB, "specs", "parts"), os.path.join(board, "specs"), os.path.join(board, "specs", "parts")):
        if os.path.isdir(d):
            try:
                index.update(verc.load_specs(d)[1])
            except Exception as e:  # one broken spec must not cost the markers; say so
                print(f"PARTS3D_WARN specs in {os.path.relpath(d, board) if d.startswith(board) else d}: {e}")
    return index, verc


def bom_info(board):
    """ref -> {value, mpn, lcsc, maker, footprint, dnp} from the netlist (circuit_graph.json), else bom_full.csv"""
    out = {}
    g = os.path.join(board, "run", "state", "circuit_graph.json")
    if os.path.exists(g):
        for c in json.load(open(g)).get("components") or []:
            out[c.get("ref", "")] = {"value": c.get("value") or "", "mpn": c.get("mpn") or "", "lcsc": c.get("lcsc") or "",
                                     "maker": c.get("manufacturer") or "", "lib_id": c.get("lib_id") or "",
                                     "dnp": bool(c.get("dnp"))}
    b = os.path.join(board, "run", "out", "bom_full.csv")
    if os.path.exists(b):
        for r in csv.DictReader(open(b, newline="")):
            for ref in (r.get("Designator") or "").split(","):
                ref = ref.strip()
                if ref and ref not in out:
                    out[ref] = {"value": r.get("Value") or "", "mpn": r.get("MPN") or "", "lcsc": r.get("LCSC Part #") or "",
                                "maker": r.get("Manufacturer") or "", "lib_id": "", "dnp": False}
    return out


def jlc_descriptions(codes, offline, budget_s=25.0):
    """LCSC code -> JLC's one-line description, from the parts cache (the gate's stock check fills it) and, unless
    offline, from JLC for the rest - within budget_s; a part JLC does not answer for just has none"""
    sys.path.insert(0, HERE)
    try:
        import parts
    except Exception:
        return {}
    out = {}

    def one(code, ttl):
        hits = [h for h in parts.jlc_search(code, 5, ttl) if h.get("componentCode") == code]
        return hits[0].get("describe") if hits else None
    todo = []
    for c in sorted(set(codes)):
        key = os.path.join(parts.CACHE, hashlib.sha1(f"jlc:{c}:5".encode()).hexdigest() + ".json")
        if os.path.exists(key):
            try:
                d = one(c, 10 * 365 * 86400)
                if d:
                    out[c] = d
                continue
            except Exception:
                pass
        todo.append(c)
    if todo and not offline:
        ex = ThreadPoolExecutor(max_workers=parts.WORKERS)
        futs = {ex.submit(one, c, parts.TTL): c for c in todo}
        done, late = wait(futs, timeout=budget_s)
        for f in done:
            try:
                if f.result():
                    out[futs[f]] = f.result()
            except Exception:
                pass
        if late:
            print(f"PARTS3D_WARN JLC descriptions: {len(late)} lookups still open after {budget_s:.0f} s, left out")
        ex.shutdown(wait=False, cancel_futures=True)
    return out


def pin_names(board, verc, info, spec):
    """pad number -> pin name: the schematic symbol's, else the spec's; a passive's "~" / its number is no name"""
    names = {}
    sym = (info.get("lib_id") or "").split(":")[-1]
    if sym and sym in SYMBOL_PINS.setdefault(board, verc.symbol_pins(board) if verc else {}):
        names.update(SYMBOL_PINS[board][sym])
    if spec:
        for k, v in (spec.get("pins") or {}).items():
            if isinstance(v, dict) and v.get("name") and str(k) not in names:
                names[str(k)] = str(v["name"])
    return {k: v for k, v in names.items() if v and v != "~" and v != k}


SYMBOL_PINS = {}


def surface_box(pads, side, top, bottom, h):
    xs, zs = [q[0] for q in pads], [q[1] for q in pads]
    y0, y1 = (top, top + h) if side == "top" else (bottom - h, bottom)
    return [min(xs) / 1000, y0, min(zs) / 1000, max(xs) / 1000, y1, max(zs) / 1000]


def union(a, b):
    return [min(a[i], b[i]) for i in range(3)] + [max(a[i], b[i]) for i in range(3, 6)]


def build(board, offline=False):
    sys.path.insert(0, HERE)
    import boardq
    pcb = os.path.join(board, "project", "board.kicad_pcb")
    text = open(pcb).read()
    m = re.search(r"\(general\s*\(thickness\s+([\d.]+)\)", text)
    thick = float(m.group(1)) / 1000 if m else 0.0016
    b = boardq.load(pcb)
    gb_path = os.path.join(board, "run", "out", "glb_parts.json")
    gb = json.load(open(gb_path)) if os.path.exists(gb_path) else {"parts": {}, "board": None}
    if gb.get("board"):
        bottom, top = gb["board"][1], gb["board"][4]
    else:
        print("PARTS3D_WARN no run/out/glb_parts.json (tools/export_glb.sh writes it): part heights guessed")
        bottom, top = 0.0, thick
    x0, y0, x1, y1 = boardq.bbox(b)
    index, verc = load_specs(board)
    info = bom_info(board)
    descs = jlc_descriptions([i["lcsc"] for i in info.values() if re.fullmatch(r"C\d+", i.get("lcsc") or "")], offline)

    pads_of = {}
    for p in b["pads"]:
        pads_of.setdefault(p["ref"], []).append(p)
    nets, net_ix = [], {}
    for p in sorted(b["pads"], key=lambda p: (natural(p["ref"]), natural(p["pad"]))):
        n = p["net"]
        if not n or n.startswith("unconnected-"):
            continue
        if n not in net_ix:
            net_ix[n] = len(nets)
            nets.append({"name": n, "refs": [], "pads": 0})
        e = nets[net_ix[n]]
        e["pads"] += 1
        if p["ref"] not in e["refs"]:
            e["refs"].append(p["ref"])

    parts, total_pins, truncated = [], 0, False
    for fp in sorted(b["parts"], key=lambda p: natural(p["ref"])):
        ref = fp["ref"]
        if not ref or ref.startswith("#") or ref == "REF**":
            continue
        inf = info.get(ref, {})
        value = inf.get("value") or fp["value"]
        spec = verc.spec_for({"mpn": inf.get("mpn"), "value": value, "lcsc": inf.get("lcsc"),
                              "lib_id": inf.get("lib_id", "")}, index) if verc else None
        pads = [q for p in pads_of.get(ref, []) for q in p["poly"]] or [(fp["x"], fp["y"])]
        surf = surface_box(pads, fp["side"], top, bottom, 0.00005)
        model = gb["parts"].get(ref)
        box = union(model, surf) if model else surface_box(pads, fp["side"], top, bottom, 0.0003)
        crt = hull(fp.get("courtyard") or [])
        if len(crt) < 3:
            m_ = 0.15
            xs, ys = [q[0] for q in pads], [q[1] for q in pads]
            crt = [(min(xs) - m_, min(ys) - m_), (max(xs) + m_, min(ys) - m_), (max(xs) + m_, max(ys) + m_),
                   (min(xs) - m_, max(ys) + m_)]
        names = pin_names(board, verc, inf, spec)
        pins = []
        for num, net in sorted(fp["pads"].items(), key=lambda kv: natural(kv[0])):
            if total_pins >= MAX_PINS or len(pins) >= 2000:
                truncated = True
                break
            pins.append([num, names.get(num, ""), net_ix.get(net, -1)])
            total_pins += 1
        e = {"ref": ref, "value": value, "mpn": inf.get("mpn", ""), "lcsc": inf.get("lcsc", ""),
             "maker": inf.get("maker", ""), "footprint": fp["footprint"].split(":")[-1],
             "kind": kind_of(ref, spec, fp["footprint"]), "side": fp["side"], "x": round(fp["x"], 3),
             "y": round(fp["y"], 3), "box": [round(v, 6) for v in box],
             "crt": [[round(x / 1000, 6), round(y / 1000, 6)] for x, y in crt], "pins": pins}
        if spec and spec.get("package"):
            e["package"] = str(spec["package"])
        if inf.get("dnp"):
            e["dnp"] = True
        if descs.get(inf.get("lcsc", "")):
            d = " ".join(str(descs[inf["lcsc"]]).split())
            e["desc"] = d if len(d) <= 200 else d[:200].rsplit(" ", 1)[0] + " …"
        e["_spec"] = spec
        parts.append(e)

    by_ref = {p["ref"]: p for p in parts}
    ann_path = os.path.join(board, "run", "annotations.yaml")
    if os.path.exists(ann_path):
        import yaml
        import annotations as A
        ann = A.check_schema(yaml.safe_load(open(ann_path)))
        groups = [{"name": a["name"], "what": a["what"], "refs": refs, "side": side, "h": a.get("h")}
                  for a, side, refs in A.sides(A.markers(ann), {r: p["side"] for r, p in by_ref.items()}, split=True)]
        source = "annotations"
    else:
        groups = generated_groups(parts, nets)
        source = "generated"
    for i, g in enumerate(groups):
        bx = [by_ref[r]["box"] for r in g["refs"]]
        x = sum((q[0] + q[3]) / 2 for q in bx) / len(bx)
        z = sum((q[2] + q[5]) / 2 for q in bx) / len(bx)
        h = g.pop("h", None)
        if g["side"] == "top":
            y = top + h / 1000 if h is not None else max(q[4] for q in bx) + LIFT
        else:
            y = bottom - h / 1000 if h is not None else min(q[1] for q in bx) - LIFT
        g["anchor"] = [round(x, 6), round(y, 6), round(z, 6)]
        for r in g["refs"]:
            by_ref[r].setdefault("g", i)
    for p in parts:
        p.pop("_spec", None)
    out = {"version": VERSION, "units": "m",
           "board": {"thickness": round(thick, 6), "top": round(top, 6), "bottom": round(bottom, 6),
                     "bbox": [round(v / 1000, 6) for v in (x0, y0, x1, y1)],
                     "sha256": hashlib.sha256(text.encode()).hexdigest()},
           "source": source, "groups": groups, "parts": parts, "nets": nets}
    if truncated:
        out["truncated"] = True
    return out


# ---------------------------------------------------------------- markers without run/annotations.yaml
def generated_groups(parts, nets):
    """the parts a newcomer asks about first, each a marker (ICs biggest first, connectors, crystals, buttons), LEDs of
    one side as one; at most MAX_GENERATED. Names and sentences from the part's kind, value, MPN and its nets."""
    def area(p):
        b = p["box"]
        return (b[3] - b[0]) * (b[5] - b[2])

    def signal_nets(p, n=4):
        out = []
        for _, _, ni in p["pins"]:
            if ni >= 0 and not POWER.match(nets[ni]["name"]) and len(nets[ni]["refs"]) <= 12:
                nm = nets[ni]["name"].lstrip("/")
                if nm not in out and not nm.startswith("Net-("):
                    out.append(nm)
        return out[:n]

    def named(p, pin_re):
        for _, nm, ni in p["pins"]:
            if ni >= 0 and re.fullmatch(pin_re, nm or "", re.I):
                return nets[ni]["name"].lstrip("/")
        return None
    live = [p for p in parts if not p.get("dnp") or p["kind"] == "Connector"]
    groups = []
    ics = sorted((p for p in live if p["kind"] in ("IC", "Linear regulator", "Step-down converter",
                                                   "Step-up converter", "Oscillator")), key=lambda p: -area(p))
    for p in ics:
        mpn = p["mpn"] or p["value"]
        pkg = p.get("package") or p["footprint"].split("_")[0]
        if p["kind"] in ("Linear regulator", "Step-down converter", "Step-up converter"):
            vin, vout = named(p, r"V?IN|VIN\d?|PVIN"), named(p, r"V?OUT|VOUT\d?")
            name = {"Linear regulator": "Voltage regulator"}.get(p["kind"], p["kind"])
            what = f"{p['kind']} {mpn} ({pkg})" + (f": makes {vout} from {vin}." if vin and vout else
                                                 f", powered from {vin}." if vin else ".")
        elif p["kind"] == "Oscillator":
            name, what = "Oscillator", f"Clock source {mpn} ({pkg})."
        else:
            sig = signal_nets(p)
            name = mpn[:60]
            what = f"Chip {mpn} ({pkg})." + (f" Its signals include {', '.join(sig)}." if sig else "")
        groups.append({"name": name, "what": what, "refs": [p["ref"]], "side": p["side"], "_pri": 0, "_a": area(p)})
    conns = [p for p in live if p["kind"] == "Connector"]
    by_fp = {}
    for p in conns:
        by_fp.setdefault((p["footprint"], p["side"]), []).append(p)
    for (fpn, side), ps in by_fp.items():
        lab = connector_label(fpn, ps[0]["value"])
        if len(ps) > 2:
            vals = ", ".join(p["value"] for p in ps if p["value"])
            groups.append({"name": lab + "s", "what": f"{len(ps)} {lab.lower()}s" + (f": {vals}." if vals else "."),
                           "refs": [p["ref"] for p in ps], "side": side, "_pri": 1, "_a": sum(map(area, ps))})
            continue
        for p in ps:
            sig = signal_nets(p, 5)
            what = f"{lab}" + (f" ({p['value']})" if p["value"] and p["value"].lower() not in lab.lower() else "") + \
                (f" for {', '.join(sig)}." if sig else ".")
            groups.append({"name": lab, "what": what, "refs": [p["ref"]], "side": side, "_pri": 1, "_a": area(p)})
    for p in live:
        if p["kind"] == "Crystal":
            users = sorted({r for _, _, ni in p["pins"] if ni >= 0 for r in nets[ni]["refs"]
                            if r != p["ref"] and r[:1] == "U"}, key=natural)
            groups.append({"name": f"Crystal {p['value']}"[:60], "what": f"Clock crystal ({p['value']})" +
                           (f" for {', '.join(users)}." if users else "."), "refs": [p["ref"]], "side": p["side"],
                           "_pri": 2, "_a": area(p)})
        elif p["kind"] in ("Switch", "Button"):
            button = p["kind"] == "Button" or re.search(r"push|tact|button", p["footprint"], re.I)
            groups.append({"name": "Button" if button else "Switch", "what": ("Push button" if button else "Switch") +
                           (f" ({p['value']})." if p["value"] else "."), "refs": [p["ref"]], "side": p["side"],
                           "_pri": 3, "_a": area(p)})
    for side in ("top", "bottom"):
        leds = [p for p in live if p["kind"] == "LED" and p["side"] == side]
        if leds:
            vals = sorted({p["value"] for p in leds if p["value"]})
            groups.append({"name": "LEDs" if len(leds) > 1 else "LED", "what": "Indicator light" +
                           ("s" if len(leds) > 1 else "") + (f" ({', '.join(vals)})." if vals else "."),
                           "refs": [p["ref"] for p in leds], "side": side, "_pri": 4, "_a": 0})
    groups.sort(key=lambda g: (g["_pri"], -g["_a"]))
    groups = groups[:MAX_GENERATED]
    for g in groups:
        g.pop("_pri"), g.pop("_a")
        g["name"] = g["name"][:60]
        g["what"] = g["what"][:400]
    return groups


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "bounds":
        if len(sys.argv) != 4:
            sys.exit("usage: parts3d.py bounds <kicad.glb> <out.json>")
        d = glb_boxes(sys.argv[2])
        tmp = sys.argv[3] + ".tmp"
        with open(tmp, "w") as f:
            json.dump(d, f, separators=(",", ":"))
        os.replace(tmp, sys.argv[3])
        print(f"PARTS3D_BOUNDS {len(d['parts'])} parts")
        return
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--offline", action="store_true", help="JLC descriptions from the parts cache only")
    ap.add_argument("-o", "--out", help="default: <board>/run/out/parts3d.json")
    a = ap.parse_args()
    board = os.path.abspath(a.board)
    try:
        d = build(board, a.offline)
    except Exception as e:  # noqa: BLE001 - one line for the release log, the reason in it
        print(f"PARTS3D_FAIL {type(e).__name__}: {e}")
        sys.exit(1)
    out = a.out or os.path.join(board, "run", "out", "parts3d.json")
    tmp = out + ".tmp"
    with open(tmp, "w") as f:
        json.dump(d, f, separators=(",", ":"), ensure_ascii=False)
    os.replace(tmp, out)
    note = "" if d["source"] == "annotations" else \
        " - no run/annotations.yaml: the markers were generated from the parts; write it (agent rules, release-board)"
    print(f"PARTS3D_OK {len(d['groups'])} markers ({d['source']}), {len(d['parts'])} parts, {len(d['nets'])} nets, "
          f"{os.path.getsize(out) // 1024} KB -> {os.path.relpath(out, board)}{note}")


if __name__ == "__main__":
    main()
