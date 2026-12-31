#!/usr/bin/env python3
"""Write a KiCad schematic straight from circuit_graph.json + symgen parts, drawn the way an engineer draws one.

  write(sch_path, graph, parts, lib="board", project="board", title="", rev=None, date=None, annotations=None)

The layout rules (docs/schematic.md):
  * A4 landscape sheets only, each with a filled title block (board title, sheet name, page n/m, date, revision,
    "faezor PCB"). A design that does not fit on one sheet gets an overview page (the root sheet: one sheet
    symbol per function) and one A4 sheet per function (KiCad hierarchical sheets); nets between sheets are global
    labels, nets within a sheet local labels, rails are power symbols everywhere.
  * One block per function, framed and titled, with a short note: the groups of run/annotations.yaml (name, what,
    notes) when the board has one, else one block per IC / connector with its support parts, named from the parts.
  * Flow: input connectors and power on the left, the main IC in the middle, interfaces and output connectors on
    the right; LEDs, buttons, test points and mounting holes last. Supply symbols point up, ground points down,
    every IC has its supply pins on top and its ground pins at the bottom (symgen).
  * Support parts sit next to the pin they serve, wired to it: decoupling caps in a row on their rail above the
    IC, pull-ups / pull-downs / series parts / LED chains / crystals beside their pin. Everything else meets by
    net label; wires are short and orthogonal, never cross a symbol, and get a junction dot at every T.
  * The 1.27 mm (50 mil) connection grid; no symbol, text, label or note overlaps another.
Connectivity is checked before the file is written (schcheck.connectivity == graph), so the schematic netlist equals
the graph by construction; netaudit.py still verifies it after kicad-cli exports it.
graph["components"][i]: {"ref", "lib_id": "<lib>:<part name>", "value", "footprint", "lcsc", "mpn"}
graph["anchors"] (optional): {support part ref: "U1.4"} - the pin a decoupling cap / pull-up serves.
"""
import datetime, glob, math, os, re, sys, uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import symgen  # noqa: E402

GAP = 12.7  # legacy: boards set these for the old shelf layout; ignored
PAGE_W = 1600.0
G = 1.27
P = 2.54
PAPER = (297.0, 210.0)  # A4 landscape, the only size
AREA = (17.78, 20.32, 279.4, 193.04)  # usable x0, y0, x1, y1 (inside KiCad's frame)
TITLE = (172.72, 158.75)  # the title block: x >= and y >= this
COMPANY = "faezor PCB"
LABEL_RESERVE = 3.3  # mm a global label's flag adds to its text
FONT = 1.27
NOTE_FONT = 1.27
HEAD_FONT = 2.0
SLOT_MIN = 5.08


def _f(v):
    return f"{v:.3f}".rstrip("0").rstrip(".")


def _q(s):
    return str(s).replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")


def tw(s, size=FONT):
    return symgen.text_width(s, size)


def snap(v, g=G):
    return round(round(v / g) * g, 4)


def snap_up(v, g=P):
    return round(math.ceil(v / g - 1e-6) * g, 4)


