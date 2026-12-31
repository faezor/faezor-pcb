#!/usr/bin/env python3
"""Power-loop and decoupling layout review (run inside the KiCad image).

  bin/kicad boards/<board> python3 /workspace/wb/loopcheck.py
    -> run/out/loops.json (findings), run/out/loops_overlay.json, run/out/loops.png

Uses the netlist + part specs (verc) to find which pads form each loop, then
measures them on the real copper:

Buck converters (spec kind: buck; pins in/sw/fb, optional bs):
  * input hot loop  VIN pad -> nearest input cap -> cap GND -> IC GND:
    polygon area, cap distance, and whether the GND return stays on the
    component layer (same zone island) or detours through vias.
  * switch node     SW net copper length/area (radiating antenna), SW->L distance.
  * bootstrap cap   distance to BS/SW pads.
  * feedback        divider distance to FB pin; FB copper clearance to SW copper.
Every IC supply pin: nearest bypass cap on that net (DECOUPLING), pad edge to pad edge like
the placement rules' rail caps (pcbgeom.pad_gap; the buck distances above: pad centres). A pin over
that rule of thumb whose part's own spec gives a capacitor of its net a reach there (a decoupling
rule with `within` whose group holds the pin) is judged by the spec: inside the reach it is no finding.
A finding accepted on purpose: erc.yaml `waive: [{id: "LOOPS:<CODE>:<ref>[.<pin>]", why: ...}]` - it is
printed as WAIVED with its reason and not counted; a waiver no finding uses is a warning (STALE_WAIVER).

Thresholds are conservative rules of thumb for <=2 A, ~1 MHz bucks on 2-layer
FR4 (TI SLVA958, ADI AN-139 guidance). Override per board in erc.yaml `layout:`.
"""
import argparse, json, math, os, sys
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbnew  # noqa: E402
import pcbgeom as G  # noqa: E402
import verc  # noqa: E402
from derive_rules import inside_reach, spec_reach  # noqa: E402

DEFAULTS = {
    "hot_loop_area_warn": 8.0, "hot_loop_area_err": 20.0,      # mm^2
    "cin_dist_warn": 2.5, "cin_dist_err": 5.0,                 # mm, VIN pad -> cap pad
    "sw_len_warn": 6.0, "sw_len_err": 12.0,                    # mm of SW-net track
    "bs_dist_warn": 3.0,                                       # mm
    "fb_dist_warn": 3.0, "fb_sw_clear_warn": 0.8,              # mm
    "decap_dist_warn": 2.35, "decap_dist_err": 5.35,           # mm, supply pin -> nearest cap, pad edge to pad edge
                                                               # (former centre limits 3 / 6 minus 0.65: derive_rules.cap_max)
}


def dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def area(poly):
    s = 0.0
    for (x1, y1), (x2, y2) in zip(poly, poly[1:] + poly[:1]):
        s += x1 * y2 - x2 * y1
    return abs(s) / 2


