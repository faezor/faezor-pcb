#!/usr/bin/env python3
"""Block placement: re-arrange / shrink a PROVEN layout by moving functional blocks with their own copper.

  $KPY tools/blockplace.py blocks boards/<b>     parts -> blocks (run/state/blocks.json, run/out/blocks.png)
  $KPY tools/blockplace.py place  boards/<b>     smallest round board (run/place_blocks.yaml, run/out/blocks_placed.png)
  $KPY tools/blockplace.py build  boards/<b>     the moved board (project/board.kicad_pcb); then route with pcbr
  (pcbw-nuc image / bin/kicad: pcbnew + shapely + PIL)

When to use it: a board derived from a validated reference (evaluation board, previous revision) must get a new outline or a
new mechanical arrangement. Flat part placement + routing from scratch would throw away the reference's fine-pitch
fan-outs (BGA escapes), hot loops and stitching; moving whole blocks keeps them and leaves only the wiring BETWEEN
blocks to the router. Configuration per board in boards/<b>/blocks.yaml (docs/placement.md, "Block placement").

Lessons built in (2026-10-08):
- footprints without courtyard (common in Altium imports): the footprint bounding box includes the import's
  assembly drawings on User layers and is far bigger than the part - use pads + body outline on silk / fab instead
- the reference itself has "overlaps" between blocks (a tall can over a low header's pads): the overlap two blocks
  have in the reference is allowed, only overlap beyond it counts
- rigid blocks inherit the reference's loose spots (a connector 20 mm from its transceivers): movable blocks split
  into islands of parts within `island_gap`
- random restarts do not find small radii; the last legal placement shrunk radially (warm start, low temperature)
  does - bisection on the radius with warm starts
- KiCad's Rotate(centre, +a) turns the other way than x' = x cos a - y sin a on y-down coordinates: apply -a
- incremental overlap evaluation (only pairs with a moved block): ~10x faster
"""
import argparse, fnmatch, json, math, os, random, re, sys

import yaml

MM = 1e6
WB = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


# ------------------------------------------------------------------------------------------------ config
def config(board):
    c = yaml.safe_load(open(os.path.join(board, "blocks.yaml")))
    c.setdefault("island_gap", 3.0)
    c.setdefault("region_grow", 0.1)
    c.setdefault("edge_clearance", 0.5)
    c.setdefault("rot_steps", [0, 90, 180, 270])
    c.setdefault("global_nets", [])
    c.setdefault("plane_nets", [])
    c.setdefault("weights", [])
    c.setdefault("symmetry", [])
    c.setdefault("fixed", [])
    c.setdefault("keep_whole", [])
    c.setdefault("legal_mm2", 0.5)
    c.setdefault("float", [])
    c.setdefault("split_symmetric", False)
    # parts the user placed by hand in the browser editor: a block that holds one stays where it is
    sys.path.insert(0, os.path.join(WB, "tools"))
    import user_placement
    c["user_fixed"] = set(user_placement.load(os.path.join(board, user_placement.FILE)))
    return c


def user_fixed_blocks(cfg, blocks):
    """the blocks that hold a part the user placed (run/user_placement.yaml)"""
    return sorted(b for b, v in blocks.items() if set(v["parts"]) & cfg["user_fixed"])


def net_weight(cfg, n):
    if not n or n in cfg["plane_nets"]:
        return 0.0
    for w in cfg["weights"]:
        if any(fnmatch.fnmatch(n, m) for m in (w["match"] if isinstance(w["match"], list) else [w["match"]])):
            return float(w["w"])
    return 1.0


# ------------------------------------------------------------------------------------------------ blocks
def part_body(pcbnew, f):
    """courtyard polygons; without a courtyard: pads + body outline on silk / fab (NOT the footprint bounding box)"""
    from shapely.geometry import Polygon
    s = "B" if f.IsFlipped() else "F"
    cy = f.GetCourtyard(pcbnew.B_CrtYd if s == "B" else pcbnew.F_CrtYd)
    polys = []
    if cy.OutlineCount():
        for i in range(cy.OutlineCount()):
            o = cy.Outline(i)
            polys.append(Polygon([(o.CPoint(j).x / MM, o.CPoint(j).y / MM) for j in range(o.PointCount())]))
        return s, polys
    pts = []
    for p in f.Pads():
        bb = p.GetBoundingBox()
        pts += [(bb.GetLeft() / MM, bb.GetTop() / MM), (bb.GetRight() / MM, bb.GetBottom() / MM)]
    for g in f.GraphicalItems():
        if g.GetClass() == "PCB_SHAPE" and g.GetLayer() in (pcbnew.F_SilkS, pcbnew.B_SilkS, pcbnew.F_Fab, pcbnew.B_Fab):
            bb = g.GetBoundingBox()
            pts += [(bb.GetLeft() / MM, bb.GetTop() / MM), (bb.GetRight() / MM, bb.GetBottom() / MM)]
    if not pts:
        return s, []
    xs, ys = [x for x, _ in pts], [y for _, y in pts]
    return s, [Polygon([(min(xs), min(ys)), (max(xs), min(ys)), (max(xs), max(ys)), (min(xs), max(ys))])]


