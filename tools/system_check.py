#!/usr/bin/env python3
"""Multi-board systems: several boards connected by cables, board-to-board connectors or flex - checked as one.
(Not tools/assembly_check.py, which checks that a board and its case go together mechanically.)

  python3 tools/system_check.py <system dir>            # reads <dir>/system.yaml, exit 1 on errors
  python3 tools/system_check.py <system dir> --strict   # warnings count as errors

Each board is checked on its own by bin/check (verc reads its erc.yaml: what arrives on its connectors is typed in by
hand there - `rails:`, `levels:`, `connector_loads:`). This checks what the boards really do to each other:

  pins        every mapped pin exists on its connector; pins with a net and no partner on the other side
  ground      ground meets ground; a connection that carries anything has a ground pin
  supplies    two supplies tied together; what a board's erc.yaml assumes for a rail (rails: min/max) against what the
              board on the other end delivers, minus the cable's voltage drop
  levels      every board's voltage-domain ERC run again with the voltages the other boards really put on its
              connector nets (instead of its erc.yaml assumptions): an input driven above its limit by the other board
              is an error here, with the pin and the board
  power       the current a board draws through a connection is the other board's connector load: declared in its
              erc.yaml connector_loads, or missing / too small (an error, with the value to declare); the supplying
              board's verc run again with those loads (regulator rating, thermal budget)
  cable       current per contact against the connector's rating (contact_rating_a), per wire against the gauge's
              ampacity, the loop voltage drop over the cable length (supply and ground wires)
  signals     slow single-ended buses (I2C, SPI) over long cables; board-to-board connectors with different pin counts

system.yaml (paths relative to it):

  name: Steering sensor kit
  boards:                         # name: board folder (a normal board: circuit_graph.json, erc.yaml, specs)
    ctrl: units/ctrl
    imu: units/imu
  connections:
    - id: W1
      kind: cable                 # cable | board_to_board | flex
      from: ctrl.J2               # <board>.<connector ref>
      to: imu.J1
      pins: straight              # straight (1-1, 2-2, ...), mirrored (1-n, 2-(n-1), ...) or {from pin: to pin}
      length_mm: 1000             # cable / flex
      awg: 26                     # cable wire gauge
      contact_rating_a: 1.0       # per contact, from the connector's datasheet
      mates: {from: GHR-04V-S, to: GHR-04V-S}   # housings / mating parts (harness list)
      note: twisted pair for CAN

Writes <dir>/run/out/system.json (boards, connections pin by pin, power, findings), system_report.md and harness.csv
(one line per wire: the cable maker's list). Prints SYSTEM_OK or SYSTEM_FAIL. docs/systems.md has the workflow.
"""
import argparse, copy, csv, io, json, os, re, sys
from collections import defaultdict

import yaml

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import verc  # noqa: E402

ERR, WARN, INFO = verc.ERR, verc.WARN, verc.INFO
KINDS = ("cable", "board_to_board", "flex")
# copper wire: ohm per metre, and a conservative current per wire in a harness (700 circular mils per amp)
AWG = {18: (0.0210, 2.3), 20: (0.0333, 1.5), 22: (0.0530, 0.92), 24: (0.0842, 0.58), 26: (0.134, 0.36),
       28: (0.213, 0.23), 30: (0.339, 0.14), 32: (0.538, 0.09)}
SLOW_BUS = re.compile(r"(^|_)(I2C|SDA|SCL|SPI|MOSI|MISO|SCK|SCLK|CS|NSS)(_|\d|$)", re.I)
LONG_SLOW_BUS_MM = 300
SPEC_FILE = "system.yaml"