class Review:
    def __init__(self, board_dir=WS, pcb=None):
        self.v = verc.Board(board_dir).check()
        self.b = G.load(pcb or os.path.join(board_dir, "project", "board.kicad_pcb"))
        cfg = (self.v.cfg.get("layout") or {})
        self.t = dict(DEFAULTS, **cfg)
        self.findings, self.overlay = [], []
        # erc.yaml `waive: [{id: "LOOPS:<CODE>:<ref>" or "LOOPS:<CODE>:<ref>.<pin>", why: ...}]`: a finding accepted on
        # purpose, with its reason (as verc's, anchorcheck's and place_check's waivers) - printed, not counted
        self.waived = {str(w.get("id")): str(w["why"]) for w in (self.v.cfg.get("waive") or [])
                       if isinstance(w, dict) and str(w.get("id", "")).startswith("LOOPS:") and w.get("why")}
        self.waiver_used = set()
        self.pad = {}
        for fp, p in G.pads(self.b):
            self.pad[(fp.GetReference(), p.GetNumber())] = (fp, p)
        self.side = {fp.GetReference(): ("B.Cu" if fp.GetLayer() == pcbnew.B_Cu else "F.Cu")
                     for fp in self.b.Footprints()}

    # ---------------------------------------------------------------- helpers
    def add(self, sev, code, ref, msg, pin=None, **geo):
        """-> the finding's severity as it is kept: an ERROR / WARN that erc.yaml waives with a reason (LOOPS:<code>:<ref>,
        or LOOPS:<code>:<ref>.<pin> for the finding of one pin) is WAIVED - printed with its reason, not counted.

        Why: this review had no way to accept a finding. A board whose part stands where its vendor's own layout has
        it (a supply ball's nearest capacitor 7.6 mm away, the vendor's 7.4) failed the whole gate on it, and the only
        ways out were to move the limit for every part of the board (erc.yaml `layout:`) or to leave the gate red."""
        if sev in ("ERROR", "WARN"):
            for fid in ([f"LOOPS:{code}:{ref}.{pin}"] if pin is not None else []) + [f"LOOPS:{code}:{ref}"]:
                if fid in self.waived:
                    self.waiver_used.add(fid)
                    sev, msg = "WAIVED", f"{msg}  [waived in erc.yaml, {fid}: {self.waived[fid]}]"
                    break
        self.findings.append(dict(sev=sev, code=code, ref=ref, msg=msg, **geo))
        return sev

    def stale_waivers(self):
        """a LOOPS: waiver that no finding used - the finding is gone or was never there: said as a warning, so the
        list does not outlive the board it was written for"""
        for fid in sorted(set(self.waived) - self.waiver_used):
            ref = fid.split(":")[-1].split(".")[0]
            self.add("WARN", "STALE_WAIVER", ref, f"erc.yaml waives {fid}, and this review has no such finding (take it out)")

    def xy(self, ref, pin):
        fp, p = self.pad[(ref, str(pin))]
        return (G.mm(p.GetPosition().x), G.mm(p.GetPosition().y))

    def pads_on_net(self, net):
        return [(r, n) for (r, n), (fp, p) in self.pad.items() if p.GetNetname() == net]

    def caps_between(self, net_a, gnd_nets):
        """2-terminal caps with one pad on net_a and the other on a ground net."""
        out = []
        for ref, kind in self.v.kind.items():
            if kind != "capacitor":
                continue
            a, b = self.v.two_term(ref)
            if a == net_a and b in gnd_nets:
                out.append((ref, "1", "2"))
            elif b == net_a and a in gnd_nets:
                out.append((ref, "2", "1"))
        return out

    def box(self, ref, pin):
        return G.pad_box(self.pad[(ref, str(pin))][1])

    def nearest_cap(self, net, at, edge=False):
        """(distance, cap, its net pad, its GND pad) of the nearest cap from `net` to GND: from the point `at` to the cap
        pad's centre, or with `edge` from the pad (ref, pin) `at`, pad edge to pad edge."""
        caps = self.caps_between(net, self.v.gnd)
        best = None
        for ref, pn, pg in caps:
            if (ref, pn) not in self.pad:
                continue
            d = G.pad_gap(self.box(ref, pn), self.box(*at)) if edge else dist(self.xy(ref, pn), at)
            if best is None or d < best[0]:
                best = (d, ref, pn, pg)
        return best

    def reach_cands(self, ref, no, net):
        """[(pad-centre distance from the nearest pin of the rule's group, cap, the spec's reach)] for every cap from
        `net` to GND that the part's own spec gives a reach at pin (ref, no) - derive_rules.spec_reach"""
        out = []
        for cref, pn, _pg in self.caps_between(net, self.v.gnd):
            if (cref, pn) not in self.pad:
                continue
            reach = spec_reach(self.v, cref, f"{ref}.{no}")
            group = [g for g in (reach[1] if reach else []) if (ref, g) in self.pad]
            if group:
                out.append((min(dist(self.xy(cref, pn), self.xy(ref, g)) for g in group), cref, reach))
        return out

    def net_track_len(self, net):
        L, segs = 0.0, []
        for t in self.b.GetTracks():
            if t.GetNetname() == net and t.GetClass() != "PCB_VIA":
                a = (G.mm(t.GetStart().x), G.mm(t.GetStart().y))
                b = (G.mm(t.GetEnd().x), G.mm(t.GetEnd().y))
                L += dist(a, b); segs.append((a, b))
        return L, segs

    def same_island(self, layer, net, pts):
        """True if all pts lie in ONE filled-zone outline of `net` on `layer`."""
        lid = G.LAYERS[layer]
        for z in self.b.Zones():
            if z.GetIsRuleArea() or z.GetNetname() != net or not z.IsOnLayer(lid):
                continue
            fp = z.GetFilledPolysList(lid)
            for i in range(fp.OutlineCount()):
                ol = fp.Outline(i)
                if all(ol.PointInside(pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y))) for x, y in pts):
                    return True
        return False

    def min_copper_gap(self, net_a, net_b):
        """Smallest distance between copper of two nets on a shared layer (mm)."""
        best = None
        items = {net_a: [], net_b: []}
        for t in self.b.GetTracks():
            if t.GetNetname() in items:
                items[t.GetNetname()].append(t)
        for (r, n), (fp, p) in self.pad.items():
            if p.GetNetname() in items:
                items[p.GetNetname()].append(p)
        for x in items[net_a]:
            for y in items[net_b]:
                for lname, lid in G.LAYERS.items():
                    if x.IsOnLayer(lid) and y.IsOnLayer(lid):
                        sx, sy = x.GetEffectiveShape(lid), y.GetEffectiveShape(lid)
                        d = G.mm(sx.GetClearance(sy)) if hasattr(sx, "GetClearance") else None
                        if d is None:
                            continue
                        if best is None or d < best:
                            best = d
        return best

    # ---------------------------------------------------------------- checks
    def bucks(self):
        for ref, s in self.v.spec.items():
            if not s or s.get("kind") != "buck":
                continue
            pin = lambda nm: self.v.pin_by_name(ref, nm)
            vin_p, sw_p, fb_p = pin(s.get("in", "IN")), pin(s.get("sw", "SW")), pin(s.get("fb", "FB"))
            gnd_p = next((no for no, ps in s["pins"].items() if ps.get("type") == "ground"), None)
            bs_p = pin(s.get("bs", "BS")) or pin("BST") or pin("BOOT")
            vin_net = self.v.pin_net.get((ref, vin_p))
            sw_net = self.v.pin_net.get((ref, sw_p))
            fb_net = self.v.pin_net.get((ref, fb_p))
            # --- input hot loop
            vin_xy, gnd_xy = self.xy(ref, vin_p), self.xy(ref, gnd_p)
            nc = self.nearest_cap(vin_net, vin_xy)
            if not nc:
                self.add("ERROR", "BUCK_NO_CIN", ref, f"no input capacitor on {vin_net}")
            else:
                d, cref, pn, pg = nc
                c_in, c_g = self.xy(cref, pn), self.xy(cref, pg)
                poly = [vin_xy, c_in, c_g, gnd_xy]
                A = area(poly)
                g_same = self.side[cref] == self.side[ref] and self.same_island(self.side[ref], self.v.pin_net[(ref, gnd_p)], [c_g, gnd_xy])
                sev = "ERROR" if A > self.t["hot_loop_area_err"] or d > self.t["cin_dist_err"] else \
                      "WARN" if A > self.t["hot_loop_area_warn"] or d > self.t["cin_dist_warn"] or not g_same else "OK"
                self.add(sev, "HOT_LOOP", ref,
                         f"input loop via {cref}: area {A:.1f} mm², VIN->Cin {d:.1f} mm, "
                         f"GND return {'same-layer pour' if g_same else 'NOT in one same-layer GND island (via detour)'}",
                         area_mm2=round(A, 2), cin=cref, cin_dist=round(d, 2), gnd_same_layer=g_same)
                self.overlay.append({"type": "poly", "pts": poly, "color": _c(sev), "width": 3,
                                     "text": f"{ref} hot loop {A:.1f}mm²", "at": [min(p[0] for p in poly), min(p[1] for p in poly) - 0.6]})
            # --- switch node
            L, segs = self.net_track_len(sw_net)
            ind = next((r for r, k in self.v.kind.items() if k == "inductor" and sw_net in self.v.two_term(r)), None)
            sev = "ERROR" if L > self.t["sw_len_err"] else "WARN" if L > self.t["sw_len_warn"] else "OK"
            extra = ""
            if ind:
                ipin = "1" if self.v.two_term(ind)[0] == sw_net else "2"
                extra = f", SW pad -> {ind} {dist(self.xy(ref, sw_p), self.xy(ind, ipin)):.1f} mm straight-line"
            self.add(sev, "SW_NODE", ref, f"{sw_net}: {L:.1f} mm of track{extra} (keep short: it is the radiating node)",
                     sw_len=round(L, 2))
            for a, b in segs:
                self.overlay.append({"type": "line", "pts": [a, b], "color": _c(sev), "width": 5})
            if segs:
                self.overlay.append({"type": "text", "pts": [segs[0][0]], "text": f"SW {L:.1f}mm", "color": _c(sev)})
            # --- bootstrap
            if bs_p and (ref, bs_p) in self.v.pin_net:
                bs_net = self.v.pin_net[(ref, bs_p)]
                cb = next((r for r, k in self.v.kind.items() if k == "capacitor"
                           and set(self.v.two_term(r)) == {bs_net, sw_net}), None)
                if cb:
                    d = min(dist(self.xy(cb, p), self.xy(ref, bs_p)) for p in ("1", "2"))
                    sev = "WARN" if d > self.t["bs_dist_warn"] else "OK"
                    self.add(sev, "BOOTSTRAP", ref, f"{cb} {d:.1f} mm from BS pad")
            # --- feedback
            if fb_net:
                rs = [r for r, k in self.v.kind.items() if k == "resistor" and fb_net in self.v.two_term(r)]
                for r in rs:
                    p = "1" if self.v.two_term(r)[0] == fb_net else "2"
                    d = dist(self.xy(r, p), self.xy(ref, fb_p))
                    sev = "WARN" if d > self.t["fb_dist_warn"] else "OK"
                    self.add(sev, "FB_DIVIDER", ref, f"{r} FB-side pad {d:.1f} mm from FB pin")
                gap = self.min_copper_gap(fb_net, sw_net)
                if gap is not None:
                    sev = "WARN" if gap < self.t["fb_sw_clear_warn"] else "OK"
                    self.add(sev, "FB_NEAR_SW", ref, f"closest {fb_net} to {sw_net} copper: {gap:.2f} mm")

    def decoupling(self):
        for ref, s in self.v.spec.items():
            if not s or s.get("kind") in ("connector", "bead", "led", "crystal"):
                continue
            for no, ps in s["pins"].items():
                if ps.get("type") not in ("supply", "supply_out") or (ref, no) not in self.pad:
                    continue
                net = self.v.pin_net.get((ref, no))
                if not net or net in self.v.gnd:
                    continue
                nc = self.nearest_cap(net, (ref, no), edge=True)
                if not nc:
                    self.add("WARN", "NO_DECOUPLING", ref, f"pin {no} {ps.get('name')} on {net}: no cap to GND on this net", pin=no)
                    continue
                d, cref, pn, pg = nc
                sev = "ERROR" if d > self.t["decap_dist_err"] else "WARN" if d > self.t["decap_dist_warn"] else "OK"
                note = ""
                if sev != "OK":
                    # over the rule of thumb, and the part's own spec gives a capacitor of this net a reach at this pin
                    # (a decoupling rule with `within` whose group holds the pin): that rule decides, by its measure -
                    # pad centres, from the nearest pin of the rule's group (derive_rules.spec_reach / inside_reach)
                    hit = inside_reach(self.reach_cands(ref, no, net))
                    if hit:
                        sev = "OK"
                        note = (f"; inside its part's spec: {hit[1]} {hit[0]:.2f} of {hit[2][0]:g} mm, pad centres, from the "
                                f"nearest of {'/'.join(hit[2][1])}")
                sev = self.add(sev, "DECOUPLING", ref, f"pin {no} {ps.get('name')} ({net}): nearest cap {cref} at {d:.2f} mm (pad edge to edge){note}", pin=no)
                if sev != "OK":
                    self.overlay.append({"type": "line", "pts": [self.xy(ref, no), self.xy(cref, pn)],
                                         "color": _c(sev), "width": 3,
                                         "text": f"{ref}.{no}->{cref} {d:.1f}mm"})


