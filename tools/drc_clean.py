#!/usr/bin/env python3
"""Clean what KiCad's DRC flags as dangling on a routed board: tracks are pulled back to their last contact or dropped
(pcbr_apply's trim, now on every flagged net incl. the plane nets, with the zones filled), vias that join nothing and
sub-20-um track slivers are dropped. Deletions go by UUID on the file text (pcbnew's Remove() breaks the bindings).

  $KPY tools/drc_clean.py <board.kicad_pcb> <drc.json> [--protect FILE]   -> DRCCLEAN_OK <n> changes
  $KPY tools/drc_clean.py --worse <drc before.json> <drc after.json>      -> nets with more unconnected items
KiCad has the last word: the flow re-checks after every round and reverts it if a net lost connections (those nets
go into --protect and are left alone).
"""
import json, math, os, re, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbnew  # noqa: E402
import pcbedit  # noqa: E402
from pcbr_apply import trim_dangling  # noqa: E402


def unconnected(d):
    out = {}
    for v in d.get("unconnected_items", []):
        m = re.search(r"\[([^\]]*)\]", v["items"][0].get("description", ""))
        if m:
            out[m.group(1)] = out.get(m.group(1), 0) + 1
    return out


def main():
    if sys.argv[1] == "--worse":
        a, b = unconnected(json.load(open(sys.argv[2]))), unconnected(json.load(open(sys.argv[3])))
        for n in sorted(b):
            if b[n] > a.get(n, 0):
                print(n)
        return
    path, drc = sys.argv[1], sys.argv[2]
    protect = set()
    if "--protect" in sys.argv:
        pf = sys.argv[sys.argv.index("--protect") + 1]
        if os.path.exists(pf):
            protect = {x.strip() for x in open(pf) if x.strip()}
    d = json.load(open(drc))
    drop, nets = set(), set()
    for v in d.get("violations", []):
        for it in v.get("items", []):
            desc = it.get("description", "")
            net = re.search(r"\[([^\]]*)\]", desc)
            if net and net.group(1) in protect:
                continue
            if v["type"] == "via_dangling":
                drop.add(it["uuid"])
            elif v["type"] == "track_dangling":
                ln = re.search(r"length ([0-9.]+) mm", desc)
                if ln and float(ln.group(1)) < 0.02:
                    drop.add(it["uuid"])
                elif net:
                    nets.add(net.group(1))
            if v["type"] == "via_dangling" and net:
                nets.add(net.group(1))  # what led to the dropped via dangles next
    if drop:  # a via joining tracks only on its own copper: the track ends get bridged to its centre first
        b0 = pcbnew.LoadBoard(path)
        nb = bridge_vias(b0, drop)
        if nb:
            pcbnew.SaveBoard(path, b0)
    strip = lambda uu: pcbedit.strip(open(path).read(), lambda node: any(u in uu for u in re.findall(r'\(uuid "([^"]+)"\)', node)))  # noqa: E731
    if drop:  # the dangling vias and slivers first, so the trim sees the board without them
        txt, _ = strip(drop)
        open(path, "w").write(txt)
    b = pcbnew.LoadBoard(path)
    flagged = {it["uuid"] for v in d.get("violations", []) if v["type"] == "track_dangling" for it in v.get("items", [])
               if not any(f"[{n}]" in it.get("description", "") for n in protect)}
    dups, tees = repair_flagged(b, flagged)
    before = {t.m_Uuid.AsString(): (t.GetStart(), t.GetEnd()) for t in b.GetTracks()}
    dead = trim_dangling(b, nets) + dups
    moved = sum(1 for t in b.GetTracks() if t.m_Uuid.AsString() in before and (t.GetStart(), t.GetEnd()) != before[t.m_Uuid.AsString()])
    pcbnew.SaveBoard(path, b)
    want = drop | set(dead)
    if dead:
        txt, _ = strip(set(dead))
        open(path, "w").write(txt)
    print(f"DRCCLEAN_OK {moved + len(want) + tees} changes: {tees} T-junctions made end-to-end, {moved} tracks shortened, {len(want)} items dropped "
          f"({len(drop)} dangling vias / slivers, {len(dead)} dead stubs) on {len(nets)} nets")


