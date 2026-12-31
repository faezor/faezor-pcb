#!/usr/bin/env python3
"""Generate KiCad symbols from pin lists (no hand drawing, no stock-library lookup).

A part is a dict:
  {"name": "PART123", "ref": "U", "footprint": "lib:fp", "description": "...",
   "units": [{"name": "POWER", "left": [pin, ...], "right": [pin, ...]}, ...]}
  pin = {"num": "A1", "name": "VSS", "type": "power_in"}      (type: KiCad electrical type)
Optional: a unit's "top" / "bottom" pin lists; the part's "kind" (resistor, capacitor, capacitor_pol, inductor,
ferrite, fuse, led, diode, schottky, zener, tvs, crystal, button, jumper, thermistor, testpoint, hole, nmos, pmos,
ic) - else it is found from the part's name, reference prefix and pins.

Drawn the way a person draws them with KiCad's own library:
  * two-terminal parts (R, C, L, ferrite, fuse, LED, diode, crystal, button, jumper) get their usual graphic, drawn
    vertically like KiCad's Device library (pin 1 / the anode / + at the top); schgen turns them as the circuit
    needs. MOSFETs (3 pins G, D, S) get a transistor graphic, test points and mounting holes theirs.
  * ICs: supply inputs (power_in) on the top edge, ground pins on the bottom edge (unless the unit has more than a
    few distinct ones - a pure power unit keeps them on its sides - or the part is a regulator: VIN stays on the
    left, VOUT on the right). Connectors keep their pin order.
  * a unit taller than MAX_ROWS pin rows is split into several units, "<name> (1/2)", ...
Pins with the same name on the same side of a unit are stacked on one position (e.g. 258 VSS balls become one
visible pin), so one connection on that point connects all of them. schgen.py places the units and uses layout()
for pin points. library() also writes schgen's power symbols (PWR_SUPPLY, PWR_GND, PWR_FLAG).
"""
import math
import re

P = 2.54  # pin pitch and grid
MAX_ROWS = 50  # pin rows per side of one unit (after stacking); taller units are split (an A4 sheet holds ~60)
MAX_TOP = 8  # distinct supply pins moved to the top edge (more: the unit keeps them on its sides)
MAX_BOTTOM = 6
NAME_OFFSET = 1.016
POWER_SYMBOLS = ("PWR_SUPPLY", "PWR_GND", "PWR_GND_SIDE", "PWR_FLAG")

GND_NAME = re.compile(r"^((A|D|P|S|C)?GND|VSS|GND|VEE|0V)([\w/+-]*)$|^(E?PAD|EP|TAB|SH|SHIELD)\d*$|^V-$", re.I)
TWO = ("resistor", "capacitor", "capacitor_pol", "inductor", "ferrite", "fuse", "led", "diode", "schottky", "zener",
       "tvs", "crystal", "button", "jumper", "thermistor", "two")
POLAR = ("led", "diode", "schottky", "zener")


# ---------------------------------------------------------------- text extents (KiCad 10's stroke font, measured)
def _cw(ch):
    if ch in "iIl1.,:;!|'` ":
        return 0.48
    if ch in "MWmw@%":
        return 1.12
    if ch.islower():
        return 0.78
    return 0.93


def text_width(s, size=1.27):
    """approx width in mm of a KiCad text (newstroke font, measured against kicad-cli SVG; 0-5 % high)"""
    return sum(_cw(c) for c in str(s)) * size + 0.15 * size


def _w(s):
    return text_width(s)