def copper_regions(pcbnew, b, blk, refs, by_ref, reg, cfg):
    """the block's own tracks / vias per copper layer ("Cu<n>"), by the same rule the build uses to keep them (net
    has pins in the block, item within copper_reach of the body region): blocks carry copper beyond their courtyards -
    keeping only courtyards apart let the moved blocks' tracks and vias run into each other (seen on a routed board).
    Zones are left out: they are refilled and flow around other nets' copper."""
    from shapely.geometry import Point, LineString
    from shapely.ops import unary_union
    nets = {p.GetNetname() for r in refs for p in by_ref[r].Pads() if p.GetNetname()}
    body = unary_union(list(reg.values())).buffer(cfg.get("copper_reach", 1.0))
    half = cfg.get("copper_gap", 0.1)                 # half the clearance between two blocks' copper
    per = {}
    if not hasattr(copper_regions, "tracks"):
        copper_regions.tracks = list(b.GetTracks())
    for t in copper_regions.tracks:
        if t.GetNetname() not in nets:
            continue
        if t.GetClass() == "PCB_VIA":
            c = t.GetPosition()
            g = Point(c.x / MM, c.y / MM)
            if not body.contains(g):
                continue
            w = t.GetWidth(pcbnew.F_Cu) if "aLayer" in (t.GetWidth.__doc__ or "") else t.GetWidth()
            shp = g.buffer(w / MM / 2 + half, 8)
            for l in range(b.GetCopperLayerCount()):
                lid = pcbnew.F_Cu if l == 0 else (pcbnew.B_Cu if l == b.GetCopperLayerCount() - 1 else getattr(pcbnew, f"In{l}_Cu"))
                if t.IsOnLayer(lid):
                    per.setdefault(f"Cu{l}", []).append(shp)
        else:
            g = LineString([(t.GetStart().x / MM, t.GetStart().y / MM), (t.GetEnd().x / MM, t.GetEnd().y / MM)])
            if not body.contains(g):
                continue
            lid = t.GetLayer()
            n = b.GetCopperLayerCount()
            l = 0 if lid == pcbnew.F_Cu else (n - 1 if lid == pcbnew.B_Cu else int(pcbnew.LayerName(lid).replace("In", "").replace(".Cu", "")) if pcbnew.LayerName(lid).startswith("In") else None)
            if l is None:
                continue
            per.setdefault(f"Cu{l}", []).append(g.buffer(t.GetWidth() / MM / 2 + half, 4))
    # through-hole pads: the hole and its rings go through every copper layer (route t29: 51 hole clearances where
    # a block's THT pads met another block's inner-layer tracks)
    n = b.GetCopperLayerCount()
    for r in refs:
        for p in by_ref[r].Pads():
            if p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH):
                q = p.GetPosition()
                sz = p.GetSize(pcbnew.F_Cu)
                shp = Point(q.x / MM, q.y / MM).buffer(max(sz.x, sz.y, p.GetDrillSize().x) / MM / 2 + half + 0.1, 12)
                for l in range(n):
                    per.setdefault(f"Cu{l}", []).append(shp)
    return {k: unary_union(v).simplify(0.05) for k, v in per.items()}


