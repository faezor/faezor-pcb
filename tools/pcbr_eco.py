#!/usr/bin/env python3
"""Re-route only what changed: the copper of a routed board is put onto a new placed board for every net the change
does not touch; pcbr then routes the rest (nets whose copper already joins all their pads are left as they are).

  $KPY tools/pcbr_eco.py <routed.kicad_pcb> <placed.kicad_pcb> <out.kicad_pcb> [--nets NET..] [--routes routes.yaml]
        [--base <placed board of the route>] [--rigid REF,REF,..:dx,dy ..] [--whole-planes] [--clearance mm]
                                                                                   # ECO_OK <n> nets to route again

A net is routed again when it has a pad on a part that moved, turned, changed sides or footprint (or is new / gone),
when its old copper would now touch a pad of another net on such a part or copper the new placed board brings along
(within the board's clearance; a drilled hole: within its hole clearance), when a hole of its old copper (a via's)
would lie nearer than the board's hole-to-hole distance to a hole the new placed board brings (a via, a pad's hole; of
any net, the same one too: two GND vias 0.27 mm apart are one DRC error), or when it is named (--nets). A member of
a differential pair takes its whole channel along (the pair and the pairs it continues through AC caps, routes.yaml
`diffpairs`). The placed board's own fixed copper (escapes, stitching vias) stays; only routed copper it does not
have is copied. Refill the zones of the result before routing (pcbr_flow.sh does).

Plane nets (routes.yaml `planes`) are kept piece by piece. A part that moves nearly always has a ground pad, and by
the rule above every stitch of the board went with it (a ten-layer board, 2026-12-10: 566 GND vias and 326 tracks of a
checked route, some of them named by the build's own tables, for a connector that moves 13 mm). A piece is copper of
the net that hangs together: tracks and vias, with the pads they touch. It goes when it touches a pad of a changed
part, or would touch another net's pad or copper on the new board; every other piece stays where it is, and the
router stitches the pads that are left without a via. --whole-planes: the old way (a plane net named with --nets
goes whole in any case).

--base <board>: the placed board the route was made on. With it only what the router added is carried over; the old
build's own copper is left to the new placed board. Without it every item the placed board lacks counts as routed:
a via the old build laid at a place the new one gave up comes back. The base also shows what the route took off the
old build (vias and stubs it left unused). Where the new board has such an item at the same place again, it comes
off again when its net keeps its route or kept copper lies across it; without the base it is copper the new board
brings, and a net routed across one is routed again (that board: 36 nets, two pair channels among them, on a
board on which nothing had changed). A net whose route was built on copper of the old build that the new board no
longer has is routed again.

--rigid "J7,U38,U39:-13,0": these parts moved together by (dx, dy) mm and nothing else about them changed (ECO_FAIL
when one of them is missing, turned, changed sides or footprint, or moved another way). A net with all its pads on
them keeps its route, moved by (dx, dy), and so does a plane-net piece that touches only their pads. What then would
touch another net's pad or copper on the new board is routed again instead (a plane piece: left out) and named; kept
copper in the way of what moved gives way. A net with pads on the group and off it is routed again as before.

The clearances are the placed board's: its <name>.kicad_pro beside it (without one KiCad's defaults apply, and the
"rules:" line of the report and the ECO_OK line say so), less KiCad's DRC epsilon, as its DRC tests a gap.

<out without .kicad_pcb>.txt holds the lists that the ECO_OK line shortens, and why each net or piece gave way.
"""
import argparse, os, re, sys

import pcbnew

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbedit  # noqa: E402

TOL = 1e-4  # mm
TOUCH = 2000  # nm: copper of one net nearer than this hangs together
CELL = pcbnew.FromMM(2.0)


def fp_key(fp):
    p = fp.GetPosition()
    return (round(pcbnew.ToMM(p.x), 4), round(pcbnew.ToMM(p.y), 4), round(fp.GetOrientationDegrees(), 2),
            fp.IsFlipped(), fp.GetFPIDAsString())