# ---------------------------------------------------------------- what a part is
def kind_of(part):
    """the drawing kind of a part (see the module doc)"""
    if part.get("kind"):
        return part["kind"]
    if len(part["units"]) != 1:
        return "ic"
    u = part["units"][0]
    pins = [p for s in ("left", "top", "right", "bottom") for p in u.get(s, [])]
    nums = {p["num"] for p in pins}
    names = {str(p["name"]).upper() for p in pins}
    name, ref = str(part["name"]), str(part.get("ref", "")).upper()
    nl = name.lower()
    if ref in ("H", "MH") or re.match(r"mounting_?hole", nl):
        return "hole" if len(nums) <= 1 else "ic"
    if len(nums) == 0:
        return "ic"
    if len(nums) == 1:
        return "testpoint" if ref == "TP" or re.match(r"(tp|test_?point)", nl) else "ic"
    if len(nums) == 3 and names <= {"G", "D", "S", "GATE", "DRAIN", "SOURCE"} and len(names) == 3 and \
            (ref.startswith("Q") or re.search(r"mos|fet", nl)):
        return "pmos" if re.search(r"pmos|p-?ch|p_?fet", nl) else "nmos"
    if len(nums) != 2:
        return "ic"
    if ref in ("J", "P", "CN", "X", "XS", "U", "IC") and not (ref == "X" and re.search(r"crystal|xtal", nl)):
        return "ic"
    by_name = [(r"^(r|r_small|r_us|res(istor)?)(_.*)?$", "resistor"), (r"^(ntc|ptc_th|thermistor)", "thermistor"),
               (r"^(cp|c_pol|cpol|c_polarized|cp_.*|c_elec.*)$", "capacitor_pol"), (r"^(c|c_small|cap(acitor)?)(_.*)?$", "capacitor"),
               (r"^(fb|ferrite.*|l_ferrite.*|bead.*)$", "ferrite"), (r"^(l|l_small|inductor)(_.*)?$", "inductor"),
               (r"^(fuse|f|polyfuse.*|ptc)(_.*)?$", "fuse"), (r"^led", "led"), (r"tvs", "tvs"), (r"zener", "zener"),
               (r"schottky", "schottky"), (r"^(d|diode)(_.*)?$", "diode"), (r"^(crystal|xtal)", "crystal"),
               (r"^(sw_push|sw|button|tact)", "button"), (r"^(solderjumper|jumper|jp)", "jumper")]
    for rx, k in by_name:
        if re.search(rx, nl):
            return k
    by_ref = {"R": "resistor", "RN": "resistor", "C": "capacitor", "L": "inductor", "FB": "ferrite", "F": "fuse",
              "LED": "led", "Y": "crystal", "X": "crystal", "SW": "button", "S": "button", "JP": "jumper",
              "NTC": "thermistor", "TH": "thermistor", "RT": "thermistor"}
    if ref in by_ref:
        return by_ref[ref]
    if ref == "D":
        return "led" if "led" in nl else "diode"
    return "two"


def _two_order(part, kind):
    """(top pin, bottom pin) of a two-terminal part: the anode / + / first listed pin on top"""
    u = part["units"][0]
    seen, pins = set(), []
    for s in ("left", "top", "right", "bottom"):
        for p in u.get(s, []):
            if p["num"] not in seen:
                seen.add(p["num"])
                pins.append(p)
    a, b = pins[0], pins[1]
    nm = lambda p: str(p["name"]).upper()  # noqa: E731
    if kind in POLAR:
        an, ca = ("A", "ANODE", "+", "AN"), ("K", "C", "CATHODE", "-", "KA")
        if nm(b) in an or nm(a) in ca:
            a, b = b, a
        elif nm(a) not in an and nm(b) not in ca and a["num"] == "1" and b["num"] == "2":
            a, b = b, a  # KiCad / JEDEC: pin 1 is the cathode
    elif kind == "capacitor_pol":
        if nm(b) in ("+", "P", "1") and nm(a) not in ("+",):
            a, b = b, a
    return a, b