def natural(s):
    return [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", str(s))]


def tf(px, py, rot, mirror=None):
    """symbol (Y up) -> sheet offset (Y down), KiCad's order: rotate, then mirror (measured with kicad-cli)"""
    dx, dy = px, -py
    c, s = {0: (1, 0), 90: (0, 1), 180: (-1, 0), 270: (0, -1)}[rot % 360]
    rx, ry = dx * c + dy * s, -dx * s + dy * c
    if mirror == "x":
        ry = -ry
    elif mirror == "y":
        rx = -rx
    return rx, ry


OUT = {0: (-1, 0), 180: (1, 0), 270: (0, 1), 90: (0, -1)}  # pin rot -> outward direction (symbol coords)


# ---------------------------------------------------------------- nets
GROUND_RX = re.compile(r"^((A|D|P|S|C|I|E)?GND|GND|VSS|0V)(_?\w*)$", re.I)
SUPPLY_RX = re.compile(r"^[+-]\w+$|^\d+V\d*\w*$|^\d+V$|^V(CC|DD|BUS|BAT|IN|SYS|MOT|M|IO|CORE|PP|SUP|S|LED|DRV|BB|AUX|USB)"
                       r"(\w*)$|^(A|D|P)V(DD|CC)\w*$|^VREF\w*$|^V\d+V?\d*\w*$", re.I)


SIGNAL_RX = re.compile(r"SENSE|SNS|DET|ADC|MON|DIV|_FB|FB$|_EN|EN$|_PG|PGOOD|_OK|CTL|CTRL|_SW$|_INT|ALERT|_LED|BTN", re.I)


class Frag:
    """drawn items in local mm (Y down); placed by translation"""

    def __init__(self):
        self.syms, self.wires, self.labels, self.ncs, self.texts, self.rects, self.junctions = [], [], [], [], [], [], []
        self.boxes = []  # occupancy rectangles (x0, y0, x1, y1) of everything drawn

    def merge(self, o, dx=0.0, dy=0.0):
        for s in o.syms:
            s2 = dict(s, x=s["x"] + dx, y=s["y"] + dy, fields=[dict(fl, x=fl["x"] + dx, y=fl["y"] + dy) for fl in s["fields"]])
            self.syms.append(s2)
        self.wires += [(a + dx, b + dy, c + dx, d + dy) for a, b, c, d in o.wires]
        self.labels += [dict(lb, x=lb["x"] + dx, y=lb["y"] + dy) for lb in o.labels]
        self.ncs += [(a + dx, b + dy) for a, b in o.ncs]
        self.texts += [dict(t, x=t["x"] + dx, y=t["y"] + dy) for t in o.texts]
        self.rects += [dict(r, x0=r["x0"] + dx, y0=r["y0"] + dy, x1=r["x1"] + dx, y1=r["y1"] + dy) for r in o.rects]
        self.junctions += [(a + dx, b + dy) for a, b in o.junctions]
        self.boxes += [(a + dx, b + dy, c + dx, d + dy) for a, b, c, d in o.boxes]
        return self

    def bbox(self):
        xs, ys = [], []
        for a, b, c, d in self.boxes:
            xs += [a, c]
            ys += [b, d]
        for a, b, c, d in self.wires:
            xs += [a, c]
            ys += [b, d]
        if not xs:
            return (0.0, 0.0, 0.0, 0.0)
        return (min(xs), min(ys), max(xs), max(ys))

    def wire(self, x0, y0, x1, y1):
        if abs(x0 - x1) > 1e-6 or abs(y0 - y1) > 1e-6:
            assert abs(x0 - x1) < 1e-6 or abs(y0 - y1) < 1e-6, "wires are orthogonal"
            self.wires.append((x0, y0, x1, y1))


def box_of_text(cx, cy, s, size=FONT, justify="center"):
    w, h = tw(s, size), size * 1.05
    if justify == "left":
        return (cx - 0.1, cy - h / 2, cx + w, cy + h / 2)
    if justify == "right":
        return (cx - w, cy - h / 2, cx + 0.1, cy + h / 2)
    return (cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2)


# ---------------------------------------------------------------- the generator
class Gen:
    def __init__(self, path, graph, parts, lib, project, title, opts):
        self.path, self.graph, self.lib, self.project, self.title = path, graph, lib, project, title or graph.get("board", "")
        self.opts = opts
        self.parts = {p["name"]: p for p in parts}
        self.lay = {}
        self.comps = {}
        for c in graph["components"]:
            name = c["lib_id"].split(":", 1)[1]
            if name not in self.parts:
                raise ValueError(f"schgen: {c['ref']} uses symbol {name!r}, which is not in the parts list")
            if name not in self.lay:
                self.lay[name] = symgen.layout(self.parts[name])
            self.comps[c["ref"]] = c
        self.netof = {}
        self.net_pins = {}
        for n in graph["nets"]:
            self.net_pins[n["name"]] = list(n["pins"])
            for pin in n["pins"]:
                self.netof[pin] = n["name"]
        self.nc = set(graph.get("no_connects", []))
        anc = graph.get("anchors") or {}
        self.anchors = anc if isinstance(anc, dict) else {}
        self.errors = []
        self.uid_ns = uuid.uuid5(uuid.NAMESPACE_URL, f"pcb-workbench-schgen:{project}:{self.title}")
        self.uid_n = 0
        self.pwr_n = 0
        self.specs = self._specs()
        self.flag_sat = {}

    # ------------------------------------------------------------ helpers
    def uid(self, key):
        self.uid_n += 1
        return str(uuid.uuid5(self.uid_ns, f"{key}:{self.uid_n}"))

    def _specs(self):
        try:
            import verc
        except Exception:  # noqa: BLE001 - names and notes only
            return {}
        board = os.path.dirname(os.path.dirname(os.path.abspath(self.path)))
        index = {}
        for d in (verc.SPEC_DIR, os.path.join(board, "specs"), os.path.join(board, "specs", "parts")):
            if os.path.isdir(d):
                index.update(verc.load_specs(d)[1])
        return {r: verc.spec_for(c, index) for r, c in self.comps.items()}

    def units(self, ref):
        return self.lay[self.comps[ref]["lib_id"].split(":", 1)[1]]

    def kind(self, ref):
        return self.units(ref)[0]["kind"]

    def ptype(self, ref, num):
        for u in self.units(ref):
            for p in u["pins"]:
                if p[0] == num:
                    return p[2]
        return "passive"

    # ------------------------------------------------------------ classification
    def classify(self):
        types = {}
        for net, pins in self.net_pins.items():
            types[net] = [self.ptype(*p.split(".", 1)) for p in pins if p.split(".", 1)[0] in self.comps]
        self.ground, self.supply = set(), set()
        for net, ts in types.items():
            pw = sum(t in ("power_in", "power_out") for t in ts)
            outs = sum(t == "power_out" for t in ts)
            names = [self.pin_name(p) for p in self.net_pins[net]]
            gnd_pins = sum(bool(symgen.GND_NAME.match(str(n))) for n in names if n)
            sig = set(ts) & {"input", "output", "bidirectional", "tri_state"}
            if GROUND_RX.match(net) or (gnd_pins and gnd_pins * 2 >= len(names) and pw):
                self.ground.add(net)
            elif (SUPPLY_RX.match(net) and (pw or (len(ts) >= 4 and not sig and not SIGNAL_RX.search(net)))) or \
                    (outs and pw >= 3) or (pw >= 3 and pw * 2 >= len(ts)):
                self.supply.add(net)
        # a filtered supply: power input pins, fed through a bead / inductor from a rail or decoupled by 2+ caps
        def two(ref):
            ps = self.units(ref)[0]["pins"] if ref in self.comps else []
            return [self.netof.get(f"{ref}.{p[0]}") for p in ps]
        for _ in range(3):
            for net, ts in types.items():
                if net in self.ground or net in self.supply:
                    continue
                caps = beads = 0
                for pin in self.net_pins[net]:
                    r = pin.split(".", 1)[0]
                    if r not in self.comps:
                        continue
                    k = self.units(r)[0]["kind"]
                    other = [n for n in two(r) if n != net]
                    if k in ("capacitor", "capacitor_pol") and other and other[0] in self.ground:
                        caps += 1
                    elif k in ("ferrite", "inductor") and other and other[0] in self.supply:
                        beads += 1
                if (beads and caps) or ("power_in" in ts and (beads or caps >= 2)):
                    self.supply.add(net)
        self.rails = self.ground | self.supply
        # nets KiCad's ERC wants a driver for: rails no output pin drives (a connector's VBUS, GND), and other nets
        # with a power input pin and nothing that drives them (an IC's internal-regulator cap pin)
        self.needs_flag = {n for n in self.rails if "power_out" not in types[n]} | {
            n for n, ts in types.items() if n not in self.rails and "power_in" in ts and
            not set(ts) & {"power_out", "output", "bidirectional", "tri_state"}}
        # parts
        self.hosts, self.sats, self.mech = [], [], []
        for ref in sorted(self.comps, key=natural):
            k = self.kind(ref)
            if k in symgen.TWO or k == "testpoint":
                self.sats.append(ref)
            elif k == "hole":
                self.mech.append(ref)
            else:
                self.hosts.append(ref)
        self.sat_set = set(self.sats)

    def pin_name(self, pin):
        ref, num = pin.split(".", 1)
        if ref not in self.comps:
            return None
        for u in self.units(ref):
            for p in u["pins"]:
                if p[0] == num:
                    return p[1]
        return None

    def sat_terms(self, ref):
        """[(num, net or None)] of a satellite, in symbol order (top pin first)"""
        u = self.units(ref)[0]
        return [(p[0], self.netof.get(f"{ref}.{p[0]}")) for p in u["pins"]]

    def unit_of(self, ref, num):
        for i, u in enumerate(self.units(ref), 1):
            if any(p[0] == num for p in u["pins"]):
                return i
        return 1

    def is_conn(self, ref):
        s = self.specs.get(ref) or {}
        if s.get("kind") == "connector":
            return True
        if s.get("kind") in ("ic", "ldo", "buck", "oscillator", "crystal"):
            return False
        name = self.comps[ref]["lib_id"].split(":", 1)[1]
        return bool(re.match(r"(J|P|CN|CON|XS|XP)\d", ref) or
                    re.search(r"conn|header|receptacle|socket|terminal|plug|type-?c\b|type-?c-|usb_?c\b|usb[_-]?(a|b|micro|mini)"
                              r"|df40|pin_?head|^b\dB-|jst|molex", name, re.I))

    def is_reg(self, ref):
        """a regulator: by its spec, else a small part with a power output (an MCU's internal-regulator pins do not
        make it one)"""
        s = self.specs.get(ref) or {}
        if s.get("kind") in ("ldo", "buck", "boost"):
            return True
        if s.get("kind") in ("ic", "connector", "oscillator", "crystal"):
            return False
        pins = {p[0] for u in self.units(ref) for p in u["pins"]}
        return len(pins) <= 12 and any(p[2] == "power_out" for u in self.units(ref) for p in u["pins"])

    # ------------------------------------------------------------ support parts -> hosts
    def assign(self):
        """sat ref -> (host ref, unit) or None"""
        host_units = {}
        for ref in self.hosts + self.mech:
            for i, _ in enumerate(self.units(ref), 1):
                host_units[(ref, i)] = []
        pins_on = {}
        for net, pins in self.net_pins.items():
            for p in pins:
                ref, num = p.split(".", 1)
                if ref in self.comps and ref not in self.sat_set:
                    pins_on.setdefault(net, []).append((ref, num))
        self.pins_on = pins_on
        out = {}
        for s in self.sats:
            a = self.anchors.get(s)
            if isinstance(a, str) and "." in a:
                r, num = a.split(".", 1)
                if r in self.comps and r not in self.sat_set:
                    out[s] = (r, self.unit_of(r, num))
                    continue
            terms = [n for _, n in self.sat_terms(s) if n]
            sig = [n for n in terms if n not in self.rails]
            best = None
            if sig:
                # nearest host pin through signal nets and other support parts
                seen, frontier, d = set(sig), list(sig), 0
                while frontier and best is None and d < 6:
                    cands = []
                    for n in frontier:
                        for r, num in pins_on.get(n, []):
                            cands.append((self.host_rank(r), natural(r), r, num))
                    if cands:
                        cands.sort()
                        _, _, r, num = cands[0]
                        best = (r, self.unit_of(r, num))
                        break
                    nxt = []
                    for n in frontier:
                        for p in self.net_pins[n]:
                            r = p.split(".", 1)[0]
                            if r in self.sat_set and r != s:
                                for _, m in self.sat_terms(r):
                                    if m and m not in self.rails and m not in seen:
                                        seen.add(m)
                                        nxt.append(m)
                    frontier, d = nxt, d + 1
            else:
                nonground = [n for n in terms if n not in self.ground]
                rail = None
                if nonground:
                    rail = min(nonground, key=lambda n: (len(self.net_pins[n]), n))
                elif terms:
                    rail = terms[0]
                if rail:
                    cands = []
                    big = self.cap_uf(s) >= 1.0
                    ons = pins_on.get(rail, [])
                    # bulk caps on a rail that enters through a power connector (and no regulator makes it) sit at the
                    # connector; on a regulator's input or output they sit at the regulator
                    entry_conn = big and not any(self.ptype(r, n) == "power_out" for r, n in ons) and \
                        any(self.is_conn(r) and self.rank(r) == 0 for r, _ in ons)
                    for r, num in ons:
                        on = sum(1 for rr, _ in ons if rr == r)
                        reg = self.is_reg(r)
                        if entry_conn:
                            pri = 0 if (self.is_conn(r) and self.rank(r) == 0) else 1
                        else:
                            pri = 0 if (big and reg) else 1
                        cands.append((pri, 1 if self.is_conn(r) and not entry_conn else 0, -on, natural(r), r, num))
                    if cands:
                        cands.sort()
                        r, num = cands[0][-2], cands[0][-1]
                        best = (r, self.unit_of(r, num))
            out[s] = best
        self.host_of = out

    def host_rank(self, ref):
        if self.is_conn(ref):
            return 2
        if len(self.units(ref)[0]["pins"]) <= 3:
            return 1
        return 0

    def cap_uf(self, ref):
        v = str(self.comps[ref].get("value", "")).replace("µ", "u")
        m = re.match(r"^\s*([\d.]+)\s*([pnuµm]?)F?", v, re.I)
        if not m or self.kind(ref) not in ("capacitor", "capacitor_pol"):
            return 0.0
        mult = {"p": 1e-6, "n": 1e-3, "u": 1.0, "m": 1e3, "": 1e6}[m.group(2).lower()]
        try:
            return float(m.group(1)) * mult
        except ValueError:
            return 0.0

    # ------------------------------------------------------------ drawing primitives
    def place(self, f, ref, ui, x, y, rot=0, mirror=None):
        """a part's unit at (x, y): {pin num: (x, y, outward dx, outward dy)}, its occupancy box"""
        u = self.units(ref)[ui - 1]
        pins = {}
        self.last_all = []  # every pin point, a number listed twice (a build script's slip) included
        for num, _, _, px, py, prot in u["pins"]:
            dx, dy = tf(px, py, rot, mirror)
            ox, oy = tf(*OUT[prot], rot, mirror)
            pt = (snap(x + dx, 0.0001), snap(y + dy, 0.0001), round(ox), round(oy))
            pins.setdefault(num, pt)
            self.last_all.append((num, pt))
        x0, y0, x1, y1 = u["box"]
        pts = [tf(a, b, rot, mirror) for a, b in ((x0, y0), (x1, y1), (x0, y1), (x1, y0))]
        pts += [(p[0] - x, p[1] - y) for p in pins.values()]
        occ = (x + min(p[0] for p in pts), y + min(p[1] for p in pts), x + max(p[0] for p in pts), y + max(p[1] for p in pts))
        comp = self.comps[ref]
        f.syms.append({"lib": f'{self.lib}:{comp["lib_id"].split(":", 1)[1]}', "ref": ref, "unit": ui, "x": x, "y": y,
                       "rot": rot, "mirror": mirror, "comp": comp, "fields": [], "pins": sorted(pins), "power": False})
        f.boxes.append(occ)
        self.last = f.syms[-1]
        return pins, occ

    def field(self, f, key, text, cx, cy, size=FONT, sym=None):
        """a visible field of a placed part (default: the last one placed), centred at (cx, cy), drawn horizontally"""
        s = sym or self.last
        ang = 90 if s["rot"] in (90, 270) else 0
        s["fields"].append({"key": key, "text": text, "x": cx, "y": cy, "angle": ang, "size": size})
        f.boxes.append(box_of_text(cx, cy, text, size))

    def power(self, f, net, x, y, d):
        """a power symbol for `net` whose pin is at (x, y), pointing d (U/D/L/R)"""
        gnd = net in self.ground
        lib = ("PWR_GND_SIDE" if d in ("L", "R") else "PWR_GND") if gnd else "PWR_SUPPLY"
        rot = ({"D": 0, "R": 90, "L": 270, "U": 180} if gnd else {"U": 0, "L": 90, "R": 270, "D": 180})[d]
        self.pwr_n += 1
        ref = f"#PWR{self.pwr_n:04d}"
        vx, vy = {"U": (0, -1), "D": (0, 1), "L": (-1, 0), "R": (1, 0)}[d]
        w, h = tw(net), FONT
        tip = 2.54
        if vy:
            cx, cy = x, y + vy * (tip + 0.5 + h / 2)
            gb = (x - 1.3, min(y, y + vy * tip), x + 1.3, max(y, y + vy * tip))
        else:
            cx, cy = x + vx * (tip + 0.6 + w / 2), y
            gb = (min(x, x + vx * tip), y - 0.78, max(x, x + vx * tip), y + 0.78)
        f.syms.append({"lib": f"{self.lib}:{lib}", "ref": ref, "unit": 1, "x": x, "y": y, "rot": rot, "mirror": None,
                       "comp": {"value": net}, "fields": [{"key": "Value", "text": net, "x": cx, "y": cy,
                                                            "angle": 90 if rot in (90, 270) else 0, "size": FONT}],
                       "pins": ["1"], "power": True, "net": net})
        f.boxes.append(gb)
        f.boxes.append(box_of_text(cx, cy, net))

    def flag(self, f, x, y):
        self.pwr_n += 1
        f.syms.append({"lib": f"{self.lib}:PWR_FLAG", "ref": f"#FLG{self.pwr_n:04d}", "unit": 1, "x": x, "y": y, "rot": 0,
                       "mirror": None, "comp": {"value": "PWR_FLAG"}, "fields": [
                           {"key": "Value", "text": "PWR_FLAG", "x": x, "y": y - 4.445, "angle": 0, "size": FONT}],
                       "pins": ["1"], "power": True, "net": None})
        f.boxes.append((x - 1.1, y - 2.6, x + 1.1, y))
        f.boxes.append(box_of_text(x, y - 4.445, "PWR_FLAG"))

    def label(self, f, net, x, y, d, shape="passive"):
        """a net label at (x, y) whose text runs d (L/R/U/D); room for a global label's flag is reserved"""
        w = tw(net) + LABEL_RESERVE
        f.labels.append({"name": net, "x": x, "y": y, "dir": d, "shape": shape})
        if d == "R":
            f.boxes.append((x, y - 1.8, x + w, y + 1.2))
        elif d == "L":
            f.boxes.append((x - w, y - 1.8, x, y + 1.2))
        elif d == "U":
            f.boxes.append((x - 1.8, y - w, x + 1.2, y))
        else:
            f.boxes.append((x - 1.8, y, x + 1.2, y + w))
        return w

    def shape_of(self, ref, num):
        return {"input": "input", "output": "output", "bidirectional": "bidirectional", "tri_state": "tri_state"}.get(
            self.ptype(ref, num), "passive")

    # ------------------------------------------------------------ support-part trees ("islands")
    def islands(self, sats, entries, host_pins=None):
        """support parts of one host unit (or a block's loose ones) -> trees of nets.
        entries: {net: (x, y, side, num)} of the host unit's labelled side pins.
        A tree node is a net: shunts (parts from it to a rail / nothing) hang off its bus, series parts lead to
        child nets. Rails are nodes only for parts between rails (decoupling caps, beads, fuses, links)."""
        nodes = {}
        edges = []
        lone = []

        def node(n):
            return nodes.setdefault(n, {"net": n, "shunts": [], "adj": []})
        for s in sats:
            t = self.sat_terms(s)
            if len(t) == 1:
                n = t[0][1]
                if n is None:
                    lone.append(s)
                else:
                    node(n)["shunts"].append((s, t[0][0], None, None))
                continue
            (pa, na), (pb, nb) = t[0], t[1]
            for p, n in ((pa, na), (pb, nb)):
                if n is None and f"{s}.{p}" not in self.nc:
                    self.errors.append(f"{s}.{p} has no net and is not marked no-connect")
            if na is None and nb is None:
                lone.append(s)
                continue
            if na is None or nb is None:
                n, p, q = (na, pa, pb) if nb is None else (nb, pb, pa)
                node(n)["shunts"].append((s, p, q, None))
                continue
            ra, rb = na in self.rails, nb in self.rails
            ga, gb = na in self.ground, nb in self.ground
            if na == nb:
                node(na)["shunts"].append((s, pa, pb, nb))
            elif not ra and not rb:
                edges.append((s, na, pa, nb, pb))
            elif ra and rb:
                if ga and not gb:
                    node(nb)["shunts"].append((s, pb, pa, na))
                elif gb and not ga:
                    node(na)["shunts"].append((s, pa, pb, nb))
                else:
                    edges.append((s, na, pa, nb, pb))
            elif ra:
                node(nb)["shunts"].append((s, pb, pa, na))
            else:
                node(na)["shunts"].append((s, pa, pb, nb))
        for s, na, pa, nb, pb in edges:
            node(na)["adj"].append((s, nb, pa, pb))
            node(nb)["adj"].append((s, na, pb, pa))
        # components
        comp, cid = {}, 0
        for n in nodes:
            if n in comp:
                continue
            stack = [n]
            comp[n] = cid
            while stack:
                m = stack.pop()
                for _, o, _, _ in nodes[m]["adj"]:
                    if o not in comp:
                        comp[o] = cid
                        stack.append(o)
            cid += 1
        trees = []
        used_edges = set()
        hostpins = set(host_pins or ())
        own = hostpins | {f"{s}.{p[0]}" for s in sats for p in self.units(s)[0]["pins"]}

        def ext(n):  # reaches pins outside this host unit and these support parts
            return any(p not in own for p in self.net_pins.get(n, []))

        def private(n):
            return not ext(n)
        todo = []
        for c in range(cid):
            members = sorted((n for n in comp if comp[n] == c), key=natural)
            on_host = [n for n in members if n in entries and n not in self.rails]
            rails = [n for n in members if n in self.rails]
            rail_pin = [n for n in rails if n in entries]
            if not on_host and rail_pin and len(rails) == 1 and len(nodes[rail_pin[0]]["shunts"]) <= 4:
                root, entry = rail_pin[0], "wire"
            elif on_host:
                root = min(on_host, key=lambda n: (entries[n][1], natural(n)))
                entry = "wire" if private(root) else "label"
            elif rails:
                root = max(rails, key=lambda n: (self.upstream(n), n not in self.ground, len(self.net_pins[n]), n))
                entry = "power"
            else:
                ex = [n for n in members if ext(n)]
                root = ex[0] if ex else members[0]
                entry = "label" if ex else "none"
            todo.append((root, entry))
        k = 0
        while k < len(todo):
            root, entry = todo[k]
            k += 1
            noshunt = entry.endswith("+")
            entry = entry.rstrip("+")
            tree = {root: []}
            order = [root]
            seen = {root}
            for m in order:
                if m != root and m not in self.rails and ext(m):
                    # a net that also goes elsewhere ends this tree in a label; what hangs on it is its own island
                    rest = [e for e in nodes[m]["adj"] if e[0] not in used_edges]
                    if rest:
                        todo.append((m, "label+"))
                    continue
                for s, o, pm, po in sorted(nodes[m]["adj"], key=lambda e: natural(e[0])):
                    if s in used_edges or o in seen:
                        continue  # o already drawn: a loop, drawn below as its own two-label island
                    used_edges.add(s)
                    seen.add(o)
                    tree[m].append((s, o, pm, po))
                    tree[o] = []
                    order.append(o)
            trees.append({"root": root, "entry": entry, "kids": tree, "nodes": nodes, "ext": {n for n in tree if ext(n)},
                          "noshunt": {root} if noshunt else set()})
        for s, na, pa, nb, pb in edges:
            if s not in used_edges:  # a part closing a loop: label - part - label (power symbols for rails)
                trees.append({"root": na, "entry": "power" if na in self.rails else "label", "nodes": {na: {"net": na, "shunts": []}, nb: {"net": nb, "shunts": []}},
                              "kids": {na: [(s, nb, pa, pb)], nb: []}, "ext": {na, nb}})
        # long rail rows wrap: a rail with more than 8 parts keeps 8, the rest are rows of their own (power symbols
        # connect them)
        out = []
        for t in trees:
            more = []
            t["sh"] = {}
            # a rail tree with many parts: the rails further down keep their power symbol, their parts move to rows
            # of their own (power symbols connect them)
            total = sum(len(t["nodes"][n]["shunts"]) for n in t["kids"] if n not in t.get("noshunt", ()))
            for n in t["kids"]:
                if n not in self.rails or n in t.get("noshunt", ()):
                    continue
                sh = t["nodes"][n]["shunts"]
                if n != t["root"] and total > 8 and sh:
                    t["sh"][n] = []
                    for i in range(0, len(sh), 8):
                        more.append({"root": n, "entry": "power", "kids": {n: []}, "ext": {n}, "sh": {},
                                     "nodes": {n: {"net": n, "shunts": sh[i:i + 8]}}})
                elif len(sh) > 8:
                    t["sh"][n] = sh[:8]
                    for i in range(8, len(sh), 8):
                        more.append({"root": n, "entry": "power", "kids": {n: []}, "ext": {n}, "sh": {},
                                     "nodes": {n: {"net": n, "shunts": sh[i:i + 8]}}})
            out.append(t)
            out += more
        ss = set(sats)
        done = set()
        for t in out:  # a PWR_FLAG on the bus of a rail no IC pin carries (it shares the sheet with the parts on it)
            for n in t["kids"]:
                if self.flag_sat.get(n) in ss and n not in done and n not in t.get("noshunt", ()):
                    t["sh"][n] = list(t["sh"].get(n, t["nodes"][n]["shunts"])) + [("#FLAG", None, None, None)]
                    done.add(n)
        for s in lone:
            out.append({"lone": s})
        return out

    def upstream(self, net):
        """how far up the power tree a rail is: 2 = enters through a connector, 1 = regulator input, 0 = else"""
        refs = [p.split(".", 1)[0] for p in self.net_pins.get(net, [])]
        hosts = [r for r in refs if r in self.comps and r not in self.sat_set]
        if any(self.is_conn(r) and self.rank(r) == 0 for r in hosts):
            return 3
        if any(self.is_conn(r) for r in hosts):
            return 2
        for p in self.net_pins.get(net, []):
            r, n = p.split(".", 1)
            if r in self.comps and r not in self.sat_set and self.is_reg(r) and self.ptype(r, n) == "power_in":
                return 1
        return 0

    def tree_sats(self, t):
        """the support parts a tree draws"""
        if "lone" in t:
            return [t["lone"]]
        out = []
        for n, ch in t["kids"].items():
            if n not in t.get("noshunt", ()):
                out += [x[0] for x in t.get("sh", {}).get(n, t["nodes"][n]["shunts"]) if x[0] != "#FLAG"]
            out += [x[0] for x in ch]
        return out

    def external(self, net, sats):
        """does `net` reach pins outside these support parts?"""
        ss = set(sats)
        return any(p.split(".", 1)[0] not in ss for p in self.net_pins.get(net, []))

    def two_rot(self, ref, near_num, d):
        """rotation of a two-terminal part whose pin near_num faces direction d (U/D/L/R) of the part"""
        top = self.units(ref)[0]["pins"][0][0]
        a = near_num == top
        return {"U": 0 if a else 180, "D": 180 if a else 0, "L": 90 if a else 270, "R": 270 if a else 90}[d]

    def sat_texts(self, ref):
        c = self.comps[ref]
        v = c.get("value", "")
        return ref, (v if v and v != c["lib_id"].split(":", 1)[1] or self.kind(ref) not in symgen.TWO else v)

    def shunt(self, f, s, near, far_num, far_net, x, y, dirx):
        """support part s hanging off a bus at (x, y): up to a supply, else down; texts on the dirx side"""
        k = self.kind(s)
        hw = symgen.TWO_HALFW.get(k, 1.27)
        up = far_net is not None and far_net in self.supply and far_net not in self.ground
        ref, val = self.sat_texts(s)
        if k == "testpoint":
            pins, occ = self.place(f, s, 1, x, y, 0)
            me = self.last
            cy = y - 3.0
            tx = x + dirx * (1.6)
        else:
            cy = y - 3.81 if up else y + 3.81
            rot = self.two_rot(s, near, "D" if up else "U")
            pins, occ = self.place(f, s, 1, x, cy, rot)
            me = self.last
            tx = x + dirx * (hw + 0.9)
            fx, fy = pins[far_num][:2]
            if far_net is None:
                f.ncs.append((fx, fy))
                f.boxes.append((fx - 0.8, fy - 0.8, fx + 0.8, fy + 0.8))
            else:
                self.power(f, far_net, fx, fy, "U" if up else "D") if far_net in self.rails else \
                    self.label(f, far_net, fx, fy, "D" if not up else "U")
        lines = [t for t in (ref, val) if t]
        for i, t in enumerate(lines):
            w = tw(t)
            self.field(f, "Reference" if i == 0 else "Value", t, tx + dirx * w / 2, cy + (i - (len(lines) - 1) / 2) * 1.7, sym=me)
        return max([tw(t) for t in lines] + [0]) + (hw + 0.9 if k != "testpoint" else 1.6)

    def series(self, f, s, near, far, x, y, dirx):
        """support part s inline on a bus from (x, y) to (x + dirx*7.62, y)"""
        k = self.kind(s)
        hw = symgen.TWO_HALFW.get(k, 1.27)
        rot = self.two_rot(s, near, "L" if dirx > 0 else "R")
        cx = x + dirx * 3.81
        self.place(f, s, 1, cx, y, rot)
        ref, val = self.sat_texts(s)
        self.field(f, "Reference", ref, cx, y - hw - 1.45)
        if val:
            self.field(f, "Value", val, cx, y + hw + 1.45)

    def series_over(self, s):
        ref, val = self.sat_texts(s)
        return max(0.0, max(tw(ref), tw(val or "")) / 2 - 3.81 + 0.7)

    def node_frag(self, t, net, dirx, is_root, start_gap=0.0):
        """one net of a tree, its bus entering at (0, 0) and growing along dirx"""
        f = Frag()
        nodes, kids = t["nodes"], t["kids"]
        entry = t["entry"] if is_root else None
        pts = [] if entry == "none" else [0.0]
        cur = 0.0
        if is_root and entry == "label":
            self.label(f, net, 0, 0, "L" if dirx > 0 else "R")
        elif is_root and entry == "power":
            self.power(f, net, 0, 0, "D" if net in self.ground else "U")
        elif (not is_root or entry == "wire") and net in self.rails:
            sh0 = [] if net in t.get("noshunt", ()) else t.get("sh", {}).get(net, nodes[net]["shunts"])
            # the symbol's name sits below (ground) / above (supply) the bus: keep the next part's text clear of it
            clash = net in self.ground or any(x[0] == "#FLAG" or (x[3] is not None and x[3] in self.supply and
                                                                 x[3] not in self.ground) for x in sh0)
            c0 = snap_up(max(P, start_gap + 1.0 + (tw(net) / 2 if clash else 0)))
            px = dirx * c0
            pts.append(px)
            self.power(f, net, px, 0, "D" if net in self.ground else "U")
            cur = c0 + (tw(net) / 2 + 0.3 if clash else 0)
        leaf = not kids.get(net)
        end_label = False
        if (is_root and entry in ("none", "wire") and net not in self.rails) or (not is_root and net not in self.rails and not leaf):
            a = snap_up(max(P, start_gap + 0.6))
            ax = dirx * a
            pts.append(ax)
            w = self.label(f, net, ax, 0, "R" if dirx > 0 else "L")
            f.labels[-1]["mid"] = True
            cur = a + w
        elif not is_root and net not in self.rails:
            end_label = True
            cur = max(cur, start_gap)
        shunts = [] if net in t.get("noshunt", ()) else t.get("sh", {}).get(net, nodes[net]["shunts"])
        ups = [x for x in shunts if x[0] != "#FLAG" and x[3] is not None and x[3] in self.supply and x[3] not in self.ground]
        if all(x[0] != "#FLAG" for x in shunts) and len(shunts) == 2 and len(ups) == 1 and not kids.get(net) and net not in t.get("ext", ()) \
                and (entry == "none" or (not is_root and not end_label)):
            # +V - R - (net) - LED - GND: one column, the net's label beside it
            xs = snap_up(cur + 1.0) if pts else 0.0
            if not pts:
                pts.append(0.0)
                w = self.label(f, net, 0, 0, "L" if dirx > 0 else "R")
            for sh in sorted(shunts, key=lambda x: x not in ups):
                self.shunt(f, sh[0], sh[1], sh[2], sh[3], dirx * xs, 0, dirx)
            pts.append(dirx * xs)
            shunts = []
        for s, near, far_num, far_net in shunts:
            if s == "#FLAG":
                xs = snap_up(cur + tw("PWR_FLAG") / 2 + 0.6)
                self.flag(f, dirx * xs, 0)
                fl = f.syms[-1]
                fl["rot"] = 180
                fl["fields"][0]["y"] = 4.445
                f.boxes[-2] = (dirx * xs - 1.1, 0, dirx * xs + 1.1, 2.6)
                f.boxes[-1] = box_of_text(dirx * xs, 4.445, "PWR_FLAG")
                pts.append(dirx * xs)
                cur = xs + tw("PWR_FLAG") / 2 + 0.6
                continue
            k = self.kind(s)
            hw = symgen.TWO_HALFW.get(k, 1.27) if k != "testpoint" else 0.8
            xs = snap_up(cur + hw + 1.0)
            used = self.shunt(f, s, near, far_num, far_net, dirx * xs, 0, dirx)
            pts.append(dirx * xs)
            cur = xs + used + 0.6
        if end_label:
            a = snap_up(max(cur + 0.6, P))
            pts.append(dirx * a)
            self.label(f, net, dirx * a, 0, "R" if dirx > 0 else "L")
        ch = kids.get(net, [])
        if ch:
            xb = snap_up(cur + 0.6) if len(pts) > 1 or cur > 0 else 0.0
            if xb > 0:
                pts.append(dirx * xb)
            yrow = 0.0
            for i, (s, child, pnear, pfar) in enumerate(ch):
                over = self.series_over(s)
                lead = snap_up(P + over)
                cf = self.node_frag(t, child, dirx, False, start_gap=over)
                if i > 0:
                    cb = cf.bbox()
                    top_need = min(cb[1], -(symgen.TWO_HALFW.get(self.kind(s), 1.27) + 2.4))
                    ny = snap_up(f.bbox()[3] + 1.9 - top_need)
                    f.wire(dirx * xb, yrow, dirx * xb, ny)
                    yrow = ny
                xa = xb + lead
                f.wire(dirx * xb, yrow, dirx * xa, yrow)
                self.series(f, s, pnear, pfar, dirx * xa, yrow, dirx)
                f.merge(cf, dirx * (xa + 7.62), yrow)
        pts = sorted(set(round(p, 4) for p in pts))
        for a, b in zip(pts, pts[1:]):
            f.wire(a, 0, b, 0)
        return f

    def chain_of(self, t, n):
        """the parts below net n if they form a simple chain ending in one part to a rail: ([(part, near, far, next
        net)], end part) else None"""
        steps = []
        while True:
            sh = [] if n in t.get("noshunt", ()) else t["nodes"][n]["shunts"]
            ch = t["kids"].get(n, [])
            if not ch:
                if len(sh) == 1 and n not in t.get("ext", ()) and self.kind(sh[0][0]) != "testpoint":
                    return steps, sh[0]
                return None
            if sh or len(ch) != 1 or n in t.get("ext", ()):
                return None
            s, o, pm, po = ch[0]
            steps.append((s, pm, po, o))
            n = o

    def fan(self, t):
        """a signal driving one or more chains (a GPIO -> R -> LED -> GND, twice): [(steps, end)] or None"""
        r = t["root"]
        if "lone" in t or r in self.rails or t["entry"] == "power":
            return None
        if t["nodes"][r]["shunts"] and r not in t.get("noshunt", ()):
            return None
        ch = t["kids"].get(r, [])
        if not ch:
            return None
        out = []
        for s, o, pm, po in ch:
            c = self.chain_of(t, o)
            if c is None:
                return None
            out.append(([(s, pm, po, o)] + c[0], c[1]))
        return out

    def fan_frag(self, t, chains, dirx):
        """the chains as vertical columns hanging off (or standing on) a bar from the entry"""
        f = Frag()
        r = t["root"]
        pts = [0.0]
        cur = 0.0
        if t["entry"] == "label":
            self.label(f, r, 0, 0, "L" if dirx > 0 else "R")
        else:
            a = P
            pts.append(dirx * a)
            cur = a + self.label(f, r, dirx * a, 0, "R" if dirx > 0 else "L")
        for steps, end in chains:
            down = not (end[3] is not None and end[3] in self.supply and end[3] not in self.ground)
            sgn = 1 if down else -1
            parts = [x[0] for x in steps] + [end[0]]
            hws = [symgen.TWO_HALFW.get(self.kind(x), 1.27) for x in parts]
            x = snap_up(cur + max(hws) + 1.3)
            if dirx < 0:  # texts sit on the right of the column: leave room for them towards the entry
                tws = [max(tw(a) for a in self.sat_texts(q) if a) for q in parts]
                x = snap_up(cur + max(h + 0.9 + w for h, w in zip(hws, tws)) + 1.3)
            pts.append(dirx * x)
            xx = dirx * x
            y = 0.0
            width = 0.0
            for (sp, pm, po, nxt) in steps:
                cy = y + sgn * 3.81
                self.place(f, sp, 1, xx, cy, self.two_rot(sp, pm, "U" if down else "D"))
                me = self.last
                width = max(width, self.part_texts(f, sp, me, xx, cy))
                y += sgn * 7.62
                ln = snap_up(tw(nxt) + 1.6)
                y2 = y + sgn * ln
                f.wire(xx, y, xx, y2)
                low = max(y, y2)
                self.label(f, nxt, xx, low, "U")
                y = y2
            sp, near, far_num, far_net = end
            cy = y + sgn * 3.81
            pins, _ = self.place(f, sp, 1, xx, cy, self.two_rot(sp, near, "U" if down else "D"))
            me = self.last
            width = max(width, self.part_texts(f, sp, me, xx, cy))
            fx, fy = pins[far_num][:2]
            if far_net is None:
                f.ncs.append((fx, fy))
                f.boxes.append((fx - 0.8, fy - 0.8, fx + 0.8, fy + 0.8))
            else:
                self.power(f, far_net, fx, fy, "D" if down else "U")
            cur = x + (width if dirx > 0 else max(hws)) + 1.0
        pts = sorted(set(round(p, 4) for p in pts))
        for a, b in zip(pts, pts[1:]):
            f.wire(a, 0, b, 0)
        return f

    def part_texts(self, f, s, me, x, cy):
        """reference + value of a vertical part, right of it; -> how far they reach right of x"""
        hw = symgen.TWO_HALFW.get(self.kind(s), 1.27)
        lines = [t for t in self.sat_texts(s) if t]
        for i, t in enumerate(lines):
            self.field(f, "Reference" if i == 0 else "Value", t, x + hw + 0.9 + tw(t) / 2,
                       cy + (i - (len(lines) - 1) / 2) * 1.7, sym=me)
        return hw + 0.9 + max([tw(t) for t in lines] + [0])

    def island_frag(self, t, dirx, vertical=False):
        if not vertical or "lone" in t:
            pass
        else:
            ch = self.fan(t)
            if ch is not None and (len(ch) > 1 or vertical == "always"):
                return self.fan_frag(t, ch, dirx)
        if "lone" in t:
            f = Frag()
            s = t["lone"]
            pins, _ = self.place(f, s, 1, 0, 0, 0)
            for num, (x, y, _, _) in pins.items():
                f.ncs.append((x, y))
            ref, val = self.sat_texts(s)
            hw = symgen.TWO_HALFW.get(self.kind(s), 1.27)
            self.field(f, "Reference", ref, hw + 0.9 + tw(ref) / 2, -0.85)
            if val:
                self.field(f, "Value", val, hw + 0.9 + tw(val) / 2, 0.85)
            return f
        return self.node_frag(t, t["root"], dirx, True)

    # ------------------------------------------------------------ an IC / connector unit with its pins wired out
    def host_pins(self, f, ref, ui, mirror=None):
        """place the unit; -> pin points grouped by position, and the side pins' stub ends per signal net"""
        pins, occ = self.place(f, ref, ui, 0, 0, 0, mirror)
        by_pt = {}
        for num, pt in self.last_all:
            if num not in by_pt.setdefault(pt, []):
                by_pt[pt].append(num)
        entries = {}
        for (x, y, ox, oy), nums in sorted(by_pt.items(), key=lambda kv: (kv[0][1], kv[0][0])):
            nets = {self.netof.get(f"{ref}.{n}") for n in nums}
            if len(nets) != 1 or oy != 0:
                continue
            net = next(iter(nets))
            if not net or (net in self.rails and (self.is_conn(ref) or net in self.ground)):
                continue
            if net not in entries or y < entries[net][1]:
                entries[net] = (x + ox * P, y, "L" if ox < 0 else "R", nums[0])
        return by_pt, entries, {f"{ref}.{n}" for n in pins}

    def draw_pins(self, f, ref, ui, by_pt, entries, routed):
        tops, bots = [], []
        for (x, y, ox, oy), nums in sorted(by_pt.items(), key=lambda kv: (kv[0][1], kv[0][0])):
            nets = {self.netof.get(f"{ref}.{n}") for n in nums}
            if len(nets) > 1:
                named = sorted(n for n in nets if n)
                self.errors.append(f"{ref} pins {'/'.join(nums)} are stacked on one position but on nets {named}")
                continue
            net = nets.pop()
            if net is None:
                for n in nums:
                    if f"{ref}.{n}" not in self.nc:
                        self.errors.append(f"{ref}.{n} ({self.pin_name(f'{ref}.{n}')}) has no net and is not marked no-connect")
                f.ncs.append((x, y))
                f.boxes.append((x - 0.8, y - 0.8, x + 0.8, y + 0.8))
                continue
            if oy == -1:
                tops.append((x, y, net, nums))
                continue
            if oy == 1:
                bots.append((x, y, net, nums))
                continue
            d = "L" if ox < 0 else "R"
            ex = x + ox * P
            f.wire(x, y, ex, y)
            if net in routed and entries.get(net, (None, None))[:2] == (ex, y):
                pass
            elif net in self.rails:
                self.power(f, net, ex, y, d)
            elif True:
                self.label(f, net, ex, y, d, self.shape_of(ref, nums[0]))
        for row, d in ((tops, "U"), (bots, "D")):
            self.edge_pins(f, ref, row, d)
        # reference + value above everything
        b = f.bbox()
        val = self.comps[ref].get("value") or self.comps[ref]["lib_id"].split(":", 1)[1]
        s = f.syms[0]
        y_v = b[1] - 1.4
        s["fields"].append({"key": "Value", "text": val, "x": 0, "y": y_v, "angle": 0, "size": FONT})
        f.boxes.append(box_of_text(0, y_v, val))
        rtxt = ref + ("A" if len(self.units(ref)) > 1 else "")
        s["fields"].append({"key": "Reference", "text": ref, "x": 0, "y": y_v - 1.8, "angle": 0, "size": FONT})
        f.boxes.append(box_of_text(0, y_v - 1.8, rtxt + "W"))

    def edge_pins(self, f, ref, row, d):
        """top (d=U) or bottom (d=D) pins: rails joined by a bar under one power symbol, signals labelled. Bars of
        neighbouring rails are staggered so no symbol's name overlaps another or is crossed by a stub"""
        sgn = -1 if d == "U" else 1
        row = sorted(row, key=lambda r: r[0])
        groups = []
        for x, y, net, nums in row:
            if groups and groups[-1]["net"] == net and net in self.rails:
                groups[-1]["pts"].append((x, y))
            else:
                groups.append({"net": net, "pts": [(x, y)], "nums": nums})
        for g in groups:
            if g["net"] not in self.rails:
                for x, y in g["pts"]:
                    f.wire(x, y, x, y + sgn * P)
                    self.label(f, g["net"], x, y + sgn * P, d, self.shape_of(ref, g["nums"][0]))
        rails = [g for g in groups if g["net"] in self.rails]
        lab = [g for g in groups if g["net"] not in self.rails]
        for g in rails:
            xs = [p[0] for p in g["pts"]]
            g["xm"] = xs[len(xs) // 2] if len(xs) % 2 else xs[len(xs) // 2 - 1]
            g["w"] = tw(g["net"])

        def geom(g, lvl):
            y0 = g["pts"][0][1]
            yb = y0 + sgn * P * lvl
            ty = yb + sgn * (2.54 + 0.5 + FONT / 2)
            tbox = (g["xm"] - g["w"] / 2 - 0.3, ty - 0.8, g["xm"] + g["w"] / 2 + 0.3, ty + 0.8)
            sym = (g["xm"] - 0.9, min(yb, yb + sgn * 2.54), g["xm"] + 0.9, max(yb, yb + sgn * 2.54))
            stubs = [(x, min(y0, yb), max(y0, yb)) for x, _ in g["pts"]] + [(g["xm"], min(yb, yb + sgn * 2.54),
                                                                            max(yb, yb + sgn * 2.54))]
            return yb, [tbox, sym], stubs

        def clash(a, b):
            _, ta, sa = a
            _, tb, sb = b
            for t1 in ta:
                for t2 in tb:
                    if overlaps(t1, t2, 0.05):
                        return True
            for t in ta:
                for x, lo, hi in sb:
                    if t[0] < x < t[2] and lo < t[3] and hi > t[1]:
                        return True
            for t in tb:
                for x, lo, hi in sa:
                    if t[0] < x < t[2] and lo < t[3] and hi > t[1]:
                        return True
            return False
        # labelled signal pins on this edge: their labels are fixed obstacles
        fixed = []
        for g in lab:
            for x, y in g["pts"]:
                w = tw(g["net"]) + LABEL_RESERVE
                fixed.append((None, [(x - 1.8, min(y + sgn * P, y + sgn * (P + w)), x + 1.8, max(y + sgn * P, y + sgn * (P + w)))],
                              [(x, min(y, y + sgn * P), max(y, y + sgn * P))]))
        placed = []
        for g in sorted(rails, key=lambda g: (g["w"], g["xm"])):  # short names low, long ones above them
            best = None
            for lvl in range(1, 13, 2):
                cand = geom(g, lvl)
                n = sum(clash(cand, o) for o in placed + fixed)
                if best is None or n < best[0]:
                    best = (n, lvl, cand)
                if n == 0:
                    break
            g["lvl"] = best[1]
            placed.append(best[2])
        for g in rails:
            yb = g["pts"][0][1] + sgn * P * g["lvl"]
            xs = [p[0] for p in g["pts"]]
            for x, y in g["pts"]:
                f.wire(x, y, x, yb)
            for a, b2 in zip(xs, xs[1:]):
                f.wire(a, yb, b2, yb)
            self.power(f, g["net"], g["xm"], yb, d)

    # ------------------------------------------------------------ a host unit with its support parts around it
    def unit_frag(self, ref, ui, sats, mirror=None, flags=(), pieces=False, force_pack=False, pack_w=110.0,
                  packs_out=None, rail_side=False):
        """an IC / connector unit with its support parts: the ones on a side pin beside it (wired when the net is
        theirs alone), decoupling rows above, the rest below. pieces=True -> {core, packs, rails, rest} (frags /
        lists of frags) for a block that has to be split over sheets"""
        hf = Frag()
        by_pt, entries, upins = self.host_pins(hf, ref, ui, mirror)
        trees = self.islands(sats, entries, upins)
        flags = list(flags)
        for net in list(flags):  # a flag rides on one of the unit's own decoupling rows when there is one
            for t in trees:
                if "lone" not in t and t["entry"] == "power" and net in t["kids"] and net not in t.get("noshunt", ()) \
                        and net in self.rails:
                    t.setdefault("sh", {})[net] = list(t.get("sh", {}).get(net, t["nodes"][net]["shunts"])) + \
                        [("#FLAG", None, None, None)]
                    flags.remove(net)
                    break
        cols = {"L": [], "R": []}
        rail_row, rest = [], []
        for t in trees:
            if "lone" not in t and t["entry"] in ("wire", "label") and t["root"] in entries:
                cols[entries[t["root"]][2]].append(t)
            elif "lone" not in t and t["entry"] == "power":
                rail_row.append(t)
            else:
                rest.append(t)
        hb0 = hf.bbox()
        packs = {}
        for side, ts in cols.items():
            if not ts:
                continue
            dirx = -1 if side == "L" else 1
            frs = [self.island_frag(t, dirx) for t in ts]
            tall = sum(fr.bbox()[3] - fr.bbox()[1] + P for fr in frs)
            if force_pack or (tall > max(hb0[3] - hb0[1] + 25.0, 50.0) and len(ts) > 1):
                # too many to stack beside the pins: label-connected, packed apart (maybe on another sheet), so the
                # unit's pins count as outside them (a net that also reaches the unit ends in a label)
                psats = sorted({x for t in ts for x in self.tree_sats(t)}, key=natural)
                packs[side] = [self.island_frag(t, 1, vertical="always") for t in self.islands(psats, {}, set())]
                cols[side] = []
        routed = {t["root"] for side in cols for t in cols[side] if t["entry"] == "wire"}
        self.draw_pins(hf, ref, ui, by_pt, entries, routed)
        f = Frag().merge(hf)
        hb = hf.bbox()
        for side, ts in cols.items():
            if not ts:
                continue
            dirx = -1 if side == "L" else 1
            ts.sort(key=lambda t: entries[t["root"]][1])
            frs = [self.island_frag(t, dirx) for t in ts]
            ys, prev = [], -1e9
            for t, fr in zip(ts, frs):
                b = fr.bbox()
                py = entries[t["root"]][1]
                ey = py if py + b[1] >= prev + P else snap_up(prev + P - b[1] - py) + py
                ys.append(ey)
                prev = ey + b[3]
            jogs = [i for i, t in enumerate(ts) if t["entry"] == "wire" and abs(ys[i] - entries[t["root"]][1]) > 1e-6]
            xlab = hb[0] if side == "L" else hb[2]
            xcol = snap_up(abs(xlab) + P * (len(jogs) + 1)) * (1 if side == "R" else -1)
            for k, (t, fr, ey) in enumerate(zip(ts, frs, ys)):
                b = fr.bbox()
                ex = snap_up(xcol - b[0]) if side == "R" else -snap_up(b[2] - xcol)
                f.merge(fr, ex, ey)
                sx, sy = entries[t["root"]][:2]
                if t["entry"] != "wire":
                    continue
                if k in jogs:
                    j = jogs.index(k)
                    xj = xcol - dirx * P * (j + 1)
                    f.wire(sx, sy, xj, sy)
                    f.wire(xj, sy, xj, ey)
                    f.wire(xj, ey, ex, ey)
                else:
                    f.wire(sx, sy, ex, ey)
        rail_frs = [self.island_frag(t, 1) for t in rail_row]
        rest_frs = [self.island_frag(t, 1, vertical=True) for t in rest]
        pack_frs = [fr for side in ("L", "R") for fr in packs.get(side, [])]
        if pieces:
            if flags:  # with the unit's own pins on those nets: KiCad wants a real pin of the net on the flag's sheet
                b = f.bbox()
                ff = self.flags_frag(flags)
                fb = ff.bbox()
                f.merge(ff, snap(b[0] - fb[0], P), snap_up(b[3] + P * 2 - fb[1]))
            return {"core": f, "packs": pack_frs, "rails": rail_frs, "rest": rest_frs}
        if flags:
            rail_frs.append(self.flags_frag(flags))
        b = f.bbox()
        if rail_frs and rail_side:  # decoupling beside the unit (a shape for a crowded sheet)
            row = pack_row(rail_frs, 60.0, gap=P * 2)
            rb = row.bbox()
            f.merge(row, snap_up(b[2] + P * 2 - rb[0]), snap_up(b[1] - rb[1]))
        elif rail_frs:
            row = pack_row(rail_frs, max(b[2] - b[0], 100.0), gap=P * 2)
            rb = row.bbox()
            f.merge(row, snap(b[0] - rb[0], P), -snap_up(rb[3] - b[1] + P * 2))
        top = f.bbox()[1]
        if packs_out is not None:  # the caller makes them a block of their own
            packs_out += pack_frs
            packs = {}
        for side, frs in packs.items():  # beside the unit, top-aligned, growing outwards (pack_w None: below it)
            b = f.bbox()
            if pack_w is None:
                row = pack_row(frs, max(b[2] - b[0], 60.0), gap=P * 2)
                rb = row.bbox()
                f.merge(row, snap(b[0] - rb[0], P), snap_up(b[3] + P * 2 - rb[1]))
                continue
            row = pack_row(frs, pack_w, gap=P * 2)
            rb = row.bbox()
            dx = snap_up(b[2] + P * 2 - rb[0]) if side == "R" else -snap_up(rb[2] - b[0] + P * 2)
            f.merge(row, dx, snap_up(top - rb[1]))
        if rest_frs:
            b = f.bbox()
            row = pack_row(rest_frs, max(b[2] - b[0], 110.0), gap=P * 2)
            rb = row.bbox()
            f.merge(row, snap(b[0] - rb[0], P), snap_up(b[3] + P * 2 - rb[1]))
        return f

    def loose_frs(self, sats):
        trees = self.islands(sats, {}, set())
        return [self.island_frag(t, 1, vertical=True) for t in trees]

    def loose_frag(self, sats):
        return pack_row(self.loose_frs(sats), 120.0, gap=P * 2)

    # ------------------------------------------------------------ functional blocks
    def blocks(self):
        """[{name, note, hosts: [(ref, unit)], sats, rank, key}] in flow order"""
        ann = self.opts.get("annotations")
        groups = []
        import annotations as A
        if ann is None:
            ap = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(self.path))), "run", "annotations.yaml")
            if os.path.exists(ap):
                import yaml
                ann = yaml.safe_load(open(ap))
        if ann:
            ann = A.check_schema(ann)
            self.ann_notes = A.notes_of(ann)
            for i, a in enumerate(A.markers(ann)):
                miss = [r for r in a["refs"] if r not in self.comps]
                if miss:
                    print(f"SCHGEN_WARN: annotation {a['name']!r}: refs not in the netlist: {miss}")
                groups.append({"name": a["name"], "what": a.get("what", ""), "notes": list(a.get("notes") or []),
                               "refs": [r for r in a["refs"] if r in self.comps], "order": i})
        in_group = {}
        for g in groups:
            for r in g["refs"]:
                in_group.setdefault(r, g)
        blocks = []
        by_host = {}
        # host units -> blocks
        mech_block = None
        for ref in self.hosts + self.mech:
            g = in_group.get(ref)
            if g is None and ref in self.mech:
                if mech_block is None:
                    mech_block = {"group": None, "name": None, "what": "", "notes": [], "hosts": [], "sats": [],
                                  "order": 997}
                    blocks.append(mech_block)
                mech_block["hosts"].append((ref, 1))
                by_host[(ref, 1)] = mech_block
                continue
            for ui, u in enumerate(self.units(ref), 1):
                if g is not None:
                    b = next((b for b in blocks if b.get("group") is g), None)
                    if b is None:
                        b = {"group": g, "name": g["name"], "what": g["what"], "notes": g["notes"], "hosts": [],
                             "sats": [], "order": g["order"]}
                        blocks.append(b)
                else:
                    b = {"group": None, "name": None, "what": "", "notes": [], "hosts": [], "sats": [], "order": 999}
                    blocks.append(b)
                b["hosts"].append((ref, ui))
                by_host[(ref, ui)] = b
        for g in groups:  # groups of support parts only (e.g. "Status LEDs")
            if not any(b.get("group") is g for b in blocks):
                blocks.append({"group": g, "name": g["name"], "what": g["what"], "notes": g["notes"], "hosts": [],
                               "sats": [], "order": g["order"]})
        self.unit_sats = {}
        loose = []
        for s in self.sats:
            g = in_group.get(s)
            h = self.host_of.get(s)
            if g is not None:
                b = next(b for b in blocks if b.get("group") is g)
                if h and h in by_host and by_host[h] is b:
                    self.unit_sats.setdefault(h, []).append(s)
                else:
                    b["sats"].append(s)
            elif h and h in by_host:
                self.unit_sats.setdefault(h, []).append(s)
            else:
                loose.append(s)
        if loose:
            kinds = {self.kind(r) for r in loose}
            nm = "LEDs" if "led" in kinds and kinds <= {"led", "resistor"} else \
                "Test points" if kinds == {"testpoint"} else "Buttons" if "button" in kinds and kinds <= {"button", "resistor", "capacitor"} \
                else "Other parts"
            blocks.append({"group": None, "name": nm, "what": "", "notes": [], "hosts": [], "sats": loose, "order": 998})
        # small hosts without a group join the IC they serve (crystal oscillators, transistors, ESD arrays)
        for b in list(blocks):
            if b["group"] is not None or len(b["hosts"]) != 1:
                continue
            ref, ui = b["hosts"][0]
            if self.is_conn(ref) or ref in self.mech:
                continue
            n = len({p[0] for u in self.units(ref) for p in u["pins"]})
            esd = re.search(r"esd|tvs|usblc|pesd|nup|tpd\d|srv05|prtr|ip4", self.comps[ref]["lib_id"] + " " +
                            str(self.comps[ref].get("value", "")), re.I)
            sk = (self.specs.get(ref) or {}).get("kind")
            helper = esd or sk in ("crystal", "oscillator") or self.kind(ref) in ("nmos", "pmos") or n <= 4 or \
                re.match(r"(Y|X|Q|OSC)\d", ref)
            if n > 8 or not helper:  # a transceiver, an amplifier, a sensor: a function of its own
                continue
            share = {}
            for u in self.units(ref):
                for p in u["pins"]:
                    net = self.netof.get(f"{ref}.{p[0]}")
                    if not net or net in self.rails:
                        continue
                    for r2, _ in self.pins_on.get(net, []):
                        if r2 != ref and (r2 not in self.mech) and (esd and self.is_conn(r2) or not esd and not self.is_conn(r2)):
                            share[r2] = share.get(r2, 0) + 1
            if not share:
                continue
            tgt = max(share, key=lambda r: (share[r], -natural(r)[1] if len(natural(r)) > 1 and isinstance(natural(r)[1], int) else 0))
            tb = next((x for x in blocks if (tgt, 1) in x["hosts"] or any(h[0] == tgt for h in x["hosts"])), None)
            if tb is None or tb is b:
                continue
            tb["hosts"].append((ref, ui))
            blocks.remove(b)
        for b in blocks:
            b["rank"] = min([self.rank(r) for r, _ in b["hosts"]] + [self.sat_rank(b["sats"])])
            if not b["name"]:
                b["name"] = self.auto_name(b)
            if not b["what"] and not b["notes"]:
                b["auto"] = self.auto_notes(b)
        blocks.sort(key=lambda b: (b["rank"], b["order"], natural(b["hosts"][0][0]) if b["hosts"] else [], b["name"]))
        return blocks

    def sat_rank(self, sats):
        if not sats:
            return 9
        return 6

    def rank(self, ref):
        """flow position: 0 power input, 1 power, 2 main IC, 3 other ICs, 4 connectors, 6 misc, 7 mechanical"""
        if ref in self.mech:
            return 7
        nets = {self.netof.get(f"{ref}.{p[0]}") for u in self.units(ref) for p in u["pins"]}
        if self.is_conn(ref):
            name = self.comps[ref]["lib_id"].split(":", 1)[1] + " " + str(self.comps[ref].get("value", ""))
            if re.search(r"usb|type-?c|barrel|dc_?jack|jack|power|pwr|batt|\bbat|lipo|vin|screw|xt30|xt60|supply", name, re.I):
                return 0
            return 4
        n = len({p[0] for u in self.units(ref) for p in u["pins"]})
        if n == self.main_pins and n > 12:
            return 2
        if self.is_reg(ref):
            return 1
        if n == self.main_pins:
            return 2
        if n <= 3:
            return 6 if self.kind(ref) not in ("nmos", "pmos") else 3
        return 3

    def auto_name(self, b):
        ref, ui = b["hosts"][0] if b["hosts"] else (None, None)
        if ref is None:
            return "Other parts"
        c = self.comps[ref]
        val = c.get("value") or c["lib_id"].split(":", 1)[1]
        units = self.units(ref)
        uname = f' {units[ui - 1]["name"]}' if len(units) > 1 else ""
        others = [h for h in b["hosts"][1:] if h[0] != ref]
        if ref in self.mech:
            return "Mounting holes" if len(b["hosts"]) > 1 else f"Mounting hole {ref}"
        if self.is_conn(ref):
            return f"{val} ({ref})"
        if self.is_reg(ref):
            out = self.reg_out(ref)
            return f"{out} supply: {val} ({ref})" if out else f"Regulator {val} ({ref})"
        un = units[ui - 1]["name"] if len(units) > 1 else ""
        m = re.match(r"^(.*?) \((\d+)/(\d+)\)$", un)
        if m and m.group(1) in (val, c["lib_id"].split(":", 1)[1]):  # a part split only for its height
            name = f"{val} ({ref}, {m.group(2)} of {m.group(3)})"
        elif len(units) > 1:
            name = f"{ref}{uname}: {val}"
        else:
            name = f"{val} ({ref})"
        if others:
            name += " + " + ", ".join(sorted({h[0] for h in others}, key=natural))
        return name

    def reg_out(self, ref):
        s = self.specs.get(ref) or {}
        outs = [self.netof.get(f"{ref}.{p[0]}") for u in self.units(ref) for p in u["pins"] if p[2] == "power_out"]
        if s.get("out"):
            for u in self.units(ref):
                for p in u["pins"]:
                    if str(p[1]).upper() == str(s["out"]).upper():
                        outs.insert(0, self.netof.get(f"{ref}.{p[0]}"))
        outs = [o for o in outs if o]
        return outs[0] if outs else None

    def auto_notes(self, b):
        """facts from the netlist and the part specs, when the board has no annotations"""
        out = []
        for ref, ui in b["hosts"]:
            s = self.specs.get(ref) or {}
            if s.get("kind") == "ldo":
                vin = None
                for u in self.units(ref):
                    for p in u["pins"]:
                        if str(p[1]).upper() in (str(s.get("in", "VIN")).upper(), "VIN", "IN"):
                            vin = vin or self.netof.get(f"{ref}.{p[0]}")
                o = self.reg_out(ref)
                bits = [f"LDO {self.comps[ref].get('value')}"]
                if vin and o:
                    bits.append(f"{vin} in, {o} out")
                if s.get("iout_max"):
                    bits.append(f"up to {s['iout_max']:g} mA")
                out.append(", ".join(bits) + ".")
            elif s.get("kind") == "buck":
                o = self.reg_out(ref) or ""
                out.append(f"Step-down converter {self.comps[ref].get('value')}" + (f" to {o}" if o else "") +
                           (f", up to {s['iout_max']:g} mA" if s.get("iout_max") else "") + ".")
        return out

    # ------------------------------------------------------------ a block's drawing
    def host_mirror(self, ref, ui):
        u = self.units(ref)[ui - 1]
        if self.is_conn(ref) and self.rank(ref) == 4 and u["pins"] and all(p[5] == 180 for p in u["pins"]):
            return "y"  # an output header on the right of the sheet: its pins face the circuit
        return None

    def note_lines(self, b):
        lines = []
        if b.get("what"):
            lines.append(b["what"])
        lines += [n for n in b.get("notes", []) if n]
        lines += b.get("auto", [])
        return lines

    def block_frag(self, b, max_w, pack_w=110.0, rail_side=False):
        """the block's frame; support parts too many to sit by their pins go to their own blocks: -> (frag, [(block,
        frag)] of those)"""
        parts = []
        flags = list(b.get("flags", []))
        uflags = b.get("unit_flags", {})
        extra = []
        for i, (ref, ui) in enumerate(b["hosts"]):
            packs = []
            parts.append(self.unit_frag(ref, ui, self.unit_sats.get((ref, ui), []), self.host_mirror(ref, ui),
                                        uflags.get(i, []), pack_w=pack_w, packs_out=packs, rail_side=rail_side))
            if packs:
                nm = self.pack_name(ref, ui, b)
                body = pack_row(packs, pack_w or 110.0, gap=P * 2)
                extra.append((dict(b, name=nm, what="", notes=[], auto=[], hosts=[], sats=[], pack=True),
                              self.framed(nm, [], body)))
        if b["sats"]:
            parts.append(self.loose_frag(b["sats"]))
        if flags:
            parts.append(self.flags_frag(flags))
        body = pack_row(parts, max_w, gap=P * 3)
        return self.framed(b["name"], self.note_lines(b), body), extra

    def pack_name(self, ref, ui, b):
        sats = self.unit_sats.get((ref, ui), [])
        kinds = {self.kind(s) for s in sats}
        if "led" in kinds and sum(self.kind(s) == "led" for s in sats) >= 2:
            return f"LEDs ({ref})" if len(b["hosts"]) > 1 else "LEDs"
        return f"{b['name']}: support parts"

    def framed(self, name, lines, body):
        """a dashed frame around the body, the block's name and its notes on top"""
        bb = body.bbox()
        f = Frag()
        head_w = tw(name, HEAD_FONT) * 1.08 + 3.0
        width = max(bb[2] - bb[0], head_w, 30.0 if not lines else 60.0)
        wrapped = []
        for ln in lines:
            wrapped += wrap(ln, width - 2.0, NOTE_FONT)
        head_h = HEAD_FONT * 1.2 + 1.5
        note_h = len(wrapped) * NOTE_FONT * 1.62 + (1.0 if wrapped else 0)
        pad = P
        top = snap_up(head_h + note_h + pad, P)
        x0 = 0.0
        f.body_off = (snap_up(-bb[0] + pad), snap_up(top - bb[1] + 1.0))
        f.merge(body, *f.body_off)
        cx0, cy0, cx1, cy1 = f.bbox()
        x1 = max(cx1 + pad, x0 + width + 2 * pad)
        y1 = cy1 + pad
        f.texts.append({"text": name, "x": x0 + 1.5, "y": 1.2 + HEAD_FONT / 2, "size": HEAD_FONT, "bold": True,
                        "italic": False, "justify": "left"})
        f.boxes.append((x0 + 1.4, 1.0, x0 + 1.5 + tw(name, HEAD_FONT) * 1.08, 1.4 + HEAD_FONT))
        if wrapped:
            ty = 1.2 + head_h
            f.texts.append({"text": "\n".join(wrapped), "x": x0 + 1.5, "y": ty, "size": NOTE_FONT, "bold": False,
                            "italic": True, "justify": "left top", "lines": len(wrapped)})
            f.boxes.append((x0 + 1.4, ty, x0 + 1.5 + max(tw(w, NOTE_FONT) for w in wrapped), ty + note_h))
        x1 = max(x1, max(bx[2] for bx in f.boxes) + pad)
        y1 = max(y1, max(bx[3] for bx in f.boxes) + pad)
        f.rects.append({"x0": x0, "y0": 0.0, "x1": snap_up(x1), "y1": snap_up(y1), "dash": True})
        f.boxes.append((x0, 0.0, snap_up(x1), snap_up(y1)))
        return f

    def split_block(self, b, max_w):
        """a block larger than a sheet: its parts as several blocks (the IC with what is wired to it, then its
        support parts, decoupling and the rest; label-connected, so any split keeps the netlist)"""
        W, H = AREA[2] - AREA[0], AREA[3] - AREA[1]
        flags = list(b.get("flags", []))
        uflags = b.get("unit_flags", {})
        groups = []  # (title, [frag, ...], is_core)
        for i, (ref, ui) in enumerate(b["hosts"]):
            d = self.unit_frag(ref, ui, self.unit_sats.get((ref, ui), []), self.host_mirror(ref, ui),
                               uflags.get(i, []), pieces=True)
            if not fits_a4(self.framed("x", [], d["core"])):  # the unit with what is wired to it: labels instead
                d = self.unit_frag(ref, ui, self.unit_sats.get((ref, ui), []), self.host_mirror(ref, ui),
                                   uflags.get(i, []), pieces=True, force_pack=True)
            nm = b["name"] if len(b["hosts"]) == 1 else self.auto_name({"hosts": [(ref, ui)]})
            groups.append((nm, [d["core"]], True))
            if d["packs"]:
                groups.append((f"{nm}: support parts", d["packs"], False))
            if d["rails"]:
                groups.append((f"{nm}: decoupling", d["rails"], False))
            if d["rest"]:
                groups.append((f"{nm}: other parts", d["rest"], False))
        if b["sats"]:
            groups.append((f"{b['name']}: parts", self.loose_frs(b["sats"]), False))
        if flags:
            groups.append((f"{b['name']}: power flags", [self.flags_frag(flags)], False))

        fits = fits_a4
        out = []
        lines = self.note_lines(b)
        for title, frs, core in groups:
            # as few blocks as fit: pack the frags, split the list where a sheet is full
            chunk = []
            k = 0
            while frs:
                fr = frs[0]
                trial = chunk + [fr]
                body = pack_row(trial, max_w, gap=P * 2)
                cand = self.framed(title + (f" ({k + 2})" if k else ""), lines if not out else [], body)
                if fits(cand):
                    chunk = trial
                    frs = frs[1:]
                    continue
                if not chunk:
                    bb = cand.bbox()
                    raise ValueError(f"schgen: {title!r} does not fit on an A4 sheet even alone "
                                     f"({bb[2] - bb[0]:.0f} x {bb[3] - bb[1]:.0f} mm)")
                out.append((dict(b, name=title + (f" ({k + 1})" if k else "")),
                            self.framed(title + (f" ({k + 1})" if k else ""), lines if not out else [],
                                        pack_row(chunk, max_w, gap=P * 2))))
                chunk, k = [], k + 1
            if chunk:
                nm = title + (f" ({k + 1})" if k else "")
                out.append((dict(b, name=nm), self.framed(nm, lines if not out else [], pack_row(chunk, max_w, gap=P * 2))))
        return out

    def flags_frag(self, nets):
        """PWR_FLAG on each rail that no output pin drives (a connector's VBUS, GND): KiCad's ERC wants a driver"""
        frs = []
        for net in nets:
            f = Frag()
            gnd = net in self.ground
            if net in self.rails:
                self.power(f, net, 0, 0, "D" if gnd else "U")
                f.wire(0, 0, 7.62, 0)
            else:
                w = self.label(f, net, 0, 0, "L")
                f.wire(0, 0, 7.62, 0)
            self.flag(f, 7.62, 0)
            if not gnd:  # the flag points down, away from the rail's name
                s = f.syms[-1]
                s["rot"] = 180
                s["fields"][0]["y"] = 4.445
                f.boxes[-2] = (7.62 - 1.1, 0, 7.62 + 1.1, 2.6)
                f.boxes[-1] = box_of_text(7.62, 4.445, "PWR_FLAG")
            frs.append(f)
        return pack_row(frs, 80.0, gap=P * 2)

    # ------------------------------------------------------------ sheets
    def pages(self, blocks):
        W = AREA[2] - AREA[0]
        frs = []
        for b in blocks:
            f, extra = self.block_frag(b, W - 6)
            if not fits_a4(f) or not all(fits_a4(e) for _, e in extra):
                frs += self.split_block(b, W - 6)
            else:
                frs.append((b, f))
                frs += extra
        one = pack_page([f for _, f in frs])
        if one is None and len(frs) <= 24:
            # other shapes of the biggest blocks (support parts packed narrower / wider) may fit one sheet
            # other shapes of the biggest blocks: the one with the smallest area, kept if it makes the sheet fit or
            # is smaller than what was there
            order = sorted(range(len(frs)), key=lambda i: -area(frs[i][1]))
            for i in order[:5]:
                if frs[i][0].get("pack") or not (frs[i][0].get("hosts") or frs[i][0].get("sats")):
                    continue  # a pack block: its shape comes with its host's block
                j = i + 1
                while j < len(frs) and frs[j][0].get("pack"):
                    j += 1
                cur_area = sum(area(f) for _, f in frs[i:j])
                best = None
                for pw, rs in ((110.0, True), (60.0, False), (60.0, True), (160.0, False), (220.0, False)):
                    alt, extra = self.block_frag(frs[i][0], W - 6, pack_w=pw, rail_side=rs)
                    if not fits_a4(alt) or not all(fits_a4(e) for _, e in extra):
                        continue
                    trial = list(frs)
                    trial[i:j] = [(frs[i][0], alt)] + extra
                    if pack_page([f for _, f in trial]) is not None:
                        best = (0, trial)
                        break
                    a = area(alt) + sum(area(e) for _, e in extra)
                    if a < cur_area - 1 and (best is None or a < best[0]):
                        best = (a, trial)
                if best is not None:
                    frs = best[1]
                one = pack_page([f for _, f in frs])
                if one is not None:
                    break
        if one is not None:
            return [{"name": self.title or "Schematic", "blocks": [b for b, _ in frs], "frags": [f for _, f in frs],
                     "pos": one}]
        # sheets by function: the blocks of one function (power, the main IC, peripherals, connectors, the rest) fill
        # their own sheets, first fit in flow order; a function whose blocks fit on the previous sheet joins it
        def func(b):
            r = b.get("rank", 9)
            return 0 if r <= 1 else r if r <= 4 else 6
        pages = []
        for fn in sorted({func(b) for b, _ in frs}):
            gp = []
            for b, f in [x for x in frs if func(x[0]) == fn]:
                for pg in gp:
                    if pack_page([x[1] for x in pg + [(b, f)]]) is not None:
                        pg.append((b, f))
                        break
                else:
                    if pack_page([f]) is None:
                        raise ValueError(f"schgen: block {b['name']!r} does not fit on an A4 sheet even alone "
                                         f"({f.bbox()[2] - f.bbox()[0]:.0f} x {f.bbox()[3] - f.bbox()[1]:.0f} mm)")
                    gp.append([(b, f)])
            if pages and len(gp) == 1 and pack_page([x[1] for x in pages[-1] + gp[0]]) is not None:
                pages[-1] += gp[0]
                gp = []
            pages += gp
        out = []
        names = {}
        for pg in pages:
            nm = page_name([b for b, _ in pg])
            names[nm] = names.get(nm, 0) + 1
            out.append({"name": nm, "blocks": [b for b, _ in pg], "frags": [f for _, f in pg],
                        "pos": pack_page([f for _, f in pg])})
        for nm, n in names.items():
            if n > 1:
                k = 0
                for p in out:
                    if p["name"] == nm:
                        k += 1
                        p["name"] = f"{nm} ({k} of {n})"
        for p in out:  # "/" separates KiCad's sheet paths
            p["name"] = p["name"].replace("/", "-")
        return out



