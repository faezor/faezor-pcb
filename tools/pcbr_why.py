#!/usr/bin/env python3
"""What a pcbr log says about its open nets (run with PCBR_WHY=1 or `why: true`, docs/pcbr.md): per net without a
path the neck that joins it, per net a negotiation left in conflict the nets it shares cells with.

  python3 tools/pcbr_why.py <pcbr.log> [--yaml <board>/run/rail_necks.yaml] [--margin 0.05]
                           [--solution <solution.json> [--tile 2] [--region NAME=x0,y0,x1,y1 ...]]

  WHY_NECK <net> (width w, neck wn): neck W mm with neck_len L mm joins its N open group(s) with the fewest squares ...
  WHY_WALL <net>: open group i has no way at any neck width - a wall (a part, a via, a keep-out), not a neck
  WHY_BLOCKED <net>: its open groups join on the fixed copper alone - the routes of [nets] close the way
  WHY_CONTESTED <time> [nets]: N cells in (x0, y0)-(x1, y1) mm, routing layers [..]
  WHY_HOT <time> (x0, y0)-(x1, y1) mm routing layer l: N cells in conflict (P % of the negotiation's), K nets [..]
  WHY_CELLS / WHY_REGION / WHY_TILE (--solution): every conflict cell the solution carries (a run with the clean-up
      off keeps them), per board layer, per named box, and the fullest tiles over all layers - the whole picture,
      where the log's WHY HOT lines give the top tiles only

--yaml writes the WHY_NECK values as `necks: {NET: {neck, neck_len}}`, the shape routes.yaml's `necks_from` reads.
The numbers are the router's own (the fields its search used), so nothing here models the router a second time. A
neck stays a proposal all the same: the narrow piece needs its drop / ripple number before the board takes it, and a
neck wider than the net's present one needs a 0b run, because the groups joined so far joined at the present neck
(a smaller `width` instead is always safe for them).
"""
import argparse, json, math, os, re, sys
from collections import defaultdict

HEAD = re.compile(r"WHY (\S+) w ([\d.]+) wn ([\d.]+) ")
NEED = re.compile(r"WHY (\S+) NEED group (\d+) neck ([\d.]+) mm: (.*)")
SPOT = re.compile(r"neck_len >= ([\d.]+) mm \(farthest narrow spot at \(([-\d.]+), ([-\d.]+)\) routing layer (\d+), "
                  r"room there for a ([\d.]+) mm track\)")
ALONE = re.compile(r"WHY (\S+) ALONE group (\d+):")
BLOCK = re.compile(r"WHY (\S+) BLOCKED by (\S+): (\d+) of the (\d+) steps a route refused the search, nearest "
                   r"\(([-\d.]+), ([-\d.]+)\) routing layer (\d+), ([\d.]+) mm from open group (\d+)")
CONT = re.compile(r"(?:\[\s*([\d.]+)s\]\s*)?WHY (\S+) CONTESTED with \[(.*?)\]: (\d+) cells in \(([-\d.]+), ([-\d.]+)\)-"
                  r"\(([-\d.]+), ([-\d.]+)\) mm, routing layers [\[{](.*?)[\]}]")
HOT = re.compile(r"(?:\[\s*([\d.]+)s\]\s*)?WHY HOT \(([-\d.]+), ([-\d.]+)\)-\(([-\d.]+), ([-\d.]+)\) mm routing layer (\d+): "
                 r"(\d+) of the (\d+) cells in conflict, (\d+) nets \[(.*?)\]")
END = re.compile(r"\[\s*([\d.]+)s\]\s*negotiation end")