# ---------------------------------------------------------------- pin layout
def _sides(part, u):
    """{side: [pin, ...]} with supply pins moved to the top and ground pins to the bottom where that helps"""
    sides = {s: list(u.get(s, [])) for s in ("left", "right", "top", "bottom")}
    if u.get("top") or u.get("bottom") or kind_of(part) != "ic":
        return sides
    if str(part.get("ref", "U")).upper()[:1] in ("J", "P") or str(part.get("ref", "")).upper() in ("CN", "X", "XS"):
        return sides
    pins = sides["left"] + sides["right"]
    if not pins:
        return sides
    gnd = [p for p in pins if p.get("type") in ("power_in", "passive") and GND_NAME.match(str(p["name"]))]
    has_out = any(p.get("type") == "power_out" for p in pins)
    sup = [] if has_out else [p for p in pins if p.get("type") == "power_in" and p not in gnd]
    moved = gnd + sup
    if not moved or len(moved) == len(pins):
        return sides
    key = lambda p: (p["name"], "left" if p in sides["left"] else "right")  # noqa: E731 - stacking as before
    if len({key(p) for p in sup}) > MAX_TOP or len({key(p) for p in gnd}) > MAX_BOTTOM:
        return sides
    ids = {id(p) for p in moved}
    return {"left": [p for p in sides["left"] if id(p) not in ids], "right": [p for p in sides["right"] if id(p) not in ids],
            "top": sup, "bottom": gnd}


def _stack_names(pins, side_of):
    """distinct stacking keys in order: same name from the same original side share one position"""
    out = []
    for p in pins:
        k = (p["name"], side_of.get(id(p), ""))
        if k not in out:
            out.append(k)
    return out


def _split(sides, side_of):
    """[sides, ...]: one per unit after splitting rows over MAX_ROWS"""
    rows = {s: _stack_names(sides[s], side_of) for s in ("left", "right")}
    n = max(len(rows["left"]), len(rows["right"]))
    if n <= MAX_ROWS:
        return [sides]
    k = math.ceil(n / MAX_ROWS)
    per = math.ceil(n / k)
    out = []
    for i in range(k):
        part = {"top": sides["top"] if i == 0 else [], "bottom": sides["bottom"] if i == 0 else []}
        for s in ("left", "right"):
            keep = set(rows[s][i * per:(i + 1) * per])
            part[s] = [p for p in sides[s] if (p["name"], side_of.get(id(p), "")) in keep]
        out.append(part)
    return out


def _ic_unit(name, sides, side_of):
    rows = {s: _stack_names(sides[s], side_of) for s in sides}
    n = max(len(rows["left"]), len(rows["right"]), 1)
    nt, nb = len(rows["top"]), len(rows["bottom"])
    wl = max([_w(k[0]) for k in rows["left"]] + [0])
    wr = max([_w(k[0]) for k in rows["right"]] + [0])
    ht = max([_w(k[0]) for k in rows["top"]] + [0])
    hb = max([_w(k[0]) for k in rows["bottom"]] + [0])
    half = math.ceil((wl + wr + 2 * NAME_OFFSET + 2.54) / 2 / P) * P
    half = max(half, 3 * P, math.ceil(((max(nt, nb) - 1) * 2 * P + 2 * P) / 2 / P) * P)
    # side rows start below the top pins' (vertical) names, end above the bottom pins' names
    dt = math.ceil((ht + NAME_OFFSET + 1.0) / P) * P if nt else P
    db = math.ceil((hb + NAME_OFFSET + 1.0) / P) * P if nb else P
    first = math.ceil(n / 2) * P
    y0 = first + dt - P / 2  # box top edge
    y1 = first - (n - 1) * P - db + P / 2
    box = (-half, y0, half, y1)
    pts = []
    for side, x, rot in (("left", -half - P, 0), ("right", half + P, 180)):
        ypos = {k: first - i * P for i, k in enumerate(rows[side])}
        for p in sides[side]:
            pts.append((p["num"], p["name"], p.get("type", "passive"), x, ypos[(p["name"], side_of.get(id(p), ""))], rot))
    for side, y, rot in (("top", y0 + P, 270), ("bottom", y1 - P, 90)):
        m = len(rows[side])
        xpos = {k: (i - (m - 1) / 2) * 2 * P for i, k in enumerate(rows[side])}
        for p in sides[side]:
            pts.append((p["num"], p["name"], p.get("type", "passive"), xpos[(p["name"], side_of.get(id(p), ""))], y, rot))
    return {"name": name, "box": box, "pins": pts, "kind": "ic"}