def area(fr):
    b = fr.bbox()
    return (b[2] - b[0]) * (b[3] - b[1])


def fits_a4(fr):
    """does a block fit on an empty A4 sheet, next to or above the title block?"""
    b = fr.bbox()
    w, h = b[2] - b[0], b[3] - b[1]
    W, H = AREA[2] - AREA[0], AREA[3] - AREA[1]
    return w <= W + 1e-6 and h <= H + 1e-6 and (w <= TITLE[0] - AREA[0] + 1e-6 or h <= TITLE[1] - AREA[1] - P * 2 + 1e-6)


def wrap(text, width, size):
    words, lines, cur = str(text).split(), [], ""
    for w in words:
        t = f"{cur} {w}".strip()
        if cur and tw(t, size) > width:
            lines.append(cur)
            cur = w
        else:
            cur = t
    if cur:
        lines.append(cur)
    return lines


def pack_row(frs, max_w, gap=P * 2):
    """frags left to right, top-aligned, wrapping at max_w"""
    out = Frag()
    x = y = 0.0
    row_h = 0.0
    for fr in frs:
        b = fr.bbox()
        w, h = b[2] - b[0], b[3] - b[1]
        if x > 0 and x + w > max_w:
            x, y, row_h = 0.0, snap_up(y + row_h + gap), 0.0
        out.merge(fr, snap_up(x - b[0]) if x - b[0] > 0 else -snap_up(b[0] - x), snap_up(y - b[1]) if y - b[1] > 0 else -snap_up(b[1] - y))
        nb = out.bbox()
        x = snap_up(x + w + gap)
        row_h = max(row_h, h)
    return out