def cmd_blocks(board, cfg):
    import pcbnew
    from shapely.geometry import Point
    from shapely.ops import unary_union
    b = pcbnew.PCB_IO_MGR.FindPlugin(pcbnew.PCB_IO_MGR.KICAD_SEXP).LoadBoard(os.path.join(board, cfg["source"]), None)
    fps = list(b.GetFootprints())
    keys = [f.GetReference() or f"_{f.GetValue() or 'fp'}_{i}" for i, f in enumerate(fps)]   # refs can be empty
    by_ref = dict(zip(keys, fps))
    block_of = {}
    for blk, refs in cfg["anchors"].items():
        for r in refs:
            if r in by_ref:
                block_of[r] = blk
    for sym in cfg["symmetry"]:               # terminal footprints (often refless) by their net
        for blk, net in sym["terminal_net"].items():
            for k, f in zip(keys, fps):
                if k not in block_of and any(p.GetNetname() == net and p.GetDrillSize().x >= sym.get("terminal_drill", 2.0) * MM
                                             for p in f.Pads()):
                    block_of[k] = blk
    apads = {}
    for r, blk in block_of.items():
        for p in by_ref[r].Pads():
            if p.GetNetname():
                apads.setdefault(p.GetNetname(), []).append((p.GetPosition(), blk))
    glob = set(cfg["global_nets"]) | set(cfg["plane_nets"])
    weak, dropped = [], []
    for r, f in zip(keys, fps):               # `float` parts (test pads, ...): each its own small movable block -
        if r not in block_of and any(fnmatch.fnmatch(r, m) for m in cfg["float"]):   # a fixed block must not
            block_of[r] = r                   # inherit one that sits far out (e.g. a test pad at r 44 mm)
    for r, f in zip(keys, fps):
        if r in block_of:
            continue
        nets = {p.GetNetname() for p in f.Pads() if p.GetNetname()}
        if not nets:
            dropped.append(r)                  # mounting holes etc. (cfg drop_netless)
            continue
        use = (nets - glob) or nets
        best = None
        for p in f.Pads():
            if p.GetNetname() not in use:
                continue
            c = p.GetPosition()
            for q, blk in apads.get(p.GetNetname(), []):
                d = math.hypot(q.x - c.x, q.y - c.y) / MM
                if best is None or d < best[0]:
                    best = (d, blk)
        if best is None:
            c = f.GetPosition()
            for ar, blk in block_of.items():
                if ar in cfg["anchors"].get(blk, []):
                    q = by_ref[ar].GetPosition()
                    d = math.hypot(q.x - c.x, q.y - c.y) / MM
                    if best is None or d < best[0]:
                        best = (d, blk)
            weak.append(r)
        block_of[r] = best[1]
    # islands of movable blocks: parts on the same side (through-hole parts on both) within island_gap
    names = list(cfg["anchors"]) + sorted({b_ for r, b_ in block_of.items() if b_ == r})
    sym_members = {b_ for s_ in cfg["symmetry"] for b_ in s_["blocks"]}
    whole = set(cfg["keep_whole"]) | set(cfg["fixed"]) | (set() if cfg.get("split_symmetric") else sym_members)
    term_ref = {}
    for sym in cfg["symmetry"]:
        for blk, net in sym["terminal_net"].items():
            for r, b_ in block_of.items():
                if b_ == blk and any(p.GetNetname() == net and p.GetDrillSize().x >= sym.get("terminal_drill", 2.0) * MM
                                     for p in by_ref[r].Pads()):
                    term_ref[blk] = r

    def sides_of(f):
        tht = any(p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH) for p in f.Pads())
        return {"F", "B"} if tht else {"B" if f.IsFlipped() else "F"}
    for blk in list(cfg["anchors"]):
        if blk in whole:
            continue
        refs = [r for r, v in block_of.items() if v == blk]
        geo = {r: unary_union(part_body(pcbnew, by_ref[r])[1]).buffer(cfg["island_gap"] / 2) for r in refs}
        sd = {r: sides_of(by_ref[r]) for r in refs}
        comp, seen = [], set()
        for r in refs:
            if r in seen:
                continue
            grp, todo = [], [r]
            seen.add(r)
            while todo:
                q = todo.pop()
                grp.append(q)
                for o in refs:
                    if o not in seen and sd[q] & sd[o] and geo[q].intersects(geo[o]):
                        seen.add(o)
                        todo.append(o)
            comp.append(grp)
        if len(comp) > 1:
            # a symmetry member keeps its name on the island with its terminal (that island stays in the group)
            comp.sort(key=lambda g_: (term_ref.get(blk) not in g_, -len(g_)))
            names.remove(blk)
            for k, grp in enumerate(comp):
                nm = blk if k == 0 else f"{blk}_{k}"
                names.append(nm)
                for q in grp:
                    block_of[q] = nm
    out = {}
    g = cfg["region_grow"]
    for blk in names:
        refs = sorted(r for r, v in block_of.items() if v == blk)
        sides = {"F": [], "B": []}
        for r in refs:
            f = by_ref[r]
            s, polys = part_body(pcbnew, f)
            sides[s] += [p.buffer(g) for p in polys]
            for p in f.Pads():                 # through holes occupy the other side too
                if p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH):
                    q = p.GetPosition()
                    sz = p.GetSize(pcbnew.F_Cu)
                    sides["F" if s == "B" else "B"].append(Point(q.x / MM, q.y / MM).buffer(max(sz.x, sz.y) / MM / 2 + g))
        reg = {s: unary_union(v) for s, v in sides.items() if v}
        reg.update(copper_regions(pcbnew, b, blk, refs, by_ref, reg, cfg))
        out[blk] = {"parts": refs,
                    "region": {s: [[[round(x, 3), round(y, 3)] for x, y in p.exterior.coords]
                                   for p in getattr(u, "geoms", [u])] for s, u in reg.items()},
                    "area": {s: round(u.area, 1) for s, u in reg.items()}}
    center = cfg["center"]
    if isinstance(center, str):               # a part's position (e.g. the angle sensor on the motor axis)
        q = by_ref[center].GetPosition()
        center = [q.x / MM, q.y / MM]
    nets, terms = {}, {}
    for r, blk in block_of.items():
        for p in by_ref[r].Pads():
            n = p.GetNetname()
            if n:
                q = p.GetPosition()
                nets.setdefault(n, {}).setdefault(blk, []).append((q.x / MM, q.y / MM))
    for sym in cfg["symmetry"]:
        for blk, net in sym["terminal_net"].items():
            for r, b_ in block_of.items():
                if b_ == blk:
                    for p in by_ref[r].Pads():
                        if p.GetNetname() == net and p.GetDrillSize().x >= sym.get("terminal_drill", 2.0) * MM:
                            terms[blk] = [p.GetPosition().x / MM, p.GetPosition().y / MM]
    cen = {n: {b_: [[sum(x for x, _ in v) / len(v), sum(y for _, y in v) / len(v)]] for b_, v in per.items()}
           for n, per in nets.items()}
    os.makedirs(os.path.join(board, "run", "state"), exist_ok=True)
    json.dump({"center": center, "blocks": out, "weak": weak, "dropped": dropped, "nets": cen, "terminals": terms},
              open(os.path.join(board, "run", "state", "blocks.json"), "w"), indent=1)
    for blk, d in out.items():
        print(f"{blk:8s} {len(d['parts']):3d} parts  F {d['area'].get('F', 0):6.0f} mm2  B {d['area'].get('B', 0):6.0f} mm2")
    print(f"BLOCKS_OK {len(block_of)} parts in {len(out)} blocks; by proximity only: {weak}; dropped (no nets): {dropped}")


