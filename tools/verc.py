#!/usr/bin/env python3
"""Voltage-domain ERC + power budget + thermal budget.

Reads a board's circuit_graph.json, the per-pin spec tables in specs/parts/,
and the board's erc.yaml. KiCad's ERC only checks that pins are connected;
this checks that what they are connected to is within the datasheet limits.

  verc.py boards/<board>                    # report to stdout, exit 1 on errors
  verc.py boards/<board> --md out.md     # also write the markdown report
  verc.py boards/<board> --strict        # NO_SPEC / warnings become errors

Model
-----
* Every net gets a DC voltage interval [lo, hi].
* Hard sources: board rails (erc.yaml), ground, LDO outputs (vout +- tol),
  buck outputs (vout from the FB divider actually in the netlist).
* Ferrite beads, inductors and 0-ohm resistors join nets into one rail tree;
  each bead drops I*DCR, which lowers `lo` downstream.
* Soft nets (signals) take the union of what can drive them: outputs
  ([0, V(ref)]), resistors to other nets (pull-ups pass the other side's
  interval), LEDs/diodes in the forward direction (hi - vf_min).
* Supply pins must lie inside [min, max]; input/io pins must stay <= max
  (INPUT_MAX) and <= abs_max (ABS_MAX) - both errors. Expressions like VDD+0.3 use the ref pin's
  lowest voltage (worst case).
* Power leaving the board: current drawn out through connector pins is declared per pin in erc.yaml
  `connector_loads` (mA) and counts like any load (rail budget, regulator rating, thermal budget). A
  regulator output that reaches a connector pin without a declared load is a warning
  (CONN_LOAD_UNDECLARED) that says how much the regulator can supply - its rating and its thermal limit
  at the worst-case input voltage and ambient.
"""
import argparse, copy, glob, json, math, os, re, sys
from collections import defaultdict

import yaml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SPEC_DIR = os.path.join(ROOT, "specs", "parts")

ERR, WARN, INFO = "ERROR", "WARN", "INFO"
# usual thick-film chip resistor ratings by package (W), larger packages first so 2512 is not read as 0251...
RES_PKG_W = [("2512", 1.0), ("2010", 0.75), ("1218", 1.0), ("1210", 0.5), ("1206", 0.25), ("0805", 0.125),
             ("0603", 0.1), ("0402", 0.0625), ("0201", 0.05), ("01005", 0.031)]
# a resistor above this share of its rating is a warning (the usual derating for chip resistors)
RES_DERATE = 0.6
# a rail whose maximum is within this of the lowest absolute maximum on it has no room for a hot-plug / surge transient
RAIL_HEADROOM = 0.15
# a resistor up to this joins two nets into one rail (a current shunt), with its value as the series resistance
SHUNT_MAX_OHM = 0.1


# ---------------------------------------------------------------- utilities
def parse_value(s):
    """'76.8k' -> 76800, '4k7' -> 4700, '0R' -> 0, '150' -> 150, '10u' -> 1e-5."""
    if s is None:
        return None
    s = str(s).strip().replace("Ω", "").replace("ohm", "").replace("µ", "u").replace("μ", "u")
    m = re.match(r"^\s*([0-9]*\.?[0-9]+)\s*([pnumkKMR]?)([0-9]*)", s)
    if not m:
        return None
    num, suf, frac = m.groups()
    mult = {"p": 1e-12, "n": 1e-9, "u": 1e-6, "m": 1e-3, "k": 1e3, "K": 1e3,
            "M": 1e6, "R": 1, "": 1}[suf]
    v = float(num + ("." + frac if frac and "." not in num else frac)) if frac else float(num)
    return v * mult


def fmt_iv(iv):
    if iv is None:
        return "?"
    lo, hi = iv
    return f"{lo:.3g}" if abs(hi - lo) < 1e-9 else f"{lo:.3g}..{hi:.3g}"


class Expr:
    """number | PIN | PIN+x | PIN-x | k*PIN — evaluated against pin voltages."""
    RX = re.compile(r"^\s*(?:([0-9.]+)\s*\*\s*)?([A-Za-z_][A-Za-z0-9_+\-/]*?)\s*(?:([+-])\s*([0-9.]+))?\s*$")

    def __init__(self, raw):
        self.raw = raw

    def eval(self, pinv, worst):
        """pinv(name) -> interval; worst='lo' uses the ref's lowest value."""
        if self.raw is None:
            return None
        if isinstance(self.raw, (int, float)):
            return float(self.raw)
        m = self.RX.match(str(self.raw))
        if not m:
            raise ValueError(f"bad expression {self.raw!r}")
        k, name, sign, off = m.groups()
        iv = pinv(name)
        if iv is None:
            return None
        base = iv[0] if worst == "lo" else iv[1]
        v = (float(k) if k else 1.0) * base
        if sign:
            v += float(off) if sign == "+" else -float(off)
        return v


# ---------------------------------------------------------------- sexpr / symbols
def _tokens(txt):
    for m in re.finditer(r'\(|\)|"(?:[^"\\]|\\.)*"|[^\s()]+', txt):
        yield m.group(0)


def parse_sexpr(txt):
    stack, cur = [], []
    for t in _tokens(txt):
        if t == "(":
            stack.append(cur); cur = []
        elif t == ")":
            done = cur; cur = stack.pop(); cur.append(done)
        else:
            cur.append(t[1:-1] if t.startswith('"') else t)
    return cur


def symbol_pins(board_dir):
    """{symbol_name: {pin_number: pin_name}} from every .kicad_sym in the project."""
    out = {}
    for path in glob.glob(os.path.join(board_dir, "project", "**", "*.kicad_sym"), recursive=True):
        try:
            tree = parse_sexpr(open(path, errors="replace").read())
        except Exception:
            continue
        lib = tree[0] if tree else []
        for node in lib:
            if isinstance(node, list) and node and node[0] == "symbol":
                pins = {}

                def walk(n):
                    for ch in n:
                        if isinstance(ch, list) and ch:
                            if ch[0] == "pin":
                                nm = next((c[1] for c in ch if isinstance(c, list) and c and c[0] == "name"), None)
                                no = next((c[1] for c in ch if isinstance(c, list) and c and c[0] == "number"), None)
                                if no is not None:
                                    pins[no] = nm
                            else:
                                walk(ch)
                walk(node)
                out[node[1]] = pins
    return out


# ---------------------------------------------------------------- specs
def spec_dirs(board_dir=None):
    """where a board's part specs come from, the first one wins: the board's own (specs/parts/, specs/ - a site board
    keeps its specs there, next to the datasheets in research/), then the workbench's specs/parts/.
    In a board's workspace (tools/ws.sh run, bin/kicad's image) specs/ is the workbench's folder; the board's own is
    linked beside it as board_specs/. Without that link every step that runs there saw none of the specs a board keeps
    itself: the power-loop review of a board with 76 of its own said LOOPS_OK with nothing reviewed (4 errors and 55
    warnings when given the board's folder)."""
    out = []
    if board_dir:
        own = "board_specs" if os.path.isdir(os.path.join(board_dir, "board_specs")) else "specs"
        out = [os.path.join(board_dir, own, "parts"), os.path.join(board_dir, own)]
    # PCBW_SPECS=board (the site's job image): only the board's own specs - written from the datasheets it keeps
    if board_dir and os.environ.get("PCBW_SPECS") == "board":
        return out
    return out + [SPEC_DIR]


def load_specs(spec_dir=SPEC_DIR):
    """the specs of one folder or of a list of folders (earlier ones win: spec_dirs); (specs, index by MPN / match)"""
    dirs = spec_dir if isinstance(spec_dir, (list, tuple)) else [spec_dir]
    specs, index = [], {}
    for d in reversed(dirs):
        for path in sorted(glob.glob(os.path.join(d, "*.yaml"))):
            s = _read_spec(path)
            if not isinstance(s, dict) or not (s.get("mpn") or s.get("match")):
                continue
            s["_file"] = os.path.relpath(path, ROOT)
            s["pins"] = {str(k): v for k, v in (s.get("pins") or {}).items()}
            specs.append(s)
            for key in [s.get("mpn")] + list(s.get("match") or []):
                if key:
                    index[str(key).upper()] = s
    return specs, index


_SPEC_CACHE = {}
_LOADER = getattr(yaml, "CSafeLoader", yaml.SafeLoader)


def _read_spec(path):
    """a spec file parsed (libyaml when there), cached per path / mtime / size; a fresh copy each time"""
    st = os.stat(path)
    key = (os.path.abspath(path), st.st_mtime_ns, st.st_size)
    if key not in _SPEC_CACHE:
        with open(path) as f:
            _SPEC_CACHE[key] = yaml.load(f, Loader=_LOADER) or {}
    return copy.deepcopy(_SPEC_CACHE[key])


def source_text(src):
    """a spec's source as one line: the PDF (file in the board or url) and its sha256, or the old free text"""
    if isinstance(src, dict):
        where = src.get("file") or src.get("url") or "?"
        return f"{where} (sha256 {str(src.get('sha256', '?'))[:12]}...)" + (f", {src['title']}" if src.get("title") else "")
    return str(src) if src else "NO SOURCE CITED"


def spec_for(comp, index):
    sym = comp.get("lib_id", "").split(":")[-1]
    for key in (comp.get("mpn"), comp.get("value"), comp.get("lcsc"), sym):
        if key and str(key).upper() in index:
            return index[str(key).upper()]
    return None


def passive_kind(ref, spec):
    if spec and spec.get("kind") in ("bead", "led", "diode", "crystal", "connector"):
        return spec["kind"]
    p = re.match(r"[A-Z#]+", ref).group(0) if re.match(r"[A-Z#]+", ref) else ""
    return {"R": "resistor", "C": "capacitor", "L": "inductor", "FB": "bead",
            "LED": "led", "D": "diode", "Y": "crystal", "J": "connector",
            "P": "connector", "TP": "connector"}.get(p)


def verc_cap_value(b, cap):
    """a capacitor's value in farads (its netlist value), or None"""
    return parse_value(b.comps[cap].get("value"))