def parse(lines):
    """-> (nets, fights). nets: {net: {"w", "wn", "need": {group: {width: None | (neck_len, x, y, layer, room)}},
    "alone": {groups that join on the fixed copper alone}, "blocked": [(other net, steps, of, x, y, layer, mm, group)]}}
    (need None: no way at that width; neck_len 0: joins with no neck beyond the pads). fights: one list per
    negotiation that ended with nets in conflict: (time, [(net, [with], cells, (x0, y0, x1, y1), [layers])])"""
    nets, fights, cur = {}, [], []

    def rec(name):
        return nets.setdefault(name, {"w": None, "wn": None, "need": {}, "alone": set(), "blocked": []})

    for line in lines:
        m = NEED.search(line)
        if m:
            net, grp, w, rest = m[1], int(m[2]), float(m[3]), m[4]
            s = SPOT.match(rest)
            v = ((float(s[1]), float(s[2]), float(s[3]), int(s[4]), float(s[5])) if s
                 else (0.0, None, None, None, None) if rest.startswith("joins with no neck") else None)
            rec(net)["need"].setdefault(grp, {})[w] = v
            continue
        m = ALONE.search(line)
        if m:
            rec(m[1])["alone"].add(int(m[2]))
            continue
        m = BLOCK.search(line)
        if m:
            rec(m[1])["blocked"].append((m[2], int(m[3]), int(m[4]), float(m[5]), float(m[6]), int(m[7]), float(m[8]),
                                         int(m[9])))
            continue
        m = CONT.search(line)
        if m:
            cur.append((m[2], sorted(x.strip().strip('"') for x in m[3].split(",") if x.strip()), int(m[4]),
                        tuple(float(m[i]) for i in (5, 6, 7, 8)), [int(x) for x in re.findall(r"\d+", m[9])]))
            continue
        m = END.search(line)
        if m:
            if cur:
                fights.append((float(m[1]), cur))
            cur = []
            continue
        m = HEAD.search(line)
        if m:
            rec(m[1]).update(w=float(m[2]), wn=float(m[3]))
    if cur:
        fights.append((None, cur))
    return nets, fights


def hot(lines):
    """the WHY HOT lines: one list per negotiation that printed them, the tile with the most conflict cells first
    -> [(time, [((x0, y0, x1, y1), layer, cells, total, nets in the tile, [names, at most 8])])]"""
    out, cur = [], []
    for line in lines:
        m = HOT.search(line)
        if m:
            cur.append((tuple(float(m[i]) for i in (2, 3, 4, 5)), int(m[6]), int(m[7]), int(m[8]), int(m[9]),
                        [x.strip().strip('"') for x in m[10].split(",") if x.strip()]))
            continue
        m = END.search(line)
        if m and cur:
            out.append((float(m[1]), cur))
            cur = []
    if cur:
        out.append((None, cur))
    return out


def conflict_cells(sol, tile=2.0, regions=()):
    """the conflict cells of a solution (nets[].conf: [board layer, x mm, y mm]) -> (total, nets in conflict,
    {board layer: cells}, [((x0, y0, x1, y1), cells, nets, {layer: cells})] fullest tile first,
    [(name, box, cells, nets)] per region in the order given). regions: [(name, (x0, y0, x1, y1))]"""
    lay, til, who, tl = defaultdict(int), defaultdict(int), defaultdict(set), defaultdict(lambda: defaultdict(int))
    reg, rwho, total, names = defaultdict(int), defaultdict(set), 0, set()
    for n in sol.get("nets", []):
        for l, x, y in n.get("conf") or []:
            total += 1
            names.add(n["name"])
            lay[l] += 1
            k = (math.floor(x / tile), math.floor(y / tile))
            til[k] += 1
            who[k].add(n["name"])
            tl[k][l] += 1
            for name, (x0, y0, x1, y1) in regions:
                if x0 <= x <= x1 and y0 <= y <= y1:
                    reg[name] += 1
                    rwho[name].add(n["name"])
    tiles = [((k[0] * tile, k[1] * tile, (k[0] + 1) * tile, (k[1] + 1) * tile), c, len(who[k]), dict(sorted(tl[k].items())))
             for k, c in sorted(til.items(), key=lambda t: (-t[1], t[0]))]
    return total, len(names), dict(sorted(lay.items())), tiles, [(n, b, reg[n], len(rwho[n])) for n, b in regions]


def up(x, q=0.05):
    return round(math.ceil(x / q - 1e-9) * q, 2)