def item_key(t):
    mm = pcbnew.ToMM
    if t.GetClass() == "PCB_VIA":
        p = t.GetPosition()
        return ("via", t.GetNetname(), round(mm(p.x), 4), round(mm(p.y), 4))
    s, e = t.GetStart(), t.GetEnd()
    a, b = (round(mm(s.x), 4), round(mm(s.y), 4)), (round(mm(e.x), 4), round(mm(e.y), 4))
    return (t.GetClass(), t.GetNetname(), t.GetLayer(), min(a, b), max(a, b))


def moved_key(k, dx, dy):
    """item_key of the same item (dx, dy) mm further"""
    if k[0] == "via":
        return k[:2] + (round(k[2] + dx, 4), round(k[3] + dy, 4))
    a, b = ((round(p[0] + dx, 4), round(p[1] + dy, 4)) for p in k[3:5])
    return k[:3] + (min(a, b), max(a, b))


def read_routes(routes):
    if not routes or not os.path.exists(routes):
        return {}
    import yaml
    with open(routes) as f:
        return yaml.safe_load(f) or {}


def channels(rs):
    """pair member -> every net of its channel (routes.yaml diffpairs, `after` links)"""
    pairs = (rs.get("diffpairs") or {}).get("pairs") or []
    by_p = {p["p"]: p for p in pairs}
    groups = []
    for p in pairs:
        g = {p["p"], p["n"]}
        q = p
        while q.get("after") and q["after"] in by_p:
            q = by_p[q["after"]]
            g |= {q["p"], q["n"]}
        groups.append(g)
    out = {}
    for g in groups:  # join groups that share a pair (a pair is in its downstream channel and its own)
        for n in g:
            out.setdefault(n, set()).update(g)
    return out


def custom_hole_to_hole(dru):
    """(mm for any two holes, mm when a pad is one of them) the board's custom rules (<board>.kicad_dru) ask: the largest
    `(constraint hole_to_hole (min <x>mm))` of the rules whose condition names a 'Pad' counts for pairs with a pad, any
    other rule's for every pair; (0, 0) without the file"""
    both = pad = 0.0
    if dru and os.path.exists(dru):
        with open(dru, encoding="utf-8") as f:
            txt = f.read()
        for r in re.finditer(r'\(rule\s+"[^"]+"(.*?)(?=\(rule\s|\Z)', txt, re.S):
            for c in re.finditer(r"\(constraint\s+hole_to_hole\s+\(min\s+([\d.]+)\s*mm\)", r.group(1)):
                if "'Pad'" in r.group(1):
                    pad = max(pad, float(c.group(1)))
                else:
                    both = max(both, float(c.group(1)))
    return both, pad


class Cu:
    """a track, arc, via or pad (ref: its part) with what the collision tests need"""
    __slots__ = ("obj", "net", "ref", "layers", "box", "sh", "hole", "key", "routed")

    def __init__(self, obj, ref=None):
        self.obj, self.net, self.ref = obj, obj.GetNetname(), ref
        self.layers = list(obj.GetLayerSet().CuStack())
        bb = obj.GetBoundingBox()
        self.box = (bb.GetLeft(), bb.GetTop(), bb.GetRight(), bb.GetBottom())
        self.sh, self.hole, self.key, self.routed = {}, None, None, True
        if ref is None:
            self.key = item_key(obj)
            if obj.GetClass() == "PCB_VIA":
                self.hole = obj.GetEffectiveHoleShape()
        elif obj.GetDrillSize().x > 0:
            self.hole = obj.GetEffectiveHoleShape()

    def shape(self, lay):
        s = self.sh.get(lay)
        if s is None:
            s = self.sh[lay] = self.obj.GetEffectiveShape(lay)
        return s

    def kind(self):
        return "pad" if self.ref is not None else "via" if self.key[0] == "via" else "track"

    def where(self):
        x, y = (self.box[0] + self.box[2]) // 2, (self.box[1] + self.box[3]) // 2
        return f"({pcbnew.ToMM(x):.3f}, {pcbnew.ToMM(y):.3f})"

    def name(self):
        if self.ref is not None:
            return f"pad {self.ref}.{self.obj.GetNumber()} ({self.net or 'no net'})"
        return f"the {self.kind()} of {self.net or 'no net'} at {self.where()}"