def bridge_vias(b, uuids):
    """for each of these vias: every track ending inside its copper (not at its centre) gets a segment from that end to
    the centre on its layer - the tracks stay joined once the via goes"""
    n = 0
    vias = [v for v in b.GetTracks() if v.GetClass() == "PCB_VIA" and v.m_Uuid.AsString() in uuids]
    for v in vias:
        c = v.GetPosition()
        r = v.GetWidth(pcbnew.F_Cu) // 2 if hasattr(v, "GetWidth") else 0
        try:
            r = v.GetWidth(pcbnew.F_Cu) // 2
        except TypeError:
            r = v.GetWidth() // 2
        for t in list(b.GetTracks()):
            if t.GetClass() != "PCB_TRACK" or t.GetNetname() != v.GetNetname():
                continue
            for e in (t.GetStart(), t.GetEnd()):
                d = math.hypot(e.x - c.x, e.y - c.y)
                if 0 < d <= r:
                    s_ = pcbnew.PCB_TRACK(b)
                    s_.SetStart(e); s_.SetEnd(c); s_.SetWidth(t.GetWidth()); s_.SetLayer(t.GetLayer()); s_.SetNet(t.GetNet())
                    b.Add(s_)
                    n += 1
    return n


def repair_flagged(b, flagged):
    """what the flagged (dangling) tracks get before the dead-stub trim: tees made end-to-end, then the ones that are
    redundant returned for deletion. A track fix_tees just joined is no longer dangling and stays out of the second
    step. Seen on a wide strip that a block lays beside a pad: its end was moved onto the pin's trace and the strip was
    then deleted as 'redundant' - redundant() kept the track in its 'without' set (identity test on SWIG objects), so
    every flagged track passed; and a short router piece at the strip's other end only overlapped a pad's edge, joined
    nothing for KiCad, the net lost a connection, the flow reverted the whole round and left the net alone (the strip
    stayed as a track_dangling warning). Returns (UUIDs to delete, tees fixed)"""
    dups, tees, fixed = fix_tees(b, flagged)
    dups += redundant(b, flagged - set(dups) - fixed)
    return dups, tees


def redundant(b, flagged):
    """flagged tracks whose removal leaves the net's pads as connected as before (contacts as KiCad makes them, see
    comps: track ends in copper, vias, pads, filled zones): what KiCad calls dangling although both ends touch copper
    (pieces left round a dropped via, duplicates) - returned for deletion"""
    out = []
    byid = {t.m_Uuid.AsString(): t for t in b.GetTracks()}
    gone = set()
    for u in sorted(flagged):
        t = byid.get(u)
        if t is None or t.GetClass() != "PCB_TRACK":
            continue
        net = t.GetNetname()
        tracks = [o for o in b.GetTracks() if o.GetNetname() == net and o.m_Uuid.AsString() not in gone]
        pads = [p for fp in b.Footprints() for p in fp.Pads() if p.GetNetname() == net]
        zones = [z for z in b.Zones() if z.GetNetname() == net and not z.GetIsRuleArea()]
        # by UUID: GetTracks() hands out a new Python object per call, so `o is not t` kept t in the 'without' set and
        # every flagged track counted as redundant
        if comps(tracks, pads, zones) == comps([o for o in tracks if o.m_Uuid.AsString() != u], pads, zones):
            out.append(u)
            gone.add(u)
    return out