TWO_BODY = {  # half height of the body (pins run from +-3.81 to it)
    "resistor": 2.54, "thermistor": 2.54, "capacitor": 0.762, "capacitor_pol": 1.016, "inductor": 2.54,
    "ferrite": 2.54, "fuse": 2.54, "led": 0.635, "diode": 0.635, "schottky": 0.635, "zener": 0.635, "tvs": 1.27,
    "crystal": 1.27, "button": 1.27, "jumper": 1.27, "two": 2.54}
TWO_HALFW = {"resistor": 1.016, "thermistor": 1.778, "capacitor": 2.032, "capacitor_pol": 2.032, "inductor": 1.016,
             "ferrite": 1.778, "fuse": 0.762, "led": 2.794, "diode": 1.27, "schottky": 1.27, "zener": 1.27,
             "tvs": 1.27, "crystal": 1.778, "button": 2.54, "jumper": 1.27, "two": 2.032}


def layout(part):
    """Per unit: box (x0,y0,x1,y1) and pin points [(num, name, type, x, y, rot)] in symbol coordinates (Y up), plus
    kind. The point is the pin's connection end; rot 0 = the pin sits on the left side (points right), 180 = on the
    right side, 270 = on the top edge (points down), 90 = on the bottom edge. box is the body (graphic) outline."""
    kind = kind_of(part)
    if kind in TWO:
        a, b = _two_order(part, kind)
        h, w = TWO_BODY[kind], TWO_HALFW[kind]
        return [{"name": part["units"][0]["name"], "box": (-w, h, w, -h), "kind": kind,
                 "pins": [(a["num"], a["name"], a.get("type", "passive"), 0, 3.81, 270),
                          (b["num"], b["name"], b.get("type", "passive"), 0, -3.81, 90)]}]
    if kind in ("nmos", "pmos"):
        u = part["units"][0]
        by = {}
        for s in ("left", "top", "right", "bottom"):
            for p in u.get(s, []):
                by.setdefault(str(p["name"]).upper()[:1], p)
        g, d, s_ = by["G"], by["D"], by["S"]
        return [{"name": u["name"], "box": (-1.778, 2.54, 2.54, -2.54), "kind": kind,
                 "pins": [(g["num"], g["name"], g.get("type", "passive"), -5.08, 0, 0),
                          (d["num"], d["name"], d.get("type", "passive"), 2.54, 5.08, 270),
                          (s_["num"], s_["name"], s_.get("type", "passive"), 2.54, -5.08, 90)]}]
    if kind == "testpoint":
        p = [q for s in ("left", "top", "right", "bottom") for q in part["units"][0].get(s, [])][0]
        return [{"name": part["units"][0]["name"], "box": (-0.762, 3.81, 0.762, 2.286), "kind": kind,
                 "pins": [(p["num"], p["name"], p.get("type", "passive"), 0, 0, 90)]}]
    if kind == "hole":
        ps = [q for s in ("left", "top", "right", "bottom") for q in part["units"][0].get(s, [])]
        pins = [(ps[0]["num"], ps[0]["name"], ps[0].get("type", "passive"), 0, -3.81, 90)] if ps else []
        return [{"name": part["units"][0]["name"], "box": (-2.032, 2.032, 2.032, -2.032), "kind": kind, "pins": pins}]
    out = []
    for u in part["units"]:
        sides = _sides(part, u)
        side_of = {}
        for s in ("left", "right", "top", "bottom"):
            for p in u.get(s, []):
                side_of[id(p)] = s
        parts = _split(sides, side_of)
        for i, sd in enumerate(parts, 1):
            nm = u["name"] if len(parts) == 1 else f'{u["name"]} ({i}/{len(parts)})'
            out.append(_ic_unit(nm, sd, side_of))
    return out


# ---------------------------------------------------------------- KiCad s-expressions
def _f(v):
    return f"{v:.3f}".rstrip("0").rstrip(".")