def pack_page(frs):
    """block frames on one A4 sheet in flow order: columns left to right, else rows; None if they do not fit.
    -> [(dx, dy)] per frag"""
    return pack_columns(frs) or pack_maxrects(frs) or pack_rows(frs)


def pack_maxrects(frs):
    """each block at the top-most, then left-most free spot, in flow order (MaxRects, the title block taken out)"""
    x0, y0, x1, y1 = AREA
    gap = P * 2
    free = [(x0, y0, x1 + gap, TITLE[1]), (x0, y0, TITLE[0], y1 + gap)]
    pos = []
    for fr in frs:
        b = fr.bbox()
        w, h = b[2] - b[0] + gap, b[3] - b[1] + gap
        best = None
        for fx0, fy0, fx1, fy1 in free:
            if fx1 - fx0 + 1e-6 >= w and fy1 - fy0 + 1e-6 >= h:
                cand = (snap_up(fy0 - y0) + y0, snap_up(fx0 - x0) + x0)
                if cand[0] + h <= fy1 + 1e-6 and cand[1] + w <= fx1 + 1e-6 and (best is None or cand < best):
                    best = cand
        if best is None:
            return None
        py, px = best
        pos.append((snap(px - b[0], P) + (P if snap(px - b[0], P) < px - b[0] - 1e-6 else 0),
                    snap(py - b[1], P) + (P if snap(py - b[1], P) < py - b[1] - 1e-6 else 0)))
        used = (px, py, px + w, py + h)
        nf = []
        for r in free:
            if not (used[0] < r[2] and r[0] < used[2] and used[1] < r[3] and r[1] < used[3]):
                nf.append(r)
                continue
            if used[0] > r[0]:
                nf.append((r[0], r[1], used[0], r[3]))
            if used[2] < r[2]:
                nf.append((used[2], r[1], r[2], r[3]))
            if used[1] > r[1]:
                nf.append((r[0], r[1], r[2], used[1]))
            if used[3] < r[3]:
                nf.append((r[0], used[3], r[2], r[3]))
        free = [r for r in nf if not any(o != r and o[0] <= r[0] and o[1] <= r[1] and o[2] >= r[2] and o[3] >= r[3]
                                         for o in nf)]
    for fr, (dx, dy) in zip(frs, pos):
        b = fr.bbox()
        if b[2] + dx > x1 + 1.3 or b[3] + dy > y1 + 1.3 or (b[2] + dx > TITLE[0] and b[3] + dy > TITLE[1]):
            return None
    return pos


