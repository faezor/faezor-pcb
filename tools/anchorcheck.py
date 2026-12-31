#!/usr/bin/env python3
"""Does the placed board keep the netlist's intent: is every part at the pin it serves?

  python3 tools/anchorcheck.py boards/<b> [--pcb run/state/routed_t3.kicad_pcb]

Two kinds of intent are explicit, and both are checked on the board file (tools/boardq.py, no KiCad):
  anchors          the netlist's `graph["anchors"]` ({"C3": "U3.1"}: the pin a cap, pull-up or filter part serves -
                   gen/build.py writes them; the schematic draws the part at that pin)
  datasheet caps   a spec pin with `cap: [min, max]` (the datasheet asks for that cap at that pin)
The distance is pad edge to pad edge (the copper gap), from the part's pad on the pin's net (else its nearest pad)
to the pin's pad. Limits: a cap by its value (derive_rules.cap_max: 0.85 / 1.85 / 3.35 mm), any other part 5 mm.
A cap over its limit by value whose part's spec holds a decoupling rule with a reach (`within`) for that pin's group
and that value is judged by that rule, as tools/speccheck.py measures it - pad centre to pad centre from the nearest
pin of the group (derive_rules.spec_reach): inside the reach it is no finding (the table says so), outside it stays
one. One verdict for one capacitor, the spec's.
Over the limit is a warning (the placement rules - tools/place_check.py - say the same, with the placer's view).
A CAP over FAR_FACTOR x its limit and at least FAR_MM away is an error: it is not at its pin at all (a bulk cap
anchored to a buck's VIN placed 121 mm away, which a 100 nF next to the pin hid from every other check). Other parts
only warn: a series resistor serves both its ends and may sit at the far one (an LED's resistor at the LED).
erc.yaml `waive: [{id: "ANCHOR:C3", why: ...}]` accepts one on purpose.

Writes run/out/anchor_check.md. Prints ANCHOR_OK, ANCHOR_WARN (passes) or ANCHOR_FAIL.
"""
import argparse, math, os, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import boardq  # noqa: E402
import verc  # noqa: E402
from derive_rules import cap_max, spec_reach  # noqa: E402

OTHER_MAX_MM = 5.0
FAR_FACTOR = 5.0
FAR_MM = 15.0


def _seg_dist(p, a, b):
    ax, ay = a
    bx, by = b
    dx, dy = bx - ax, by - ay
    L = dx * dx + dy * dy
    t = 0.0 if L == 0 else max(0.0, min(1.0, ((p[0] - ax) * dx + (p[1] - ay) * dy) / L))
    return math.hypot(p[0] - ax - t * dx, p[1] - ay - t * dy)


def _inside(p, poly):
    x, y = p
    n = len(poly)
    c = False
    for i in range(n):
        (x1, y1), (x2, y2) = poly[i], poly[(i + 1) % n]
        if (y1 > y) != (y2 > y) and x < (x2 - x1) * (y - y1) / ((y2 - y1) or 1e-12) + x1:
            c = not c
    return c


def poly_gap(p, q):
    """the gap between two pad outlines (0 when they touch or overlap)"""
    p, q = [tuple(map(float, v)) for v in p], [tuple(map(float, v)) for v in q]
    if not p or not q:
        return math.inf
    if any(_inside(v, q) for v in p) or any(_inside(v, p) for v in q):
        return 0.0
    d = math.inf
    for P, Q in ((p, q), (q, p)):
        for v in P:
            for i in range(len(Q)):
                d = min(d, _seg_dist(v, Q[i], Q[(i + 1) % len(Q)]))
    return d


def pad_outline(pad):
    poly = pad.get("poly")
    if poly is not None and len(poly):
        return poly
    return [(pad["x"], pad["y"])]


def intents(v):
    """[(part, pin "U3.1", source)]: the netlist's anchors, then the datasheet caps the anchors do not name"""
    out = []
    anc = v.g.get("anchors") or {}
    if isinstance(anc, dict):
        for part, pin in anc.items():
            if isinstance(pin, str) and "." in pin and part in v.comps:
                out.append((part, pin, "netlist anchor"))
    named = {p for p, _, _ in out}
    for ref, s in sorted(v.spec.items()):
        for no, ps in ((s or {}).get("pins") or {}).items():
            if not ps.get("cap") or (ref, no) not in v.pin_net:
                continue
            net = v.pin_net[(ref, no)]
            caps = [c for c, k in v.kind.items() if k == "capacitor" and net in v.two_term(c)
                    and any(x in v.gnd for x in v.two_term(c)) and c not in named]
            # the datasheet cap is the one meant for this pin: when several share the net, the one nearest is taken
            # below (it is enough that one sits at the pin)
            if caps:
                out.append((tuple(caps), f"{ref}.{no}", f"datasheet: {ps.get('name', no)} needs {ps['cap'][0]}-{ps['cap'][1]} uF"))
    return out


