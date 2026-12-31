#!/usr/bin/env python3
"""Minimal RS-274X reader for reference-design reuse (Allegro/Altium/KiCad output).

  g = parse("L3_INT_1.art")  ->  {"draws": [(x1, y1, x2, y2, width)], "arcs": [...],
                                  "flashes": [(x, y, aperture)], "regions": [[(x, y), ...]]}
Coordinates in mm, Gerber orientation (Y up). Apertures: {"shape": "C"|"R"|"O"|"P"|"M", "d": [...] mm}.
Supported: %FS/%MO, %AD (C, R, O, P; macros "M" with outline primitives expanded to "polys"), G01/G02/G03 (arcs are
approximated by chords), G36/G37 regions, D01/D02/D03, G74/G75. Enough for copper/mask/paste
layers of the boards we reuse; anything unknown is ignored, not guessed.
"""
import math, re


def parse(path):
    t = open(path, errors="replace").read()
    fs = re.search(r"%FS[LT]?[AI]?X(\d)(\d)Y(\d)(\d)\*", t)
    xi, xd = (int(fs.group(1)), int(fs.group(2))) if fs else (2, 5)
    unit = 1.0 if re.search(r"MOMM\*", t) else 25.4  # Gerber default and Allegro: inch
    lz = "%FSL" in t or "%FSLA" in t or not re.search(r"%FST", t)  # leading zeros omitted (default)
    macros = {}
    for m in re.finditer(r"%AM([A-Za-z_][A-Za-z0-9_.$]*)\*(.*?)%", t, re.S):
        polys = []
        for prim in m.group(2).replace("\n", "").split("*"):
            v = [x for x in prim.split(",") if x.strip()]
            if len(v) > 4 and v[0].strip() == "4":  # outline: 4,exposure,n,x0,y0,...,xn,yn,rotation
                n = int(float(v[2]))
                pts = [(float(v[3 + 2 * i]) * unit, float(v[4 + 2 * i]) * unit) for i in range(n + 1)]
                rot = math.radians(float(v[3 + 2 * (n + 1)])) if len(v) > 3 + 2 * (n + 1) else 0.0
                if rot:
                    pts = [(x * math.cos(rot) - y * math.sin(rot), x * math.sin(rot) + y * math.cos(rot)) for x, y in pts]
                polys.append(pts)
        macros[m.group(1)] = polys
    ap = {}
    for m in re.finditer(r"%ADD(\d+)([A-Za-z_][A-Za-z0-9_.$]*),?([^*]*)\*%", t):
        mods = [float(v) * unit for v in m.group(3).split("X") if v.strip() and re.match(r"^[\d.]+$", v.strip())]
        sh = m.group(2)
        ap[int(m.group(1))] = {"shape": sh if sh in ("C", "R", "O", "P") else "M", "d": mods, "name": sh,
                               "polys": macros.get(sh, [])}

    def num(s):
        if s is None:
            return None
        neg = s.startswith("-")
        s = s.lstrip("+-")
        if "." in s:
            v = float(s)
        elif lz:
            v = int(s) / 10 ** xd
        else:
            s = s.ljust(xi + xd, "0")
            v = int(s) / 10 ** xd
        return (-v if neg else v) * unit

    state = {"x": 0.0, "y": 0.0, "cur": None, "interp": 1, "region": False, "poly": []}
    out = {"draws": [], "flashes": [], "regions": [], "apertures": ap, "region_pol": [], "flash_pol": [],
           "seq": []}  # drawing order: ("region"|"flash", index, polarity) - needed to evaluate LPD/LPC layers
    # polarity changes (%LPD*% / %LPC*%) sit in the parameter blocks: split the body at them
    pol = "D"
    for chunk in re.split(r"(%LP[DC]\*%)", t):
        if chunk in ("%LPD*%", "%LPC*%"):
            pol = chunk[3]
            continue
        _parse_chunk(re.sub(r"%[^%]*%", "", chunk), out, ap, num, pol, state)
    return out