# ---------------------------------------------------------------- core
class Board:
    def __init__(self, board_dir, spec_dir=SPEC_DIR, graph=None, cfg=None):
        self.dir = board_dir
        self.g = graph if graph is not None else json.load(
            open(os.path.join(board_dir, "run", "state", "circuit_graph.json")))
        cfg_path = os.path.join(board_dir, "erc.yaml")
        self.cfg = cfg if cfg is not None else (
            yaml.safe_load(open(cfg_path)) if os.path.exists(cfg_path) else {}) or {}
        self.specs, self.index = load_specs(spec_dirs(board_dir) if spec_dir == SPEC_DIR else spec_dir)
        self.syms = symbol_pins(board_dir) if graph is None else {}
        self.findings = []
        self.comps = {c["ref"]: c for c in self.g["components"] if not c["ref"].startswith("#")}
        self.pin_net = {}
        self.net_pins = defaultdict(list)
        for n in self.g["nets"]:
            for p in n["pins"]:
                ref, pin = p.split(".", 1)
                if ref.startswith("#"):
                    continue
                self.pin_net[(ref, pin)] = n["name"]
                self.net_pins[n["name"]].append((ref, pin))
        self.nc = set()
        for x in self.g.get("no_connects") or []:
            if isinstance(x, str) and "." in x:
                self.nc.add(tuple(x.split(".", 1)))
        self.spec = {r: spec_for(c, self.index) for r, c in self.comps.items()}
        self.kind = {r: passive_kind(r, self.spec[r]) for r in self.comps}
        self.ov = self.cfg.get("overrides") or {}
        self.waived = {w["id"]: w.get("why", "") for w in self.cfg.get("waive") or []}
        # erc.yaml connector_loads: {"J2.3": 80 | {i: 80, why: ...}} - mA drawn out of the board through that pin
        self.conn_loads = {}
        for k, v in (self.cfg.get("connector_loads") or {}).items():
            ref, _, pin = str(k).partition(".")
            i, why = (v.get("i"), v.get("why", "")) if isinstance(v, dict) else (v, "")
            self.conn_loads[(ref, pin)] = (float(i or 0), why)

    # -------------------------------------------------------------- helpers
    def add(self, sev, code, ref, msg, pin=None):
        fid = f"{code}:{ref}" + (f".{pin}" if pin else "")
        if fid in self.waived or f"{code}:{ref}" in self.waived:
            sev = INFO
            msg += f"  [waived: {self.waived.get(fid) or self.waived.get(f'{code}:{ref}')}]"
        self.findings.append({"sev": sev, "code": code, "ref": ref, "pin": pin, "msg": msg, "id": fid})
        return sev

    def pins_of(self, ref):
        return {pin: net for (r, pin), net in self.pin_net.items() if r == ref}

    def pinspec(self, ref, pin):
        s = self.spec.get(ref)
        return (s or {}).get("pins", {}).get(pin) if s else None

    def pin_by_name(self, ref, name):
        s = self.spec.get(ref) or {}
        for no, ps in s.get("pins", {}).items():
            if str(ps.get("name", "")).upper() == str(name).upper():
                return no
        return name if name in (s.get("pins") or {}) else None

    def net_of(self, ref, pin_or_name):
        pin = self.pin_by_name(ref, pin_or_name) or pin_or_name
        return self.pin_net.get((ref, pin))

    def two_term(self, ref):
        p = self.pins_of(ref)
        return p.get("1"), p.get("2")

    def res_value(self, ref):
        return parse_value(self.comps[ref].get("value"))

    # -------------------------------------------------------------- rail trees
    def build_links(self):
        """Union nets joined by beads/inductors/0R - and current shunts (resistors up to SHUNT_MAX_OHM, their value
        as the DCR) - into rail trees: a 20 mOhm sense resistor does not make a rail into two."""
        self.links = []  # (ref, netA, netB, dcr_ohm)
        for r, k in self.kind.items():
            rv = self.res_value(r) if k == "resistor" else None
            if k in ("bead", "inductor") or (k == "resistor" and rv is not None and rv <= SHUNT_MAX_OHM):
                a, b = self.two_term(r)
                if a and b:
                    s = self.spec.get(r) or {}
                    dcr = float(self.ov.get(r, {}).get("dcr", s.get("dcr", rv or 0.0)))
                    self.links.append((r, a, b, dcr))
        self.adj = defaultdict(list)
        for r, a, b, d in self.links:
            self.adj[a].append((b, r, d)); self.adj[b].append((a, r, d))

    def ground_nets(self):
        g = set()
        for (r, p), n in self.pin_net.items():
            ps = self.pinspec(r, p)
            if ps and ps.get("type") == "ground":
                g.add(n)
        for n in self.net_pins:
            if re.fullmatch(r"A?GND[A-Z0-9_]*|VSS[A-Z]*|0V", n, re.I):
                g.add(n)
        return g

    def sources(self):
        """{net: (lo, hi, source_ref, info)} hard sources before bead drops."""
        src = {}
        for n in self.gnd:
            src[n] = (0.0, 0.0, "GND", {})
        for n, r in (self.cfg.get("rails") or {}).items():
            src[n] = (float(r["min"]), float(r["max"]), "external", r)
        for ref, s in self.spec.items():
            if not s:
                continue
            ov = self.ov.get(ref, {})
            if s.get("kind") == "ldo":
                out = self.net_of(ref, s.get("out", "OUT")) or next(
                    (self.pin_net.get((ref, no)) for no, ps in s["pins"].items()
                     if ps.get("type") == "supply_out"), None)
                vout = float(ov.get("vout", s.get("vout", 0)))
                tol = float(s.get("vout_tol", 0.02))
                if out and vout:
                    lo, hi = vout * (1 - tol), vout * (1 + tol)
                    info = {"kind": "ldo"}
                    # out of regulation: output follows Vin - dropout (needs Vin, known
                    # from the previous solve_power iteration)
                    vin_net = self.net_of(ref, s.get("in", "IN")) or self.net_of(ref, "VIN")
                    vin = getattr(self, "net_iv", {}).get(vin_net)
                    if vin:
                        d = float(s.get("dropout", 0))
                        imax = float(s.get("iout_max", 0) or 0)
                        if imax and d:
                            d *= max(getattr(self, "reg_out_load", {}).get(ref, 0) / imax, 0.1)
                        if vin[0] - d < lo:
                            lo = max(0.0, vin[0] - d)
                            info["dropout_limited"] = True
                    src[out] = (lo, hi, ref, info)
            elif s.get("kind") == "buck":
                res = self.buck_vout(ref, s)
                if res:
                    out, lo, hi, info = res
                    src[out] = (lo, hi, ref, info)
        return src

    def buck_vout(self, ref, s):
        fb = self.net_of(ref, s.get("fb", "FB"))
        if not fb:
            self.add(ERR, "BUCK_NO_FB", ref, "buck FB pin unconnected")
            return None
        rs = [r for r, k in self.kind.items() if k == "resistor" and fb in self.two_term(r)]
        top = bot = None
        for r in rs:
            a, b = self.two_term(r)
            other = b if a == fb else a
            if other in self.gnd:
                bot = (r, self.res_value(r))
            else:
                top = (r, self.res_value(r), other)
        if not (top and bot):
            self.add(ERR, "BUCK_DIVIDER", ref, f"cannot find FB divider on {fb} (resistors: {rs})")
            return None
        vref = float(s.get("vref", 0.6))
        vtol = float(s.get("vref_tol", 0.015)) + 0.01  # + 1 % resistors
        vout = vref * (1 + top[1] / bot[1])
        info = {"kind": "buck", "divider": f"{top[0]}={top[1]:g} / {bot[0]}={bot[1]:g}",
                "vout": vout}
        return top[2], vout * (1 - vtol), vout * (1 + vtol), info

    # -------------------------------------------------------------- loads
    def supply_loads(self):
        """{net: [(ref, pin, mA)]} static loads from spec i_max + overrides."""
        loads = defaultdict(list)
        for (r, p), n in self.pin_net.items():
            ps = self.pinspec(r, p)
            if ps and ps.get("type") == "supply":
                i = float(self.ov.get(r, {}).get(f"i_{p}", ps.get("i_max", 0) or 0))
                if "duty" in self.ov.get(r, {}):
                    i *= float(self.ov[r]["duty"])
                if i:
                    loads[n].append((r, p, i))
        for r, o in self.ov.items():
            if "i" in o and r in self.comps:
                n = self.load_net_for(r)
                if n:
                    loads[n].append((r, "*", float(o["i"])))
        for (r, p), (i, _why) in self.conn_loads.items():
            n = self.pin_net.get((r, p))
            if n and i:
                loads[n].append((r, p, i))
        return loads

    def load_net_for(self, ref):
        """For an LED/extra load override: the supply-side net."""
        p = self.pins_of(ref)
        if self.kind.get(ref) in ("led", "diode"):
            return p.get(self.anode_pin(ref))
        return next(iter(p.values()), None)

    def anode_pin(self, ref):
        s = self.spec.get(ref) or {}
        for no, ps in (s.get("pins") or {}).items():
            if str(ps.get("name", "")).upper() in ("A", "ANODE"):
                return no
        return "2"  # KiCad Device:LED / Device:D: 1 = K, 2 = A

    def solve_power(self):
        """Walk each rail tree from its source; compute currents, drops, loads."""
        self.net_iv = {}
        self.origin, self.lo_origin, self.root_iv = {}, {}, {}
        self.reg_out_load = {}
        loads = self.supply_loads()
        self.bead_rows = []
        # regulators feeding from a net add their input current as a load there.
        # Do this in dependency order: repeat until stable (few iterations).
        reg_in = {}
        for it in range(8):
            src = self.sources()
            self.rails = []
            extra = defaultdict(list)
            for ref, (net, i_in) in reg_in.items():
                extra[net].append((ref, "in", i_in))
            reg_out_load = {}
            self.bead_rows = []
            visited = set()
            for net, (lo, hi, sref, info) in src.items():
                if net in visited or net in self.gnd:
                    continue
                tree_nets, parent = [net], {net: None}
                stack = [net]
                while stack:
                    x = stack.pop()
                    for y, r, d in self.adj[x]:
                        if y not in parent and y not in self.gnd:
                            parent[y] = (x, r, d); tree_nets.append(y); stack.append(y)
                visited |= set(tree_nets)

                def subtree_load(n):
                    tot = sum(i for _, _, i in loads.get(n, []) + extra.get(n, []))
                    for y, r, d in self.adj[n]:
                        if parent.get(y) and parent[y][0] == n and parent[y][1] == r:
                            tot += subtree_load(y)
                    return tot

                total = subtree_load(net)
                reg_out_load[sref] = reg_out_load.get(sref, 0) + total
                # voltages with drops
                drop = {net: 0.0}
                for y in tree_nets[1:]:
                    x, r, d = parent[y]
                    i = subtree_load(y)
                    drop[y] = drop.get(x, 0.0) + i * 1e-3 * d
                    s = self.spec.get(r) or {}
                    self.bead_rows.append((r, x, y, i, d, i * 1e-3 * d, s.get("i_rated")))
                for y in tree_nets:
                    self.net_iv[y] = (lo - drop[y], hi)
                    # rail origin: V(y) = V(root) - drop, same operating point
                    self.origin[y] = {(net, 0.0)}
                    self.lo_origin[y] = (net, -drop[y])
                self.root_iv[net] = (lo, hi)
                self.rails.append({"net": net, "source": sref, "lo": lo, "hi": hi, "info": info,
                                   "nets": tree_nets, "load_mA": total,
                                   "loads": [(n, x) for n in tree_nets for x in loads.get(n, []) + extra.get(n, [])]})
            # regulator input currents for next iteration
            new_in = {}
            for ref, s in self.spec.items():
                if not s or s.get("kind") not in ("ldo", "buck"):
                    continue
                vin_net = self.net_of(ref, s.get("in", "IN")) or self.net_of(ref, "VIN")
                iout = reg_out_load.get(ref, 0.0)
                if not vin_net:
                    continue
                if s["kind"] == "ldo":
                    i_in = iout + float(s.get("iq", 0))
                else:
                    vin_iv = self.net_iv.get(vin_net)
                    rail = next((r for r in self.rails if r["source"] == ref), None)
                    if not vin_iv or not rail:
                        continue
                    eff = float(s.get("efficiency", 0.85))
                    i_in = rail["hi"] * iout / (eff * vin_iv[0]) + float(s.get("iq", 0))
                new_in[ref] = (vin_net, i_in)
            self.reg_out_load = reg_out_load
            if new_in == reg_in and it > 1:
                break
            reg_in = new_in
        self.reg_out_load = reg_out_load
        self.reg_in = reg_in
        for n in self.gnd:
            self.net_iv[n] = (0.0, 0.0)

    # -------------------------------------------------------------- signals
    def solve_signals(self):
        hard = set(self.net_iv)
        ext_levels = self.cfg.get("levels") or {}
        for n, lv in ext_levels.items():
            if "rail" in lv:  # driven / pulled up from one of our rails (e.g. the carrier from the CM 3.3 V output)
                rn = lv["rail"]
                self.net_iv[n] = (0.0, self.net_iv[rn][1])
                self.origin[n] = set(self.origin.get(rn) or {(rn, 0.0)})
            else:
                self.net_iv[n] = (float(lv.get("min", 0)), float(lv["max"]))
            hard.add(n)
        for _ in range(20):
            changed = False
            contrib = defaultdict(list)
            orig = defaultdict(set)
            for (r, p), n in self.pin_net.items():
                if n in hard:
                    continue
                ps = self.pinspec(r, p)
                s = self.spec.get(r) or {}
                typ = (ps or {}).get("type")
                if typ in ("output", "io"):  # io pins (GPIO) can drive their net to V(ref)
                    ref = ps.get("ref") or s.get("vdd", "VDD")
                    rv = self.pin_voltage(r, ref)
                    if rv:
                        contrib[n].append((0.0, rv[1]))
                        orig[n] |= self.origin.get(self.net_of(r, ref), {(None, rv[1])})
            for r, k in self.kind.items():
                a, b = self.two_term(r)
                if not (a and b):
                    continue
                if k == "resistor" and self.res_value(r):
                    for x, y in ((a, b), (b, a)):
                        if y not in hard and x in self.net_iv:
                            contrib[y].append(self.net_iv[x])
                            orig[y] |= self.origin.get(x, {(None, self.net_iv[x][1])})
                elif k in ("led", "diode"):
                    ap = self.anode_pin(r)
                    an, cn = self.pins_of(r).get(ap), self.pins_of(r).get("1" if ap == "2" else "2")
                    s = self.spec.get(r) or {}
                    vf = float(s.get("vf_min", 1.6 if k == "led" else 0.2))
                    if cn and cn not in hard and an in self.net_iv:
                        lo, hi = self.net_iv[an]
                        contrib[cn].append((0.0, max(0.0, hi - vf)))
                        orig[cn] |= {(rt, off - vf) for rt, off in self.origin.get(an, {(None, hi)})}
            for n, ivs in contrib.items():
                lo = min(i[0] for i in ivs); hi = max(i[1] for i in ivs)
                old = self.net_iv.get(n)
                new = (min(lo, old[0]), max(hi, old[1])) if old else (lo, hi)
                if new != old or orig[n] - self.origin.get(n, set()):
                    self.net_iv[n] = new; changed = True
                    self.origin[n] = self.origin.get(n, set()) | orig[n]
            if not changed:
                break

    def correlated_hi(self, ref, net, raw):
        """Worst signal voltage relative to a PIN+x limit, honouring rail origins.

        Returns (excess_V, detail) where excess > 0 is a violation, or None when
        the expression is not of the form PIN+x / PIN-x / PIN."""
        if not isinstance(raw, str):
            return None
        m = Expr.RX.match(raw)
        if not m or m.group(1):  # k*PIN is not offset-correlated
            return None
        name, sign, off = m.group(2), m.group(3), m.group(4)
        x = (float(off) if sign == "+" else -float(off)) if sign else 0.0
        rnet = self.net_of(ref, name)
        if not rnet or rnet not in self.lo_origin or net not in self.origin:
            return None
        rroot, rdrop = self.lo_origin[rnet]
        worst, detail = None, ""
        for root, o in self.origin[net]:
            if root is not None and root == rroot:
                ex = o - (rdrop + x)          # same rail, same operating point
                ex = ex if ex > 0.01 else ex - 1  # <=10 mV of bead-drop skew is noise
                d = f"same rail {root}: signal {o * 1000:+.0f} mV vs {name} {rdrop * 1000:+.0f} mV{x:+.2f} V"
            else:
                shi = (self.root_iv[root][1] + o) if root in self.root_iv else o
                lim = self.root_iv[rroot][0] + rdrop + x
                ex = shi - lim
                d = f"{root or 'signal'} up to {shi:.3f} V vs {name} min {lim - x:.3f} V{x:+.2f} V"
            if worst is None or ex > worst:
                worst, detail = ex, d
        return (worst, detail) if worst is not None else None

    def pin_voltage(self, ref, pin_or_name):
        n = self.net_of(ref, pin_or_name)
        return self.net_iv.get(n) if n else None

    # -------------------------------------------------------------- checks
    def check(self):
        for (r, p) in self.conn_loads:
            if (r, p) not in self.pin_net:
                self.add(ERR, "CONN_LOAD_PIN", r, f"erc.yaml connector_loads names {r}.{p}, which is no connected "
                         "pin of the netlist", p)
        self.gnd = self.ground_nets()
        self.build_links()
        self.solve_power()
        self.solve_signals()
        self.pin_rows = []
        for ref, c in sorted(self.comps.items(), key=lambda kv: natkey(kv[0])):
            s = self.spec[ref]
            k = self.kind[ref]
            if not s:
                if k in ("resistor", "capacitor", "inductor", "bead", "led", "diode", "crystal"):
                    continue
                self.add(WARN, "NO_SPEC", ref, f"no spec for {c.get('mpn') or c.get('value')} "
                         f"({c.get('lib_id')}) — add specs/parts/<mpn>.yaml")
                continue
            self.check_symbol(ref, s)
            used = self.pins_of(ref)
            for pin, ps in s["pins"].items():
                self.check_pin(ref, pin, ps, used.get(pin))
            for pin in used:
                if pin not in s["pins"] and s.get("kind") not in ("connector",):
                    self.add(WARN, "SPEC_PIN_MISSING", ref, f"pin {pin} (net {used[pin]}) not in {s['_file']}", pin)
        self.check_outputs()
        self.check_regulators()
        self.check_beads()
        self.check_thermal()
        self.check_resistor_power()
        self.check_rail_abs_max()
        self.check_opto_feedback()
        self.check_dac_range()
        self.check_tl431_bias()
        self.check_connector_power()
        self.check_crystals()
        return self

    def check_symbol(self, ref, s):
        sym = self.comps[ref].get("lib_id", "").split(":")[-1]
        pins = self.syms.get(sym)
        if not pins or s.get("kind") == "connector":
            return
        for no, ps in s["pins"].items():
            if no not in pins:
                self.add(WARN, "SYM_PIN", ref, f"spec pin {no} ({ps.get('name')}) absent in symbol {sym}", no)
            else:
                a, b = norm_name(pins[no]), norm_name(ps.get("name"))
                if a and b and a != b and a not in b and b not in a:
                    self.add(WARN, "SYM_NAME", ref, f"pin {no}: symbol says {pins[no]!r}, spec says {ps.get('name')!r}", no)
        for no in pins:
            if no not in s["pins"]:
                self.add(WARN, "SPEC_PIN_MISSING", ref, f"symbol pin {no} ({pins[no]}) not in {s['_file']}", no)

    def check_pin(self, ref, pin, ps, net):
        typ = ps.get("type", "passive")
        name = ps.get("name", pin)
        iv = self.net_iv.get(net) if net else None
        row = {"ref": ref, "pin": pin, "name": name, "type": typ, "net": net or "-",
               "v": fmt_iv(iv), "limit": "", "status": "ok"}
        self.pin_rows.append(row)
        def pv_for(worst):
            # A limit referenced to a pin on the SAME net (VREF+ <= VDDA, both on
            # +1V8D) is correlated: compare at the same sample, not worst vs worst.
            def pv(nm):
                if net and self.net_of(ref, nm) == net and iv:
                    v = iv[1] if worst == "lo" else iv[0]
                    return (v, v)
                return self.pin_voltage(ref, nm)
            return pv

        def ev(key, worst):
            try:
                return Expr(ps.get(key)).eval(pv_for(worst), worst)
            except ValueError as e:
                self.add(ERR, "SPEC_EXPR", ref, str(e), pin)
                return None

        if not net:
            if (ref, pin) in self.nc or typ in ("nc", "passive", "bus") and ps.get("nc_ok", True):
                row["status"] = "nc"
                if typ in ("supply", "ground") and (ref, pin) in self.nc:
                    self.add(ERR, "SUPPLY_NC", ref, f"{name} ({typ}) marked no-connect", pin)
                    row["status"] = "ERROR"
                return
            if typ in ("supply", "ground"):
                self.add(ERR, "SUPPLY_UNCONNECTED", ref, f"{name} ({typ}) is not connected", pin)
                row["status"] = "ERROR"
            elif ps.get("requires") == "connected":
                self.add(WARN, "UNCONNECTED", ref, f"{name} must not float", pin)
                row["status"] = "WARN"
            else:
                row["status"] = "nc"
            return
        if ps.get("cap"):
            self.check_cap(ref, pin, name, net, ps["cap"], row)
        if typ == "ground":
            if net not in self.gnd:
                self.add(ERR, "GROUND_PIN", ref, f"{name} is ground but on net {net} ({fmt_iv(iv)})", pin)
                row["status"] = "ERROR"
            return
        if typ in ("supply", "input", "io", "analog", "supply_in"):
            vmin, vmax, amax = ev("min", "hi"), ev("max", "lo"), ev("abs_max", "lo")
            row["limit"] = " ".join(x for x in (
                f"min {vmin:.3g}" if vmin is not None else "",
                f"max {vmax:.3g}" if vmax is not None else "",
                f"abs {amax:.3g}" if amax is not None else "") if x)
            if iv is None:
                if typ == "supply":
                    self.add(ERR, "UNPOWERED", ref, f"{name} on {net}: no voltage source reaches this net", pin)
                    row["status"] = "ERROR"
                elif typ in ("input", "analog") and self.is_undriven(net):
                    self.add(WARN, "UNDRIVEN", ref, f"{name} on {net}: nothing drives this input "
                             f"(declare external levels in erc.yaml `levels:`)", pin)
                    row["status"] = "WARN"
                else:
                    row["status"] = "?"
                return
            lo, hi = iv
            bad = []
            cor = {k: self.correlated_hi(ref, net, ps.get(k)) for k in ("max", "abs_max")} \
                if typ != "supply" else {}
            if cor.get("abs_max"):
                ex, d = cor["abs_max"]
                if ex > 0:
                    bad.append((ERR, "ABS_MAX", f"{name} on {net} exceeds abs max {ps.get('abs_max')} by {ex * 1000:.0f} mV ({d})"))
                amax = None
            if cor.get("max"):
                ex, d = cor["max"]
                if ex > 0:
                    bad.append((ERR, "INPUT_MAX", f"{name} on {net} exceeds operating max {ps.get('max')} by {ex * 1000:.0f} mV ({d})"))
                vmax = None
            if amax is not None and hi > amax + 1e-9:
                bad.append((ERR, "ABS_MAX", f"{name} on {net} reaches {hi:.3g} V > abs max {amax:.3g} V ({ps.get('abs_max')})"))
            if typ == "supply":
                if vmin is not None and lo < vmin - 1e-9:
                    bad.append((ERR, "SUPPLY_RANGE", f"{name} on {net} = {fmt_iv(iv)} V, below min {vmin:.3g} V"))
                if vmax is not None and hi > vmax + 1e-9:
                    bad.append((ERR, "SUPPLY_RANGE", f"{name} on {net} = {fmt_iv(iv)} V, above max {vmax:.3g} V"))
            else:
                if vmax is not None and hi > vmax + 1e-9 and not any(b[1] == "ABS_MAX" for b in bad):
                    # outside recommended operating conditions = out of spec (not
                    # "just a warning"); marginal cases get a reasoned waiver
                    bad.append((ERR, "INPUT_MAX", f"{name} on {net} reaches {hi:.3g} V > operating max {vmax:.3g} V ({ps.get('max')})"))
            for sev, code, msg in bad:
                self.add(sev, code, ref, msg, pin)
            if bad:
                row["status"] = bad[0][0]

    def check_cap(self, ref, pin, name, net, rng, row):
        """Required capacitance (uF) from this net to ground, e.g. regulator bypass."""
        lo, hi = float(rng[0]), float(rng[1])
        caps = [(r, parse_value(self.comps[r]["value"]) or 0) for r, k in self.kind.items()
                if k == "capacitor" and net in self.two_term(r)
                and any(t in self.gnd for t in self.two_term(r))]
        tot = sum(c for _, c in caps) * 1e6
        row["limit"] = (row["limit"] + f" C {lo:g}..{hi:g}uF").strip()
        if not (lo - 1e-9 <= tot <= hi + 1e-9):
            self.add(ERR, "CAP_VALUE", ref, f"{name} on {net}: {tot:g} uF to GND "
                     f"({', '.join(f'{r}={c * 1e6:g}u' for r, c in caps) or 'none'}), "
                     f"datasheet requires {lo:g}..{hi:g} uF", pin)
            row["status"] = "ERROR"

    def is_undriven(self, net):
        for r, p in self.net_pins[net]:
            ps = self.pinspec(r, p)
            t = (ps or {}).get("type")
            if t in ("output", "io", "supply_out", "bus") or self.kind.get(r) in ("resistor", "connector", "led", "diode"):
                return False
            if not ps and not self.kind.get(r) == "capacitor":
                return False
        return True

    def check_outputs(self):
        for net, pins in self.net_pins.items():
            outs = [(r, p) for r, p in pins if (self.pinspec(r, p) or {}).get("type") == "output"]
            if len(outs) > 1:
                self.add(WARN, "OUTPUT_CONFLICT", outs[0][0], f"net {net} driven by several outputs: {outs}")
            if outs and (net in self.gnd or any(r["net"] == net for r in self.rails)):
                self.add(WARN, "OUTPUT_ON_RAIL", outs[0][0], f"output {outs[0][1]} tied to rail {net}", outs[0][1])

    def check_regulators(self):
        for ref, s in self.spec.items():
            if not s or s.get("kind") not in ("ldo", "buck"):
                continue
            iout = self.reg_out_load.get(ref, 0.0)
            imax = float(s.get("iout_max", 0) or 0)
            if imax:
                pct = 100 * iout / imax
                if pct > 100:
                    self.add(ERR, "REG_OVERLOAD", ref, f"load {iout:.1f} mA > rated {imax:g} mA ({pct:.0f} %)")
                elif pct > 80:
                    self.add(WARN, "REG_HEADROOM", ref, f"load {iout:.1f} mA = {pct:.0f} % of {imax:g} mA")
            vin = self.pin_voltage(ref, s.get("in", "IN")) or self.pin_voltage(ref, "VIN")
            rail = next((r for r in self.rails if r["source"] == ref), None)
            if s["kind"] == "ldo" and vin and rail:
                dropout = float(s.get("dropout", 0))
                if imax and dropout:
                    dropout *= max(iout / imax, 0.1)  # dropout scales ~linearly with load
                head = vin[0] - rail["hi"]
                if head < dropout:
                    self.add(WARN, "LDO_DROPOUT", ref, f"Vin min {vin[0]:.3g} - Vout max {rail['hi']:.3g} = "
                             f"{head * 1000:.0f} mV < dropout {dropout * 1000:.0f} mV at {iout:.0f} mA")
                vmin_in = s.get("vin_min")
                if vmin_in and vin[0] < float(vmin_in):
                    self.add(ERR, "REG_VIN", ref, f"Vin {fmt_iv(vin)} below vin_min {vmin_in}")
            if s["kind"] == "buck" and vin:
                if s.get("vin_min") and vin[0] < float(s["vin_min"]):
                    self.add(ERR, "REG_VIN", ref, f"Vin {fmt_iv(vin)} below vin_min {s['vin_min']}")
                if s.get("vin_max") and vin[1] > float(s["vin_max"]):
                    self.add(ERR, "REG_VIN", ref, f"Vin {fmt_iv(vin)} above vin_max {s['vin_max']}")

    def check_beads(self):
        for r, x, y, i, d, drop, irated in self.bead_rows:
            if irated and i > float(irated):
                self.add(ERR, "BEAD_CURRENT", r, f"{i:.0f} mA through bead > rated {irated} mA")
            elif irated and i > 0.8 * float(irated):
                self.add(WARN, "BEAD_CURRENT", r, f"{i:.0f} mA = {100 * i / float(irated):.0f} % of rated {irated} mA")

    def check_thermal(self):
        ta = float(self.cfg.get("ambient_max", 70))
        self.thermal_rows = []
        for ref, s in sorted(self.spec.items(), key=lambda kv: natkey(kv[0])):
            if not s or not s.get("theta_ja"):
                continue
            p, how = self.dissipation(ref, s)
            if p is None:
                continue
            tj = ta + p * float(s["theta_ja"])
            lim = self.tj_limit(s)
            st = "ok"
            if lim is not None and tj > lim:
                sev = self.add(ERR, "THERMAL", ref, f"Tj {tj:.0f} °C > {lim} °C (P {p * 1000:.0f} mW, θJA {s['theta_ja']} °C/W, Ta {ta:g} °C)")
                st = "WAIVED" if sev == INFO else "ERROR"
            elif lim is not None and tj > lim - 15:
                sev = self.add(WARN, "THERMAL", ref, f"Tj {tj:.0f} °C within 15 °C of {lim} °C (P {p * 1000:.0f} mW)")
                st = "WAIVED" if sev == INFO else "WARN"
            self.thermal_rows.append((ref, s.get("mpn"), p, how, s["theta_ja"], tj, lim, st))

    def dissipation(self, ref, s):
        kind = s.get("kind")
        rail = next((r for r in self.rails if r["source"] == ref), None)
        iout = self.reg_out_load.get(ref, 0.0) * 1e-3
        if kind == "ldo":
            vin = self.pin_voltage(ref, s.get("in", "IN")) or self.pin_voltage(ref, "VIN")
            if not (vin and rail):
                return None, ""
            p = (vin[1] - rail["lo"]) * iout + vin[1] * float(s.get("iq", 0)) * 1e-3
            return p, f"({vin[1]:.2f}-{rail['lo']:.2f}) V x {iout * 1000:.0f} mA"
        if kind == "buck":
            if not rail:
                return None, ""
            eff = float(s.get("efficiency", 0.85))
            pout = rail["hi"] * iout
            return pout * (1 / eff - 1), f"{pout * 1000:.0f} mW out @ η {eff:g}"
        p = 0.0
        for no, ps in s["pins"].items():
            if ps.get("type") == "supply":
                n = self.pin_net.get((ref, no))
                iv = self.net_iv.get(n) if n else None
                i = float(self.ov.get(ref, {}).get(f"i_{no}", ps.get("i_max", 0) or 0))
                if "duty" in self.ov.get(ref, {}):
                    i *= float(self.ov[ref]["duty"])
                if iv:
                    p += iv[1] * i * 1e-3
        return p, "Σ V·I_max of supply pins"

    # -------------------------------------------------------------- resistor power
    def res_rating(self, ref):
        """(watts, basis) of a resistor: erc.yaml overrides `p_rated`, its spec's `p_rated`, the power in its value or MPN
        ("1/4W", "0.5W", "250mW"), else the usual thick-film rating of its package; (None, why) when none is known"""
        ov = self.ov.get(ref, {})
        s = self.spec.get(ref) or {}
        for src, v in (("erc.yaml overrides", ov.get("p_rated")), (s.get("_file", "spec"), s.get("p_rated"))):
            if v is not None:
                return float(v), src
        c = self.comps[ref]
        for txt in (c.get("value"), c.get("mpn"), c.get("description")):
            m = re.search(r"(\d+)\s*/\s*(\d+)\s*W\b", str(txt or ""), re.I)
            if m:
                return int(m.group(1)) / int(m.group(2)), f"'{m.group(0)}' in the part"
            m = re.search(r"(\d*\.?\d+)\s*(m?)W\b", str(txt or ""))
            if m:
                return float(m.group(1)) * (1e-3 if m.group(2) else 1), f"'{m.group(0)}' in the part"
        fp = str(c.get("footprint") or c.get("lib_id") or "")
        for pkg, w in RES_PKG_W:
            if re.search(rf"(?<!\d){pkg}(?!\d)", fp):
                return w, f"{pkg} package (typical thick-film rating)"
        return None, f"no rating: footprint {fp or '?'} (set `p_rated` in erc.yaml overrides)"

    def switching_net(self, net):
        """does a net look like a switch node: a winding (inductor / transformer) and a transistor or a switch pin on it"""
        winding = trans = False
        for r, p in self.net_pins.get(net, []):
            k = self.kind.get(r)
            nm = str(((self.pinspec(r, p) or {}).get("name")) or "")
            if k == "inductor" or re.match(r"T\d", r):
                winding = True
            if re.match(r"Q\d", r) or re.fullmatch(r"(SW|LX|PH|DRAIN|DRN|SW\d|LX\d)", nm, re.I):
                trans = True
        return winding and trans

    def check_resistor_power(self):
        """What each resistor dissipates against its rating - where verc can work it out:
        * across two rails (bleeders, dummy loads, dividers between supplies): the worst-case voltage across, V²/R; two
          nets of one rail tree (a current shunt) are left out;
        * an RC snubber on a switch node: the cap is charged and discharged through R every cycle, P = C·ΔV²·f, with
          the node's swing and frequency from erc.yaml `switch_nodes` ({NET: {f_khz, swing_v, why}}); an RC on a net
          that looks like one (a winding and a transistor or SW/LX pin) without a declaration is a warning;
        * a dissipation the designer declares (erc.yaml overrides: {R5: {p_w: 0.3}}).
        Over the rating is an error, over 60 % of it (the usual derating) a warning."""
        sw = self.cfg.get("switch_nodes") or {}
        rail_of = {}
        for i, r in enumerate(self.rails):
            for n in r["nets"]:
                rail_of[n] = i
        hard = set(rail_of) | set(self.gnd)
        self.res_rows = []
        for ref in sorted((r for r, k in self.kind.items() if k == "resistor"), key=natkey):
            rv = self.res_value(ref)
            a, b = self.two_term(ref)
            if not rv or not a or not b:
                continue
            cands = []
            ov = self.ov.get(ref, {})
            if ov.get("p_w") is not None:
                cands.append((float(ov["p_w"]), f"declared in erc.yaml ({ov.get('why', 'overrides p_w')})"))
            # across two rails
            if a in hard and b in hard and not (a in rail_of and rail_of.get(a) == rail_of.get(b)) and a != b:
                ia, ib = self.net_iv.get(a), self.net_iv.get(b)
                if ia and ib:
                    v = max(abs(ia[1] - ib[0]), abs(ib[1] - ia[0]))
                    if v > 0:
                        cands.append((v * v / rv, f"{v:.2f} V across ({a} - {b})"))
            # an RC snubber: R in series with a cap through a net only the two of them touch
            for mid, far in ((a, b), (b, a)):
                pins = [x for x in self.net_pins.get(mid, [])]
                if len(pins) != 2:
                    continue
                cap = next((r for r, _ in pins if r != ref and self.kind.get(r) == "capacitor"), None)
                if not cap:
                    continue
                cv = verc_cap_value(self, cap)
                ca, cb = self.two_term(cap)
                cfar = cb if ca == mid else ca
                node = next((n for n in (far, cfar) if n in sw), None)
                if node:
                    d = sw[node]
                    f = float(d.get("f_khz", 0)) * 1e3
                    dv = float(d.get("swing_v", 0))
                    if cv and f and dv:
                        cands.append((cv * dv * dv * f, f"snubber with {cap} ({self.comps[cap].get('value')}) on {node}: "
                                      f"C·ΔV²·f = {cv * 1e9:g} nF x ({dv:g} V)² x {f / 1e3:g} kHz"))
                elif any(self.switching_net(n) for n in (far, cfar)):
                    n = next(n for n in (far, cfar) if self.switching_net(n))
                    self.add(WARN, "SNUBBER_UNDECLARED", ref,
                             f"{ref} + {cap} look like an RC snubber on the switch node {n}: R dissipates C·ΔV²·f, which "
                             f"verc cannot know - declare the node in erc.yaml switch_nodes: {{{n}: {{f_khz: <switching "
                             f"frequency>, swing_v: <peak-to-peak swing incl. reflected voltage>, why: ...}}}}")
            if not cands:
                continue
            p, how = max(cands, key=lambda x: x[0])
            w, basis = self.res_rating(ref)
            st = "ok"
            if w is None:
                if p > 0.05:
                    self.add(WARN, "RES_RATING", ref, f"{ref} dissipates {p * 1000:.0f} mW ({how}) and its rating is "
                             f"unknown: {basis}")
                st = "?"
            elif p > w:
                sev = self.add(ERR, "RES_POWER", ref, f"{ref} ({self.comps[ref].get('value')}) dissipates {p * 1000:.0f} mW "
                               f"> its {w * 1000:g} mW rating ({basis}); {how} - a larger package or a higher-power part")
                st = "WAIVED" if sev == INFO else "ERROR"
            elif p > RES_DERATE * w:
                sev = self.add(WARN, "RES_POWER", ref, f"{ref} dissipates {p * 1000:.0f} mW, {p / w:.0%} of its "
                               f"{w * 1000:g} mW rating ({basis}; derate to {RES_DERATE:.0%}); {how}")
                st = "WAIVED" if sev == INFO else "WARN"
            self.res_rows.append((ref, self.comps[ref].get("value"), p, how, w, basis, st))

    # -------------------------------------------------------------- topology helpers (the static simulation tier)
    def spec_kind(self, ref):
        return (self.spec.get(ref) or {}).get("kind")

    def resistors_between(self, a, b):
        """resistors with one end on net a and the other on net b"""
        return [r for r, k in self.kind.items() if k == "resistor" and set(self.two_term(r)) == {a, b}]

    def reaches(self, net, target):
        """net is target, or joined to it by a resistor (a series / gate resistor does not change a polarity)"""
        return net is not None and (net == target or bool(self.resistors_between(net, target)))

    def rail_nets(self):
        """every net that belongs to a rail tree (a supply, not a signal), and the nets a part's supply_out pin
        drives (a PWM controller's VB / VREF, which verc does not model as a rail)"""
        nets = {n for r in self.rails for n in r["nets"]}
        for (r, p), n in self.pin_net.items():
            ps = self.pinspec(r, p)
            if ps and ps.get("type") == "supply_out":
                nets.add(n)
        return nets

    def supply_lo(self, net):
        """the lowest voltage of a supply net: verc's interval, else a PWM controller's `vb` on its VB pin, else None"""
        iv = self.net_iv.get(net)
        if iv:
            return iv[0]
        for r, p in self.net_pins.get(net, []):
            s = self.spec.get(r) or {}
            if s.get("kind") == "pwm_controller" and (self.pinspec(r, p) or {}).get("type") == "supply_out" and s.get("vb"):
                return float(s["vb"])
        return None

    def pullup_of(self, net):
        """(resistor, rail net) of a pull-up resistor from `net` to a rail, or None"""
        for r, k in self.kind.items():
            if k != "resistor":
                continue
            a, b = self.two_term(r)
            if net in (a, b):
                other = b if a == net else a
                if other in self.rail_nets() and other not in self.gnd:
                    return r, other
        return None

    def expr_lo(self, ref, raw):
        """a spec expression (number, PIN, PIN-x, k*PIN) at the pin's lowest voltage, or None"""
        try:
            return Expr(raw).eval(lambda nm: self.pin_voltage(ref, nm), "lo")
        except ValueError:
            return None

    # -------------------------------------------------------------- rail absolute maxima, TVS parts
    def check_rail_abs_max(self):
        """Each rail against the lowest absolute maximum of the supply pins on it (the worst-case rail voltage over it
        is an error; within 15 % a warning on a rail that enters through a connector with no TVS: no
        headroom for a hot-plug / surge transient, the dynamic stage's rails), and the TVS
        parts on the rail (spec kind `tvs`: `vrwm`, `vc`): a clamp above that minimum fails, a working voltage below
        the rail's maximum warns (the TVS conducts in normal operation)."""
        self.rail_abs_rows = []
        for rail in self.rails:
            if rail["source"] == "GND":
                continue
            lim, who = None, None
            for n in rail["nets"]:
                for r, p in self.net_pins.get(n, []):
                    ps = self.pinspec(r, p)
                    if not ps or ps.get("type") != "supply" or ps.get("abs_max") is None:
                        continue
                    am = self.expr_lo(r, ps["abs_max"])
                    if am is not None and (lim is None or am < lim):
                        lim, who = am, f"{r}.{p}"
            tvs = []
            for r in self.comps:
                if self.spec_kind(r) != "tvs":
                    continue
                pins = list(self.pins_of(r).values())
                if any(n in rail["nets"] for n in pins) and any(n in self.gnd for n in pins):
                    tvs.append(r)
            hi = rail["hi"]
            st = "ok"
            rank = {"ok": 0, "WAIVED": 1, "WARN": 2, "ERROR": 3}

            def bump(sev, label):
                nonlocal st
                nxt = "WAIVED" if sev == INFO else label
                if rank[nxt] > rank[st]:
                    st = nxt

            if lim is not None:
                if hi > lim + 1e-9:
                    bump(self.add(ERR, "RAIL_ABS_MAX", who.split(".")[0], f"{rail['net']} reaches {hi:.2f} V, above the "
                                  f"{lim:g} V absolute maximum of {who}", who.split(".")[1]), "ERROR")
                elif hi * (1 + RAIL_HEADROOM) > lim and rail["source"] == "external" and not tvs and any(
                        self.kind.get(r) == "connector" for n in rail["nets"] for r, _ in self.net_pins.get(n, [])):
                    bump(self.add(WARN, "RAIL_ABS_MAX", who.split(".")[0], f"{rail['net']} at {hi:.2f} V has under "
                                  f"{RAIL_HEADROOM:.0%} "
                                  f"headroom to the {lim:g} V absolute maximum of {who}: a hot-plug or surge transient can "
                                  "exceed it - simulate the input (hot-plug stage) or clamp lower", who.split(".")[1]), "WARN")
            for t in tvs:
                ts = self.spec[t]
                vc, vrwm = ts.get("vc"), ts.get("vrwm")
                if vc is not None and lim is not None and float(vc) > lim:
                    bump(self.add(ERR, "TVS_CLAMP", t, f"{t} clamps at {float(vc):g} V (datasheet VC at IPP), above the "
                                  f"{lim:g} V absolute maximum of {who} on {rail['net']}: it does not protect that pin"), "ERROR")
                if vrwm is not None and float(vrwm) < hi:
                    bump(self.add(WARN, "TVS_VRWM", t, f"{t}'s working voltage {float(vrwm):g} V is below {rail['net']}'s "
                                  f"maximum {hi:.2f} V: it conducts (leaks, heats) in normal operation"), "WARN")
            self.rail_abs_rows.append((rail["net"], hi, lim, who, tvs, st))

    def surge_rails(self):
        """the rails a hot-plug / surge simulation should look at: externally supplied, with the lowest absolute
        maximum on them and their TVS parts - [{net, hi, abs_max, abs_max_pin, tvs: [ref]}]"""
        return [{"net": n, "hi": hi, "abs_max": lim, "abs_max_pin": who, "tvs": tvs}
                for n, hi, lim, who, tvs, _ in getattr(self, "rail_abs_rows", [])
                if any(r["net"] == n and r["source"] == "external" for r in self.rails)]

    # -------------------------------------------------------------- PWM controller + optocoupler feedback
    def opto_pins(self, ref):
        """(led anode net, led cathode net, collector net, emitter net) of an optocoupler (spec kind `opto`:
        `led: [A, K]`, `transistor: [C, E]` pin numbers)"""
        s = self.spec.get(ref) or {}
        led, tr = s.get("led") or [], s.get("transistor") or []
        if len(led) != 2 or len(tr) != 2:
            return None
        n = lambda p: self.pin_net.get((ref, str(p)))  # noqa: E731
        return n(led[0]), n(led[1]), n(tr[0]), n(tr[1])

    def check_opto_feedback(self):
        """A PWM controller's control pin (spec kind `pwm_controller`, `control_pin: {pin, sense, pullup, v_stop}`)
        and the optocoupler that closes the loop: the opto transistor must pull the pin toward LESS duty when the
        TL431 conducts (sense `higher` = a higher control voltage means more duty: the opto pulls DOWN, collector on
        the pin, emitter on the controller's ground, a pull-up from VB / VREF; sense `lower`: the other way round).
        The wrong way round the loop runs away - and with no LED current the pin then sits at ground, below the
        stop-switching threshold (`v_stop`): the converter never starts."""
        self.ctl_rows = []
        for cref, s in sorted(self.spec.items()):
            if not s or s.get("kind") != "pwm_controller" or not s.get("control_pin"):
                continue
            cp = s["control_pin"]
            ctl_net = self.net_of(cref, cp.get("pin", "CTL"))
            if not ctl_net:
                continue
            ctl_no = self.pin_by_name(cref, cp.get("pin", "CTL")) or cp.get("pin", "CTL")
            sense = str(cp.get("sense", "higher")).lower()
            want_down = sense.startswith("higher")
            v_stop = cp.get("v_stop")
            for oref in sorted(self.comps):
                if self.spec_kind(oref) != "opto":
                    continue
                op = self.opto_pins(oref)
                if not op:
                    continue
                _, _, c_net, e_net = op
                c_on, e_on = self.reaches(c_net, ctl_net), self.reaches(e_net, ctl_net)
                if not (c_on or e_on):
                    continue
                pulls_down = c_on and (e_net in self.gnd or any(self.reaches(e_net, g) for g in self.gnd))
                pulls_up = e_on and c_net in self.rail_nets() and c_net not in self.gnd
                pu = self.pullup_of(ctl_net) or (self.pullup_of(c_net) if c_on else None)
                to_gnd = [r for g in self.gnd for r in self.resistors_between(ctl_net, g)]
                row = {"controller": cref, "pin": f"{cref}.{cp.get('pin', 'CTL')}", "net": ctl_net, "opto": oref,
                       "sense": sense, "opto_pulls": "down" if pulls_down else "up" if pulls_up else "?",
                       "pullup": pu[0] if pu else None, "ok": True}
                fix = (f"collector on {ctl_net}, emitter on the controller's ground, a pull-up from "
                       f"{cp.get('pullup', 'VB')} to {ctl_net}" if want_down else
                       f"emitter on {ctl_net}, collector on {cp.get('pullup', 'VB')}, a resistor from {ctl_net} to ground")
                if (want_down and pulls_up) or (not want_down and pulls_down):
                    row["ok"] = False
                    self.add(ERR, "OPTO_POLARITY", oref,
                             f"{oref} pulls {cref}'s {cp.get('pin', 'CTL')} {'up' if pulls_up else 'down'} when the "
                             f"TL431 conducts, which means MORE duty ({cref}: {sense} = more duty): the loop runs away "
                             f"instead of regulating. Wire it the other way: {fix}")
                    if v_stop is not None and pulls_up and (to_gnd or not pu):
                        self.add(ERR, "CTL_NO_START", cref,
                                 f"with no LED current {cp.get('pin', 'CTL')} is held at "
                                 f"{'0 V by ' + ', '.join(to_gnd) if to_gnd else 'nothing (floating)'}"
                                 f"{', below' if to_gnd else '; below'} the {float(v_stop):g} V stop-switching "
                                 "threshold: the converter cannot start", ctl_no)
                elif want_down and pulls_down and not pu and str(cp.get("pullup", "")).lower() != "internal":
                    row["ok"] = False
                    self.add(ERR, "CTL_NO_PULLUP", cref, f"{oref} pulls {cp.get('pin', 'CTL')} down but nothing pulls "
                             f"it up: add a resistor from {cp.get('pullup', 'VB')} to {ctl_net} (else the pin never "
                             "rises above the stop threshold)", ctl_no)
                self.ctl_rows.append(row)

    # -------------------------------------------------------------- DAC range against its supply and the requirement
    def check_dac_range(self):
        """A DAC (spec kind `dac`: `vref`, `gain`, `vdd`, `vout_clip`): its full scale against VDD (above it the top
        codes clip - a warning with the achievable maximum), then the chain after it - an op-amp (spec kind `opamp`:
        `inp`, `inn`, `out`, `vcc`, `voh_drop`) with its feedback resistors, through a diode to the line - against
        the board's requirement for that line (erc.yaml `requirements: {<net or J2.3>: {max, min, why}}`): a line that
        cannot reach its required full scale is an error, with every factor named."""
        self.dac_rows = []
        reqs = self.cfg.get("requirements") or {}
        for dref, s in sorted(self.spec.items()):
            if not s or s.get("kind") != "dac":
                continue
            vref, gain = s.get("vref"), float(s.get("gain", 1))
            vdd = self.pin_voltage(dref, s.get("vdd", "VDD"))
            if vref is None or not vdd:
                continue
            full = float(vref) * gain
            clip = self.expr_lo(dref, s.get("vout_clip", f"{s.get('vdd', 'VDD')}-0.01"))
            vmax = min(full, clip) if clip is not None else full
            if clip is not None and full > clip + 1e-9:
                self.add(WARN, "DAC_CLIP", dref, f"{dref}'s full scale {full:g} V (Vref {float(vref):g} V x gain "
                         f"{gain:g}) is above its output swing {clip:.3g} V at VDD {vdd[0]:.3g} V: the top codes clip, "
                         f"the achievable maximum is {vmax:.3g} V")
            outs = [no for no, ps in s["pins"].items() if ps.get("type") == "output"]
            for no in outs:
                net = self.pin_net.get((dref, no))
                if not net:
                    continue
                chain = [f"{dref} {s['pins'][no].get('name', no)}: {vmax:.3g} V"]
                line_max, line_nets = vmax, {net}
                amp = self.opamp_after(net)
                if amp:
                    aref, g, swing, out_net, how = amp
                    line_max = min(vmax * g, swing) if swing is not None else vmax * g
                    chain.append(f"{aref} gain {g:.3g} ({how}){f', swing {swing:.3g} V' if swing is not None else ''}")
                    line_nets = self.past_diodes(out_net)
                targets = []
                for ln in line_nets:
                    if ln in reqs:
                        targets.append((ln, reqs[ln]))
                    for r, p in self.net_pins.get(ln, []):
                        if self.kind.get(r) == "connector" and f"{r}.{p}" in reqs:
                            targets.append((f"{r}.{p}", reqs[f"{r}.{p}"]))
                st = "ok"
                for tname, rq in targets:
                    need = rq.get("max") if isinstance(rq, dict) else rq
                    if need is not None and line_max + 1e-9 < float(need):
                        st = "ERROR"
                        self.add(ERR, "REQ_RANGE", dref, f"{tname} must reach {float(need):g} V "
                                 f"({rq.get('why', 'erc.yaml requirements') if isinstance(rq, dict) else 'requirement'}) "
                                 f"but the chain reaches {line_max:.3g} V: " + " -> ".join(chain))
                self.dac_rows.append((dref, no, net, full, vmax, line_max, sorted(line_nets),
                                      [t for t, _ in targets], st))

    def opamp_after(self, net):
        """the op-amp whose non-inverting input `net` drives (directly or through a resistor): (ref, closed-loop
        gain, output swing (Vcc - voh_drop) or None, output net, how the gain was found)"""
        for aref, s in sorted(self.spec.items()):
            if not s or s.get("kind") != "opamp":
                continue
            inp, inn = self.net_of(aref, s.get("inp", "IN+")), self.net_of(aref, s.get("inn", "IN-"))
            out = self.net_of(aref, s.get("out", "OUT"))
            if not (inp and inn and out) or not self.reaches(net, inp):
                continue
            vcc = self.pin_voltage(aref, s.get("vcc", "VCC"))
            swing = vcc[0] - float(s.get("voh_drop", 0)) if vcc else None
            # the feedback: Rf from the output (or a node past a diode inside the loop) to IN-, Rg from IN- to ground
            fb_nodes = self.past_diodes(out)
            rf = next(((r, n) for n in fb_nodes for r in self.resistors_between(out if n == out else n, inn)), None)
            rg = next((r for g in self.gnd for r in self.resistors_between(inn, g)), None)
            if inn in fb_nodes:
                return aref, 1.0, swing, out, "follower"
            if rf and rg and self.res_value(rf[0]) and self.res_value(rg):
                return aref, 1 + self.res_value(rf[0]) / self.res_value(rg), swing, out, f"1 + {rf[0]}/{rg}"
            return aref, 1.0, swing, out, "feedback not recognised: gain 1 assumed"
        return None

    def past_diodes(self, net):
        """`net` and the nets a diode leads to from it (anode on net -> cathode net), e.g. the line past a series diode"""
        out = {net}
        for r, k in self.kind.items():
            if k != "diode":
                continue
            a, c = self.two_term(r)
            ap = self.anode_pin(r)
            an, cn = (a, c) if ap == "1" else (c, a)
            if an == net and cn:
                out.add(cn)
        return out

    # -------------------------------------------------------------- TL431 bias
    def check_tl431_bias(self):
        """A shunt reference (spec kind `shunt_ref`: `k`, `ika_min` mA) whose cathode current flows only through an
        opto LED (no bias resistor across the LED): at its minimum cathode current the opto already conducts
        CTR_max x IKA_min; through the control pin's pull-up that may hold the pin below the stop threshold - the
        converter stops at light load. A warning, with the bias resistor as the fix."""
        for tref, s in sorted(self.spec.items()):
            if not s or s.get("kind") != "shunt_ref":
                continue
            kn = self.net_of(tref, s.get("k", "K"))
            if not kn:
                continue
            ika = float(s.get("ika_min", 1.0))
            opto, led_other = None, None
            for oref in sorted(self.comps):
                if self.spec_kind(oref) != "opto":
                    continue
                op = self.opto_pins(oref)
                if op and kn in (op[0], op[1]):
                    opto, led_other = oref, op[0] if op[1] == kn else op[1]
            if not opto:
                continue
            # a bias resistor across the LED, or from the cathode to a rail: the TL431's current has another path
            if self.resistors_between(kn, led_other) or self.pullup_of(kn):
                continue
            ctr = (self.spec[opto].get("ctr") or [None, None])[1]
            _, _, c_net, e_net = self.opto_pins(opto)
            pu = self.pullup_of(c_net) or self.pullup_of(e_net)
            ctl = next((row for row in getattr(self, "ctl_rows", []) if row["opto"] == opto), None)
            if ctr is None or not pu:
                self.add(WARN, "TL431_BIAS", tref, f"{tref}'s cathode current flows only through {opto}'s LED: at "
                         f"IKA(min) {ika:g} mA the opto conducts already; add a bias resistor across the LED (a few "
                         "hundred ohms to a few kilohms) so the TL431 stays in regulation at light load")
                continue
            r, rail = pu
            drop = float(ctr) * ika * 1e-3 * (self.res_value(r) or 0)
            rail_lo = self.supply_lo(rail)
            if rail_lo is None:
                continue
            level = rail_lo - drop
            cs = self.spec.get(ctl["controller"]) if ctl else None
            v_stop = (cs or {}).get("control_pin", {}).get("v_stop") if cs else None
            if v_stop is not None and level < float(v_stop):
                self.add(WARN, "TL431_BIAS", tref, f"at {tref}'s minimum cathode current ({ika:g} mA, no bias resistor "
                         f"across {opto}'s LED) the opto pulls {ctl['net']} to {level:.2f} V through {r} (CTR max "
                         f"{float(ctr):g}), below the {float(v_stop):g} V stop threshold: the converter stops at light "
                         "load. Add a bias resistor across the LED")

    @staticmethod
    def tj_limit(s):
        lims = [x for x in (s.get("tj_max"), s.get("tsd")) if x is not None]
        return min(lims) if lims else None

    def reg_capacity(self, ref, s):
        """What regulator `ref` can supply in total: (rated mA or None, thermal mA or None, basis text). Thermal:
        the output current at which Tj reaches its limit at ambient_max and the worst-case (highest) input voltage."""
        rated = float(s.get("iout_max") or 0) or None
        th, lim = s.get("theta_ja"), self.tj_limit(s)
        rail = next((r for r in self.rails if r["source"] == ref), None)
        if not (th and lim is not None and rail):
            return rated, None, "no theta_ja / tj_max in the spec" if rail else "no output rail"
        ta = float(self.cfg.get("ambient_max", 70))
        pmax = (float(lim) - ta) / float(th)
        if s.get("kind") == "ldo":
            vin = self.pin_voltage(ref, s.get("in", "IN")) or self.pin_voltage(ref, "VIN")
            if not vin:
                return rated, None, "input voltage unknown"
            p_q = vin[1] * float(s.get("iq", 0)) * 1e-3
            head = vin[1] - rail["lo"]
            i = max(pmax - p_q, 0.0) / head * 1000 if head > 0 else None
            return rated, i, (f"Tj {float(lim):g} °C at {ta:g} °C ambient, θJA {float(th):g} °C/W -> {pmax * 1000:.0f} mW; "
                              f"({vin[1]:.2f} - {rail['lo']:.2f}) V across it")
        eff = float(s.get("efficiency", 0.85))
        loss_per_a = rail["hi"] * (1 / eff - 1)
        i = pmax / loss_per_a * 1000 if loss_per_a > 0 else None
        return rated, i, f"Tj {float(lim):g} °C at {ta:g} °C ambient -> {pmax * 1000:.0f} mW loss at η {eff:g}"

    def check_connector_power(self):
        """Regulator outputs that leave the board through connector pins: the declared load (erc.yaml
        connector_loads) counts in the budgets; an undeclared one is a warning with what the regulator can supply."""
        self.conn_rows = []
        for rail in self.rails:
            ref = rail["source"]
            s = self.spec.get(ref) or {}
            if s.get("kind") not in ("ldo", "buck"):
                continue
            pins = sorted({(r, p) for n in rail["nets"] for r, p in self.net_pins.get(n, [])
                           if self.kind.get(r) == "connector" and not r.startswith("TP")},
                          key=lambda rp: (natkey(rp[0]), natkey(rp[1])))
            if not pins:
                continue
            rated, thermal, basis = self.reg_capacity(ref, s)
            caps = [x for x in (rated, thermal) if x is not None]
            cap = min(caps) if caps else None
            ext = sum(self.conn_loads.get(rp, (0.0, ""))[0] for rp in pins)
            own = rail["load_mA"] - ext
            left = cap - own if cap is not None else None
            supply = (f"{ref} can supply {cap:.0f} mA in total (" +
                      ", ".join(x for x in (f"rated {rated:.0f} mA" if rated else "",
                                            f"thermal {thermal:.0f} mA: {basis}" if thermal is not None else
                                            f"thermal unknown: {basis}") if x) + ")") if cap is not None else \
                f"{ref}'s capacity is unknown ({basis})"
            for r, p in pins:
                name = ((self.pinspec(r, p) or {}).get("name") or p)
                decl = self.conn_loads.get((r, p))
                self.conn_rows.append({"pin": f"{r}.{p}", "name": name, "net": self.pin_net[(r, p)], "rail": rail["net"],
                                       "source": ref, "declared": decl[0] if decl else None,
                                       "why": decl[1] if decl else "", "rated": rated, "thermal": thermal,
                                       "own": own, "left": left, "basis": basis})
                if decl is None:
                    self.add(WARN, "CONN_LOAD_UNDECLARED", r,
                             f"{rail['net']} from {ref} leaves the board on {r}.{p} ({name}) with no declared load: "
                             f"{supply}; this board uses {own:.0f} mA of it"
                             + ((f", so {left:.0f} mA are left for what is connected" if left >= 0 else
                                 f", so nothing is left: the board alone is {-left:.0f} mA over it")
                                if left is not None else "")
                             + f". Declare the current drawn there in erc.yaml connector_loads ({r}.{p}: <mA>; 0 if "
                             "nothing draws from it) and state the real available current", p)

    def check_crystals(self):
        for ref, s in self.spec.items():
            if not s or s.get("kind") != "crystal" or not s.get("cl_pf"):
                continue
            caps = []
            for pin, net in self.pins_of(ref).items():
                if net in self.gnd:
                    continue
                for r, k in self.kind.items():
                    if k == "capacitor" and net in self.two_term(r) and any(t in self.gnd for t in self.two_term(r)):
                        caps.append((r, parse_value(self.comps[r]["value"]) * 1e12))
            if len(caps) != 2:
                self.add(WARN, "XTAL_CAPS", ref, f"expected 2 load caps, found {caps}")
                continue
            cstray = float(self.cfg.get("xtal_stray_pf", 3.0))
            c1, c2 = caps[0][1], caps[1][1]
            cl = c1 * c2 / (c1 + c2) + cstray
            want = 2 * (float(s["cl_pf"]) - cstray)
            if abs(cl - float(s["cl_pf"])) > 2.0:
                self.add(ERR, "XTAL_CL", ref, f"load {c1:g}/{c2:g} pF + {cstray:g} pF stray = {cl:.1f} pF, "
                         f"crystal CL {s['cl_pf']} pF -> use ~{want:.0f} pF each")

    # -------------------------------------------------------------- report
    def errors(self):
        return [f for f in self.findings if f["sev"] == ERR]

    def report(self, strict=False):
        L = []
        name = os.path.basename(os.path.abspath(self.dir))
        errs = self.errors()
        warns = [f for f in self.findings if f["sev"] == WARN]
        L.append(f"# Voltage-domain ERC — {name}\n")
        L.append(f"{len(errs)} error(s), {len(warns)} warning(s). "
                 f"Ambient {self.cfg.get('ambient_max', 70)} °C. Specs: `specs/parts/`.\n")
        if self.findings:
            L.append("## Findings\n\n| sev | code | where | detail |\n|---|---|---|---|")
            order = {ERR: 0, WARN: 1, INFO: 2}
            for f in sorted(self.findings, key=lambda f: (order[f["sev"]], natkey(f["ref"]))):
                where = f["ref"] + (f".{f['pin']}" if f["pin"] else "")
                L.append(f"| {f['sev']} | {f['code']} | {where} | {f['msg'].replace('|', '/')} |")
            L.append("")
        L.append("## Rails (power budget)\n\n| rail | source | V | load mA | rated mA | use | nets |\n|---|---|---|---|---|---|---|")
        for r in sorted(self.rails, key=lambda r: r["net"]):
            s = self.spec.get(r["source"]) or {}
            rated = s.get("iout_max")
            use = f"{100 * r['load_mA'] / float(rated):.0f} %" if rated else ""
            extra = f" ({r['info'].get('divider')})" if r["info"].get("divider") else ""
            L.append(f"| {r['net']} | {r['source']}{extra} | {r['lo']:.3g}..{r['hi']:.3g} | {r['load_mA']:.1f} | "
                     f"{rated or '-'} | {use} | {', '.join(r['nets'])} |")
        L.append("\n### Loads\n\n| rail | net | ref.pin | mA |\n|---|---|---|---|")
        for r in sorted(self.rails, key=lambda r: r["net"]):
            for n, (ref, pin, i) in r["loads"]:
                L.append(f"| {r['net']} | {n} | {ref}.{pin} | {i:.2f} |")
        if self.bead_rows:
            L.append("\n### Beads / series inductors\n\n| ref | from | to | mA | DCR Ω | drop mV | rated mA |\n|---|---|---|---|---|---|---|")
            for r, x, y, i, d, drop, ir in self.bead_rows:
                L.append(f"| {r} | {x} | {y} | {i:.1f} | {d:g} | {drop * 1000:.1f} | {ir or '-'} |")
        L.append("\n## Thermal budget\n\n| ref | part | P mW | basis | θJA °C/W | Tj °C | limit °C | |\n|---|---|---|---|---|---|---|---|")
        for ref, mpn, p, how, th, tj, lim, st in self.thermal_rows:
            L.append(f"| {ref} | {mpn} | {p * 1000:.0f} | {how} | {th} | {tj:.0f} | {lim} | {st} |")
        if getattr(self, "res_rows", None):
            L.append("\n## Resistor dissipation\n\n| ref | value | P mW | basis | rating mW | rating from | |\n"
                     "|---|---|---|---|---|---|---|")
            for ref, val, p, how, w, basis, st in self.res_rows:
                L.append(f"| {ref} | {val} | {p * 1000:.0f} | {how} | {'?' if w is None else f'{w * 1000:g}'} | "
                         f"{basis} | {st} |")
        if getattr(self, "rail_abs_rows", None):
            L.append("\n## Rails against absolute maxima\n\n| rail | max V | lowest abs max | pin | TVS | |\n"
                     "|---|---|---|---|---|---|")
            for n, hi, lim, who, tvs, st in self.rail_abs_rows:
                L.append(f"| {n} | {hi:.2f} | {'-' if lim is None else f'{lim:g}'} | {who or '-'} | "
                         f"{', '.join(tvs) or '-'} | {st} |")
        if getattr(self, "ctl_rows", None):
            L.append("\n## PWM feedback (controller, optocoupler)\n\n| control pin | net | opto pulls | sense | "
                     "pull-up | |\n|---|---|---|---|---|---|")
            for r in self.ctl_rows:
                L.append(f"| {r['pin']} | {r['net']} | {r['opto']} {r['opto_pulls']} | {r['sense']} = more duty | "
                         f"{r['pullup'] or '-'} | {'ok' if r['ok'] else 'ERROR'} |")
        if getattr(self, "dac_rows", None):
            L.append("\n## DAC chains\n\n| DAC | out | net | full scale V | at VDD | line max V | line | requirement | |"
                     "\n|---|---|---|---|---|---|---|---|---|")
            for d, no, net, full, vmax, lm, nets, tg, st in self.dac_rows:
                L.append(f"| {d} | {no} | {net} | {full:.3g} | {vmax:.3g} | {lm:.3g} | {', '.join(nets)} | "
                         f"{', '.join(tg) or '-'} | {st} |")
        if self.conn_rows:
            L.append("\n## Power out through connectors\n\nRegulator outputs that leave the board (declared in erc.yaml "
                     "`connector_loads`; the regulator's total capacity is the lower of its rating and its thermal "
                     "limit at the worst-case input and ambient).\n\n| pin | rail | source | declared mA | rated mA | "
                     "thermal mA | board's own mA | left mA | |\n|---|---|---|---|---|---|---|---|---|")
            for c in self.conn_rows:
                f = lambda x: "-" if x is None else f"{x:.0f}"  # noqa: E731
                L.append(f"| {c['pin']} ({c['name']}) | {c['rail']} | {c['source']} | "
                         f"{'UNDECLARED' if c['declared'] is None else f(c['declared'])} | {f(c['rated'])} | "
                         f"{f(c['thermal'])} | {f(c['own'])} | {f(c['left'])} | {c['why'] or c['basis']} |")
        L.append("\n## Per-pin table\n\n| ref | pin | name | type | net | V | limit | status |\n|---|---|---|---|---|---|---|---|")
        for r in self.pin_rows:
            L.append(f"| {r['ref']} | {r['pin']} | {r['name']} | {r['type']} | {r['net']} | {r['v']} | {r['limit']} | {r['status']} |")
        L.append("\n## Spec sources\n")
        seen = set()
        for ref, s in sorted(self.spec.items(), key=lambda kv: natkey(kv[0])):
            if s and s["_file"] not in seen:
                seen.add(s["_file"])
                L.append(f"- `{s['_file']}` ({s.get('mpn')}): {source_text(s.get('source'))}")
        return "\n".join(L) + "\n"