def _c(sev):
    return {"ERROR": [255, 40, 40, 230], "WARN": [255, 170, 0, 230], "OK": [0, 230, 160, 220], "WAIVED": [150, 150, 160, 220]}[sev]


def unreviewed(findings, kind, wired=None):
    """[(ref, message)] for the parts verc has no spec for (its NO_SPEC findings, waived ones too) that could have a
    loop or a supply pin - not a connector or test pad (kind: verc's, by reference), and not a part without one pin on
    a net (wired: the references that have one; a mounting hole or a fiducial in the netlist has neither a loop nor a
    supply pin - a board's four M2 holes failed its gate): nothing of theirs is reviewed"""
    return [(f["ref"], f["msg"].split("  [waived")[0].replace(" — add specs/parts/<mpn>.yaml", "")
             + ": its loops and supply pins are not reviewed")
            for f in findings if f.get("code") == "NO_SPEC" and kind.get(f["ref"]) != "connector"
            and (wired is None or f["ref"] in wired)]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board-dir", default=WS)
    ap.add_argument("--png", default=WS + "/run/out/loops.png")
    ap.add_argument("--all", action="store_true", help="print OK findings too")
    a = ap.parse_args()
    r = Review(a.board_dir)
    r.bucks(); r.decoupling()
    # a part without a spec has no loop and no supply pin to review: say so instead of passing it over (a board whose
    # own specs the workspace did not show had 51 such parts and LOOPS_OK: 0 error(s), 0 warning(s))
    for ref, msg in unreviewed(r.v.findings, r.v.kind, {ref for pins in r.v.net_pins.values() for ref, _ in pins}):
        r.add("ERROR", "NO_SPEC", ref, msg)
    r.stale_waivers()
    out = os.path.join(a.board_dir, "run", "out")
    json.dump(r.findings, open(os.path.join(out, "loops.json"), "w"), indent=1)
    json.dump(r.overlay, open(os.path.join(out, "loops_overlay.json"), "w"))
    import boardview
    img = boardview.render(r.b, "top", 22, overlay=r.overlay)
    img.convert("RGB").save(a.png)
    for f in r.findings:
        if a.all or f["sev"] != "OK":
            print(f"{f['sev']:5} {f['code']:<14} {f['ref']:<5} {f['msg']}")
    errs = sum(f["sev"] == "ERROR" for f in r.findings)
    warns = sum(f["sev"] == "WARN" for f in r.findings)
    print(f"render: {a.png}")
    wv = sum(f["sev"] == "WAIVED" for f in r.findings)
    print(f"LOOPS_{'FAIL' if errs else 'OK'}: {errs} error(s), {warns} warning(s)" + (f", {wv} waived in erc.yaml" if wv else ""))
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main())