def _prop(key, val, x, y, hide=False, justify=None):
    h = " (hide yes)" if hide else ""
    j = f" (justify {justify})" if justify else ""
    return (f'\t\t(property "{key}" "{val}"\n\t\t\t(at {_f(x)} {_f(y)} 0)\n'
            f'\t\t\t(effects (font (size 1.27 1.27)){j}{h})\n\t\t)\n')


def _pl(pts, width=0.254, fill="none"):
    xy = " ".join(f"(xy {_f(x)} {_f(y)})" for x, y in pts)
    return f'\t\t\t(polyline (pts {xy}) (stroke (width {_f(width)}) (type default)) (fill (type {fill})))\n'


def _rect(x0, y0, x1, y1, width=0.254, fill="none"):
    return (f'\t\t\t(rectangle (start {_f(x0)} {_f(y0)}) (end {_f(x1)} {_f(y1)})\n'
            f'\t\t\t\t(stroke (width {_f(width)}) (type default)) (fill (type {fill})))\n')


def _arc(s, m, e, width=0.254):
    return (f'\t\t\t(arc (start {_f(s[0])} {_f(s[1])}) (mid {_f(m[0])} {_f(m[1])}) (end {_f(e[0])} {_f(e[1])})\n'
            f'\t\t\t\t(stroke (width {_f(width)}) (type default)) (fill (type none)))\n')


def _circle(x, y, r, width=0.254, fill="none"):
    return (f'\t\t\t(circle (center {_f(x)} {_f(y)}) (radius {_f(r)})\n'
            f'\t\t\t\t(stroke (width {_f(width)}) (type default)) (fill (type {fill})))\n')