def pack_rows(frs):
    """rows top to bottom, each left to right; a row's height is its tallest block"""
    x0, y0, x1, y1 = AREA
    gap = P * 2
    pos, x, y, row_h = [], x0, y0, 0.0
    for fr in frs:
        b = fr.bbox()
        w, h = b[2] - b[0], b[3] - b[1]
        if x > x0 and x + w > x1 + 1e-6:
            x, y, row_h = x0, snap_up(y + row_h + gap), 0.0
        if x + w > x1 + 1e-6 or y + h > y1 + 1e-6 or (x + w > TITLE[0] and y + h > TITLE[1] - gap):
            # the title block: try the next row
            if x > x0:
                x, y, row_h = x0, snap_up(y + row_h + gap), 0.0
                if x + w > x1 + 1e-6 or y + h > y1 + 1e-6 or (x + w > TITLE[0] and y + h > TITLE[1] - gap):
                    return None
            else:
                return None
        pos.append((snap(x - b[0], P), snap(y - b[1], P)))
        x = snap_up(x + w + gap)
        row_h = max(row_h, h)
    for fr, (dx, dy) in zip(frs, pos):
        b = fr.bbox()
        if b[2] + dx > x1 + 1.3 or b[3] + dy > y1 + 1.3 or (b[2] + dx > TITLE[0] and b[3] + dy > TITLE[1]):
            return None
    return pos


