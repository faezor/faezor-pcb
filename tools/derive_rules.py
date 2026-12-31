#!/usr/bin/env python3
"""Derive the implicit placement rules of a board from its netlist + part specs.

  derive_rules.py BOARD_DIR [--problem run/state/place_problem.json]
    -> run/state/place_rules.json   (for pcbplace and loopcheck)
    -> run/out/place_rules.md       (the same rules as a review table)

Nothing here knows about coordinates except for one tie-break: when several
caps sit on the same supply net, each supply pin gets the nearest remaining
small cap in the *current* placement (so the rules follow the designer's
intent of which cap belongs to which pin).

Rule vocabulary (docs/placement.md): near, closer, loop, apart, fixed.
Rail caps (datasheet caps, decoupling, regulator output, bead / entry / proximity bulk
caps) are measured pad EDGE to pad EDGE (`edge: true`: the copper gap between the cap's
pad and the pin's, whatever the packages; see cap_max), every other near rule pad centre
to pad centre.
Fixed by default: connectors, mounting holes / mechanical parts (part of the
outline, not components), parts locked in KiCad and parts the user placed by hand
(run/user_placement.yaml - `free` cannot lift those); everything else moves and
rotates freely (45-degree steps). Per board: erc.yaml `place: {fixed: {REF: why}, free: [REF], rot_step: 90,
rules: [{type: near|loop|..., ..., why: ...}]}` (rules no spec can express, e.g. a half-bridge's commutation loop).
"""
import argparse, json, math, os, sys
from collections import defaultdict
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import verc  # noqa: E402

def cap_max(uF):
    """Distance limit by capacitor value, pad edge to pad edge (mm).

    Edges, not centres: the centre distance adds both pads' reach, and that depends on the package - a 100 nF cap could
    never meet the former 1.5 mm (centres) at a SOIC-16 pin (1.95 mm long pads: 2.2 mm with the pads 0.77 mm apart).
    The limits are the former centre limits (1.5 / 2.5 / 4.0) minus 0.65 mm, the reach of an 0402 cap pad plus a QFN
    pin end-on (0.3 + 0.35), so small packages keep their verdicts; 0.85 mm is also within what the placer can reach
    with an 0603 at a KiCad IC pin (courtyard margins 0.28 + 0.28 + its 0.25 mm routing gap = 0.81 mm)."""
    if uF <= 0.15:
        return 0.85
    if uF <= 1.5:
        return 1.85
    return 3.35


def spec_reach(v, cap, pin):
    """The reach the part's own spec gives a capacitor at this pin: (mm, [the group's pins]) from the `decoupling` rule
    with a `within` whose group holds the pin and whose `caps` list a capacitor of this value (value +-tol, or >=
    min); of several the one with the fewest pins. tools/speccheck.py judges that rule: pad centre to pad centre, from
    the nearest pin of the group. None when the spec has none - then the limit is the one by value (cap_max).

    Why: a part whose spec carries its reach (a radar chip with 37 such rules from its vendor's layout: a 10 uF within
    5 mm of its group, a 220 nF within 3) was judged a second time by the value alone - 61 capacitors "over their
    limit" in the placement rules and the anchor check that the spec's own rule passes."""
    ref, no = pin.split(".", 1)
    s = v.spec.get(ref) or {}
    cv = verc.parse_value(v.comps[cap].get("value")) or 0.0
    best = None
    for r in s.get("rules") or []:
        if not isinstance(r, dict) or r.get("type") != "decoupling" or r.get("within") is None:
            continue
        names = r.get("pins") or r.get("pin") or []
        pins = []
        for w in map(str, names if isinstance(names, list) else [names]):
            hit = [n for n, ps in (s.get("pins") or {}).items()
                   if isinstance(ps, dict) and str(ps.get("name", "")).upper() == w.upper()]
            pins += [h for h in (hit or [w]) if h not in pins]
        if no not in pins:
            continue
        for want in r.get("caps") or []:
            if not isinstance(want, dict):
                continue
            val = verc.parse_value(want.get("value")) if want.get("value") is not None else None
            vmin = verc.parse_value(want.get("min")) if want.get("min") is not None else None
            if cv and ((val and abs(cv - val) <= float(want.get("tol", 0.2)) * val) or (vmin and cv >= vmin * 0.999)):
                if best is None or len(pins) < len(best[1]):
                    best = (float(r["within"]), pins)
                break
    return best