def _graphic(kind, box):
    """the body of a two-terminal / small part, vertical, pins at (0, +-3.81)"""
    x0, h, x1, _ = box
    g = []
    if kind in ("resistor", "two"):
        g.append(_rect(x0, h, x1, -h))
    elif kind == "thermistor":
        g.append(_rect(-1.016, h, 1.016, -h))
        g.append(_pl([(-1.778, -2.032), (1.778, 2.032), (1.778, 2.794)]))
    elif kind == "capacitor":
        g.append(_pl([(-2.032, 0.762), (2.032, 0.762)], 0.508))
        g.append(_pl([(-2.032, -0.762), (2.032, -0.762)], 0.508))
    elif kind == "capacitor_pol":
        g.append(_rect(-2.032, 1.016, 2.032, 0.508))
        g.append(_rect(-2.032, -0.508, 2.032, -1.016, fill="outline"))
        g.append(_pl([(-1.778, 2.286), (-0.762, 2.286)]))
        g.append(_pl([(-1.27, 2.794), (-1.27, 1.778)]))
    elif kind == "inductor":
        for i in range(4):
            y = 2.54 - i * 1.27
            g.append(_arc((0, y), (0.635, y - 0.635), (0, y - 1.27)))
    elif kind == "ferrite":
        g.append(_pl([(-0.254, -2.286), (-1.778, -0.762), (0.254, 2.286), (1.778, 0.762), (-0.254, -2.286)]))
        g.append(_pl([(0, 2.54), (0, 1.524)]))
        g.append(_pl([(0, -2.54), (0, -1.524)]))
    elif kind == "fuse":
        g.append(_rect(-0.762, h, 0.762, -h))
        g.append(_pl([(0, h), (0, -h)]))
    elif kind in ("led", "diode", "schottky", "zener"):
        g.append(_pl([(-1.27, 0.635), (1.27, 0.635), (0, -0.635), (-1.27, 0.635)], fill="none"))
        if kind == "zener":
            g.append(_pl([(-1.778, -1.016), (-1.27, -0.635), (1.27, -0.635), (1.778, -0.254)]))
        elif kind == "schottky":
            g.append(_pl([(-1.778, -0.127), (-1.778, -0.635), (1.27, -0.635), (1.27, -1.143), (1.778, -1.143)]))
        else:
            g.append(_pl([(-1.27, -0.635), (1.27, -0.635)]))
        if kind == "led":
            for dy in (0.508, -0.762):
                g.append(_pl([(1.524, dy), (2.54, dy + 1.016)]))
                g.append(_pl([(2.54, dy + 1.016), (1.778, dy + 1.016), (2.54, dy + 1.016), (2.54, dy + 0.254)]))
    elif kind == "tvs":
        g.append(_pl([(-1.27, 1.27), (1.27, 1.27), (0, 0), (-1.27, 1.27)]))
        g.append(_pl([(-1.27, -1.27), (1.27, -1.27), (0, 0), (-1.27, -1.27)]))
        g.append(_pl([(-1.778, 0.508), (-1.27, 0), (1.27, 0), (1.778, -0.508)]))
    elif kind == "crystal":
        g.append(_rect(-1.016, 0.635, 1.016, -0.635))
        g.append(_pl([(-1.778, 1.27), (1.778, 1.27)]))
        g.append(_pl([(-1.778, -1.27), (1.778, -1.27)]))
    elif kind == "button":
        g.append(_circle(0, 1.778, 0.508))
        g.append(_circle(0, -1.778, 0.508))
        g.append(_pl([(-0.762, 2.286), (-0.762, -2.286)]))
        g.append(_pl([(-0.762, 0), (-2.286, 0)]))
        g.append(_pl([(-2.286, 0.762), (-2.286, -0.762)]))
    elif kind == "jumper":
        g.append(_arc((0.889, 0.254), (0, 1.143), (-0.889, 0.254)))
        g.append(_pl([(-0.889, 0.254), (0.889, 0.254)]))
        g.append(_arc((-0.889, -0.254), (0, -1.143), (0.889, -0.254)))
        g.append(_pl([(-0.889, -0.254), (0.889, -0.254)]))
    elif kind in ("nmos", "pmos"):
        g.append(_pl([(-1.778, 1.778), (-1.778, -1.778)]))  # gate plate
        for y in (1.778, 0, -1.778):
            g.append(_pl([(-1.016, y + 0.635), (-1.016, y - 0.635)]))  # channel segments
        g.append(_pl([(-1.016, 1.778), (2.54, 1.778), (2.54, 2.54)]))
        g.append(_pl([(-1.016, -1.778), (2.54, -1.778), (2.54, -2.54)]))
        g.append(_pl([(-1.016, 0), (2.54, 0), (2.54, -1.778)]))
        if kind == "nmos":
            g.append(_pl([(-0.889, 0), (0.127, 0.508), (0.127, -0.508), (-0.889, 0)], fill="outline"))
        else:
            g.append(_pl([(0.254, 0), (-0.762, 0.508), (-0.762, -0.508), (0.254, 0)], fill="outline"))
        g.append(_circle(0.508, 0, 2.794))
    elif kind == "testpoint":
        g.append(_circle(0, 3.048, 0.762))
    elif kind == "hole":
        g.append(_circle(0, 0, 2.032))
        g.append(_circle(0, 0, 1.016))
    return "".join(g)