# ------------------------------------------------------------------------------------------------ place
def load_blocks(board):
    from shapely.geometry import Polygon
    from shapely.ops import unary_union
    d = json.load(open(os.path.join(board, "run", "state", "blocks.json")))
    blocks = {}
    for name, v in d["blocks"].items():
        blocks[name] = {"parts": v["parts"],
                        "reg": {s: unary_union([Polygon(p) for p in ps if len(p) > 2]).simplify(0.1)
                                for s, ps in v["region"].items()}}
    return d, blocks


def pose_geom(g, pose, c):
    from shapely import affinity
    return affinity.translate(affinity.rotate(g, pose["rot"], origin=(c[0], c[1])), pose["dx"], pose["dy"])


def pose_pt(p, pose, c):
    a = math.radians(pose["rot"])
    x, y = p[0] - c[0], p[1] - c[1]
    return (c[0] + x * math.cos(a) - y * math.sin(a) + pose["dx"], c[1] + x * math.sin(a) + y * math.cos(a) + pose["dy"])


def sym_poses(sym, theta0, rt, terms, c, spin=0.0):
    """members of a rotational group: rotate about the axis so terminal k lands at theta0 + k*step on radius rt, then
    every member turned by the same `spin` about its own terminal (the group stays symmetric; an elongated member can
    lie tangentially instead of radially)"""
    out = {}
    for k, blk in enumerate(sym["blocks"]):
        tx, ty = terms[blk]
        target = theta0 + sym.get("step_deg", 360 / len(sym["blocks"])) * k
        rot = target - math.degrees(math.atan2(ty - c[1], tx - c[0])) + spin
        t = math.radians(target)
        T = (c[0] + rt * math.cos(t), c[1] + rt * math.sin(t))          # where the terminal must end up
        a = math.radians(rot)
        x, y = tx - c[0], ty - c[1]
        p = (c[0] + x * math.cos(a) - y * math.sin(a), c[1] + x * math.sin(a) + y * math.cos(a))
        out[blk] = {"rot": rot, "dx": T[0] - p[0], "dy": T[1] - p[1]}
    return out