def proposal(n, margin):
    """the necks of the ladder that join every open group of the net, the one with the fewest squares first
    (neck_len / neck: the most the narrow piece can add to the rail's resistance, in squares of its layer's copper;
    a tie goes to the wider) -> [(neck, neck_len, squares, farthest spot)], empty when some group has no way at any
    width. neck_len: the farthest narrow spot + margin, rounded up to 0.05 mm"""
    out = []
    for w in sorted({w for g in n["need"].values() for w in g}, reverse=True):
        vs = [g.get(w) for g in n["need"].values()]
        if all(v is not None for v in vs):
            far = max(vs, key=lambda v: v[0])
            ln = up(far[0] + margin) if far[0] > 0 else 0.0
            out.append((w, ln, ln / w, far))
    return sorted(out, key=lambda c: (round(c[2], 3), -c[0]))


def groups(fight):
    """the nets of one negotiation's CONTESTED lines as connected groups: [(nets, cells, box, layers)]"""
    par = {}

    def find(a):
        par.setdefault(a, a)
        while par[a] != a:
            par[a] = par[par[a]]
            a = par[a]
        return a

    for net, with_, _c, _b, _l in fight:
        for o in with_:
            par[find(o)] = find(net)
    out = defaultdict(lambda: [set(), 0, [1e9, 1e9, -1e9, -1e9], set()])
    for net, with_, cells, box, layers in fight:
        g = out[find(net)]
        g[0].update([net] + with_)
        g[1] = max(g[1], cells)
        g[2] = [min(g[2][0], box[0]), min(g[2][1], box[1]), max(g[2][2], box[2]), max(g[2][3], box[3])]
        g[3].update(layers)
    return sorted(((sorted(g[0]), g[1], g[2], sorted(g[3])) for g in out.values()), key=lambda g: g[0])