def symbol(part, lib=None):
    """One (symbol ...) s-expression. lib given -> name is "lib:name" (for lib_symbols in a .kicad_sch)."""
    name = part["name"]
    full = f"{lib}:{name}" if lib else name
    lay = layout(part)
    kind = lay[0]["kind"]
    simple = kind != "ic"
    top = max(u["box"][1] for u in lay)
    hide_names = simple or all(re.fullmatch(r"\d+|~", str(p[1])) for u in lay for p in u["pins"])
    pn = '\t\t(pin_names (offset 0) (hide yes))\n' if hide_names else '\t\t(pin_names (offset 1.016))\n'
    pnum = '\t\t(pin_numbers (hide yes))\n' if simple else ""
    s = [f'\t(symbol "{full}"\n{pnum}{pn}\t\t(exclude_from_sim no)\n\t\t(in_bom yes)\n\t\t(on_board yes)\n']
    if simple:
        s.append(_prop("Reference", part.get("ref", "U"), 3.048, 1.27, justify="left"))
        s.append(_prop("Value", name, 3.048, -1.27, justify="left"))
    else:
        s.append(_prop("Reference", part.get("ref", "U"), 0, top + 2.5))
        s.append(_prop("Value", name, 0, top + 5))
    s.append(_prop("Footprint", part.get("footprint", ""), 0, 0, hide=True))
    s.append(_prop("Datasheet", part.get("datasheet", ""), 0, 0, hide=True))
    s.append(_prop("Description", part.get("description", ""), 0, 0, hide=True))
    for i, u in enumerate(lay, 1):
        x0, y0, x1, y1 = u["box"]
        s.append(f'\t\t(symbol "{name}_{i}_1"\n')
        if simple:
            s.append(_graphic(kind, u["box"]))
        else:
            s.append(_rect(x0, y0, x1, y1, fill="background"))
            if len(lay) > 1:
                s.append(f'\t\t\t(text "{u["name"]}" (at {_f(x0 + 0.6)} {_f(y1 - 1.5)} 0) (effects (font (size 1.27 1.27)) '
                         f'(justify left)))\n')
        # Stacked duplicates stay visible (drawn on top of each other): KiCad turns HIDDEN power_in pins into
        # implicit global nets named after the pin, which would merge e.g. every part's "VSS" regardless of labels.
        for num, pname, typ, x, y, rot in u["pins"]:
            if simple:
                ln = (abs(y) - (TWO_BODY.get(kind, 2.54) if kind in TWO else 0)) if rot in (90, 270) else P
                if kind in ("nmos", "pmos"):
                    ln = 2.54 if rot in (90, 270) else 3.302
                elif kind == "testpoint":
                    ln = 2.286
                elif kind == "hole":
                    ln = 1.778
            else:
                ln = P
            s.append(f'\t\t\t(pin {typ} line (at {_f(x)} {_f(y)} {rot}) (length {_f(ln)})\n'
                     f'\t\t\t\t(name "{pname}" (effects (font (size 1.27 1.27))))\n'
                     f'\t\t\t\t(number "{num}" (effects (font (size 1.27 1.27))))\n\t\t\t)\n')
        s.append("\t\t)\n")
    s.append("\t)\n")
    return "".join(s)