def natkey(s):
    return [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", s or "")]


def norm_name(n):
    return re.sub(r"[^A-Z0-9]", "", str(n or "").upper())


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board", help="board directory (contains run/state/circuit_graph.json)")
    ap.add_argument("--md", help="write markdown report here (default run/out/verc_report.md)")
    ap.add_argument("--specs", default=SPEC_DIR)
    ap.add_argument("--strict", action="store_true", help="warnings count as errors")
    ap.add_argument("-q", "--quiet", action="store_true")
    a = ap.parse_args()
    b = Board(a.board, a.specs).check()
    md = a.md or os.path.join(a.board, "run", "out", "verc_report.md")
    os.makedirs(os.path.dirname(md), exist_ok=True)
    open(md, "w").write(b.report())
    for f in b.findings:
        if f["sev"] != INFO and not (a.quiet and f["sev"] == WARN):
            print(f"{f['sev']:5} {f['code']:<18} {f['ref'] + ('.' + f['pin'] if f['pin'] else ''):<10} {f['msg']}")
    for r in sorted(b.rails, key=lambda r: r["net"]):
        print(f"rail {r['net']:<10} {r['lo']:.3f}..{r['hi']:.3f} V  {r['load_mA']:7.1f} mA  from {r['source']}")
    for ref, mpn, p, how, th, tj, lim, st in b.thermal_rows:
        print(f"thermal {ref:<5} {p * 1000:6.0f} mW  Tj {tj:5.1f} °C  (limit {lim})  {st}")
    for c in b.conn_rows:
        dec = "UNDECLARED" if c["declared"] is None else f"{c['declared']:.0f} mA declared"
        left = "" if c["left"] is None else (f", {c['left']:.0f} mA left for what is connected" if c["left"] >= 0
                                             else f", nothing left (the board alone is {-c['left']:.0f} mA over)")
        print(f"connector {c['pin']} ({c['name']}, {c['rail']} from {c['source']}): {dec}; board's own load "
              f"{c['own']:.0f} mA{left}")
    errs = b.errors()
    warns = [f for f in b.findings if f["sev"] == WARN]
    print(f"report: {md}")
    if errs or (a.strict and warns):
        print(f"VERC_FAIL: {len(errs)} error(s), {len(warns)} warning(s)")
        return 1
    print(f"VERC_OK ({len(warns)} warning(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