def inside_reach(cands):
    """Of a supply pin's capacitors that their part's spec gives a reach - cands: [(pad-centre distance from the nearest
    pin of the rule's group, capacitor, spec_reach()'s (mm, pins) or None)] - the nearest one inside its reach, or None.

    Why: tools/loopcheck.py judged every supply pin by a rule of thumb alone (its nearest capacitor within 5.35 mm, pad
    edge to pad edge) - a radar chip's supply pin whose 10 uF stands 7.6 mm away was an error, although the part's
    spec gives that capacitor a reach of 8.4 mm there, measured on the vendor's own board (7.4 mm). Where the spec has
    a rule it decides, by its measure (tools/speccheck.py: pad centres, from the nearest pin of the group) - as in
    tools/anchorcheck.py and tools/place_check.py for a capacitor over its limit by value."""
    ok = [(dc, c, r) for dc, c, r in cands if r and dc <= r[0] + 1e-6]
    return min(ok, key=lambda t: (t[0], t[1])) if ok else None


class Deriver:
    def __init__(self, board_dir, problem):
        self.board_dir = board_dir
        self.v = verc.Board(board_dir).check()
        self.p = problem
        self.parts = {q["ref"]: q for q in problem["parts"]} if problem else {}
        self.rules = []
        self.reserved = set()
        self.cfg = (self.v.cfg.get("place") or {})

    def pos(self, ref, pin):
        q = self.parts.get(ref)
        if not q:
            return None
        pad = next((p for p in q["variants"][0]["pads"] if p["num"] == str(pin)), None)
        return (q["x"] + pad["dx"], q["y"] + pad["dy"]) if pad else None

    def add(self, **r):
        self.rules.append(r)

    def cap_pad(self, cap, net):
        a, b = self.v.two_term(cap)
        return "1" if a == net else "2"

    def cap_uF(self, cap):
        return (verc.parse_value(self.v.comps[cap].get("value")) or 0) * 1e6

    # ---------------------------------------------------------------- rules
    def fixed(self):
        free = set(self.cfg.get("free") or [])
        explicit = self.cfg.get("fixed") or {}
        # parts the user placed by hand in the browser editor stay where the user put them: `free` cannot lift that
        import user_placement
        user = user_placement.load(os.path.join(self.board_dir, user_placement.FILE))
        for ref, q in self.parts.items():
            if ref in user:
                self.add(type="fixed", ref=ref, why="placed by the user (run/user_placement.yaml)")
                continue
            why = None
            if ref in explicit:
                why = explicit[ref]
            elif q.get("hole"):
                h = q["hole"]
                why = f"mounting hole ({h['screw']}: no part within {h['r']} mm of its centre, either side)"
            elif q["locked"]:
                why = "locked in KiCad"
            elif q["mechanical"]:
                why = "mechanical (mounting hole / no net)"
            elif self.v.kind.get(ref) == "connector":
                why = "connector (mechanical interface)"
            if why and ref not in free:
                self.add(type="fixed", ref=ref, why=why)

    def datasheet_caps(self):
        """Spec pins with a datasheet-required cap (`cap: [min, max]`) get that cap
        anchored to exactly this pin, ahead of any heuristic (optional `place_max`: mm, pad edge to pad edge)."""
        for ref, s in sorted(self.v.spec.items()):
            if not s:
                continue
            for no, ps in s["pins"].items():
                if not ps.get("cap") or (ref, no) not in self.v.pin_net:
                    continue
                net = self.v.pin_net[(ref, no)]
                caps = [c for c, k in self.v.kind.items() if k == "capacitor" and net in self.v.two_term(c)
                        and any(x in self.v.gnd for x in self.v.two_term(c)) and c not in self.reserved]
                # the cap the netlist anchors to this pin is the one; without such an anchor the caps it anchors to no
                # other pin. A cap anchored elsewhere belongs there, not here because it shares the net (a buck's
                # three output caps, anchored to its inductor, and four loads' 100 nF were all held 2 mm from the next
                # regulator's VIN) - unless this pin would be left without any
                for c in ([c for c in caps if self.anchor_of(c) == f"{ref}.{no}"]
                          or [c for c in caps if not self.anchor_of(c)] or caps):
                    self.reserved.add(c)
                    self.add(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=f"{ref}.{no}",
                             max=float(ps.get("place_max", 1.35)), edge=True, w=12.0,
                             why=f"{ref} {ps.get('name', no)} requires this cap (datasheet: {ps['cap'][0]}-{ps['cap'][1]} uF)")

    def anchor_of(self, cap):
        """the pin the netlist names for this part (graph["anchors"]); None when it names none, or one that is not on
        one of the part's nets (graph_anchors makes no rule from such an entry either)"""
        anc = self.v.g.get("anchors") or {}
        pin = anc.get(cap) if isinstance(anc, dict) else None
        if not isinstance(pin, str) or "." not in pin:
            return None
        net = self.v.pin_net.get(tuple(pin.split(".", 1)))
        return pin if net and net in self.v.two_term(cap) else None

    def graph_anchors(self):
        """The netlist's own anchors (graph["anchors"]: {"C3": "U3.1"} - gen/build.py names the pin each cap serves) come
        before the proximity heuristics: the cap belongs at that pin, wherever the current placement put it. Caps only
        (a series resistor serves both ends); a cap a datasheet rule already holds keeps that rule."""
        anc = self.v.g.get("anchors") or {}
        if not isinstance(anc, dict):
            return
        for c, pin in sorted(anc.items()):
            if self.v.kind.get(c) != "capacitor" or c in self.reserved or not isinstance(pin, str) or "." not in pin:
                continue
            ref, no = pin.split(".", 1)
            net = self.v.pin_net.get((ref, no))
            if not net or net not in self.v.two_term(c):
                continue
            self.reserved.add(c)
            ps = (self.v.spec.get(ref) or {}).get("pins", {}).get(no, {})
            why = f"netlist anchor: {c} ({self.v.comps[c]['value']}) serves {ref} {ps.get('name', no)} ({net})"
            r = dict(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=pin, max=cap_max(self.cap_uF(c)), edge=True, w=10.0,
                     why=why)
            # the limit stays the one by value (what the placer aims for); where the part's own spec gives this
            # capacitor a reach, the rule carries it, and the reports say when a capacitor over the value's limit is
            # inside it (tools/place_check.py, tools/anchorcheck.py): one verdict for one capacitor, the spec's
            reach = spec_reach(self.v, c, pin)
            if reach:
                r["spec"] = {"within": reach[0], "pins": [f"{ref}.{g}" for g in reach[1]]}
            self.add(**r)

    def decoupling(self):
        """Global matching per supply net: every supply pin on the net (any IC) gets its
        nearest small cap (pairing by pad centres in the current placement); leftover caps are bulk caps
        near their nearest supply pin. Limits pad edge to pad edge (cap_max)."""
        gnd = self.v.gnd
        taken = set(self.reserved)
        pins_by_net = defaultdict(list)
        for ref, s in sorted(self.v.spec.items()):
            if not s or s.get("kind") in ("connector", "bead", "led", "crystal"):
                continue
            for no, ps in s["pins"].items():
                net = self.v.pin_net.get((ref, no))
                if ps.get("type") in ("supply", "supply_out") and net and net not in gnd:
                    pins_by_net[net].append((ref, no, ps))
        primary = defaultdict(list)  # (ref, no) -> near rules for the "closer" pass
        # regulator outputs first: their output cap is a stability requirement of the
        # regulator (datasheet), so it belongs at VOUT, not to whichever load is nearest
        for net, pins in pins_by_net.items():
            for ref, no, ps in pins:
                s = self.v.spec.get(ref) or {}
                if ps.get("type") != "supply_out" or s.get("kind") not in ("ldo", "buck"):
                    continue
                caps = [c for c, k in self.v.kind.items() if k == "capacitor" and net in self.v.two_term(c)
                        and any(x in gnd for x in self.v.two_term(c)) and c not in taken]
                if not caps:
                    continue
                at = self.pos(ref, no)
                c = max(caps, key=lambda c: (self.cap_uF(c), -math.dist(self.pos(c, self.cap_pad(c, net)) or (1e9, 1e9), at or (0, 0))))
                taken.add(c)
                r = dict(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=f"{ref}.{no}", max=min(cap_max(self.cap_uF(c)), 1.85),
                         edge=True, w=12.0, why=f"{ref} output cap {self.v.comps[c]['value']} at {ps.get('name', no)} (regulator stability)")
                self.add(**r); primary[(ref, no)].append(r)
        for net, pins in pins_by_net.items():
            caps = [c for c, k in self.v.kind.items() if k == "capacitor" and net in self.v.two_term(c)
                    and any(x in gnd for x in self.v.two_term(c)) and c not in taken]
            if not caps:
                continue
            d = lambda c, pin: math.dist(self.pos(c, self.cap_pad(c, net)) or (1e9, 1e9), self.pos(pin[0], pin[1]) or (0, 0))
            pairs = sorted(((d(c, pin), c, pin) for c in caps if self.cap_uF(c) <= 1.5 for pin in pins), key=lambda x: x[0])
            done_pins = set()
            for dist_, c, pin in pairs:
                if c in taken or (pin[0], pin[1]) in done_pins:
                    continue
                taken.add(c); done_pins.add((pin[0], pin[1]))
                ref, no, ps = pin
                r = dict(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=f"{ref}.{no}", max=cap_max(self.cap_uF(c)), edge=True, w=10.0,
                         why=f"decoupling {ref} {ps.get('name', no)} ({net}), {self.v.comps[c]['value']}")
                self.add(**r); primary[(ref, no)].append(r)
            for c in sorted(caps, key=self.cap_uF):
                if c in taken:
                    continue
                # a reason beats proximity: filter bulk at the bead output, entry bulk at the power connector
                bead = self.bead_feeding(net)
                if bead:
                    taken.add(c)
                    self.add(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=f"{bead[0]}.{bead[1]}", max=2.35, edge=True, w=4.0,
                             why=f"{bead[0]} filter bulk cap {self.v.comps[c]['value']} at the bead output")
                    continue
                conn = self.connector_feeding(net)
                if conn:
                    taken.add(c)
                    self.add(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=f"{conn[0]}.{conn[1]}", max=4.35, edge=True, w=4.0,
                             why=f"input bulk cap {self.v.comps[c]['value']} on {net} at power entry {conn[0]}")
                    continue
                pin = min(pins, key=lambda pin: d(c, pin))
                taken.add(c)
                ref, no, ps = pin
                r = dict(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=f"{ref}.{no}", max=cap_max(self.cap_uF(c)) + 2.0,
                         edge=True, w=3.0, weak=True, why=f"bulk cap on {net} ({self.v.comps[c]['value']}) near {ref} (anchor chosen by proximity)")
                self.add(**r); primary[(ref, no)].append(r)
        for key, rs in primary.items():
            rs = sorted(rs, key=lambda r: self.cap_uF(r["a"].split(".")[0]))
            for small_r, big_r in zip(rs, rs[1:]):
                if self.cap_uF(small_r["a"].split(".")[0]) < self.cap_uF(big_r["a"].split(".")[0]):
                    self.add(type="closer", a=small_r["a"], b=small_r["b"], c=big_r["a"], w=2.0,
                             why=f"{small_r['a'].split('.')[0]} (smaller) closer to {small_r['b']} than {big_r['a'].split('.')[0]}")

    def bead_feeding(self, net):
        """(bead ref, output pad) if `net` is the downstream side of a ferrite bead / inductor filter."""
        srcs = {r["net"] for r in self.v.rails}
        for ref, k in self.v.kind.items():
            if k not in ("bead", "inductor"):
                continue
            a, b = self.v.two_term(ref)
            if net in (a, b):
                other = b if net == a else a
                if other in srcs or net not in srcs:
                    return ref, ("1" if net == a else "2")
        return None

    def connector_feeding(self, net):
        """(connector ref, pin) if `net` is an external rail entering through a connector."""
        ext = {r["net"] for r in self.v.rails if r["source"] == "external"}
        if net not in ext:
            return None
        for r, p in self.v.net_pins.get(net, []):
            if self.v.kind.get(r) == "connector":
                return r, p
        return None

    def signal_caps(self):
        """Caps from a signal net to GND (reset / filter caps) sit at the IC pin on that net."""
        rails = {r["net"] for r in self.v.rails} | {n for r in self.v.rails for n in r["nets"]} | self.v.gnd
        for c, k in self.v.kind.items():
            if k != "capacitor" or c in self.reserved:
                continue
            a, b = self.v.two_term(c)
            sig = a if b in self.v.gnd else (b if a in self.v.gnd else None)
            if not sig or sig in rails or any(r.get("a", "").startswith(c + ".") for r in self.rules):
                continue
            ic = [(r, p) for r, p in self.v.net_pins.get(sig, []) if self.v.spec.get(r) and self.v.kind.get(r) is None]
            if ic:
                r, p = ic[0]
                name = self.v.spec[r]["pins"].get(p, {}).get("name", p)
                self.add(type="near", a=f"{c}.{self.cap_pad(c, sig)}", b=f"{r}.{p}", max=2.0, w=5.0,
                         why=f"{c} ({self.v.comps[c]['value']}) filters {r} {name} ({sig})")

    def bucks(self):
        bucks = [(ref, s) for ref, s in self.v.spec.items() if s and s.get("kind") == "buck"]
        cins = set()
        # every buck's input cap first: a buck's output rail feeds other converters, and their input caps are no
        # output caps of the buck before them
        for ref, s in bucks:
            pin = lambda nm: self.v.pin_by_name(ref, nm)
            vin = pin(s.get("in", "IN"))
            gndp = next(no for no, ps in s["pins"].items() if ps.get("type") == "ground")
            vin_net = self.v.pin_net.get((ref, vin))
            caps = [c for c, k in self.v.kind.items() if k == "capacitor" and vin_net in self.v.two_term(c)
                    and any(t in self.v.gnd for t in self.v.two_term(c))]
            # the cap the netlist anchors to this pin, else one it anchors to no other pin (that cap belongs there,
            # wherever the placement put it), else any on the net as before; among them by size and distance
            caps = ([c for c in caps if self.anchor_of(c) == f"{ref}.{vin}"]
                    or [c for c in caps if not self.anchor_of(c)] or caps)
            at = self.pos(ref, vin)
            if caps:
                caps.sort(key=lambda c: (self.cap_uF(c) < 4.0, math.dist(self.pos(c, self.cap_pad(c, vin_net)) or (1e9, 1e9), at or (0, 0))))
                cin = caps[0]
                cins.add(cin)
                self.reserved.add(cin)  # the hot-loop cap belongs to the buck, not to decoupling
                pn = self.cap_pad(cin, vin_net)
                pg = "2" if pn == "1" else "1"
                self.add(type="loop", pads=[f"{ref}.{vin}", f"{cin}.{pn}", f"{cin}.{pg}", f"{ref}.{gndp}"], max=6.0, w=20.0,
                         why=f"buck {ref} input hot loop via {cin}")
                self.add(type="near", a=f"{cin}.{pn}", b=f"{ref}.{vin}", max=1.5, w=15.0, why=f"buck {ref} input cap")
        for ref, s in bucks:
            pin = lambda nm: self.v.pin_by_name(ref, nm)
            sw, fb = pin(s.get("sw", "SW")), pin(s.get("fb", "FB"))
            sw_net, fb_net = (self.v.pin_net.get((ref, p)) for p in (sw, fb))
            ind = next((r for r, k in self.v.kind.items() if k == "inductor" and sw_net in self.v.two_term(r)), None)
            if ind:
                ip = "1" if self.v.two_term(ind)[0] == sw_net else "2"
                op = "2" if ip == "1" else "1"
                out_net = self.v.two_term(ind)[int(op) - 1]
                self.add(type="near", a=f"{ind}.{ip}", b=f"{ref}.{sw}", max=2.0, w=15.0, why=f"buck {ref} switch node short")
                # output caps close the output loop at the inductor's output pad. Not every cap of 4 uF and more on the
                # output rail is one: the input cap of a converter the rail feeds is not, and neither is a cap the
                # netlist anchors to a pin (a load's, held there by its anchor rule; one anchored to the inductor's
                # pad has that rule already). A 5 V rail feeding twelve converters had twelve rules "at the inductor,
                # 3 mm" for their input caps, 70 - 100 mm away, that no placement can meet
                for c, k in self.v.kind.items():
                    if k == "capacitor" and out_net in self.v.two_term(c) and any(x in self.v.gnd for x in self.v.two_term(c)) \
                            and self.cap_uF(c) >= 4.0 and c not in cins and not self.anchor_of(c):
                        self.reserved.add(c)
                        self.add(type="near", a=f"{c}.{self.cap_pad(c, out_net)}", b=f"{ind}.{op}", max=3.0, w=8.0,
                                 why=f"buck {ref} output cap {self.v.comps[c]['value']} at the inductor")
            bs = pin(s.get("bs", "BS"))
            if bs and (ref, bs) in self.v.pin_net:
                bs_net = self.v.pin_net[(ref, bs)]
                cb = next((c for c, k in self.v.kind.items() if k == "capacitor" and set(self.v.two_term(c)) == {bs_net, sw_net}), None)
                if cb:
                    self.add(type="near", a=f"{cb}.{self.cap_pad(cb, bs_net)}", b=f"{ref}.{bs}", max=1.5, w=8.0,
                             why=f"buck {ref} bootstrap cap")
            for r_, k in self.v.kind.items():
                if k == "resistor" and fb_net in self.v.two_term(r_):
                    p = "1" if self.v.two_term(r_)[0] == fb_net else "2"
                    self.add(type="near", a=f"{r_}.{p}", b=f"{ref}.{fb}", max=2.5, w=6.0, why=f"buck {ref} feedback divider")
            if fb_net and sw_net:
                self.add(type="apart", a=fb_net, b=sw_net, min=1.0, w=5.0, why=f"buck {ref} FB away from switch node")

    def crystals(self):
        for ref, s in self.v.spec.items():
            if not s or s.get("kind") != "crystal":
                continue
            for pin, net in self.v.pins_of(ref).items():
                if net in self.v.gnd:
                    continue
                ic = [(r, p) for r, p in self.v.net_pins[net] if r != ref and self.v.kind.get(r) is None]
                for r, p in ic:
                    self.add(type="near", a=f"{ref}.{pin}", b=f"{r}.{p}", max=4.0, w=6.0, why=f"crystal {ref} next to {r} oscillator pin")
                for c, k in self.v.kind.items():
                    if k == "capacitor" and net in self.v.two_term(c):
                        self.add(type="near", a=f"{c}.{self.cap_pad(c, net)}", b=f"{ref}.{pin}", max=2.0, w=5.0,
                                 why=f"crystal {ref} load cap")

    def beads(self):
        for ref, k in self.v.kind.items():
            if k != "bead":
                continue
            a, b = self.v.two_term(ref)
            # downstream = the side that is not a rail source
            srcs = {r["net"] for r in self.v.rails}
            down = b if a in srcs else a
            dp = "2" if down == b else "1"
            caps = [c for c, kk in self.v.kind.items() if kk == "capacitor" and down in self.v.two_term(c)]
            # where the netlist anchors the bead to a pin, it belongs there (the limit of tools/anchorcheck.py for a
            # part that is no capacitor, pad edges), and it is asked to sit at a capacitor too only if that one is
            # anchored to no pin of its own: a bead anchored at its source, its capacitors anchored at the load's
            # balls 50 mm on, had the rule "the bead feeds its cap, 3 mm" besides
            mine = self.anchor_of(ref)
            if mine:
                pad = "1" if self.v.pin_net.get(tuple(mine.split(".", 1))) == a else "2"
                self.add(type="near", a=f"{ref}.{pad}", b=mine, max=5.0, edge=True, w=2.0,
                         why=f"netlist anchor: {ref} serves {mine} ({a if pad == '1' else b})")
                caps = [c for c in caps if not self.anchor_of(c)]
            if caps:
                c = min(caps, key=lambda c: math.dist(self.pos(c, self.cap_pad(c, down)) or (1e9, 1e9), self.pos(ref, dp) or (0, 0)))
                self.add(type="near", a=f"{ref}.{dp}", b=f"{c}.{self.cap_pad(c, down)}", max=3.0, w=2.0,
                         why=f"filter {ref} feeds its cap {c}")

    def connector_parts(self):
        for ref, k in self.v.kind.items():
            if k not in ("resistor", "capacitor", "diode"):
                continue
            nets = [n for n in self.v.two_term(ref) if n]
            rails = {r["net"] for r in self.v.rails} | {n for r in self.v.rails for n in r["nets"]} | self.v.gnd
            if any(n in rails for n in nets):
                continue  # rail caps are decoupling, handled above
            conn = set()
            only = True
            for n in nets:
                others = {r for r, p in self.v.net_pins[n] if r != ref}
                cs = {r for r in others if self.v.kind.get(r) == "connector"}
                if not cs:
                    only = False
                conn |= cs
            if only and conn and nets:
                j = sorted(conn)[0]
                for i, n in enumerate(self.v.two_term(ref)):
                    jp = next((p for r, p in self.v.net_pins.get(n, []) if r == j), None)
                    if jp:
                        self.add(type="near", a=f"{ref}.{i + 1}", b=f"{j}.{jp}", max=6.0, w=2.0,
                                 why=f"{ref} belongs at connector {j} (termination / protection)")
                        break

    def run(self):
        self.fixed(); self.datasheet_caps(); self.graph_anchors(); self.bucks(); self.decoupling(); self.crystals(); self.signal_caps(); self.beads(); self.connector_parts()
        self.board_rules()
        self.review()
        return self.rules

    def board_rules(self):
        """erc.yaml `place.rules`: rules no spec can express, each with its `why` - e.g. the commutation loop of a
        half-bridge (high-side FET, low-side FET, DC-link capacitor) or the gate-drive path of a power stage.
        Same vocabulary as the derived rules (near / closer / loop / apart / fixed)."""
        for r in self.cfg.get("rules") or []:
            r = dict(r)
            if not r.get("why"):
                raise SystemExit(f"derive_rules: erc.yaml place.rules entry without 'why': {r}")
            r.setdefault("w", 4.0)
            self.add(**r)

    def review(self):
        """Invariants that catch mis-derived rules (see docs/placement.md, 'Review')."""
        self.findings = []
        anchored = {}
        for r in self.rules:
            for key in ("a", "c"):
                if key in r and "." in str(r[key]):
                    anchored.setdefault(r[key].split(".")[0], []).append(r)
            if r["type"] == "loop":
                for pad in r["pads"]:
                    anchored.setdefault(pad.split(".")[0], []).append(r)
            if r["type"] == "near" and "." in r["b"]:
                anchored.setdefault(r["b"].split(".")[0], []).append(r)
        fixed = {r["ref"] for r in self.rules if r["type"] == "fixed"}
        for ref, k in sorted(self.v.kind.items()):
            if k in ("capacitor", "inductor", "bead", "crystal") and ref not in anchored and ref not in fixed:
                self.findings.append(("WARN", "UNANCHORED", ref, f"{ref} ({self.v.comps[ref]['value']}) has no placement rule"))
            elif ref in anchored and all(r.get("weak") for r in anchored[ref] if r["type"] == "near" and r["a"].startswith(ref + ".")) \
                    and any(r["type"] == "near" and r["a"].startswith(ref + ".") for r in anchored[ref]):
                self.findings.append(("WARN", "WEAK_ANCHOR", ref, f"{ref} anchored only by proximity: "
                                      + "; ".join(r["why"] for r in anchored[ref] if r.get("weak"))))
        for ref, s in self.v.spec.items():
            if not s or s.get("kind") not in ("ldo", "buck"):
                continue
            for no, ps in s["pins"].items():
                if ps.get("type") not in ("supply", "supply_out") or (ref, no) not in self.v.pin_net:
                    continue
                if s["kind"] == "buck" and ps.get("type") == "supply_out":
                    continue
                if not any(r["type"] in ("near", "loop") and (r.get("b") == f"{ref}.{no}" or f"{ref}.{no}" in r.get("pads", []))
                           for r in self.rules):
                    net = self.v.pin_net[(ref, no)]
                    has_cap = any(k == "capacitor" and net in self.v.two_term(c) for c, k in self.v.kind.items())
                    self.findings.append(("ERROR" if has_cap else "WARN", "REGULATOR_CAP", ref,
                                          f"{ref} {ps.get('name', no)} ({net}) has no cap rule" + ("" if has_cap else " and no cap on the net")))