def power_symbol(name, lib=None):
    """schgen's helper symbols: PWR_SUPPLY (arrow up), PWR_GND (ground), PWR_FLAG. The net is the instance's Value
    (KiCad 7+), so one supply symbol serves every rail."""
    full = f"{lib}:{name}" if lib else name
    head = (f'\t(symbol "{full}"\n\t\t(power)\n\t\t(pin_numbers (hide yes))\n\t\t(pin_names (offset 0) (hide yes))\n'
            f'\t\t(exclude_from_sim no)\n\t\t(in_bom yes)\n\t\t(on_board yes)\n')
    if name == "PWR_SUPPLY":
        body = (_prop("Reference", "#PWR", 0, -3.81, hide=True) + _prop("Value", "VCC", 0, 3.81) +
                _prop("Footprint", "", 0, 0, hide=True) + _prop("Datasheet", "", 0, 0, hide=True) +
                _prop("Description", "supply rail (the net is the Value)", 0, 0, hide=True) +
                f'\t\t(symbol "{name}_0_1"\n' + _pl([(0, 0), (0, 2.54)]) +
                _pl([(-0.762, 1.27), (0, 2.54), (0.762, 1.27)]) + "\t\t)\n" +
                f'\t\t(symbol "{name}_1_1"\n\t\t\t(pin power_in line (at 0 0 90) (length 0) (hide yes)\n'
                '\t\t\t\t(name "~" (effects (font (size 1.27 1.27))))\n\t\t\t\t(number "1" (effects (font (size 1.27 1.27))))\n'
                "\t\t\t)\n\t\t)\n")
    elif name == "PWR_GND":
        body = (_prop("Reference", "#PWR", 0, -6.35, hide=True) + _prop("Value", "GND", 0, -3.81) +
                _prop("Footprint", "", 0, 0, hide=True) + _prop("Datasheet", "", 0, 0, hide=True) +
                _prop("Description", "ground (the net is the Value)", 0, 0, hide=True) +
                f'\t\t(symbol "{name}_0_1"\n' +
                _pl([(0, 0), (0, -1.27), (1.27, -1.27), (0, -2.54), (-1.27, -1.27), (0, -1.27)]) + "\t\t)\n" +
                f'\t\t(symbol "{name}_1_1"\n\t\t\t(pin power_in line (at 0 0 270) (length 0) (hide yes)\n'
                '\t\t\t\t(name "~" (effects (font (size 1.27 1.27))))\n\t\t\t\t(number "1" (effects (font (size 1.27 1.27))))\n'
                "\t\t\t)\n\t\t)\n")
    elif name == "PWR_GND_SIDE":  # a compact (three-bar) ground for pins in a dense row, drawn sideways
        body = (_prop("Reference", "#PWR", 0, -6.35, hide=True) + _prop("Value", "GND", 0, -3.81) +
                _prop("Footprint", "", 0, 0, hide=True) + _prop("Datasheet", "", 0, 0, hide=True) +
                _prop("Description", "ground, compact (the net is the Value)", 0, 0, hide=True) +
                f'\t\t(symbol "{name}_0_1"\n' + _pl([(0, 0), (0, -1.27)]) + _pl([(-0.762, -1.27), (0.762, -1.27)]) +
                _pl([(-0.508, -1.778), (0.508, -1.778)]) + _pl([(-0.254, -2.286), (0.254, -2.286)]) + "\t\t)\n" +
                f'\t\t(symbol "{name}_1_1"\n\t\t\t(pin power_in line (at 0 0 270) (length 0) (hide yes)\n'
                '\t\t\t\t(name "~" (effects (font (size 1.27 1.27))))\n\t\t\t\t(number "1" (effects (font (size 1.27 1.27))))\n'
                "\t\t\t)\n\t\t)\n")
    elif name == "PWR_FLAG":
        body = (_prop("Reference", "#FLG", 0, 1.905, hide=True) + _prop("Value", "PWR_FLAG", 0, 4.445) +
                _prop("Footprint", "", 0, 0, hide=True) + _prop("Datasheet", "", 0, 0, hide=True) +
                _prop("Description", "marks a net as driven (power from a connector) for ERC", 0, 0, hide=True) +
                f'\t\t(symbol "{name}_0_0"\n\t\t\t(pin power_out line (at 0 0 90) (length 0)\n'
                '\t\t\t\t(name "pwr" (effects (font (size 1.27 1.27))))\n\t\t\t\t(number "1" (effects (font (size 1.27 1.27))))\n'
                "\t\t\t)\n\t\t)\n" + f'\t\t(symbol "{name}_0_1"\n' +
                _pl([(0, 0), (0, 1.27), (-1.016, 1.905), (0, 2.54), (1.016, 1.905), (0, 1.27)]) + "\t\t)\n")
    else:
        raise ValueError(name)
    return head + body + "\t)\n"


def library(parts):
    names = {p["name"] for p in parts}
    clash = names & set(POWER_SYMBOLS)
    if clash:
        raise ValueError(f"symgen: part names {sorted(clash)} are reserved for schgen's power symbols")
    body = "".join(symbol(p) for p in parts) + "".join(power_symbol(n) for n in POWER_SYMBOLS)
    return f'(kicad_symbol_lib\n\t(version 20241209)\n\t(generator "pcb-workbench-symgen")\n\t(generator_version "9.0")\n{body})\n'


def two_pin(name, ref, n1="1", n2="2", t="passive"):
    """Small 2-pin parts (R, C, L, FB): one unit, pin 1 left (drawn on top), pin 2 right (drawn at the bottom)."""
    return {"name": name, "ref": ref,
            "units": [{"name": name, "left": [{"num": n1, "name": n1, "type": t}],
                       "right": [{"num": n2, "name": n2, "type": t}]}]}