def pack_columns(frs):
    x0, y0, x1, y1 = AREA
    gap = P * 2
    cols = []
    for i, fr in enumerate(frs):
        b = fr.bbox()
        w, h = b[2] - b[0], b[3] - b[1]
        placed = False
        if cols:
            c = cols[-1]
            cx = c["x"]
            limit = (TITLE[1] - gap) if cx + max(c["w"], w) > TITLE[0] else y1
            if c["y"] + h <= limit + 1e-6 and cx + max(c["w"], w) <= x1 + 1e-6:
                c["items"].append((i, c["y"]))
                c["y"] = snap_up(c["y"] + h + gap)
                c["w"] = max(c["w"], w)
                placed = True
        if not placed:
            cx = x0 if not cols else snap_up(cols[-1]["x"] + cols[-1]["w"] + gap)
            limit = (TITLE[1] - gap) if cx + w > TITLE[0] else y1
            if cx + w > x1 + 1e-6 or y0 + h > limit + 1e-6:
                return None
            cols.append({"x": cx, "w": w, "y": snap_up(y0 + h + gap), "items": [(i, y0)]})
    # spread the columns over the width (keeping clear of the title block)
    used = cols[-1]["x"] + cols[-1]["w"] - x0 if cols else 0
    spare = (x1 - x0) - used
    n = len(cols)
    if n > 1 and spare > 0:
        step = spare / (n - 1)
        for k in range(n - 1, 0, -1):
            c = cols[k]
            sh = snap(step * k, P)
            while sh > 0:
                tall = c_y_end(frs, c)
                if c["x"] + sh + c["w"] > x1 + 1e-6 or (c["x"] + sh + c["w"] > TITLE[0] and tall > TITLE[1] - gap):
                    sh -= P
                    continue
                break
            c["x"] += max(sh, 0)
    pos = [None] * len(frs)
    for c in cols:
        for i, yy in c["items"]:
            b = frs[i].bbox()
            pos[i] = (snap(c["x"] - b[0], P), snap(yy - b[1], P))
    # rounding may have pushed a frame into the title block or off the sheet
    for i, fr in enumerate(frs):
        b = fr.bbox()
        dx, dy = pos[i]
        if b[2] + dx > x1 + 1.3 or b[3] + dy > y1 + 1.3 or (b[2] + dx > TITLE[0] and b[3] + dy > TITLE[1]):
            return None
    return pos


def c_y_end(frs, c):
    i, yy = c["items"][-1]
    b = frs[i].bbox()
    return yy + b[3] - b[1]


CAT = {0: "Power input", 1: "Power", 2: "Main IC", 3: "Peripherals", 4: "Connectors", 6: "Indicators and other parts",
       7: "Mechanical", 9: "Other parts"}


def page_name(blocks, limit=36):
    """a short sheet name from its blocks: their names up to a ':' ("U1 DDR: <part>" -> "U1 DDR"), joined while
    short, else the function"""
    blocks = [b for b in blocks if not b.get("index")]
    short = []
    for b in blocks:
        nm = b["name"].split(":", 1)[0].strip()
        if nm not in short:
            short.append(nm)
    if len(short) == 1:
        return short[0][:limit]
    for k in range(len(short), 0, -1):
        t = (", ".join(short[:-1]) + " and " + short[-1]) if k == len(short) else ", ".join(short[:k]) + " and more"
        if len(t) <= limit:
            return t
    cats = []
    for b in blocks:
        c = CAT.get(b.get("rank", 9), "Other parts")
        if c not in cats:
            cats.append(c)
    t = cats[0] if len(cats) == 1 else ", ".join(cats[:-1]) + " and " + cats[-1]
    return t if len(t) <= limit else cats[0] + " and more"


# ---------------------------------------------------------------- the files
def _today(opts):
    if opts.get("date"):
        return str(opts["date"])
    sde = os.environ.get("SOURCE_DATE_EPOCH")
    if sde:
        return datetime.datetime.fromtimestamp(int(sde), datetime.timezone.utc).date().isoformat()
    return datetime.date.today().isoformat()


ANG = {"R": 0, "L": 180, "U": 90, "D": 270}