class System:
    def __init__(self, sdir, cfg=None):
        self.dir = os.path.abspath(sdir)
        self.cfg = cfg if cfg is not None else (yaml.safe_load(open(os.path.join(self.dir, SPEC_FILE))) or {})
        self.findings = []
        self.boards = {}       # name -> verc.Board as checked on its own
        self.paths = {}
        self.connections = []  # resolved: id, kind, from/to (board, ref), pairs, cable data
        self.power = []        # what flows from one board's rail into another's
        self.added = {}        # board -> verc findings that appear only with the other boards' real values

    def add(self, sev, code, where, msg):
        self.findings.append({"sev": sev, "code": code, "where": where, "msg": msg})

    # ------------------------------------------------------------ loading
    def load(self):
        boards = self.cfg.get("boards") or {}
        if not isinstance(boards, dict) or not boards:
            self.add(ERR, "NO_BOARDS", SPEC_FILE, "`boards:` must name at least one board folder")
            return self
        for name, rel in boards.items():
            path = os.path.normpath(os.path.join(self.dir, str(rel)))
            self.paths[name] = path
            if not os.path.exists(os.path.join(path, "run", "state", "circuit_graph.json")):
                self.add(ERR, "BOARD_NOT_BUILT", name, f"{rel}: no run/state/circuit_graph.json yet (build the "
                         "board's netlist first)")
                continue
            self.boards[name] = verc.Board(path).check()
        for i, c in enumerate(self.cfg.get("connections") or []):
            self.resolve(c, i)
        return self

    def endpoint(self, s, cid):
        board, _, ref = str(s or "").partition(".")
        if board not in self.paths:
            self.add(ERR, "BAD_ENDPOINT", cid, f"{s!r}: no board {board!r} in `boards:`")
            return None
        if board not in self.boards:
            return None
        if ref not in self.boards[board].comps:
            self.add(ERR, "BAD_ENDPOINT", cid, f"{s!r}: {board} has no part {ref!r}")
            return None
        return board, ref

    def conn_pins(self, board, ref):
        """{pin: net} of a connector: its connected pins and its no-connects (net None)"""
        b = self.boards[board]
        pins = {p: n for (r, p), n in b.pin_net.items() if r == ref}
        for r, p in b.nc:
            if r == ref:
                pins.setdefault(p, None)
        return pins

    def resolve(self, c, i):
        cid = str(c.get("id") or f"connection {i + 1}")
        kind = c.get("kind", "cable")
        if kind not in KINDS:
            self.add(ERR, "BAD_KIND", cid, f"kind {kind!r}: one of {', '.join(KINDS)}")
            kind = "cable"
        a, b = self.endpoint(c.get("from"), cid), self.endpoint(c.get("to"), cid)
        if not a or not b:
            return
        pa, pb = self.conn_pins(*a), self.conn_pins(*b)
        spec = c.get("pins", "straight")
        if spec == "straight":
            pmap = {p: p for p in sorted(set(pa) | set(pb), key=verc.natkey)}
        elif spec == "mirrored":
            pmap = dict(zip(sorted(pa, key=verc.natkey), reversed(sorted(pb, key=verc.natkey))))
        elif isinstance(spec, dict):
            pmap = {str(k): str(v) for k, v in spec.items()}
        else:
            self.add(ERR, "BAD_PINMAP", cid, f"pins: {spec!r} - straight, mirrored or a map {{from pin: to pin}}")
            return
        named = lambda e, pins: f"{e[0]}.{e[1]} (pins {', '.join(sorted(pins, key=verc.natkey)) or 'none'})"  # noqa: E731
        pairs = []
        for fp, tp in pmap.items():
            if isinstance(spec, dict) and fp not in pa:
                self.add(ERR, "PIN_MISSING", cid, f"{named(a, pa)} has no pin {fp}")
            if isinstance(spec, dict) and tp not in pb:
                self.add(ERR, "PIN_MISSING", cid, f"{named(b, pb)} has no pin {tp}")
            na, nb = pa.get(fp), pb.get(tp)
            if na and nb:
                pairs.append({"from_pin": fp, "to_pin": tp, "from_net": na, "to_net": nb})
            elif na or nb:
                side, other, net = (f"{a[0]}.{a[1]}.{fp}", f"{b[0]}.{b[1]}.{tp}", na) if na else \
                    (f"{b[0]}.{b[1]}.{tp}", f"{a[0]}.{a[1]}.{fp}", nb)
                self.add(WARN, "PIN_OPEN", cid, f"{side} carries {net} but {other} is not connected on its board")
        for fp, n in pa.items():
            if n and fp not in pmap:
                self.add(WARN, "PIN_UNMAPPED", cid, f"{a[0]}.{a[1]}.{fp} ({n}) has no partner in `pins:`")
        for tp, n in pb.items():
            if n and tp not in pmap.values():
                self.add(WARN, "PIN_UNMAPPED", cid, f"{b[0]}.{b[1]}.{tp} ({n}) has no partner in `pins:`")
        if kind == "board_to_board" and len(pa) != len(pb):
            self.add(WARN, "PIN_COUNT", cid, f"{a[0]}.{a[1]} has {len(pa)} pins, {b[0]}.{b[1]} {len(pb)}: do the two "
                     "connectors mate?")
        self.connections.append({
            "id": cid, "kind": kind, "from": {"board": a[0], "ref": a[1]}, "to": {"board": b[0], "ref": b[1]},
            "pairs": pairs, "length_mm": c.get("length_mm"), "awg": c.get("awg"),
            "contact_rating_a": c.get("contact_rating_a"), "mates": c.get("mates") or {}, "note": c.get("note", ""),
        })

    # ------------------------------------------------------------ checks
    def role(self, board, net):
        """what a net is on its own board: ground, supply (a rail with a source there), input (assumed in its
        erc.yaml rails / levels), signal (driven there), or None (nothing drives it there)"""
        b = self.boards[board]
        if net in b.gnd:
            return "ground"
        if net in (b.cfg.get("rails") or {}) or net in (b.cfg.get("levels") or {}):
            return "input"
        for r in b.rails:
            if net in r["nets"] and r["source"] not in ("external", "GND"):
                return "supply"
        return "signal" if net in b.net_iv else None

    def check(self):
        inject = defaultdict(lambda: {"rails": {}, "levels": {}})
        loads = defaultdict(dict)  # board -> {(ref, pin): mA drawn out there}
        for c in self.connections:
            A, B = c["from"], c["to"]
            for p in c["pairs"]:
                p["from_role"] = self.role(A["board"], p["from_net"])
                p["to_role"] = self.role(B["board"], p["to_net"])
            gnd = sum(1 for p in c["pairs"] if p["from_role"] == "ground" and p["to_role"] == "ground")
            carries = any(not (p["from_role"] == "ground" and p["to_role"] == "ground") for p in c["pairs"])
            c["ground_pins"] = gnd
            for p in c["pairs"]:
                ra, rb = p["from_role"], p["to_role"]
                if (ra == "ground") != (rb == "ground"):
                    g, o = (A, p["from_net"], p["from_pin"]), (B, p["to_net"], p["to_pin"])
                    if rb == "ground":
                        g, o = o, g
                    self.add(ERR, "GROUND_TO_NET", c["id"], f"{g[0]['board']}'s ground {g[1]} ({g[0]['ref']}.{g[2]}) "
                             f"meets {o[0]['board']}'s {o[1]} ({o[0]['ref']}.{o[2]})")
                elif ra == "supply" and rb == "supply":
                    self.add(ERR, "SUPPLIES_TIED", c["id"], f"{A['board']}'s supply {p['from_net']} and "
                             f"{B['board']}'s supply {p['to_net']} are tied together "
                             f"({A['ref']}.{p['from_pin']} - {B['ref']}.{p['to_pin']}): two regulators fight")
            for p in c["pairs"]:
                for src, dst, sn, dn, sp, dp in ((A, B, p["from_net"], p["to_net"], p["from_pin"], p["to_pin"]),
                                                 (B, A, p["to_net"], p["from_net"], p["to_pin"], p["from_pin"])):
                    rs, rd = self.role(src["board"], sn), self.role(dst["board"], dn)
                    if rd not in ("input", None):
                        continue
                    if rs == "supply":
                        self.supply(c, src, dst, sn, dn, sp, dp, inject, loads)
                    elif rs == "signal":
                        lo, hi = self.boards[src["board"]].net_iv[sn]
                        lv = inject[dst["board"]]["levels"]
                        old = lv.get(dn)
                        lv[dn] = {"min": min(lo, old["min"]) if old else lo, "max": max(hi, old["max"]) if old else hi}
                        self.compare_level(c, dst["board"], dn, lv[dn], src["board"], sn)
            if carries and not gnd:
                self.add(ERR, "NO_GROUND", c["id"], f"{A['board']}.{A['ref']} - {B['board']}.{B['ref']} carries "
                         "signals or power but no ground: there is no return path")
            self.cable(c)
            self.bus_hints(c)
        self.rerun(inject, loads)
        return self

    def supply(self, c, src, dst, sn, dn, sp, dp, inject, loads):
        """a rail of `src` feeds net `dn` of `dst`: the current dst draws, the voltage after the cable"""
        bs, bd = self.boards[src["board"]], self.boards[dst["board"]]
        lo, hi = bs.net_iv[sn]
        rail = next((r for r in bd.rails if dn in r["nets"]), None)
        if rail is None:
            # dst does not declare the net as a rail (erc.yaml rails:): verc again with it, for its load
            cfg = copy.deepcopy(bd.cfg)
            cfg.setdefault("rails", {})[dn] = {"min": lo, "max": hi}
            (cfg.get("levels") or {}).pop(dn, None)
            rail = next((r for r in verc.Board(bd.dir, cfg=cfg).check().rails if dn in r["nets"]), None)
        i_ma = rail["load_mA"] if rail else 0.0
        side = "from" if src is c["from"] else "to"
        n_wires = max(1, sum(1 for q in c["pairs"] if q[f"{side}_net"] == sn))
        share = i_ma / n_wires
        key = (src["ref"], sp)
        loads[src["board"]][key] = max(loads[src["board"]].get(key, 0.0), share)
        drop = self.loop_drop(c, i_ma, n_wires)
        lo_d = max(0.0, lo - drop)
        rails = inject[dst["board"]]["rails"]
        old = rails.get(dn)
        rails[dn] = {"min": min(lo_d, old["min"]) if old else lo_d, "max": max(hi, old["max"]) if old else hi}
        frm, to = f"{src['board']}.{src['ref']}.{sp}", f"{dst['board']}.{dst['ref']}.{dp}"
        if any(r["from"] == frm and r["to"] == to for r in self.power):
            return
        self.power.append({"connection": c["id"], "from": frm, "from_net": sn, "to": to, "to_net": dn,
                           "delivered": [round(lo, 3), round(hi, 3)], "drop_v": round(drop, 4),
                           "arrives": [round(lo_d, 3), round(hi, 3)], "load_mA": round(share, 1),
                           "rail_load_mA": round(i_ma, 1), "wires": n_wires})
        assumed = (bd.cfg.get("rails") or {}).get(dn)
        if assumed:
            amin, amax = float(assumed["min"]), float(assumed["max"])
            if lo_d < amin - 1e-9 or hi > amax + 1e-9:
                self.add(WARN, "RAIL_ASSUMPTION", c["id"], f"{dst['board']}'s erc.yaml assumes {dn} {amin:.3f}.."
                         f"{amax:.3f} V; {src['board']} delivers {lo:.3f}..{hi:.3f} V on {sn}"
                         + (f", {lo_d:.3f} V after {drop * 1000:.0f} mV cable drop" if drop > 0 else "")
                         + f" - checked with the delivered values; update {dst['board']}'s erc.yaml")
        decl = bs.conn_loads.get(key)
        if decl is None:
            self.add(ERR, "LOAD_UNDECLARED", c["id"], f"{dst['board']} draws {share:.0f} mA from {src['board']}'s "
                     f"{sn} through {src['ref']}.{sp}; declare it in {src['board']}'s erc.yaml: connector_loads: "
                     f"{{{src['ref']}.{sp}: {max(1, round(share))}}}")
        elif decl[0] + 1e-6 < share:
            self.add(ERR, "LOAD_TOO_SMALL", c["id"], f"{src['board']}'s erc.yaml declares {decl[0]:.0f} mA on "
                     f"{src['ref']}.{sp}, but {dst['board']} draws {share:.0f} mA there: raise it to "
                     f"{max(1, round(share))}")

    def compare_level(self, c, board, net, got, src_board, src_net):
        assumed = (self.boards[board].cfg.get("levels") or {}).get(net)
        if assumed and "max" in assumed and got["max"] > float(assumed["max"]) + 1e-9:
            self.add(WARN, "LEVEL_ASSUMPTION", c["id"], f"{board}'s erc.yaml assumes {net} at most "
                     f"{float(assumed['max']):.2f} V; {src_board} drives it up to {got['max']:.2f} V ({src_net})")

    def loop_drop(self, c, i_ma, n_wires):
        """volts lost in the supply wires and the ground return over the cable"""
        if c["kind"] == "board_to_board" or not c.get("length_mm") or c.get("awg") not in AWG:
            return 0.0
        r = AWG[c["awg"]][0] * float(c["length_mm"]) / 1000.0
        return i_ma / 1000.0 * r * (1.0 / n_wires + 1.0 / max(1, c.get("ground_pins", 0)))

    def cable(self, c):
        rows = [r for r in self.power if r["connection"] == c["id"]]
        if not rows:
            return
        rating = c.get("contact_rating_a")
        wired = c["kind"] != "board_to_board" and c.get("length_mm")
        if wired and c.get("awg") not in AWG:
            self.add(WARN, "NO_GAUGE", c["id"], f"a {c['kind']} carrying power without `awg:` "
                     f"({', '.join(str(x) for x in AWG)}): no voltage drop or wire current check")
        total = sum(r["load_mA"] * r["wires"] for r in rows)
        per = [(r["from"], r["load_mA"]) for r in rows] + [("ground return", total / max(1, c.get("ground_pins", 0)))]
        for where, ma in per:
            a = ma / 1000.0
            if rating and a > float(rating):
                self.add(ERR, "CONTACT_CURRENT", c["id"], f"{where}: {a:.2f} A per contact, over the connector's "
                         f"{float(rating):.2f} A rating")
            if wired and c.get("awg") in AWG and a > AWG[c["awg"]][1]:
                self.add(WARN, "WIRE_CURRENT", c["id"], f"{where}: {a:.2f} A in one AWG {c['awg']} wire (conservative "
                         f"limit {AWG[c['awg']][1]:.2f} A): a thicker gauge or more wires in parallel")
        if not rating:
            self.add(INFO, "NO_CONTACT_RATING", c["id"], "no contact_rating_a: the current per contact is not checked")

    def bus_hints(self, c):
        if c["kind"] == "board_to_board" or not c.get("length_mm") or float(c["length_mm"]) <= LONG_SLOW_BUS_MM:
            return
        nets = sorted({p["from_net"] for p in c["pairs"] if SLOW_BUS.search(p["from_net"])})
        if nets:
            self.add(WARN, "BUS_OVER_CABLE", c["id"], f"{', '.join(nets)} over {float(c['length_mm']):.0f} mm of "
                     "cable: I2C / SPI are board-level buses (capacitance, ringing, ground shift) - a differential "
                     "link (CAN, RS-485), a bus extender or a shorter cable")

    def rerun(self, inject, loads):
        """each board's verc again with the other boards' real values: the findings it did not have on its own"""
        key = lambda f: (f["code"], f["ref"], f["pin"])  # noqa: E731
        for name, b in self.boards.items():
            inj, ld = inject.get(name), loads.get(name)
            if not inj and not ld:
                continue
            cfg = copy.deepcopy(b.cfg)
            if inj:
                for n, v in inj["rails"].items():
                    cfg.setdefault("rails", {})[n] = v
                    (cfg.get("levels") or {}).pop(n, None)
                for n, v in inj["levels"].items():
                    if n not in (cfg.get("rails") or {}):
                        cfg.setdefault("levels", {})[n] = v
            if ld:
                cl = cfg.setdefault("connector_loads", {})
                for (ref, pin), ma in ld.items():
                    v = cl.get(f"{ref}.{pin}")
                    old = (v.get("i") if isinstance(v, dict) else v) if v is not None else 0
                    cl[f"{ref}.{pin}"] = max(float(old or 0), ma)
            nb = verc.Board(b.dir, cfg=cfg).check()
            before = {key(f) for f in b.findings if f["sev"] in (ERR, WARN)}
            new = [f for f in nb.findings if f["sev"] in (ERR, WARN) and key(f) not in before
                   and f["code"] != "CONN_LOAD_UNDECLARED"]
            self.added[name] = new
            for f in new:
                where = f"{name}.{f['ref']}" + (f".{f['pin']}" if f["pin"] else "")
                self.add(f["sev"], f"BOARD_{f['code']}", where, f"with the other boards connected: {f['msg']}")

    # ------------------------------------------------------------ output
    def errors(self, strict=False):
        return [f for f in self.findings if f["sev"] == ERR or (strict and f["sev"] == WARN)]

    def summary(self):
        boards = []
        for name, path in self.paths.items():
            try:
                meta = json.load(open(os.path.join(path, "project.json")))
            except (OSError, ValueError):
                meta = {}
            b = self.boards.get(name)
            boards.append({"name": name, "path": os.path.relpath(path, self.dir),
                           "title": meta.get("title", "") if isinstance(meta, dict) else "",
                           "built": b is not None, "errors": len(b.errors()) if b else None})
        return {"name": self.cfg.get("name") or os.path.basename(self.dir), "ok": not self.errors(),
                "boards": boards, "connections": self.connections, "power": self.power, "findings": self.findings}

    def harness_rows(self):
        rows = []
        for c in self.connections:
            for i, p in enumerate(c["pairs"], 1):
                rows.append({"connection": c["id"], "kind": c["kind"], "wire": i,
                             "from": f"{c['from']['board']}.{c['from']['ref']}.{p['from_pin']}", "from_net": p["from_net"],
                             "to": f"{c['to']['board']}.{c['to']['ref']}.{p['to_pin']}", "to_net": p["to_net"],
                             "awg": c.get("awg") or "", "length_mm": c.get("length_mm") or "",
                             "from_mate": c["mates"].get("from", ""), "to_mate": c["mates"].get("to", "")})
        return rows

    def report(self):
        s = self.summary()
        warns = sum(1 for f in self.findings if f["sev"] == WARN)
        out = [f"# System check: {s['name']}", "",
               f"**{'OK' if s['ok'] else 'FAIL'}** - {len(self.errors())} error(s), {warns} warning(s)", "",
               "## Boards", "", "| board | folder | title | its own verc errors |", "|---|---|---|---|"]
        for b in s["boards"]:
            out.append(f"| {b['name']} | {b['path']} | {b['title']} | {'not built' if not b['built'] else b['errors']} |")
        out += ["", "## Connections", ""]
        for c in self.connections:
            extra = ", ".join(x for x in (
                f"{c['length_mm']} mm" if c.get("length_mm") else "", f"AWG {c['awg']}" if c.get("awg") else "",
                f"{c['contact_rating_a']} A per contact" if c.get("contact_rating_a") else "") if x)
            out += [f"### {c['id']} ({c['kind']}{', ' + extra if extra else ''})", "",
                    f"{c['from']['board']}.{c['from']['ref']} - {c['to']['board']}.{c['to']['ref']}"
                    + (f": {c['note']}" if c.get("note") else ""), "",
                    "| from pin | net | to pin | net |", "|---|---|---|---|"]
            out += [f"| {p['from_pin']} | {p['from_net']} | {p['to_pin']} | {p['to_net']} |" for p in c["pairs"]]
            out.append("")
        if self.power:
            out += ["## Power between boards", "",
                    "| connection | from | to | delivered | cable drop | arrives | per wire |",
                    "|---|---|---|---|---|---|---|"]
            for r in self.power:
                out.append(f"| {r['connection']} | {r['from']} ({r['from_net']}) | {r['to']} ({r['to_net']}) | "
                           f"{r['delivered'][0]:.3f}..{r['delivered'][1]:.3f} V | {r['drop_v'] * 1000:.0f} mV | "
                           f"{r['arrives'][0]:.3f}..{r['arrives'][1]:.3f} V | {r['load_mA']:.0f} mA |")
            out.append("")
        out += ["## Findings", ""]
        for f in sorted(self.findings, key=lambda f: ({ERR: 0, WARN: 1}.get(f["sev"], 2), f["where"])):
            out.append(f"- **{f['sev']}** `{f['code']}` {f['where']}: {f['msg']}")
        if not self.findings:
            out.append("none")
        return "\n".join(out) + "\n"

    def write(self, outdir=None):
        outdir = outdir or os.path.join(self.dir, "run", "out")
        os.makedirs(outdir, exist_ok=True)

        def put(name, text):
            tmp = os.path.join(outdir, f".{name}.{os.getpid()}.tmp")
            with open(tmp, "w", newline="") as f:
                f.write(text)
            os.replace(tmp, os.path.join(outdir, name))  # the site reads these while runs write them

        put("system.json", json.dumps(self.summary(), indent=1))
        put("system_report.md", self.report())
        buf = io.StringIO()
        w = csv.DictWriter(buf, fieldnames=["connection", "kind", "wire", "from", "from_net", "to", "to_net", "awg",
                                            "length_mm", "from_mate", "to_mate"])
        w.writeheader()
        w.writerows(self.harness_rows())
        put("harness.csv", buf.getvalue())
        return outdir


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("system", help=f"folder with {SPEC_FILE}")
    ap.add_argument("--strict", action="store_true", help="warnings count as errors")
    ap.add_argument("-q", "--quiet", action="store_true", help="errors only")
    a = ap.parse_args()
    if not os.path.exists(os.path.join(a.system, SPEC_FILE)):
        print(f"SYSTEM_FAIL: no {SPEC_FILE} in {a.system}")
        return 1
    s = System(a.system).load().check()
    out = s.write()
    for f in s.findings:
        if f["sev"] == ERR or (f["sev"] == WARN and not a.quiet):
            print(f"{f['sev']:5} {f['code']:<20} {f['where']:<16} {f['msg']}")
    for r in s.power:
        print(f"power {r['from']} -> {r['to']}: {r['load_mA']:.0f} mA per wire, {r['delivered'][0]:.3f}.."
              f"{r['delivered'][1]:.3f} V, {r['arrives'][0]:.3f} V after {r['drop_v'] * 1000:.0f} mV")
    print(f"report: {os.path.join(out, 'system_report.md')}")
    warns = sum(1 for f in s.findings if f["sev"] == WARN)
    if s.errors(a.strict):
        print(f"SYSTEM_FAIL: {len(s.errors())} error(s), {warns} warning(s)")
        return 1
    print(f"SYSTEM_OK: {len(s.boards)} boards, {len(s.connections)} connections ({warns} warning(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