def check(board_dir, pcb=None):
    v = verc.Board(board_dir).check()
    b = boardq.load(pcb or board_dir)
    pads = {}
    for p in b["pads"]:
        pads.setdefault(p["ref"], []).append(p)
    waived = {w["id"] for w in (v.cfg.get("waive") or []) if "why" in w}
    rows = []
    for part, pin, src in intents(v):
        ref, no = pin.split(".", 1)
        target = next((p for p in pads.get(ref, []) if p["pad"] == no), None)
        cands = part if isinstance(part, tuple) else (part,)
        best = None
        for c in cands:
            ps = pads.get(c, [])
            if not ps:
                continue
            net = target["net"] if target else None
            on = [p for p in ps if net and p["net"] == net] or ps
            if not target:
                continue
            d = min(poly_gap(pad_outline(p), pad_outline(target)) for p in on)
            if best is None or d < best[1]:
                best = (c, d)
        if not target or best is None:
            rows.append(dict(part="/".join(cands), pin=pin, src=src, gap=None, limit=None, sev=verc.WARN,
                             note="not on the board" if not target else "part not on the board"))
            continue
        c, d = best
        kind = v.kind.get(c)
        limit = cap_max((verc.parse_value(v.comps[c].get("value")) or 0) * 1e6) if kind == "capacitor" else OTHER_MAX_MM
        sev = None
        if kind == "capacitor" and d > max(FAR_FACTOR * limit, FAR_MM):
            sev = verc.ERR
        elif d > limit:
            sev = verc.WARN
        note = ""
        reach = spec_reach(v, c, pin) if sev and kind == "capacitor" and src == "netlist anchor" else None
        if reach:
            # over the limit by value, and the part's own spec gives this capacitor a reach: that rule decides, by its
            # measure (tools/speccheck.py: pad centres, from the nearest pin of the rule's group)
            group = [p for p in pads.get(ref, []) if p["pad"] in reach[1]]
            on = [p for p in pads.get(c, []) if p["net"] == target["net"]] or pads.get(c, [])
            if group and on:
                dc = min(math.dist((a["x"], a["y"]), (q["x"], q["y"])) for a in on for q in group)
                if dc <= reach[0] + 1e-6:
                    sev, note = None, f"inside its part's spec: {dc:.2f} of {reach[0]:g} mm, pad centres"
                else:
                    note = f"its part's spec: {dc:.2f} mm, wants {reach[0]:g}"
        if sev and f"ANCHOR:{c}" in waived:
            sev, note = None, "waived in erc.yaml"
        rows.append(dict(part=c, pin=pin, src=src, gap=round(d, 2), limit=limit, sev=sev, note=note,
                         value=v.comps[c].get("value", "")))
    return rows


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--pcb", help="board file (default project/board.kicad_pcb)")
    a = ap.parse_args()
    pcb = a.pcb or os.path.join(a.board, "project", "board.kicad_pcb")
    if not os.path.exists(pcb):
        print(f"ANCHOR_FAIL: no board file {pcb}")
        return 1
    rows = check(a.board, pcb)
    errs = [r for r in rows if r["sev"] == verc.ERR]
    warns = [r for r in rows if r["sev"] == verc.WARN]
    spec = [r for r in rows if r["sev"] is None and r["note"].startswith("inside its part's spec")]
    L = ["# Parts at their pins (netlist anchors, datasheet caps)", "",
         f"{len(rows)} checked: {len(errs)} far from their pin, {len(warns)} over the limit"
         + (f"; {len(spec)} more are over the limit by value and inside the reach their part's spec gives them." if spec
            else "."), "",
         "| part | value | serves | why | gap mm (pad edge) | limit mm | |", "|---|---|---|---|---|---|---|"]
    for r in sorted(rows, key=lambda r: ({verc.ERR: 0, verc.WARN: 1}.get(r["sev"], 2), -(r["gap"] or 0))):
        st = {verc.ERR: "FAR", verc.WARN: "over"}.get(r["sev"], "ok") + (f" ({r['note']})" if r["note"] else "")
        L.append(f"| {r['part']} | {r.get('value', '')} | {r['pin']} | {r['src']} | "
                 f"{'?' if r['gap'] is None else r['gap']} | {'?' if r['limit'] is None else r['limit']} | {st} |")
    out = os.path.join(a.board, "run", "out")
    os.makedirs(out, exist_ok=True)
    open(os.path.join(out, "anchor_check.md"), "w").write("\n".join(L) + "\n")
    for r in errs + warns:
        what = r["note"] if r["gap"] is None else f"{r['gap']} mm from {r['pin']} (limit {r['limit']} mm)"
        print(f"{r['sev']:5} {r['part']:<8} {what} - {r['src']}")
    if errs:
        print(f"ANCHOR_FAIL: {len(errs)} part(s) far from the pin they serve: "
              + ", ".join(f"{r['part']} {r['gap']} mm from {r['pin']}" for r in errs[:5]))
        return 1
    if warns:
        print(f"ANCHOR_WARN: {len(warns)} of {len(rows)} part(s) over their limit (run/out/anchor_check.md)")
        return 0
    print(f"ANCHOR_OK: {len(rows)} part(s) at the pin they serve")
    return 0


if __name__ == "__main__":
    sys.exit(main())