def hit(a, b, clr, hclr=0):
    """copper of a and b nearer than clr on a layer both have, or (hclr) copper of one nearer than hclr to the other's
    drilled hole"""
    m = max(clr, hclr)
    if a.box[0] - m > b.box[2] or b.box[0] - m > a.box[2] or a.box[1] - m > b.box[3] or b.box[1] - m > a.box[3]:
        return False
    for lay in a.layers:
        if lay in b.layers and a.shape(lay).Collide(b.shape(lay), clr):
            return True
    if hclr:
        if a.hole is not None and b.layers and a.hole.Collide(b.shape(b.layers[0]), hclr):
            return True
        if b.hole is not None and a.layers and b.hole.Collide(a.shape(a.layers[0]), hclr):
            return True
    return False


def holes_hit(a, b, hh):
    """the drilled holes of a and b (a via's, a pad's) nearer than hh edge to edge - of any nets: the fab's drill
    spacing does not care whose copper it is"""
    return bool(hh) and a.hole is not None and b.hole is not None and a.hole.Collide(b.hole, hh)


class Grid:
    """copper by 2 mm cell, so that a test asks only what lies near"""

    def __init__(self, items=()):
        self.m = {}
        for c in items:
            self.add(c)

    @staticmethod
    def cells(box, pad=0):
        for i in range((box[0] - pad) // CELL, (box[2] + pad) // CELL + 1):
            for j in range((box[1] - pad) // CELL, (box[3] + pad) // CELL + 1):
                yield i, j

    def add(self, c):
        for k in self.cells(c.box):
            self.m.setdefault(k, []).append(c)

    def near(self, c, pad):
        seen = set()
        for k in self.cells(c.box, pad):
            for o in self.m.get(k, ()):
                if id(o) not in seen:
                    seen.add(id(o))
                    yield o


def copy_item(t, board, dx=0, dy=0):
    """a copy of a routed item for `board`, moved by (dx, dy) nm and not added yet; None: the board has no such net"""
    ni = board.FindNet(t.GetNetname())
    if ni is None:
        return None

    def at(p):
        return pcbnew.VECTOR2I(p.x + dx, p.y + dy)
    if t.GetClass() == "PCB_VIA":
        c = pcbnew.PCB_VIA(board)
        c.SetPosition(at(t.GetPosition()))
        c.SetViaType(t.GetViaType())
        all_l = getattr(pcbnew.PADSTACK, "ALL_LAYERS", pcbnew.F_Cu)  # no per-via assert (1-arg form)
        c.SetWidth(all_l, t.GetWidth(all_l))
        c.SetDrill(t.GetDrillValue())
        c.SetLayerPair(t.TopLayer(), t.BottomLayer())
    elif t.GetClass() == "PCB_ARC":
        c = pcbnew.PCB_ARC(board)
        c.SetStart(at(t.GetStart())); c.SetMid(at(t.GetMid())); c.SetEnd(at(t.GetEnd()))
        c.SetWidth(t.GetWidth()); c.SetLayer(t.GetLayer())
    else:
        c = pcbnew.PCB_TRACK(board)
        c.SetStart(at(t.GetStart())); c.SetEnd(at(t.GetEnd()))
        c.SetWidth(t.GetWidth()); c.SetLayer(t.GetLayer())
    c.SetNet(ni)
    return c


def pieces(items, pads):
    """one net's copper in the pieces that hang together: [(its tracks and vias, the parts whose pads they touch)]"""
    nodes = list(items) + list(pads)
    up = list(range(len(nodes)))

    def find(i):
        while up[i] != i:
            up[i] = up[up[i]]
            i = up[i]
        return i
    idx = {id(c): i for i, c in enumerate(nodes)}
    g = Grid(nodes)
    for i in range(len(items)):  # track / via against track / via / pad; two pads alone are no piece
        for o in g.near(nodes[i], TOUCH):
            j = idx[id(o)]
            if (j > i or j >= len(items)) and find(i) != find(j) and hit(nodes[i], o, TOUCH):
                up[find(i)] = find(j)
    out = {}
    for i, c in enumerate(nodes):
        its, refs = out.setdefault(find(i), ([], set()))
        if c.ref is None:
            its.append(c)
        else:
            refs.add(c.ref)
    return [p for p in out.values() if p[0]]


class Unit:
    """routed copper that goes one way together: a net, or one piece of a plane net"""

    def __init__(self, net, its, g=None, piece=False):
        self.net, self.its, self.g, self.piece, self.why, self.copies, self.over = net, its, g, piece, None, [], {}


def fail(msg):
    print(f"ECO_FAIL {msg}")
    sys.exit(1)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("routed"); ap.add_argument("placed"); ap.add_argument("out")
    ap.add_argument("--nets", nargs="*", default=[], help="nets routed again in any case")
    ap.add_argument("--routes", help="routes.yaml (pair channels, planes; default: the board's run/routes.yaml)")
    ap.add_argument("--base", help="the placed board the route was made on: only what the router added is carried over")
    ap.add_argument("--rigid", nargs="*", default=[], metavar="REF,REF,..:dx,dy",
                    help="parts that moved together by (dx, dy) mm: a net wholly on them keeps its route, moved")
    ap.add_argument("--whole-planes", action="store_true", help="a plane net with a pad on a changed part goes whole")
    ap.add_argument("--clearance", type=float, help="mm (default: the placed board's minimum clearance)")
    a = ap.parse_args(argv)
    b0, b1 = pcbnew.LoadBoard(a.routed), pcbnew.LoadBoard(a.placed)
    base = {item_key(t) for t in pcbnew.LoadBoard(a.base).GetTracks()} if a.base else None
    fp0 = {f.GetReference(): f for f in b0.Footprints()}
    fp1 = {f.GetReference(): f for f in b1.Footprints()}
    changed = sorted(r for r in set(fp0) | set(fp1) if r not in fp0 or r not in fp1 or fp_key(fp0[r]) != fp_key(fp1[r]))
    chg = set(changed)
    groups, rigid_of = [], {}  # (dx, dy in nm, "dx,dy", (dx, dy) in mm), part -> its group
    for spec in a.rigid:
        try:
            refs, by = spec.rsplit(":", 1)
            dx, dy = (float(v) for v in by.split(","))
        except ValueError:
            fail(f"--rigid {spec}: REF,REF,..:dx,dy is the form")
        for r in [r for r in refs.split(",") if r]:
            if r in rigid_of:
                fail(f"--rigid: {r} is named twice")
            if r not in fp0 or r not in fp1:
                fail(f"--rigid: {r} is not on both boards")
            k0, k1 = fp_key(fp0[r]), fp_key(fp1[r])
            if k0[2:] != k1[2:] or abs(k1[0] - k0[0] - dx) > 2e-3 or abs(k1[1] - k0[1] - dy) > 2e-3:
                fail(f"--rigid: {r} went from {k0} to {k1}, not by ({dx:g}, {dy:g}) mm alone")
            rigid_of[r] = len(groups)
        groups.append((pcbnew.FromMM(dx), pcbnew.FromMM(dy), by, (dx, dy)))
    routes = a.routes
    if not routes:  # project/<board> or run/state/<board>
        d = os.path.dirname(os.path.abspath(a.placed))
        for top in (os.path.dirname(d), os.path.dirname(os.path.dirname(d))):
            if os.path.exists(os.path.join(top, "run", "routes.yaml")):
                routes = os.path.join(top, "run", "routes.yaml")
                break
    rs = read_routes(routes)
    ch = channels(rs)
    planes = set() if a.whole_planes else set(rs.get("planes") or []) - set(a.nets)
    ds = b1.GetDesignSettings()
    clr = pcbnew.FromMM(a.clearance) if a.clearance is not None else ds.m_MinClearance
    hclr = ds.m_HoleClearance
    both, with_pad = custom_hole_to_hole(os.path.splitext(os.path.abspath(a.placed))[0] + ".kicad_dru")
    hh_via = max(ds.m_HoleToHoleMin, pcbnew.FromMM(both))      # two vias
    hh_pad = max(hh_via, pcbnew.FromMM(with_pad))              # a pad's hole and any other
    pro = os.path.splitext(os.path.abspath(a.placed))[0] + ".kicad_pro"
    src = (f"the placed board's {os.path.basename(pro)}" if os.path.exists(pro) else
           f"KiCad's defaults (no {os.path.basename(pro)} beside the placed board)")
    rules = (f"clearance {pcbnew.ToMM(clr):g} mm" + (" (--clearance)" if a.clearance is not None else "")
             + f", hole clearance {pcbnew.ToMM(hclr):g} mm, hole to hole {pcbnew.ToMM(hh_via):g} mm "
             f"({pcbnew.ToMM(hh_pad):g} mm with a pad), {src}")
    # a gap is short only by more than KiCad's DRC epsilon, as in its DRC. A router writes mm and the board holds nm:
    # a via at y 155.149999 was 1 nm nearer to a track than the hole clearance, and what had moved together "touched"
    eps = ds.GetDRCEpsilon()
    clr, hclr, hh_via, hh_pad = (max(0, v - eps) for v in (clr, hclr, hh_via, hh_pad))
    reach = max(clr, hclr, hh_pad)
    pads0 = [Cu(p, f.GetReference()) for f in b0.Footprints() for p in f.Pads()]
    pads1 = [Cu(p, f.GetReference()) for f in b1.Footprints() for p in f.Pads()]
    on = {}  # net -> the parts it has a pad on, on either board
    for p in pads0 + pads1:
        if p.net:
            on.setdefault(p.net, set()).add(p.ref)
    # which way each net with a pad on a changed part goes: again, or along with its group
    nets, carry = set(a.nets), {}
    for n in {p.net for p in pads0 + pads1 if p.net and p.ref in chg} - planes:
        gi = {rigid_of.get(r) for r in on[n]}
        if n not in nets and len(gi) == 1 and None not in gi:
            carry[n] = gi.pop()
        else:
            nets.add(n)
    notes = []

    def spread():  # a channel goes one way: all its nets moved with one group, all kept, or all routed again
        more = True
        while more:
            more = False
            for n in list(nets) + list(carry):
                way = {"again" if m in nets else ("move", carry[m]) if m in carry else "keep" for m in ch.get(n, ())}
                if len(way) > 1:
                    for m in ch[n]:
                        carry.pop(m, None)
                        if m not in nets:
                            nets.add(m)
                            notes.append(f"{m}: routed again with its channel ({n})")
                            more = True
    spread()
    nets.discard("")
    # the routed board's copper, net by net; plane nets piece by piece
    fix1 = [Cu(t) for t in b1.GetTracks()]
    fixed = {id(c) for c in fix1}
    have = {c.key for c in fix1}
    by_net, keys0 = {}, set()
    for t in b0.GetTracks():
        c = Cu(t)
        c.routed = base is None or c.key not in base
        keys0.add(c.key)
        by_net.setdefault(c.net, []).append(c)
    gone = base - keys0 if base is not None else set()  # the old build's copper that the route took off

    def shift_of(n):  # mm: the way a net goes with its group
        return groups[carry[n]][3] if n in carry else (0.0, 0.0)

    def gives_up(n, why):
        carry.pop(n, None)
        nets.add(n)
        notes.append(f"{n}: routed again: {why}")
    if base is not None:  # a route built on copper of the old build that the new board no longer has
        for n, its in sorted(by_net.items()):
            if n in planes or n in nets:
                continue
            lost = [c for c in its if not c.routed and moved_key(c.key, *shift_of(n)) not in have]
            if lost:
                gives_up(n, f"the new board lacks {len(lost)} items of the old build on it (the {lost[0].kind()} at "
                            f"{lost[0].where()} ..)")
        spread()
    pads_of = {}
    for p in pads0:
        if p.net in planes:
            pads_of.setdefault(p.net, []).append(p)
    units, stat = [], {}
    for n, its in sorted(by_net.items()):
        if n not in planes:
            if n not in nets:
                g = carry.get(n)
                r = [c for c in its if c.routed and (g is not None or c.key not in have)]
                if r:
                    units.append(Unit(n, r, g))
            continue
        st = stat[n] = {"items": 0, "kept": 0, "moved": 0, "pieces": 0, "changed": 0, "way": 0}
        for its_p, refs in pieces(its, pads_of.get(n, [])):
            gi = {rigid_of.get(r) for r in refs & chg}
            g = gi.pop() if len(gi) == 1 and None not in gi and all(r in rigid_of for r in refs) else None
            r = [c for c in its_p if c.routed and (g is not None or c.key not in have)]
            if not r:
                continue
            st["items"] += len(r)
            st["pieces"] += 1
            u = Unit(n, r, g, True)
            if refs & chg and g is None:
                u.why = "at a changed part"
                st["changed"] += 1
                notes.append(f"{n}: the piece at {r[0].where()} ({len(r)} items) is left out: it touches a pad of "
                             f"{sorted(refs & chg)[:4]}")
            units.append(u)
    # what the new board has: its pads and its own copper; what is new there for copper that stays in place
    edge = b1.GetBoardEdgesBoundingBox()
    ebox = (edge.GetLeft(), edge.GetTop(), edge.GetRight(), edge.GetBottom()) if edge.GetWidth() > 0 else None
    g_all = Grid(pads1 + fix1)
    g_new = Grid([p for p in pads1 if p.ref in chg] + [c for c in fix1 if c.key not in keys0])

    def taken_off(o):  # copper of the new board at the very place where the old route took it off the old one
        return bool(gone) and id(o) in fixed and moved_key(o.key, *(-v for v in shift_of(o.net))) in gone

    def blocked(u, c, grids):
        if ebox and (c.box[0] < ebox[0] or c.box[1] < ebox[1] or c.box[2] > ebox[2] or c.box[3] > ebox[3]):
            return "the outside of the board"
        for g in grids:
            for o in g.near(c, reach):
                hh = hh_pad if o.ref is not None else hh_via      # c is a track or a via, never a pad
                holes = holes_hit(c, o, hh)
                if (o.net != c.net and hit(c, o, clr, hclr)) or holes:
                    if not taken_off(o):
                        return o.name() + (f" (hole to hole under {pcbnew.ToMM(hh + eps):g} mm)" if holes else "")
                    u.over[id(o)] = o
        return None

    def stays(u):
        return not u.why and (u.piece or (u.net not in nets and carry.get(u.net) == u.g))

    def gives_way(u, why):
        u.why = why
        if u.piece:
            stat[u.net]["way"] += 1
            notes.append(f"{u.net}: the piece at {u.its[0].where()} ({len(u.its)} items) is left out: {why}")
        else:
            gives_up(u.net, why)
    # 1. what moves with its parts must clear everything the new board has (and what moved before it)
    g_moved = Grid()
    for u in units:
        if u.g is None or not stays(u):
            continue
        dx, dy, by, _ = groups[u.g]
        for c in u.its:
            n = copy_item(c.obj, b1, dx, dy)
            if n is None:
                continue
            k = Cu(n)
            if k.key in have:
                continue
            why = blocked(u, k, (g_all, g_moved))
            if why:
                gives_way(u, f"moved by ({by}) its {k.kind()} at {k.where()} would touch {why}")
                break
            u.copies.append(k)
        if not u.why:
            for k in u.copies:
                g_moved.add(k)
    spread()
    g_moved = Grid(k for u in units if u.g is not None and stays(u) for k in u.copies)
    # 2. what stays in place must clear the changed parts' pads, the new board's new copper and what moved
    for u in units:
        if u.g is not None or not stays(u):
            continue
        for c in u.its:
            why = blocked(u, c, (g_new, g_moved))
            if why:
                gives_way(u, f"its {c.kind()} at {c.where()} would touch {why}")
                break
    spread()
    # what the old route took off comes off again: of a net that keeps its route, and where kept copper lies across it
    off = {id(c): c for c in fix1 if c.net not in planes and c.net not in nets and taken_off(c)}
    kept = moved = 0
    for u in units:
        if not stays(u):
            continue
        off.update(u.over)
        if u.g is not None:
            for k in u.copies:
                b1.Add(k.obj)
            moved += len(u.copies)
            if u.piece:
                stat[u.net]["moved"] += len(u.copies)
        else:
            for c in u.its:
                n = copy_item(c.obj, b1)
                if n is not None:
                    b1.Add(n)
                    kept += 1
                    if u.piece:
                        stat[u.net]["kept"] += 1
    pcbnew.SaveBoard(a.out, b1)
    if off:  # on the text: pcbnew's Remove() is not safe (pcbedit.py)
        uu = {c.obj.m_Uuid.AsString() for c in off.values()}
        with open(a.out) as f:
            txt, n = pcbedit.strip(f.read(), lambda node: any(u in uu for u in re.findall(r'\(uuid "([^"]+)"\)', node)))
        if n != len(uu):
            fail(f"{n} of the {len(uu)} items to take off again were found in {a.out}")
        with open(a.out, "w") as f:
            f.write(txt)
    went = sorted(n for n in carry if n not in nets)
    pl = "; ".join(f"{n} {s['kept'] + s['moved']} of {s['items']} items kept"
                   + (f" ({s['moved']} moved)" if s["moved"] else "")
                   + f", {s['changed']} of {s['pieces']} pieces at changed parts"
                   + (f", {s['way']} in the way" if s["way"] else "") for n, s in sorted(stat.items()))
    line = (f"ECO_OK {len(changed)} parts changed {changed[:12]}, {len(nets)} nets to route again {sorted(nets)[:20]}, "
            f"{kept} routed items kept"
            + (f", {moved} moved with their parts ({len(went)} nets {went[:12]})" if groups else "")
            + (f", {len(off)} of the build's items off again as the route had them" if base is not None else "")
            + (f", planes by piece: {pl}" if stat else "")
            + ("" if os.path.exists(pro) else f", rules: {src}")
            + f" -> {a.out}")
    with open(os.path.splitext(a.out)[0] + ".txt", "w") as f:
        f.write(f"parts changed ({len(changed)}): {' '.join(changed)}\n")
        for i, g in enumerate(groups):
            f.write(f"moved by ({g[2]}): {' '.join(sorted(r for r, gi in rigid_of.items() if gi == i))}\n")
        f.write(f"nets to route again ({len(nets)}): {' '.join(sorted(nets))}\n")
        f.write(f"nets moved with their parts ({len(went)}): {' '.join(went)}\n")
        f.write(f"planes by piece: {pl or '-'}\n")
        f.write(f"rules: {rules}\n")
        for c in sorted(off.values(), key=lambda c: (c.net, c.box)):
            f.write(f"off again as the route had it: {c.name()}\n")
        for n in notes:
            f.write(n + "\n")
        f.write(line + "\n")
    print(line)
    return 0

if __name__ == "__main__":
    sys.exit(main())