class Placer:
    def __init__(self, cfg, d, blocks, R, rng):
        from shapely.geometry import Point
        self.cfg, self.blocks, self.R, self.rng = cfg, blocks, R, rng
        self.c = d["center"]
        self.terms = d["terminals"]
        self.nets = {n: per for n, per in d["nets"].items() if net_weight(cfg, n) and len(per) > 1}
        self.w = {n: net_weight(cfg, n) for n in self.nets}
        self.disk = Point(self.c).buffer(R - cfg["edge_clearance"], 256)
        self.sym_blocks = {b for s in cfg["symmetry"] for b in s["blocks"]}
        self.free = [b for b in blocks if b not in cfg["fixed"] and b not in self.sym_blocks]
        names = list(blocks)
        self.allow = {}
        for i, a in enumerate(names):
            for b in names[i + 1:]:
                for s in set(blocks[a]["reg"]) & set(blocks[b]["reg"]):
                    ga, gb = blocks[a]["reg"].get(s), blocks[b]["reg"].get(s)
                    if ga is not None and gb is not None and ga.intersects(gb):
                        self.allow[(a, b, s)] = ga.intersection(gb).area

    def geom(self, b, pose):
        return {s: pose_geom(g, pose, self.c) for s, g in self.blocks[b]["reg"].items()}

    def pair(self, a, b, ga, gb):
        if a > b:
            a, b, ga, gb = b, a, gb, ga
        v = 0.0
        for s in set(ga) & set(gb):               # sides F/B and copper layers Cu<n>
            x, y = ga.get(s), gb.get(s)
            if x is not None and y is not None and x.intersects(y):
                v += max(0.0, x.intersection(y).area - self.allow.get((a, b, s), 0.0))
        return v

    def out_of(self, g):
        return sum(x.difference(self.disk).area for x in g.values())

    def wire(self, poses):
        tot = 0.0
        for n, per in self.nets.items():
            xs, ys = [], []
            for b, pts in per.items():
                for p in pts:
                    x, y = pose_pt(p, poses[b], self.c)
                    xs.append(x)
                    ys.append(y)
            tot += self.w[n] * ((max(xs) - min(xs)) + (max(ys) - min(ys)))
        return tot

    def run(self, iters, start=None):
        rng, c, cfg = self.rng, self.c, self.cfg
        syms = cfg["symmetry"]
        if start:
            poses = json.loads(json.dumps(start))
        else:
            poses = {b: {"rot": 0.0, "dx": 0.0, "dy": 0.0} for b in cfg["fixed"]}
            for b in self.free:
                a = rng.uniform(0, 2 * math.pi)
                r = rng.uniform(0, self.R * 0.6)
                poses[b] = {"rot": float(rng.choice(cfg["rot_steps"])), "dx": r * math.cos(a), "dy": r * math.sin(a)}
            poses["_sym"] = [{"theta0": s.get("theta0", -90.0), "rt": self.R - 6.0, "spin": 0.0} for s in syms]
        for s, sp in zip(syms, poses["_sym"]):
            sp.setdefault("spin", 0.0)
            poses.update(sym_poses(s, sp["theta0"], sp["rt"], self.terms, c, sp["spin"]))
        names = [b for b in self.blocks]
        G = {b: self.geom(b, poses[b]) for b in names}
        P = {}
        for i, a in enumerate(names):
            for b in names[i + 1:]:
                P[(a, b)] = self.pair(a, b, G[a], G[b])
        O = {b: self.out_of(G[b]) for b in names}
        viol = sum(P.values()) + sum(O.values())
        wl = self.wire(poses)
        T0 = 5.0 if start else 50.0
        key = lambda v, w: (v >= cfg["legal_mm2"], v if v >= cfg["legal_mm2"] else 0.0, w)
        best = (viol, wl, json.loads(json.dumps(poses)))
        for it in range(iters):
            T = T0 * (1 - it / iters) + 0.05
            cand = {k: (dict(v) if isinstance(v, dict) else json.loads(json.dumps(v))) for k, v in poses.items()}
            moved = []
            if syms and rng.random() < 0.15:
                k = rng.randrange(len(syms))
                sp = cand["_sym"][k]
                r_ = rng.random()
                if r_ < 0.35 and not syms[k].get("theta_fixed"):
                    sp["theta0"] += rng.gauss(0, 8)
                elif r_ < 0.7 and syms[k].get("spin", True):
                    sp["spin"] = sp.get("spin", 0.0) + rng.gauss(0, 10)
                else:
                    sp["rt"] = min(self.R - 3.5, max(5.0, sp["rt"] + rng.gauss(0, 1.0)))
                cand.update(sym_poses(syms[k], sp["theta0"], sp["rt"], self.terms, c, sp.get("spin", 0.0)))
                moved = list(syms[k]["blocks"])
            elif self.free:
                b = rng.choice(self.free)
                if rng.random() < 0.2:
                    cand[b]["rot"] = float(rng.choice([r for r in cfg["rot_steps"] if r != cand[b]["rot"]] or [0]))
                else:
                    step = 1.0 + 6.0 * (1 - it / iters)
                    cand[b]["dx"] += rng.gauss(0, step)
                    cand[b]["dy"] += rng.gauss(0, step)
                moved = [b]
            G2 = dict(G)
            for b in moved:
                G2[b] = self.geom(b, cand[b])
            P2, O2 = dict(P), dict(O)
            for b in moved:
                O2[b] = self.out_of(G2[b])
                for o in names:
                    if o != b:
                        k_ = (b, o) if (b, o) in P2 else (o, b)
                        P2[k_] = self.pair(k_[0], k_[1], G2[k_[0]], G2[k_[1]])
            v2 = sum(P2.values()) + sum(O2.values())
            w2 = self.wire(cand)
            f1, f2 = 200.0 * viol + wl, 200.0 * v2 + w2
            if f2 <= f1 or rng.random() < math.exp(-(f2 - f1) / T):
                poses, G, P, O, viol, wl = cand, G2, P2, O2, v2, w2
                if key(viol, wl) < key(best[0], best[1]):
                    best = (viol, wl, json.loads(json.dumps(poses)))
        return best