def _parse_chunk(body, out, ap, num, pol, st):
    x, y, cur, interp, region, poly = st["x"], st["y"], st["cur"], st["interp"], st["region"], st["poly"]
    for cmd in body.replace("\n", "").split("*"):
        cmd = cmd.strip()
        if not cmd or cmd.startswith("G04"):
            continue
        for g in re.findall(r"G0?(\d+)", cmd):
            g = int(g)
            if g in (1, 2, 3):
                interp = g
            elif g == 36:
                region, poly = True, []
            elif g == 37:
                if len(poly) > 2:
                    out["seq"].append(("region", len(out["regions"]), pol))
                    out["regions"].append(poly)
                    out["region_pol"].append(pol)
                region, poly = False, []
        m = re.search(r"D(\d+)$", cmd)
        dcode = int(m.group(1)) if m else None
        if dcode is not None and dcode >= 10:
            cur = dcode
            continue
        mx = re.search(r"X([+-]?[\d.]+)", cmd)
        my = re.search(r"Y([+-]?[\d.]+)", cmd)
        mi = re.search(r"I([+-]?[\d.]+)", cmd)
        mj = re.search(r"J([+-]?[\d.]+)", cmd)
        if not (mx or my or dcode in (1, 2, 3)):
            continue
        nx = num(mx.group(1)) if mx else x
        ny = num(my.group(1)) if my else y
        if dcode is None:
            dcode = 1 if (mx or my) and region else dcode
        if dcode == 2:
            if region and len(poly) > 2:
                out["seq"].append(("region", len(out["regions"]), pol))
                out["regions"].append(poly)
                out["region_pol"].append(pol)
            if region:
                poly = [(nx, ny)]
        elif dcode == 1 or dcode is None:
            pts = [(nx, ny)]
            if interp in (2, 3) and (mi or mj):
                cx, cy = x + (num(mi.group(1)) if mi else 0), y + (num(mj.group(1)) if mj else 0)
                a0, a1 = math.atan2(y - cy, x - cx), math.atan2(ny - cy, nx - cx)
                r = math.hypot(x - cx, y - cy)
                if interp == 3 and a1 <= a0:
                    a1 += 2 * math.pi
                if interp == 2 and a1 >= a0:
                    a1 -= 2 * math.pi
                n = max(2, int(abs(a1 - a0) * r / 0.05))
                pts = [(cx + r * math.cos(a0 + (a1 - a0) * k / n), cy + r * math.sin(a0 + (a1 - a0) * k / n)) for k in range(1, n + 1)]
            if region:
                if not poly:
                    poly = [(x, y)]
                poly.extend(pts)
            else:
                w = ap.get(cur, {}).get("d", [0])[0] if ap.get(cur, {}).get("shape") == "C" else None
                px, py = x, y
                for qx, qy in pts:
                    if w is not None:
                        out["draws"].append((px, py, qx, qy, w))
                    px, py = qx, qy
        elif dcode == 3:
            out["seq"].append(("flash", len(out["flashes"]), pol))
            out["flashes"].append((nx, ny, cur))
            out["flash_pol"].append(pol)
        x, y = nx, ny
    st.update(x=x, y=y, cur=cur, interp=interp, region=region, poly=poly)


def drill(path):
    """Excellon: [(x, y, diameter_mm)] (inch or metric, as declared)."""
    t = open(path, errors="replace").read()
    unit = 25.4 if re.search(r"^INCH", t, re.M) or "M72" in t else 1.0
    fmt = re.search(r"FILE_FORMAT=(\d):(\d)", t)
    dec = int(fmt.group(2)) if fmt else 5
    tools, cur, out = {}, None, []
    for l in t.splitlines():
        m = re.match(r"^T(\d+)C([\d.]+)", l)
        if m:
            tools[int(m.group(1))] = float(m.group(2)) * unit
            continue
        m = re.match(r"^T(\d+)$", l)
        if m:
            cur = int(m.group(1))
            continue
        m = re.match(r"^X([+-]?\d+)Y([+-]?\d+)", l)
        if m and cur in tools:
            f = lambda s: (int(s) / 10 ** dec) * unit if "." not in s else float(s) * unit  # noqa: E731
            out.append((f(m.group(1)), f(m.group(2)), tools[cur]))
    return out


def copper(g, window=None, kinds=("region", "flash")):
    """Evaluate regions + flashes in drawing order (dark adds, clear removes) -> shapely geometry.
    Tracks (draws) are not included. window: optional shapely geometry to clip to (faster)."""
    from shapely.geometry import Point, Polygon
    from shapely.ops import unary_union
    geo, block, bpol = None, [], None

    def shape(kind, i):
        if kind == "region":
            pg = Polygon(g["regions"][i]).buffer(0)
        else:
            x, y, a = g["flashes"][i]
            ap = g["apertures"].get(a, {})
            if ap.get("shape") == "C" and ap.get("d"):
                pg = Point(x, y).buffer(ap["d"][0] / 2, 16)
            elif ap.get("shape") in ("R", "O") and len(ap.get("d", [])) >= 2:
                w, h = ap["d"][0], ap["d"][1]
                pg = Polygon([(x - w / 2, y - h / 2), (x + w / 2, y - h / 2), (x + w / 2, y + h / 2), (x - w / 2, y + h / 2)])
            elif ap.get("polys"):
                pg = unary_union([Polygon([(x + px, y + py) for px, py in pp]).buffer(0) for pp in ap["polys"]])
            else:
                return None
        if window is not None and not pg.intersects(window):
            return None
        return pg

    def flush():
        nonlocal geo, block
        if not block:
            return
        u = unary_union(block)
        if bpol == "D":
            geo = u if geo is None else geo.union(u)
        elif geo is not None:
            geo = geo.difference(u)
        block = []
    for kind, i, pol in g["seq"]:
        if kind not in kinds:
            continue
        if pol != bpol:
            flush()
            bpol = pol
        sh = shape(kind, i)
        if sh is not None and not sh.is_empty:
            block.append(sh)
    flush()
    if geo is not None and window is not None:
        geo = geo.intersection(window)
    return geo