class Emit:
    def __init__(self, gen, root_uuid, rev, date):
        self.g, self.root, self.rev, self.date = gen, root_uuid, rev, date

    def title_block(self, sheet_name):
        g = self.g
        sn = sheet_name if tw("Sheet: " + sheet_name) < 100 else sheet_name[:60].rsplit(" ", 1)[0] + " ..."
        return (f'\t(title_block\n\t\t(title "{_q(g.title)}")\n\t\t(date "{_q(self.date)}")\n\t\t(rev "{_q(self.rev)}")\n'
                f'\t\t(company "{COMPANY}")\n\t\t(comment 1 "Sheet: {_q(sn)}")\n'
                f'\t\t(comment 2 "Generated from the netlist (run/state/circuit_graph.json) - do not edit by hand")\n\t)\n')

    def lib_symbols(self, used):
        g = self.g
        out = []
        for name in sorted(used):
            if name in symgen.POWER_SYMBOLS:
                out.append(symgen.power_symbol(name, lib=g.lib))
            else:
                out.append(symgen.symbol(g.parts[name], lib=g.lib))
        return "\t(lib_symbols\n" + "".join(out) + "\t)\n"

    def sheet_body(self, f, path, glob_nets):
        g = self.g
        u = g.uid
        out = []
        used = set()
        for s in f.syms:
            name = s["lib"].split(":", 1)[1]
            used.add(name)
            c = s["comp"]
            mir = f' (mirror {s["mirror"]})' if s["mirror"] else ""
            dnp = "yes" if c.get("dnp") else "no"
            inbom = "no" if c.get("dnp") else "yes"
            props = []
            vis = {fl["key"]: fl for fl in s["fields"]}
            ang0 = 90 if s["rot"] in (90, 270) else 0

            def prop(key, val, hide):
                fl = vis.get(key)
                if fl and not hide:
                    return (f'\t\t(property "{key}" "{_q(val)}" (at {_f(fl["x"])} {_f(fl["y"])} {fl["angle"]})\n'
                            f'\t\t\t(effects (font (size {_f(fl["size"])} {_f(fl["size"])}))))\n')
                return (f'\t\t(property "{key}" "{_q(val)}" (at {_f(s["x"])} {_f(s["y"])} {ang0})\n'
                        f'\t\t\t(effects (font (size 1.27 1.27)) (hide yes)))\n')
            if s["power"]:
                props.append(prop("Reference", s["ref"], True))
                props.append(prop("Value", c.get("value", ""), False))
                props.append(prop("Footprint", "", True))
                props.append(prop("Datasheet", "", True))
            else:
                props.append(prop("Reference", s["ref"], "Reference" not in vis))
                props.append(prop("Value", c.get("value", "") or name, "Value" not in vis))
                props.append(prop("Footprint", c.get("footprint", ""), True))
                props.append(prop("Datasheet", c.get("datasheet", ""), True))
                for k in ("LCSC", "MPN", "Manufacturer"):
                    v = c.get(k.lower())
                    if v:
                        props.append(prop(k, v, True))
            pins = "".join(f'\t\t(pin "{_q(n)}" (uuid "{u("pin")}"))\n' for n in s["pins"])
            out.append(f'\t(symbol (lib_id "{_q(s["lib"])}") (at {_f(s["x"])} {_f(s["y"])} {s["rot"]}){mir} (unit {s["unit"]})\n'
                       f'\t\t(exclude_from_sim no) (in_bom {inbom}) (on_board yes) (dnp {dnp})\n'
                       f'\t\t(uuid "{u("sym")}")\n' + "".join(props) + pins +
                       f'\t\t(instances (project "{_q(g.project)}" (path "{path}" (reference "{_q(s["ref"])}") '
                       f'(unit {s["unit"]}))))\n\t)\n')
        for x0, y0, x1, y1 in f.wires:
            out.append(f'\t(wire (pts (xy {_f(x0)} {_f(y0)}) (xy {_f(x1)} {_f(y1)})) (stroke (width 0) (type default)) '
                       f'(uuid "{u("wire")}"))\n')
        for x, y in junctions(f):
            out.append(f'\t(junction (at {_f(x)} {_f(y)}) (diameter 0) (color 0 0 0 0) (uuid "{u("junc")}"))\n')
        for x, y in f.ncs:
            out.append(f'\t(no_connect (at {_f(x)} {_f(y)}) (uuid "{u("nc")}"))\n')
        for lb in f.labels:
            a = ANG[lb["dir"]]
            if lb["name"] in glob_nets:
                j = "left" if lb["dir"] in ("R", "U") else "right"
                out.append(f'\t(global_label "{_q(lb["name"])}" (shape {lb["shape"]}) (at {_f(lb["x"])} {_f(lb["y"])} {a})\n'
                           f'\t\t(fields_autoplaced yes) (effects (font (size 1.27 1.27)) (justify {j})) (uuid "{u("gl")}")\n'
                           f'\t\t(property "Intersheetrefs" "${{INTERSHEET_REFS}}" (at {_f(lb["x"])} {_f(lb["y"])} 0)\n'
                           f'\t\t\t(effects (font (size 1.27 1.27)) (hide yes))))\n')
            else:
                j = "left bottom" if lb["dir"] in ("R", "U") else "right bottom"
                out.append(f'\t(label "{_q(lb["name"])}" (at {_f(lb["x"])} {_f(lb["y"])} {a})\n'
                           f'\t\t(effects (font (size 1.27 1.27)) (justify {j})) (uuid "{u("lb")}"))\n')
        for t in f.texts:
            st = (" (bold yes)" if t.get("bold") else "") + (" (italic yes)" if t.get("italic") else "")
            out.append(f'\t(text "{_q(t["text"])}" (exclude_from_sim no) (at {_f(t["x"])} {_f(t["y"])} 0)\n'
                       f'\t\t(effects (font (size {_f(t["size"])} {_f(t["size"])}){st}) (justify {t["justify"]})) '
                       f'(uuid "{u("txt")}"))\n')
        for r in f.rects:
            ty = "dash" if r.get("dash") else "default"
            out.append(f'\t(rectangle (start {_f(r["x0"])} {_f(r["y0"])}) (end {_f(r["x1"])} {_f(r["y1"])})\n'
                       f'\t\t(stroke (width 0.1524) (type {ty})) (fill (type none)) (uuid "{u("rect")}"))\n')
        return "".join(out), used

    def file(self, uuid_, sheet_name, body, used, root=False, sheet_syms=""):
        head = (f'(kicad_sch\n\t(version 20250114)\n\t(generator "pcb-workbench-schgen")\n\t(generator_version "10.0")\n'
                f'\t(uuid "{uuid_}")\n\t(paper "A4")\n' + self.title_block(sheet_name) + self.lib_symbols(used))
        tail = '\t(sheet_instances (path "/" (page "1")))\n' if root else ""
        return head + body + sheet_syms + tail + "\t(embedded_fonts no)\n)\n"


def label_box(lb, glob):
    """the drawn extent of a label (as schcheck measures it)"""
    x, y, w = lb["x"], lb["y"], tw(lb["name"]) + (2.9 if glob else 0.3)
    d = lb["dir"]
    if glob:
        return {"R": (x, y - 1.2, x + w, y + 1.2), "L": (x - w, y - 1.2, x, y + 1.2),
                "U": (x - 1.2, y - w, x + 1.2, y), "D": (x - 1.2, y, x + 1.2, y + w)}[d]
    return {"R": (x, y - 1.8, x + w, y - 0.45), "L": (x - w, y - 1.8, x, y - 0.45),
            "U": (x - 1.8, y - w, x - 0.45, y), "D": (x - 1.8, y, x - 0.45, y + w)}[d]


def overlaps(a, b, tol=0.1):
    return a[0] + tol < b[2] and b[0] + tol < a[2] and a[1] + tol < b[3] and b[1] + tol < a[3]


def junctions(f):
    """a dot wherever three or more wire ends / pins meet"""
    cnt = {}

    def k(x, y):
        return (round(x, 3), round(y, 3))
    for x0, y0, x1, y1 in f.wires:
        for p in (k(x0, y0), k(x1, y1)):
            cnt[p] = cnt.get(p, 0) + 1
    pins = set()
    for s in f.syms:
        for p in s.get("_pts", []):
            pins.add(k(*p))
    for p in pins:
        if p in cnt:
            cnt[p] += 1
    return sorted(p for p, n in cnt.items() if n >= 3)


def slug(s):
    t = re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")
    return (t[:40].rstrip("-") or "sheet")


def write(path, graph, parts, lib, project="board", title="", **opts):
    """the board's schematic: one A4 sheet, or an overview + one A4 sheet per function (see the module doc).
    opts: rev, date (ISO; else SOURCE_DATE_EPOCH or today), annotations (list; default run/annotations.yaml next to
    the project), notes (extra general notes). Returns {units, labels, no_connects, page_mm, pages, sheets}."""
    g = Gen(path, graph, parts, lib, project, title, opts)
    g.classify()
    g.main_pins = max([len({p[0] for u in g.units(r) for p in u["pins"]}) for r in g.hosts if not g.is_conn(r)] + [0])
    g.ann_notes = []
    g.assign()
    blocks = g.blocks()
    add_flags_and_notes(g, blocks, opts)
    g.pages_blocks = blocks
    if g.errors:
        e = g.errors
        raise ValueError("schgen: " + "; ".join(e[:20]) + (f" ... {len(e)} total" if len(e) > 20 else ""))
    pages = g.pages(blocks)
    if g.errors:  # found while drawing (a pin on no net, stacked pins on different nets)
        e = sorted(set(g.errors))
        raise ValueError("schgen: " + "; ".join(e[:20]) + (f" ... {len(e)} total" if len(e) > 20 else ""))
    rev = str(opts.get("rev") or graph.get("rev") or graph.get("revision") or "1")
    date = _today(opts)
    root = str(uuid.uuid5(g.uid_ns, "root"))
    em = Emit(g, root, rev, date)
    pdir = os.path.dirname(os.path.abspath(path))
    stem = os.path.splitext(os.path.basename(path))[0]
    if 2 <= len(pages) <= 4:
        add_index_panel(g, pages)
    page_frags = []
    for pg in pages:
        pf = Frag()
        for fr, (dx, dy) in zip(pg["frags"], pg["pos"]):
            pf.merge(fr, dx, dy)
        record_pins(g, pf)
        page_frags.append(pf)
    # nets with labels on more than one sheet are global
    seen = {}
    for i, pf in enumerate(page_frags):
        for lb in pf.labels:
            seen.setdefault(lb["name"], set()).add(i)
    glob_nets = {n for n, s in seen.items() if len(s) > 1}
    while glob_nets:
        more = set()
        for pf in page_frags:
            gl = [label_box(lb, True) for lb in pf.labels if lb["name"] in glob_nets]
            for lb in pf.labels:
                if lb["name"] not in glob_nets and not any(x.get("mid") for x in pf.labels if x["name"] == lb["name"]) \
                        and any(overlaps(label_box(lb, False), b) for b in gl):
                    more.add(lb["name"])
        if not more:
            break
        glob_nets |= more
    written = []
    sheets_info = []
    if len(pages) == 1:
        body, used = em.sheet_body(page_frags[0], f"/{root}", set())
        txt = em.file(root, pages[0]["name"], body, used, root=True)
        open(path, "w").write(txt)
        written.append(path)
        sheets_info.append({"file": os.path.basename(path), "name": pages[0]["name"], "page": 1})
    elif len(pages) <= 4 and index_fits(g, pages):
        # 2-4 sheets: the first sheet is the root and carries an index of the others (no near-empty overview)
        files = sub_files(stem, pages[1:])
        sheet_uuids = [str(uuid.uuid5(g.uid_ns, f"sheet:{fn}")) for fn in files]
        for pg, pf, fn, su in zip(pages[1:], page_frags[1:], files, sheet_uuids):
            body, used = em.sheet_body(pf, f"/{root}/{su}", glob_nets)
            fp = os.path.join(pdir, fn)
            open(fp, "w").write(em.file(str(uuid.uuid5(g.uid_ns, f"file:{fn}")), pg["name"], body, used))
            written.append(fp)
        body, used = em.sheet_body(page_frags[0], f"/{root}", glob_nets)
        sheet_syms = index_sheets(g, pages, files, sheet_uuids, root)
        open(path, "w").write(em.file(root, pages[0]["name"], body, used, root=True, sheet_syms=sheet_syms))
        written.insert(0, path)
        sheets_info.append({"file": os.path.basename(path), "name": pages[0]["name"], "page": 1})
        for i, (pg, fn) in enumerate(zip(pages[1:], files), 2):
            sheets_info.append({"file": fn, "name": pg["name"], "page": i})
    else:
        files = []
        names_used = set()
        for i, pg in enumerate(pages, 2):
            sl = slug(pg["name"])
            fn = f"{stem}-{sl}.kicad_sch"
            k = 2
            while fn in names_used:
                fn = f"{stem}-{sl}-{k}.kicad_sch"
                k += 1
            names_used.add(fn)
            files.append(fn)
        sheet_uuids = [str(uuid.uuid5(g.uid_ns, f"sheet:{fn}")) for fn in files]
        for pg, pf, fn, su in zip(pages, page_frags, files, sheet_uuids):
            body, used = em.sheet_body(pf, f"/{root}/{su}", glob_nets)
            txt = em.file(str(uuid.uuid5(g.uid_ns, f"file:{fn}")), pg["name"], body, used)
            fp = os.path.join(pdir, fn)
            open(fp, "w").write(txt)
            written.append(fp)
        ov, sheet_syms = overview(g, pages, files, sheet_uuids, root)
        body, used = em.sheet_body(ov, f"/{root}", glob_nets)
        open(path, "w").write(em.file(root, "Overview", body, used, root=True, sheet_syms=sheet_syms))
        written.insert(0, path)
        sheets_info.append({"file": os.path.basename(path), "name": "Overview", "page": 1})
        for i, (pg, fn) in enumerate(zip(pages, files), 2):
            sheets_info.append({"file": fn, "name": pg["name"], "page": i})
    # sub-sheets of an earlier generation that are no longer used
    keep = {os.path.basename(p) for p in written}
    for old in glob.glob(os.path.join(pdir, f"{stem}-*.kicad_sch")):
        if os.path.basename(old) in keep:
            continue
        try:
            head = open(old).read(400)
        except OSError:
            continue
        if '(generator "pcb-workbench-schgen")' in head:
            os.remove(old)
    ensure_power_symbols(pdir, lib)
    import schcheck
    rep = schcheck.check(path, graph)
    if rep["connectivity"]:
        raise ValueError("schgen: the drawn schematic does not match the netlist: " + "; ".join(rep["connectivity"][:10]))
    if rep["overlaps"] or rep["wire_through"] or rep["off_grid"] or rep["sheet_size"]:
        print(f"SCHGEN_WARN: {len(rep['overlaps'])} overlaps, {len(rep['wire_through'])} wires through symbols, "
              f"{len(rep['off_grid'])} off-grid points, {len(rep['sheet_size'])} sheets not A4: "
              + "; ".join((rep["overlaps"] + rep["wire_through"] + rep["off_grid"] + rep["sheet_size"])[:5]))
    nunits = sum(1 for pf in page_frags for s in pf.syms if not s["power"])
    return {"units": nunits, "labels": sum(len(pf.labels) for pf in page_frags),
            "no_connects": sum(len(pf.ncs) for pf in page_frags), "page_mm": PAPER,
            "pages": len(sheets_info), "sheets": sheets_info, "blocks": [b["name"] for b in blocks]}


def record_pins(g, f):
    """pin points of every placed symbol (for junction dots)"""
    for s in f.syms:
        if s["power"]:
            s["_pts"] = [(s["x"], s["y"])]
            continue
        pts = []
        u = g.units(s["ref"])[s["unit"] - 1]
        for num, _, _, px, py, _ in u["pins"]:
            dx, dy = tf(px, py, s["rot"], s["mirror"])
            pts.append((s["x"] + dx, s["y"] + dy))
        s["_pts"] = sorted(set((round(a, 3), round(b, 3)) for a, b in pts))