def table(rules, parts=None):
    L = ["# Placement rules (derived)", "", "| type | constraint | weight | why |", "|---|---|---|---|"]
    for r in rules:
        if r["type"] == "near":
            c = f"{r['a']} ≤ {r['max']} mm from {r['b']}" + (" (pad edge to edge)" if r.get("edge") else "")
        elif r["type"] == "closer":
            c = f"{r['a']} closer to {r['b']} than {r['c']}"
        elif r["type"] == "loop":
            c = f"loop {' → '.join(r['pads'])} ≤ {r['max']} mm²"
        elif r["type"] == "apart":
            c = f"net {r['a']} ≥ {r['min']} mm from net {r['b']}"
        else:
            c = r.get("ref", "")
        L.append(f"| {r['type']} | {c} | {r.get('w', '')} | {r['why']} |")
    return "\n".join(L) + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board", nargs="?", default=WS)
    ap.add_argument("--problem")
    a = ap.parse_args()
    pp = a.problem or os.path.join(a.board, "run", "state", "place_problem.json")
    prob = json.load(open(pp)) if os.path.exists(pp) else None
    dv = Deriver(a.board, prob)
    Deriver.last = dv
    rules = dv.run()
    json.dump(rules, open(os.path.join(a.board, "run", "state", "place_rules.json"), "w"), indent=1)
    d = Deriver.last
    md = table(rules)
    if d.findings:
        md += "\n## Review\n\n" + "\n".join(f"- **{s}** {code} {ref}: {msg}" for s, code, ref, msg in d.findings) + "\n"
    os.makedirs(os.path.join(a.board, "run", "out"), exist_ok=True)
    open(os.path.join(a.board, "run", "out", "place_rules.md"), "w").write(md)
    counts = defaultdict(int)
    for r in rules:
        counts[r["type"]] += 1
    print(f"{len(rules)} rules: " + ", ".join(f"{v} {k}" for k, v in sorted(counts.items())))
    json.dump([{"sev": s, "code": c, "ref": r, "msg": m} for s, c, r, m in dv.findings],
              open(os.path.join(a.board, "run", "state", "place_rules_review.json"), "w"), indent=1)
    for s, c, r, m in dv.findings:
        print(f"{s:5} {c:<14} {m}")
    if any(s == "ERROR" for s, *_ in dv.findings):
        print("RULES_FAIL: derivation left a regulator without its caps")
        return 1


if __name__ == "__main__":
    sys.exit(main())