def comps(tracks, pads, zones):
    """number of groups the pads fall into through the copper, joined the way KiCad's connectivity joins it: a track
    to what one of its ends lies in (pad, via, filled zone, another track's copper) and a via to the track its centre
    lies on - not by copper that merely overlaps (a track's body over a pad's edge joins nothing); pads, vias and zones
    to each other where their copper meets"""
    items = list(tracks) + list(pads) + list(zones)
    par = list(range(len(items)))

    def find(a):
        while par[a] != a:
            par[a] = par[par[a]]
            a = par[a]
        return a
    lays = [pcbnew.F_Cu] + [getattr(pcbnew, f"In{i}_Cu") for i in range(1, 31)] + [pcbnew.B_Cu]

    def layers(it):
        if isinstance(it, pcbnew.ZONE):
            return [l for l in lays if it.IsOnLayer(l)]
        if it.GetClass() == "PCB_VIA" or isinstance(it, pcbnew.PAD):
            return [l for l in lays if it.IsOnLayer(l)]
        return [it.GetLayer()]
    item_layers = [layers(it) for it in items]
    shapes = {}
    for i, it in enumerate(items):
        for l in item_layers[i]:
            if isinstance(it, pcbnew.ZONE):
                if it.HasFilledPolysForLayer(l):
                    shapes[(i, l)] = it.GetFilledPolysList(l)
            else:
                shapes[(i, l)] = it.GetEffectiveShape(l)

    # Bounding boxes in nm for fast O(1) rejection before SWIG Collide()
    bboxes = []
    for it in items:
        bb = it.GetBoundingBox()
        bboxes.append((bb.GetLeft(), bb.GetTop(), bb.GetRight(), bb.GetBottom()))

    def anch_of(it):  # the points KiCad joins an item at: a track's ends, a via's centre (pads and zones: none)
        if it.GetClass() in ("PCB_TRACK", "PCB_ARC"):
            return [pcbnew.SHAPE_CIRCLE(it.GetStart(), 1), pcbnew.SHAPE_CIRCLE(it.GetEnd(), 1)]
        if it.GetClass() == "PCB_VIA":
            return [pcbnew.SHAPE_CIRCLE(it.GetPosition(), 1)]
        return None
    anch = [anch_of(it) for it in items]
    is_tracky = [it.GetClass() in ("PCB_TRACK", "PCB_ARC") for it in items]
    is_zone = [isinstance(it, pcbnew.ZONE) for it in items]

    def meets(shape, probe):
        return shape.Collide(probe, 0)

    def check_pair(i, j):
        if find(i) == find(j):
            return
        bi, bj = bboxes[i], bboxes[j]
        if bi[2] < bj[0] or bj[2] < bi[0] or bi[3] < bj[1] or bj[3] < bi[1]:
            return
        for l in item_layers[i]:
            a = shapes.get((i, l))
            c = shapes.get((j, l))
            if a is None or c is None:
                continue
            if is_zone[i] and is_zone[j]:
                continue
            if (is_tracky[i] or is_tracky[j]) and (anch[i] or anch[j]):
                hit = any(meets(c, p) for p in (anch[i] or ())) or any(meets(a, p) for p in (anch[j] or ()))
            else:
                if is_zone[i]:
                    hit = a.Collide(c, 0)
                elif is_zone[j]:
                    hit = c.Collide(a, 0)
                else:
                    hit = a.Collide(c, 0)
            if hit:
                ri, rj = find(i), find(j)
                if ri != rj:
                    par[ri] = rj
                return

    # Union against zones first: collapses large plane nets (e.g. GND) in O(N * Z) so find(i)==find(j) skips 99%+ of pairs
    zone_ids = [i for i in range(len(items)) if is_zone[i]]
    non_zone_ids = [i for i in range(len(items)) if not is_zone[i]]
    for z in zone_ids:
        for i in non_zone_ids:
            check_pair(i, z)
    for idx_a, i in enumerate(non_zone_ids):
        for j in non_zone_ids[idx_a + 1:]:
            check_pair(i, j)
    k0 = len(tracks)
    return len({find(k0 + q) for q in range(len(pads))})


def fix_tees(b, flagged):
    """flagged tracks whose end sits on the side of another track of the net (a T KiCad does not count as joined):
    that track is split at the point, the end moved onto it; a flagged track lying exactly on another is a duplicate
    (returned for deletion). Returns (duplicates, tees made, UUIDs of the flagged tracks whose end was moved)"""
    tr = [t for t in b.GetTracks() if t.GetClass() == "PCB_TRACK"]
    by = {}
    for t in tr:
        by.setdefault((t.GetNetname(), t.GetLayer()), []).append(t)
    dups, n, fixed = [], 0, set()
    for t in tr:
        if t.m_Uuid.AsString() not in flagged:
            continue
        group = by[(t.GetNetname(), t.GetLayer())]
        ends = {(t.GetStart().x, t.GetStart().y), (t.GetEnd().x, t.GetEnd().y)}
        if any(o is not t and {(o.GetStart().x, o.GetStart().y), (o.GetEnd().x, o.GetEnd().y)} == ends for o in group):
            dups.append(t.m_Uuid.AsString())
            continue
        for ei in (0, 1):
            e = t.GetStart() if ei == 0 else t.GetEnd()
            for o in list(group):
                if o is t:
                    continue
                a, c = o.GetStart(), o.GetEnd()
                if (e.x, e.y) in ((a.x, a.y), (c.x, c.y)):
                    continue
                L2 = float((c.x - a.x) ** 2 + (c.y - a.y) ** 2)
                if L2 == 0:
                    continue
                u = ((e.x - a.x) * (c.x - a.x) + (e.y - a.y) * (c.y - a.y)) / L2
                if not 0.0 < u < 1.0:
                    continue
                q = pcbnew.VECTOR2I(int(round(a.x + u * (c.x - a.x))), int(round(a.y + u * (c.y - a.y))))
                if math.hypot(q.x - e.x, q.y - e.y) > o.GetWidth() / 2:
                    continue
                rest = pcbnew.PCB_TRACK(b)
                rest.SetStart(q); rest.SetEnd(c); rest.SetWidth(o.GetWidth()); rest.SetLayer(o.GetLayer()); rest.SetNet(o.GetNet())
                b.Add(rest)
                group.append(rest)
                o.SetEnd(q)
                if ei == 0:
                    t.SetStart(q)
                else:
                    t.SetEnd(q)
                n += 1
                fixed.add(t.m_Uuid.AsString())
                break
    return dups, n, fixed


if __name__ == "__main__":
    main()