def build_why_json(nets, fights, hots, sol=None, model=None, tile=2.0):
    """Build structured JSON of hot boxes, open nets, and (if model given) blocking components/pins."""
    hot_boxes = []
    # 1. From WHY HOT log tiles (last negotiation first)
    for _t, tiles in hots:
        for box, layer, cells, _total, _n, names in tiles:
            hot_boxes.append({
                "id": len(hot_boxes),
                "kind": "conflict_cluster",
                "bbox_mm": [round(v, 3) for v in box],
                "layers": [layer],
                "cells": cells,
                "nets": list(names),
                "severity": float(cells),
            })
    # 2. From WHY CONTESTED groups
    for _t, fight in fights:
        for names, cells, box, layers in groups(fight):
            hot_boxes.append({
                "id": len(hot_boxes),
                "kind": "contested_group",
                "bbox_mm": [round(v, 3) for v in box],
                "layers": list(layers),
                "cells": cells,
                "nets": list(names),
                "severity": float(cells),
            })
    # 3. From solution.json conflict cells
    unrouted_nets = []
    if sol is not None:
        _tot, _k, _lay, stiles, _regs = conflict_cells(sol, tile=tile)
        for box, cells, _kn, per_l in stiles[:24]:
            hot_boxes.append({
                "id": len(hot_boxes),
                "kind": "solution_conflict_tile",
                "bbox_mm": [round(v, 3) for v in box],
                "layers": sorted(int(l) for l in per_l),
                "cells": cells,
                "nets": [],
                "severity": float(cells),
            })
        for n in sol.get("nets") or []:
            if not n.get("routed", False):
                unrouted_nets.append({
                    "name": n["name"],
                    "islands": n.get("islands", 2),
                    "conflict_cells": len(n.get("conf") or []),
                })
    # 4. From WHY BLOCKED entries
    blocked_summary = {}
    for nm, info in sorted(nets.items()):
        if info["blocked"]:
            blocked_summary[nm] = [
                {"by": o, "steps": c, "of": tot, "pos": [round(x, 3), round(y, 3)], "layer": l}
                for o, c, tot, x, y, l, _d, _g in info["blocked"]
            ]
    # 5. Intersect model pads/fps with hot_boxes when model.json is supplied
    blocking_components = []
    blocking_pins = []
    if model is not None:
        tol = 0.5
        pads_by_ref = defaultdict(list)
        for p in model.get("pads") or []:
            pads_by_ref[p["ref"]].append(p)
        fp_by_ref = {f["ref"]: f for f in (model.get("fps") or [])}
        comp_boxes = defaultdict(set)
        comp_nets = defaultdict(set)
        for hb in hot_boxes:
            x0, y0, x1, y1 = hb["bbox_mm"]
            for p in model.get("pads") or []:
                px, py = p["pos"]
                if x0 - tol <= px <= x1 + tol and y0 - tol <= py <= y1 + tol:
                    comp_boxes[p["ref"]].add(hb["id"])
                    if p.get("net"):
                        comp_nets[p["ref"]].add(p["net"])
                    blocking_pins.append({
                        "ref": p["ref"],
                        "num": p["num"],
                        "net": p.get("net", ""),
                        "pos": [round(px, 3), round(py, 3)],
                        "hot_box_id": hb["id"],
                    })
        for refdes, hids in sorted(comp_boxes.items()):
            pads = pads_by_ref[refdes]
            fp = fp_by_ref.get(refdes)
            pos = fp["pos"] if fp else [
                sum(p["pos"][0] for p in pads) / max(1, len(pads)),
                sum(p["pos"][1] for p in pads) / max(1, len(pads)),
            ]
            blocking_components.append({
                "ref": refdes,
                "pos": [round(pos[0], 3), round(pos[1], 3)],
                "side": fp["side"] if fp else "F",
                "pad_count": len({p["num"] for p in pads}) or len(pads),
                "in_hot_boxes": sorted(hids),
                "involved_nets": sorted(comp_nets[refdes]),
            })
    return {
        "unrouted_count": len(unrouted_nets),
        "unrouted_nets": unrouted_nets,
        "hot_boxes": hot_boxes,
        "blocking_components": blocking_components,
        "blocking_pins": blocking_pins,
        "blocked_by": blocked_summary,
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("log")
    ap.add_argument("--yaml", help="write the necks as `necks: {NET: {neck, neck_len}}` (routes.yaml necks_from)")
    ap.add_argument("--margin", type=float, default=0.05, help="mm past the farthest narrow spot (default 0.05)")
    ap.add_argument("--solution", help="the run's solution.json: tally its conflict cells (WHY_CELLS / _REGION / _TILE)")
    ap.add_argument("--tile", type=float, default=2.0, help="tile size in mm for WHY_TILE (default 2)")
    ap.add_argument("--region", action="append", default=[], metavar="NAME=x0,y0,x1,y1",
                    help="a named box in board mm to count conflict cells in (repeatable)")
    ap.add_argument("--json", help="write structured congestion/blocker report JSON (for pcbplace_coupled --nudge)")
    ap.add_argument("--model", help="optional model.json to populate blocking_components and blocking_pins in --json")
    a = ap.parse_args(argv)
    with open(a.log, errors="replace") as f:
        lines = f.readlines()
    nets, fights = parse(lines)
    hots = hot(lines)
    necks, walls, blocked = {}, 0, 0
    for name in sorted(nets):
        n = nets[name]
        if n["alone"] or n["blocked"]:
            blocked += 1
            by = ", ".join(f"{o} ({c} of {t} refused steps, nearest ({x:g}, {y:g}) routing layer {l})"
                           for o, c, t, x, y, l, _d, _g in n["blocked"]) or "routes that no longer stand"
            print(f"WHY_BLOCKED {name}: {len(n['alone'])} open group(s) join on the fixed copper alone - the way is "
                  f"closed by the routes of {by}: a matter of order, room or placement, not of the neck")
        if not n["need"]:
            continue
        for grp in sorted(n["need"]):
            g = n["need"][grp]
            print(f"  {name} group {grp}: " + "  ".join(
                f"{w:g}:{'-' if g[w] is None else format(g[w][0], 'g')}" for w in sorted(g, reverse=True)))
        ps = proposal(n, a.margin)
        if not ps:
            walls += 1
            bad = [grp for grp, g in sorted(n["need"].items()) if all(v is None for v in g.values())]
            print(f"WHY_WALL {name}: open group(s) {bad or sorted(n['need'])} have no way at any neck width - a wall "
                  f"(a part, a via, a keep-out), not a neck: see the net's WHY lines in the log")
            continue
        w, ln, sq, far = ps[0]
        necks[name] = {"neck": w, "neck_len": ln}
        head = f"WHY_NECK {name} (width {n['w']:g}, neck {n['wn']:g})" if n["w"] is not None else f"WHY_NECK {name}"
        spot = (f"; farthest narrow spot ({far[1]:g}, {far[2]:g}) routing layer {far[3]}, room there for a {far[4]:g} mm "
                f"track" if far[1] is not None else "")
        note = ""
        if n["wn"] is not None and w > n["wn"] + 1e-9:
            note = (f"; wider than the present neck {n['wn']:g}: the groups joined so far are not re-checked - run "
                    f"0b with it, or take width {w:g} at the present neck")
        others = ("; other necks that join: " + ", ".join(f"{c[0]:g} / {c[1]:g} ({c[2]:.1f} sq)" for c in ps[1:4])
                  if len(ps) > 1 else "")
        print(f"{head}: neck {w:g} mm with neck_len {ln:g} mm joins its {len(n['need'])} open group(s) with the fewest "
              f"squares ({sq:.1f}: the most the narrow piece adds to the rail's resistance){others}{spot}{note}")
    for t, fight in fights:
        for names, cells, box, layers in groups(fight):
            print(f"WHY_CONTESTED {'end' if t is None else format(t, '.0f') + ' s'} {names}: up to {cells} cells in "
                  f"({box[0]:g}, {box[1]:g})-({box[2]:g}, {box[3]:g}) mm, routing layers {layers}")
    for t, tiles in hots:
        for box, layer, cells, total, n, names in tiles:
            print(f"WHY_HOT {'end' if t is None else format(t, '.0f') + ' s'} ({box[0]:g}, {box[1]:g})-({box[2]:g}, "
                  f"{box[3]:g}) mm routing layer {layer}: {cells} cells in conflict ({100 * cells / max(total, 1):.0f} % "
                  f"of the negotiation's {total}), {n} nets {names}")
    sol_obj = None
    if a.solution:
        regions = []
        for r in a.region:
            name, _, box = r.partition("=")
            v = [float(x) for x in box.split(",")]
            if len(v) != 4:
                ap.error(f"--region {r}: want NAME=x0,y0,x1,y1")
            regions.append((name, tuple(v)))
        with open(a.solution) as f:
            sol_obj = json.load(f)
        total, k, lay, tiles, regs = conflict_cells(sol_obj, a.tile, regions)
        print(f"WHY_CELLS {total} conflict cells, {k} nets in conflict; per board layer {lay}")
        for name, b, c, kn in regs:
            print(f"WHY_REGION {name} ({b[0]:g}, {b[1]:g})-({b[2]:g}, {b[3]:g}): {c} cells "
                  f"({100 * c / max(total, 1):.0f} %), {kn} nets")
        for b, c, kn, per in tiles[:12]:
            print(f"WHY_TILE ({b[0]:g}, {b[1]:g})-({b[2]:g}, {b[3]:g}) mm: {c} cells ({100 * c / max(total, 1):.0f} %), "
                  f"{kn} nets, per board layer {per}")
    if a.json:
        model_obj = None
        if a.model:
            with open(a.model) as f:
                model_obj = json.load(f)
        jout = build_why_json(nets, fights, hots, sol=sol_obj, model=model_obj, tile=a.tile)
        with open(a.json, "w") as f:
            json.dump(jout, f, indent=2)
        print(f"WHY_JSON hot_boxes={len(jout['hot_boxes'])} blocking_components={len(jout['blocking_components'])} -> {a.json}")
    if a.yaml and necks:
        with open(a.yaml, "w") as f:
            # the log's name, not its path: the file goes into git, a home directory does not belong there
            f.write(f"# generated by tools/pcbr_why.py from {os.path.basename(a.log)} - do not edit; each neck needs its drop / ripple "
                    f"number (docs/pcbr.md)\nnecks:\n")
            for name, v in sorted(necks.items()):
                f.write(f"  {name}: {{neck: {v['neck']:g}, neck_len: {v['neck_len']:g}}}\n")
        print(f"WHY_YAML {len(necks)} nets -> {a.yaml}")
    print(f"WHY_DONE {len(necks)} necks proposed, {walls} walls, {blocked} blocked by other routes, "
          f"{sum(len(groups(f)) for _t, f in fights)} contested groups in {len(fights)} negotiation(s), "
          f"{sum(len(h) for _t, h in hots)} hot tiles")
    return 0


if __name__ == "__main__":
    sys.exit(main())