def add_flags_and_notes(g, blocks, opts):
    """PWR_FLAG next to where each undriven rail enters (ERC), general notes as their own block"""
    need = sorted(g.needs_flag, key=natural)
    g.flag_sat = {}
    for net in need:
        best = None
        on = [p.split(".", 1) for p in g.net_pins.get(net, [])]
        for bi, b in enumerate(blocks):
            for hi, (ref, ui) in enumerate(b["hosts"]):
                mine = [n for r, n in on if r == ref and g.unit_of(r, n) == ui]
                if not mine:
                    continue
                reg_in = g.is_reg(ref) and any(g.ptype(ref, n) == "power_in" for n in mine)
                score = (0 if g.is_conn(ref) and g.rank(ref) == 0 else 1 if reg_in else 2 if g.is_conn(ref) else 3,
                         b["rank"], -len(mine), bi, hi)
                if best is None or score < best[0]:
                    best = (score, b, hi)
        if best is not None:
            _, b, hi = best
            b.setdefault("unit_flags", {}).setdefault(hi, []).append(net)
        else:
            # on the bus of the first part that has this rail as its bus (a cap to ground, a bead, a net tie)
            cands = []
            for x in g.sats:
                terms = [n for _, n in g.sat_terms(x)]
                if net in terms and all(n in g.rails for n in terms if n) and len([n for n in terms if n]) == 2 and \
                        (net not in g.ground or all(n in g.ground for n in terms)):
                    cands.append(x)
            if cands:
                g.flag_sat[net] = min(cands, key=natural)
            else:
                holder = next((b for b in blocks if any(
                    x in b["sats"] or any(x in g.unit_sats.get(h, []) for h in b["hosts"])
                    for x in {p.split(".", 1)[0] for p in g.net_pins.get(net, [])})), blocks[0] if blocks else None)
                if holder is not None:
                    holder.setdefault("flags", []).append(net)
    general = list(opts.get("notes") or []) + list(getattr(g, "ann_notes", []))
    for n in list(general):
        tgt = None
        if isinstance(n, dict):
            refs = n.get("refs") or []
            blk = n.get("block")
            text = n.get("text", "")
            if refs:
                txt = ", ".join(refs) + ": " + text
                for b in blocks:
                    if any(r in [h[0] for h in b["hosts"]] or r in b["sats"] or
                           any(r in g.unit_sats.get(h, []) for h in b["hosts"]) for r in refs):
                        tgt = b
                        break
            elif blk:
                txt = text
                tgt = next((b for b in blocks if b["name"].lower() == str(blk).lower()), None)
            else:
                txt = text
            if tgt is not None:
                tgt.setdefault("notes", []).append(txt)
                general.remove(n)
            else:
                general[general.index(n)] = txt
    if general:
        blocks.append({"group": None, "name": "Notes", "what": "", "notes": [str(x) for x in general], "hosts": [],
                       "sats": [], "order": 1000, "rank": 10})


def power_tree(g):
    """the rails as a tree, from where power enters (a connector) through links (fuse, bead, diode) and regulators"""
    edges = {}
    for ref in g.hosts:
        if not g.is_reg(ref):
            continue
        ins, outs = set(), set()
        for u in g.units(ref):
            for p in u["pins"]:
                n = g.netof.get(f"{ref}.{p[0]}")
                if n in g.supply:
                    (outs if p[2] == "power_out" else ins if p[2] == "power_in" else set()).add(n)
        o = g.reg_out(ref)
        if o:
            outs.add(o)
        if not outs:  # a switcher: its output is the inductor's far side
            for u in g.units(ref):
                for p in u["pins"]:
                    sw = g.netof.get(f"{ref}.{p[0]}")
                    for q in g.net_pins.get(sw, []) if sw and sw not in g.rails else []:
                        r = q.split(".", 1)[0]
                        if r in g.sat_set and g.kind(r) == "inductor":
                            outs |= {n for _, n in g.sat_terms(r) if n in g.supply}
        for a in ins - outs:
            for b in outs:
                edges.setdefault(a, []).append((f"{ref} {g.comps[ref].get('value', '')}".strip(), b))
    sourced = {b for v in edges.values() for _, b in v} | {n for n in g.supply if g.upstream(n) >= 2}
    for s in g.sats:
        k = g.kind(s)
        if k not in ("ferrite", "inductor", "fuse", "diode", "schottky", "resistor"):
            continue
        ns = [n for _, n in g.sat_terms(s)]
        if len(ns) != 2 or not all(n in g.supply for n in ns) or ns[0] == ns[1]:
            continue
        if k in ("diode", "schottky"):  # the anode (drawn on top) side feeds the cathode side
            a, b = ns
        elif (ns[0] in sourced) != (ns[1] in sourced):
            a, b = ns if ns[0] in sourced else ns[::-1]
        elif ns[1].startswith(ns[0]) or ns[0].startswith(ns[1]):  # +2V4 -> +2V4_F
            a, b = sorted(ns, key=len)
        else:
            a, b = sorted(ns, key=lambda n: (-g.upstream(n), -len(g.net_pins.get(n, [])), n))
        edges.setdefault(a, []).append((f"{s} {g.comps[s].get('value', '')}".strip(), b))
    if not edges:
        return []
    fed = {b for v in edges.values() for _, b in v}
    roots = sorted((n for n in edges if n not in fed), key=lambda n: (-g.upstream(n), natural(n)))
    lines, seen = [], set()

    def src(n):
        cs = sorted({r for r, _ in g.pins_on.get(n, []) if g.is_conn(r)}, key=natural)
        return f" (from {', '.join(cs)})" if cs else ""

    def walk(n, depth):
        for part, b in sorted(edges.get(n, []), key=lambda e: natural(e[1])):
            lines.append("    " * depth + f"-> {part} -> {b}")
            if b not in seen:
                seen.add(b)
                walk(b, depth + 1)
    for r in roots:
        seen.add(r)
        lines.append(r + src(r))
        walk(r, 1)
    return lines


IDX_W, IDX_H, IDX_PITCH = 55.88, 5.08, 8.89


def add_index_panel(g, pages):
    """a framed "Sheets" block on the first sheet with a sheet symbol per other sheet; moves the first sheet's last
    blocks on if it does not fit. pages[0]["index"] is set when it fits"""
    n = len(pages) - 1
    f = Frag()
    for i in range(n):
        y = 2.54 + i * IDX_PITCH
        f.boxes.append((0, y - 1.8, IDX_W, y + IDX_H + 0.4))
    panel = g.framed("Sheets", [], f)
    for _ in range(3):
        frs = pages[0]["frags"] + [panel]
        pos = pack_page(frs)
        if pos is not None:
            pages[0]["frags"], pages[0]["pos"] = frs, pos
            pages[0]["blocks"] = pages[0]["blocks"] + [{"name": "Sheets", "index": True, "rank": 99}]
            pages[0]["index"] = (panel, pos[-1])
            return
        if len(pages[0]["frags"]) < 2:
            return
        # the last block of the first sheet moves to the second (if it fits there)
        fr, bl = pages[0]["frags"][-1], pages[0]["blocks"][-1]
        if pack_page(pages[1]["frags"] + [fr]) is None:
            return
        pages[0]["frags"], pages[0]["blocks"] = pages[0]["frags"][:-1], pages[0]["blocks"][:-1]
        pages[1]["frags"], pages[1]["blocks"] = pages[1]["frags"] + [fr], pages[1]["blocks"] + [bl]
        pages[0]["pos"] = pack_page(pages[0]["frags"])
        pages[1]["pos"] = pack_page(pages[1]["frags"])


def index_fits(g, pages):
    return "index" in pages[0]


def sub_files(stem, pages):
    files, used = [], set()
    for pg in pages:
        sl = slug(pg["name"])
        fn, k = f"{stem}-{sl}.kicad_sch", 2
        while fn in used:
            fn, k = f"{stem}-{sl}-{k}.kicad_sch", k + 1
        used.add(fn)
        files.append(fn)
    return files


def index_sheets(g, pages, files, sheet_uuids, root):
    panel, (dx, dy) = pages[0]["index"]
    bx, by = panel.body_off  # where framed() put the reserved slots
    out = []
    for i, (pg, fn, su) in enumerate(zip(pages[1:], files, sheet_uuids)):
        x = dx + bx
        y = dy + by + 2.54 + i * IDX_PITCH
        out.append(f'\t(sheet (at {_f(x)} {_f(y)}) (size {_f(IDX_W)} {_f(IDX_H)}) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)\n'
                   f'\t\t(stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0.0000)) (uuid "{su}")\n'
                   f'\t\t(property "Sheetname" "{_q(pg["name"])}" (at {_f(x)} {_f(y - 0.7)} 0)\n'
                   f'\t\t\t(effects (font (size 1.27 1.27)) (justify left bottom)))\n'
                   f'\t\t(property "Sheetfile" "{_q(fn)}" (at {_f(x)} {_f(y + IDX_H + 0.6)} 0)\n'
                   f'\t\t\t(effects (font (size 1.27 1.27)) (justify left top) (hide yes)))\n'
                   f'\t\t(instances (project "{_q(g.project)}" (path "/{root}" (page "{i + 2}")))))\n')
    return "".join(out)


def overview(g, pages, files, sheet_uuids, root):
    """the root sheet of a multi-sheet design: one sheet symbol per sheet, in flow order, with what is on it.
    Cards (sheet name, page, its blocks) while they fit; with more sheets the cards get fewer lines, then the sheets
    become an index (a slim symbol per sheet, down the columns). A column ends above what stands below it (the power
    tree bottom left, the title block bottom right); the power tree goes only when even the index does not fit."""
    x0, y0, x1, y1 = AREA
    n = len(pages)
    top = y0 + 15.24
    tree = power_tree(g)
    if len(tree) > 22:
        tree = tree[:21] + [f"... {len(tree) - 21} more lines"]
    tlines = ["Power tree"] + tree
    ty = y1 - len(tlines) * NOTE_FONT * 1.62 - 1.0

    def tree_w(s):  # as KiCad draws it: tw() is short on the indent and on "->" (measured on a plot, 2026-12)
        t = s.lstrip(" ")
        return (len(s) - len(t)) * 0.78 * NOTE_FONT + tw(t, NOTE_FONT) * 1.12
    tree_box = (x0 + max(tree_w(s) for s in tlines), ty) if tree else None

    def bottom(x, w, tb):
        lim = tb[1] - 6.0 if tb and x < tb[0] + P else y1
        return min(lim, TITLE[1]) if x + w > TITLE[0] else lim

    def cards(cols, maxl, tb):
        w = snap((x1 - x0 - (cols - 1) * 7.62) / cols - 1, P)
        out, y, c, row_bottom = [], top, 0, None
        for i, pg in enumerate(pages):
            lines = []
            for b in pg["blocks"]:
                lines += wrap("- " + b["name"], w - 3.0, NOTE_FONT)
            if len(lines) > maxl:
                lines = lines[:maxl - 1] + [f"  ... {len(pg['blocks'])} blocks"]
            h = snap_up(max(10.16, len(lines) * 2.06 + 4.5))
            while True:  # the next column this card fits in (one below is taken: skip it)
                if c == cols:
                    if row_bottom is None:
                        return None
                    y, c, row_bottom = snap_up(row_bottom + 6.35), 0, None
                x = snap(x0 + c * (w + 7.62), P)
                c += 1
                if y + h <= bottom(x, w, tb):
                    break
            row_bottom = max(row_bottom or 0.0, y + h)
            out.append((x, y, w, h, f"Page {i + 2}\n" + "\n".join(lines)))
        return out

    def index(cols, tb):
        w = round(math.floor((x1 - x0 - (cols - 1) * 7.62) / cols / P + 1e-6) * P, 4)
        if max(tw(pg["name"], FONT) for pg in pages) * 1.1 > w + 5.08:  # a name may reach into the column gap
            return None
        out, i = [], 0
        for c in range(cols):
            x, y = snap(x0 + c * (w + 7.62), P), top
            while i < n and y + IDX_H <= bottom(x, w, tb):
                head = f"Page {i + 2}: "
                room = (w - 3.0) / 1.1 - tw(head + " ...", NOTE_FONT)
                ls = wrap(", ".join(b["name"] for b in pages[i]["blocks"]), room, NOTE_FONT)
                first = ls[0] if ls else ""
                while first and tw(first, NOTE_FONT) > room:
                    first = first[:-1]
                more = len(ls) > 1 or (ls and first != ls[0])
                out.append((x, y, w, IDX_H, head + first + (" ..." if more else "")))
                i, y = i + 1, round(y + IDX_PITCH, 4)
        return out if i == n else None

    cols = 5 if n > 18 else 4 if n > 8 else 3 if n > 4 else 2 if n > 1 else 1
    maxl = 3 if n > 12 else 6
    tries = [("cards", cols, maxl)] + ([("cards", cols, 2)] if maxl > 2 else []) + [("index", 4, 0), ("index", 5, 0)]
    lay = style = tb = None
    for tb in ([tree_box, None] if tree_box else [None]):
        for style, c, m in tries:
            lay = cards(c, m, tb) if style == "cards" else index(c, tb)
            if lay:
                break
        if lay:
            break
    if not lay:
        raise ValueError(f"schgen: the overview page is full ({n} sheets)")

    f = Frag()
    f.texts.append({"text": g.title or "Schematic", "x": x0, "y": y0 + 2, "size": 3.0, "bold": True, "italic": False,
                    "justify": "left"})
    f.texts.append({"text": f"{len(pages) + 1} sheets: this overview, then one sheet per function. Nets between sheets are "
                            "global labels; power rails are power symbols.", "x": x0, "y": y0 + 7, "size": NOTE_FONT,
                    "bold": False, "italic": True, "justify": "left"})
    if tb:  # bottom left, clear of the title block
        f.texts.append({"text": "\n".join(tlines), "x": x0, "y": ty, "size": NOTE_FONT, "bold": False,
                        "italic": False, "justify": "left top"})
    card = style == "cards"
    name_fx = "(font (size 1.524 1.524) (bold yes))" if card else "(font (size 1.27 1.27))"
    file_fx = "(justify left top)" if card else "(justify left top) (hide yes)"
    syms = []
    for i, ((x, y, w, h, text), pg, fn, su) in enumerate(zip(lay, pages, files, sheet_uuids)):
        syms.append(f'\t(sheet (at {_f(x)} {_f(y)}) (size {_f(w)} {_f(h)}) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)\n'
                    f'\t\t(stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0.0000)) (uuid "{su}")\n'
                    f'\t\t(property "Sheetname" "{_q(pg["name"])}" (at {_f(x)} {_f(y - 0.7)} 0)\n'
                    f'\t\t\t(effects {name_fx} (justify left bottom)))\n'
                    f'\t\t(property "Sheetfile" "{_q(fn)}" (at {_f(x)} {_f(y + h + 0.6)} 0)\n'
                    f'\t\t\t(effects (font (size 1.27 1.27)) {file_fx}))\n'
                    f'\t\t(instances (project "{_q(g.project)}" (path "/{root}" (page "{i + 2}")))))\n')
        f.texts.append({"text": text, "x": x + 1.5, "y": y + (1.5 if card else 1.9), "size": NOTE_FONT,
                        "bold": False, "italic": False, "justify": "left top"})
        f.boxes.append((x, y - 2.5, x + w, y + h + (2.0 if card else 0.4)))
    return f, "".join(syms)


def ensure_power_symbols(pdir, lib):
    """the board's own symbol library carries schgen's power symbols (older build scripts write it before symgen had
    them; ERC compares the schematic's symbols with the library)"""
    p = os.path.join(pdir, f"{lib}.kicad_sym")
    if not os.path.exists(p):
        return
    txt = open(p).read()
    missing = [n for n in symgen.POWER_SYMBOLS if f'(symbol "{n}"' not in txt]
    if not missing:
        return
    i = txt.rstrip().rfind(")")
    txt = txt[:i] + "".join(symgen.power_symbol(n) for n in missing) + txt[i:]
    open(p, "w").write(txt)