def cmd_place(board, cfg, a):
    from shapely.ops import unary_union
    d, blocks = load_blocks(board)
    c = d["center"]
    for b in user_fixed_blocks(cfg, blocks):
        if b not in cfg["fixed"]:
            print(f"block {b} holds parts the user placed: fixed")
            cfg["fixed"].append(b)

    def shrink(start, r_old, r_new):
        f = r_new / r_old
        out = json.loads(json.dumps(start))
        for b, p in out.items():
            if b == "_sym" or b in cfg["fixed"] or b in {x for s in cfg["symmetry"] for x in s["blocks"]}:
                continue
            ct = unary_union([pose_geom(x, p, c) for x in blocks[b]["reg"].values()]).centroid
            p["dx"] += (ct.x - c[0]) * (f - 1)
            p["dy"] += (ct.y - c[1]) * (f - 1)
        for sp in out["_sym"]:
            sp["rt"] *= f
        return out
    lo, hi, found, start, r_found = a.rmin, a.rmax, None, None, None
    if a.start:                               # continue from a previous result (run/place_blocks.yaml)
        prev = yaml.safe_load(open(os.path.join(board, "run", "place_blocks.yaml")))
        start = dict(prev["poses"])
        start["_sym"] = prev["symmetry"]
        r_found = hi = prev["R"]
        found = (prev["R"], (0.0, 0.0, start))
    for _ in range(a.steps):
        R = round((lo + hi) / 2, 2) if found else hi
        best = None
        for s in range(a.restarts):
            pl = Placer(cfg, d, blocks, R, random.Random(a.seed * 100 + s))
            r = pl.run(a.iters, shrink(start, r_found, R) if (start and s < a.restarts // 2) else None)
            if best is None or (r[0] >= cfg["legal_mm2"], r[0], r[1]) < (best[0] >= cfg["legal_mm2"], best[0], best[1]):
                best = r
        ok = best[0] < cfg["legal_mm2"]
        print(f"R {R:5.2f}: violation {best[0]:7.2f} mm2, wire {best[1]:8.0f}  {'OK' if ok else 'no'}", flush=True)
        if ok:
            found, start, r_found, hi = (R, best), best[2], R, R
        elif not found:
            break
        else:
            lo = R
        if found and hi - lo < a.tol:
            break
    if not found:
        raise SystemExit("PLACE_BLOCKS_FAIL: no legal placement up to rmax")
    R, best = found
    poses = best[2]
    yaml.safe_dump({"_doc": "generated by tools/blockplace.py place - do not edit", "R": R, "center": c,
                    "symmetry": poses["_sym"],
                    "poses": {b: {k: round(v, 4) for k, v in p.items()} for b, p in poses.items() if b != "_sym"}},
                   open(os.path.join(board, "run", "place_blocks.yaml"), "w"), sort_keys=False)
    draw(c, blocks, poses, R, os.path.join(board, "run", "out", "blocks_placed.png"))
    print(f"PLACE_BLOCKS_OK R {R:.2f} mm (diameter {2 * R:.1f}); symmetry radii "
          f"{[round(s['rt'], 2) for s in poses['_sym']]}; wire {best[1]:.0f}")


def draw(c, blocks, poses, R, path, scale=10):
    from PIL import Image, ImageDraw
    pal = [(230, 90, 70), (240, 160, 60), (220, 210, 70), (90, 170, 230), (120, 120, 240), (200, 90, 200),
           (90, 200, 160), (80, 220, 80), (160, 160, 160), (250, 250, 250), (230, 230, 230)]
    W = int(2 * R * scale) + 40
    im = Image.new("RGB", (2 * W + 20, W), (20, 40, 30))
    d = ImageDraw.Draw(im)
    x0, y0 = c[0] - R - 2, c[1] - R - 2
    for k, s in enumerate(("F", "B")):
        ox = k * (W + 20)
        d.ellipse([ox + 2 * scale, 2 * scale, ox + (2 * R + 2) * scale, (2 * R + 2) * scale], outline=(220, 220, 220))
        d.text((ox + 8, 8), f"{'top' if s == 'F' else 'bottom (seen from top)'}  R {R:.1f} mm", fill=(255, 255, 255))
        for i, (b, v) in enumerate(blocks.items()):
            g = v["reg"].get(s)                   # body regions only (copper layers are in the check, not drawn)
            if g is None or b not in poses:
                continue
            g = pose_geom(g, poses[b], c)
            col = pal[hash(b.rstrip("0123456789")) % len(pal)]
            for p in getattr(g, "geoms", [g]):
                d.polygon([(ox + (x - x0) * scale, (y - y0) * scale) for x, y in p.exterior.coords],
                          outline=col, fill=tuple(q // 3 for q in col))
            ct = g.centroid
            d.text((ox + (ct.x - x0) * scale - 12, (ct.y - y0) * scale), b, fill=col)
        d.ellipse([ox + (c[0] - x0) * scale - 4, (c[1] - y0) * scale - 4, ox + (c[0] - x0) * scale + 4,
                   (c[1] - y0) * scale + 4], outline=(255, 0, 0))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    im.save(path)


# ------------------------------------------------------------------------------------------------ build
def cmd_build(board, cfg):
    """move every footprint, its block's copper and zone pieces by the block pose; round outline; planes"""
    import pcbnew
    from shapely.geometry import Polygon, Point, LineString
    from shapely.ops import unary_union
    sys.path.insert(0, os.path.join(WB, "tools"))
    from pcbedit import nodes
    src = os.path.join(board, cfg["source"])
    tmp = os.path.join(board, "run", "state", "blockplace_stage1.kicad_pcb")
    out = os.path.join(board, "project", "board.kicad_pcb")
    d = json.load(open(os.path.join(board, "run", "state", "blocks.json")))
    blocks = d["blocks"]
    bc = cfg.get("build") or {}
    move_only = set(bc.get("move_only") or [])            # hybrid: only these blocks move (with their copper)
    if bc.get("symmetry_pose"):
        # poses given, no search: fixed blocks stay, the symmetry group at (theta0, rt, spin), radius bc["R"]
        sp = bc["symmetry_pose"]
        poses = {b_: {"rot": 0.0, "dx": 0.0, "dy": 0.0} for b_ in cfg["fixed"]}
        for sym in cfg["symmetry"]:
            poses.update(sym_poses(sym, sp["theta0"], sp["rt"], d["terminals"], d["center"], sp.get("spin", 0.0)))
        pl = {"R": bc["R"], "center": d["center"], "poses": poses}
    else:
        pl = yaml.safe_load(open(os.path.join(board, "run", "place_blocks.yaml")))
        poses = pl["poses"]
    if move_only:
        blocks = {k: v for k, v in blocks.items() if k in move_only}
    for b in user_fixed_blocks(cfg, blocks):
        p = poses.get(b) or {}
        if abs(p.get("rot", 0.0)) > 1e-9 or abs(p.get("dx", 0.0)) > 1e-6 or abs(p.get("dy", 0.0)) > 1e-6:
            raise SystemExit(f"BLOCKPLACE_FAIL block {b} holds parts the user placed "
                             f"({', '.join(sorted(set(blocks[b]['parts']) & cfg['user_fixed']))}) but its pose moves it: "
                             "run `place` again (it keeps such blocks fixed) or ask the user")
    free_fps = set()                                       # the other parts: kept, unmoved, unlocked
    # 1. analysis
    b = pcbnew.PCB_IO_MGR.FindPlugin(pcbnew.PCB_IO_MGR.KICAD_SEXP).LoadBoard(src, None)
    part_block = {r: k for k, v in blocks.items() for r in v["parts"]}
    region = {k: unary_union([Polygon(p) for s in v["region"].values() for p in s if len(p) > 2])
              for k, v in blocks.items()}
    reg1 = {k: v.buffer(cfg.get("copper_reach", 1.0)) for k, v in region.items()}
    reg05 = {k: v.buffer(0.5) for k, v in region.items()}
    net_blocks, pins_in, keep, owner = {}, {}, set(), {}
    for i, f in enumerate(b.GetFootprints()):
        r = f.GetReference() or f"_{f.GetValue() or 'fp'}_{i}"
        blk = part_block.get(r)
        if blk is None:
            if move_only and any(p.GetNetname() for p in f.Pads()):
                free_fps.add(f.m_Uuid.AsString())
                keep.add(f.m_Uuid.AsString())
            continue
        u = f.m_Uuid.AsString()
        keep.add(u)
        owner[u] = blk
        for p in f.Pads():
            n = p.GetNetname()
            if n:
                net_blocks.setdefault(n, set()).add(blk)
                pins_in[(n, blk)] = pins_in.get((n, blk), 0) + 1
    for t in b.GetTracks():
        n = t.GetNetname()
        if not n:
            continue
        geo = Point(t.GetPosition().x / MM, t.GetPosition().y / MM) if t.GetClass() == "PCB_VIA" else \
            LineString([(t.GetStart().x / MM, t.GetStart().y / MM), (t.GetEnd().x / MM, t.GetEnd().y / MM)])
        cand = [k for k in net_blocks.get(n, ()) if reg1[k].contains(geo)]
        if cand:
            u = t.m_Uuid.AsString()
            keep.add(u)
            owner[u] = max(cand, key=lambda k: pins_in.get((n, k), 0))
    zones = {}
    for z in b.Zones():
        if z.GetIsRuleArea() or not z.GetNetname():
            continue
        o = z.Outline()
        polys = []
        for i in range(o.OutlineCount()):
            ol = o.Outline(i)
            pg = Polygon([(ol.CPoint(j).x / MM, ol.CPoint(j).y / MM) for j in range(ol.PointCount())])
            if pg.is_valid and pg.area > 0:
                polys.append(pg)
        if not polys:
            continue
        zp = unary_union(polys)
        pieces = []
        for k in net_blocks.get(z.GetNetname(), ()):
            g = zp.intersection(reg05[k])
            for p in getattr(g, "geoms", [g]):
                if p.geom_type == "Polygon" and p.area > 1.0:
                    pieces.append((k, list(p.exterior.coords)))
        if pieces:
            keep.add(z.m_Uuid.AsString())
            zones[z.m_Uuid.AsString()] = pieces
    # 2. text stage: drop what does not stay (no pcbnew Remove())
    txt = open(src).read()
    parts, i, nd = [], 0, 0
    for s, e, t in nodes(txt, ["footprint", "segment", "via", "arc", "zone", "gr_text_box", "gr_text", "gr_line",
                               "gr_arc", "gr_poly", "gr_circle", "gr_rect", "dimension"]):
        parts.append(txt[i:s])
        u = re.search(r'\(uuid "([^"]+)"\)', t)
        ok = not t.startswith(("(gr_", "(dimension")) and not ("(rule_area" in t or "(keepout" in t) and \
            bool(u and u.group(1) in keep)
        if ok:
            parts.append(t)
        else:
            nd += 1
        i = e
    parts.append(txt[i:])
    open(tmp, "w").write("".join(parts))
    # 3. pcbnew stage
    io = pcbnew.PCB_IO_MGR.FindPlugin(pcbnew.PCB_IO_MGR.KICAD_SEXP)
    b = io.LoadBoard(tmp, None)
    cx, cy = pl["center"]
    C = pcbnew.VECTOR2I(int(cx * MM), int(cy * MM))

    def place(item, blk):
        p = poses[blk]
        item.Rotate(C, pcbnew.EDA_ANGLE(-p["rot"], pcbnew.DEGREES_T))   # KiCad's sense is opposite (y down)
        item.Move(pcbnew.VECTOR2I(int(p["dx"] * MM), int(p["dy"] * MM)))
        if bc.get("lock"):
            item.SetLocked(True)                 # autoplace keeps it, pcbplace treats it as fixed / an obstacle
    nf = nt = nz = 0
    for f in b.GetFootprints():
        k = owner.get(f.m_Uuid.AsString())
        if k:
            place(f, k)
            nf += 1
    for t in b.GetTracks():
        k = owner.get(t.m_Uuid.AsString())
        if k:
            place(t, k)
            nt += 1
    for z in list(b.Zones()):
        pieces = zones.get(z.m_Uuid.AsString())
        if not pieces:
            continue
        objs = [z] + [pcbnew.ZONE(z) for _ in pieces[1:]]
        order = {k: i for i, k in enumerate(blocks)}
        base = z.GetAssignedPriority()
        for obj, (k, pts) in zip(objs, pieces):
            if obj is not z:
                b.Add(obj)
            # pieces of different blocks may now overlap: equal priorities are a DRC error (zones_intersect) -
            # keep the reference's order, break ties by block
            obj.SetAssignedPriority(base * 50 + order[k])
            obj.Outline().RemoveAllContours()
            obj.Outline().NewOutline()
            for x, y in pts:
                obj.Outline().Append(int(x * MM), int(y * MM))
            obj.UnFill()
            place(obj, k)
            nz += 1
    R = pl["R"]
    circ = pcbnew.PCB_SHAPE(b, pcbnew.SHAPE_T_CIRCLE)
    circ.SetCenter(C)
    circ.SetEnd(pcbnew.VECTOR2I(int((cx + R) * MM), int(cy * MM)))
    circ.SetLayer(pcbnew.Edge_Cuts)
    circ.SetWidth(int(0.05 * MM))
    b.Add(circ)
    for pz in cfg.get("planes") or []:        # planes over the whole board at the lowest priority
        for lname in pz["layers"]:
            lay = getattr(pcbnew, lname.replace(".", "_"))
            for z in b.Zones():
                if not z.GetIsRuleArea() and z.IsOnLayer(lay):
                    z.SetAssignedPriority(z.GetAssignedPriority() + 1)
            z = pcbnew.ZONE(b)
            z.SetLayer(lay)
            z.SetNet(b.FindNet(pz["net"]))
            z.SetAssignedPriority(0)
            z.SetZoneName(f"{pz['net']}_blockplace")
            z.SetMinThickness(int(0.2 * MM))
            z.SetLocalClearance(int(pz.get("clearance", 0.3) * MM))
            z.SetPadConnection(pcbnew.ZONE_CONNECTION_THERMAL)
            z.Outline().NewOutline()
            for k in range(96):
                a = 2 * math.pi * k / 96
                z.Outline().Append(int((cx + (R - 0.3) * math.cos(a)) * MM), int((cy + (R - 0.3) * math.sin(a)) * MM))
            if pz.get("r_min"):               # an annulus (e.g. DC link / power ground in the ring of the power stage)
                z.Outline().AddHole(pcbnew.SHAPE_LINE_CHAIN())
                hole = z.Outline().Hole(0, 0)
                for k in range(96):
                    a = -2 * math.pi * k / 96
                    hole.Append(int((cx + pz["r_min"] * math.cos(a)) * MM), int((cy + pz["r_min"] * math.sin(a)) * MM))
                hole.SetClosed(True)
            b.Add(z)
    io.SaveBoard(out, b)
    print(f"BLOCKPLACE_BUILD_OK R {R} mm: {nf} footprints, {nt} tracks/vias, {nz} zone pieces moved; {nd} items dropped "
          f"(wiring between blocks, graphics, rule areas) -> project/board.kicad_pcb")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["blocks", "place", "build"])
    ap.add_argument("board")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--iters", type=int, default=8000)
    ap.add_argument("--restarts", type=int, default=4)
    ap.add_argument("--steps", type=int, default=8)
    ap.add_argument("--rmax", type=float, default=45.0)
    ap.add_argument("--rmin", type=float, default=20.0)
    ap.add_argument("--tol", type=float, default=0.5)
    ap.add_argument("--start", action="store_true", help="place: warm start from run/place_blocks.yaml (its R = upper bound)")
    a = ap.parse_args()
    board = os.path.abspath(a.board)
    cfg = config(board)
    {"blocks": lambda: cmd_blocks(board, cfg), "place": lambda: cmd_place(board, cfg, a),
     "build": lambda: cmd_build(board, cfg)}[a.cmd]()


if __name__ == "__main__":
    main()
