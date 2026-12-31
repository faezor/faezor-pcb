#!/usr/bin/env python3
"""Layout blocks: lay out a functional group by hand, from a description - its parts at exact places around an anchor
part and the group's own copper - so the router only joins what leaves the group.

  (in the board's run/build_pcb.py, KiCad's python)
      import layoutblock
      lb = layoutblock.Blocks(WS)                    # run/layout_blocks.yaml
      exact, loose = lb.place(fps)                   # after the anchors are placed; before every other part
      ...                                            # mark `exact` placed, give `loose` to the build's own search,
      ...                                            # keep other parts off lb.via_points()
      lb.copper(board, nets)                         # the blocks' tracks and vias
      dru += lb.dru(fps)                             # KiCad rule: the blocks' own courtyard overlaps are intended
  $KPY tools/layoutblock.py pins    boards/<b> U7    the anchor's pads relative to its centre (to write a block)
  $KPY tools/layoutblock.py check   boards/<b>       every block part on its target, its tracks there (LAYOUTBLOCK_OK)
  $KPY tools/layoutblock.py waivers boards/<b>       the blocks' courtyard overlaps into erc.yaml's waive list

When to use it: a group the router cannot be trusted with - a switching regulator's power stage (hot loops, switch
nodes, gate drive, bootstrap caps around a fine-pitch IC), a crystal, an RF match - where the datasheet's layout
example says where each part goes. tools/blockplace.py moves groups that are already laid out (a reference board, the
previous revision); this tool creates them.

run/layout_blocks.yaml:

  blocks:
    - name: target-supply
      anchor: U7                 # the part the block is built around; the build places it first
      coords: board              # "board": the numbers below are board mm with the anchor where the build put it
                                 # (default "anchor": mm relative to the anchor's centre); either way, seen from the top
      side: B                    # the block's side (default: the anchor's)
      parts:                     # ref -> {net: [x, y]} where that net's pad goes; the rotation is solved
        Q1: {BB_DR1H: [47.44, 12.55], BB_SW1: [47.44, 14.45], VBUS_SW: [45.56, 13.5]}
        C42: {BB_SW1: [50.72, 14.3], BB_BOOT1: [51.68, 14.3]}
      loose: [C47]               # near their target only (the build's own search); no block copper to them
      tracks:                    # layer S = the block's side, O = the other outer side, or a KiCad name (In3.Cu)
        - {net: BB_SW1, width: 0.25, path: ["U7:23", [51.45, 13.6], C42]}
        - {net: BB_DR1L, width: 0.25, path: ["U7:1@50.46,12.94", V_DL]}
        - {net: BB_DR1L, width: 0.25, layer: In3.Cu, path: [V_DL, V_DLQ]}
      vias: {V_DL: {net: BB_DR1L, at: [49.3, 13.4]}, V_DLQ: {net: BB_DR1L, at: [44.8, 18.9]}}
      plane_vias: {GND: [[44.5, 16.34], [42.3, 16.65]]}
    - name: aux-supply
      copy: target-supply        # the same block around another anchor
      anchor: U18
      refs: {U7: U18, Q1: Q5, C42: C82}
      nets: {"BB_*": "AX_*", VTS_OUT: AUX_BB}
      transform: auto            # auto (from the anchors' pads) | {mirror: x|none, rotate: 0|90|180|270}
      parts: {C95: {VBUS_SW: [1.9, 36.4], GND: [1.9, 38.3]}}   # replaces a part's targets (in this block's coords)
      vias: {V_DLQ: [2.5, 31.0]}  # moves a via
      loose: [C87]
      drop: [R35]                # source parts this copy does not have
      drop_tracks: [[GND, C80, C95]]                           # tracks by net and the parts on their path
      plane_vias: {}             # replaces the source's

Track points: "REF" (that part's pad on the track's net), "REF:PIN" or "REF:PIN@x,y" (the pin's pad nearest x, y),
[x, y], or a via's name. A track to a part that is not at its exact place is left out (the router joins it).
A copy's points, pads and vias go through the transform that turns the source anchor's pads onto the copy's: `auto`
finds it (mirror and rotation), or fails when no such transform exists.
On the bottom side a footprint is mirrored: a SOT-23 with its gate above its source on the top is below it on the
bottom; a part whose pads cannot all land is reported (LAYOUTBLOCK_WARN, how far off) and placed loose.
"""
import fnmatch, math, os, re, sys

import yaml

try:
    import pcbnew
except ImportError:  # the yaml side (load, transforms) works without KiCad
    pcbnew = None

CONFIG = "run/layout_blocks.yaml"
TOL = 0.05   # mm: a pad on its target
WHY = "layout block"   # marks the waivers the tool writes into erc.yaml


def mm(v):
    return pcbnew.ToMM(v)


def MM(v):
    return pcbnew.FromMM(v)


def xform(mirror, rotate):
    """(x, y) relative -> (x', y'): mirror about the y axis ("x": x -> -x), then turn (y down, degrees as KiCad)"""
    a = math.radians(rotate)
    c, s = round(math.cos(a)), round(math.sin(a))

    def f(p):
        x, y = (-p[0] if mirror == "x" else p[0]), p[1]
        return (x * c + y * s, -x * s + y * c)
    return f


TRANSFORMS = [(m, r) for m in ("none", "x") for r in (0, 90, 180, 270)]


def map_net(nets, n):
    if n in nets:
        return nets[n]
    for k, v in nets.items():
        if "*" in k and fnmatch.fnmatchcase(n, k):
            pre, suf = k.split("*", 1)
            return v.replace("*", n[len(pre):len(n) - len(suf)] if suf else n[len(pre):], 1)
    return n


def put(fp, x, y, rot, side):
    """fp at (x, y) mm, turned rot degrees, on side F / B"""
    if (side == "B") != (fp.GetLayer() == pcbnew.B_Cu):
        fp.Flip(fp.GetPosition(), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
    fp.SetOrientationDegrees(rot)
    fp.SetPosition(pcbnew.VECTOR2I(MM(x), MM(y)))


def solve(fp, side, targets):
    """position and rotation that put fp's pads on targets {net: (x, y)} -> (x, y, rot, worst miss mm)"""
    best = None
    for rot in (0, 90, 180, 270):
        put(fp, 0.0, 0.0, rot, side)
        offs = {}
        for p in fp.Pads():
            n = p.GetNetname()
            if n in targets and n not in offs:
                offs[n] = (mm(p.GetPosition().x), mm(p.GetPosition().y))
        missing = set(targets) - set(offs)
        if missing:
            raise ValueError(f"{fp.GetReference()} has no pad on {', '.join(sorted(missing))}")
        cx = sum(targets[k][0] - o[0] for k, o in offs.items()) / len(offs)
        cy = sum(targets[k][1] - o[1] for k, o in offs.items()) / len(offs)
        err = max(math.hypot(cx + o[0] - targets[k][0], cy + o[1] - targets[k][1]) for k, o in offs.items())
        if best is None or err < best[3] - 1e-9:
            best = (cx, cy, rot, err)
    return best


def pad_xy(p):
    return (mm(p.GetPosition().x), mm(p.GetPosition().y))


def centre(fp):
    return (mm(fp.GetPosition().x), mm(fp.GetPosition().y))


class Block:
    """one block, resolved to board mm around its anchor as placed"""

    def __init__(self, d):
        self.d = d
        self.name = d["name"]
        self.anchor = d["anchor"]


class Blocks:
    def __init__(self, ws, cfg=None):
        self.ws = ws
        if cfg is None:
            path = os.path.join(ws, CONFIG)
            cfg = yaml.safe_load(open(path)) if os.path.exists(path) else {}
        self.raw = (cfg or {}).get("blocks") or []
        names = [b["name"] for b in self.raw]
        dup = {n for n in names if names.count(n) > 1}
        if dup:
            raise ValueError(f"layout blocks named twice: {', '.join(sorted(dup))}")
        self.blocks = []        # resolved: dicts with board-mm geometry (after place())
        self.exact = {}

    # ---------------------------------------------------------------- resolve: every block in board mm
    def _src(self, name):
        for b in self.raw:
            if b["name"] == name:
                return b
        raise ValueError(f"layout block {name!r}: no such block to copy")

    def _base(self, b, fps):
        """a block of its own: its points in board mm"""
        ax, ay = centre(fps[b["anchor"]])
        board = b.get("coords", "anchor") == "board"
        P = (lambda p: (float(p[0]), float(p[1]))) if board else (lambda p: (ax + float(p[0]), ay + float(p[1])))
        side = b.get("side") or ("B" if fps[b["anchor"]].GetLayer() == pcbnew.B_Cu else "F")
        return {
            "name": b["name"], "anchor": b["anchor"], "side": side,
            "parts": {r: {n: P(xy) for n, xy in t.items()} for r, t in (b.get("parts") or {}).items()},
            "loose": set(b.get("loose") or []),
            "tracks": [{"net": t["net"], "width": float(t["width"]), "layer": t.get("layer", "S"),
                        "path": [P(p) if isinstance(p, (list, tuple)) else self._hint(p, P) for p in t["path"]]}
                       for t in (b.get("tracks") or [])],
            "vias": {k: (v["net"], P(v["at"])) for k, v in (b.get("vias") or {}).items()},
            "plane_vias": [(n, P(xy)) for n, pts in (b.get("plane_vias") or {}).items() for xy in pts],
        }

    @staticmethod
    def _hint(p, P):
        if "@" in p:
            head, hint = p.split("@", 1)
            hx, hy = map(float, hint.split(","))
            return (head, P((hx, hy)))
        return p

    def transform_of(self, src_anchor, dst_anchor, spec="auto"):
        """the transform (mirror, rotate) that turns the source anchor's pads onto the copy's, and its worst miss"""
        sa, da = centre(src_anchor), centre(dst_anchor)
        sp = [(p.GetNumber(), (pad_xy(p)[0] - sa[0], pad_xy(p)[1] - sa[1])) for p in src_anchor.Pads()]
        dp = {}
        for p in dst_anchor.Pads():
            dp.setdefault(p.GetNumber(), []).append((pad_xy(p)[0] - da[0], pad_xy(p)[1] - da[1]))
        cands = TRANSFORMS if spec in (None, "auto") else [(spec.get("mirror", "none"), int(spec.get("rotate", 0)))]
        best = None
        for m, r in cands:
            f = xform(m, r)
            worst = 0.0
            for num, xy in sp:
                q = f(xy)
                worst = max(worst, min((math.hypot(q[0] - d[0], q[1] - d[1]) for d in dp.get(num, [])), default=1e9))
            if best is None or worst < best[2]:
                best = (m, r, worst)
        return best

    def _copy(self, b, fps, resolved):
        src = resolved[b["copy"]]
        m, r, worst = self.transform_of(fps[src["anchor"]], fps[b["anchor"]], b.get("transform", "auto"))
        if worst > TOL:
            raise ValueError(f"layout block {b['name']!r}: no mirror / rotation turns {src['anchor']}'s pads onto "
                             f"{b['anchor']}'s (best {m}/{r} deg misses by {worst:.2f} mm)")
        f = xform(m, r)
        sa, da = centre(fps[src["anchor"]]), centre(fps[b["anchor"]])
        T = lambda p: tuple(x + y for x, y in zip(da, f((p[0] - sa[0], p[1] - sa[1]))))
        refs = dict(b.get("refs") or {})
        refs.setdefault(src["anchor"], b["anchor"])
        nets = b.get("nets") or {}
        R = lambda ref: refs.get(ref, ref)
        N = lambda n: map_net(nets, n)
        drop = set(b.get("drop") or [])
        # the copy's own coordinates (its parts / vias overrides) - "anchor" relative to its anchor or "board"
        board = b.get("coords", "anchor") == "board"
        P = (lambda p: (float(p[0]), float(p[1]))) if board else (lambda p: (da[0] + float(p[0]), da[1] + float(p[1])))
        parts = {R(ref): {N(n): T(xy) for n, xy in t.items()} for ref, t in src["parts"].items() if ref not in drop}
        for ref, t in (b.get("parts") or {}).items():
            parts[ref] = {n: P(xy) for n, xy in t.items()}
        loose = {R(x) for x in src["loose"] if x not in drop} | set(b.get("loose") or [])
        dropped = [(d[0], set(d[1:])) for d in (b.get("drop_tracks") or [])]
        tracks = []
        for t in src["tracks"]:
            path, ok = [], True
            for p in t["path"]:
                if isinstance(p, tuple) and isinstance(p[0], str):        # ("U7:1", hint)
                    head = p[0]
                    ref = head.split(":")[0]
                    if ref in drop:
                        ok = False
                    path.append((R(ref) + head[len(ref):], T(p[1])))
                elif isinstance(p, tuple):
                    path.append(T(p))
                elif p in src["vias"]:
                    path.append(p)
                else:
                    ref = p.split(":")[0]
                    if ref in drop:
                        ok = False
                    path.append(R(ref) + p[len(ref):])
            net = N(t["net"])
            on = {(q[0] if isinstance(q, tuple) else q).split(":")[0] for q in path if isinstance(q, str) or isinstance(q[0], str)}
            if ok and not any(net == dn and refs_ <= on for dn, refs_ in dropped):
                tracks.append({**t, "net": net, "path": path})
        vias = {k: (N(net), T(xy)) for k, (net, xy) in src["vias"].items()}
        for k, xy in (b.get("vias") or {}).items():
            if k not in vias:
                raise ValueError(f"layout block {b['name']!r}: via {k} is not in {b['copy']!r}")
            vias[k] = (vias[k][0], P(xy))
        if "plane_vias" in b:
            pv = [(n, P(xy)) for n, pts in (b["plane_vias"] or {}).items() for xy in pts]
        else:
            pv = [(N(n), T(xy)) for n, xy in src["plane_vias"]]
        side = b.get("side") or ("B" if fps[b["anchor"]].GetLayer() == pcbnew.B_Cu else "F")
        print(f"LAYOUTBLOCK {b['name']}: copy of {b['copy']} turned {m}/{r} deg onto {b['anchor']}")
        return {"name": b["name"], "anchor": b["anchor"], "side": side, "parts": parts, "loose": loose,
                "tracks": tracks, "vias": vias, "plane_vias": pv}

    def resolve(self, fps):
        resolved = {}
        todo = list(self.raw)
        while todo:
            b = todo.pop(0)
            if b.get("copy") and b["copy"] not in resolved:
                if not any(x["name"] == b["copy"] for x in todo):
                    self._src(b["copy"])
                    raise ValueError(f"layout block {b['name']!r}: copies itself in a cycle")
                todo.append(b)
                continue
            for k in ("anchor",):
                if b.get(k) not in fps:
                    raise ValueError(f"layout block {b['name']!r}: anchor {b.get(k)!r} is not on the board")
            resolved[b["name"]] = self._copy(b, fps, resolved) if b.get("copy") else self._base(b, fps)
        self.blocks = [resolved[b["name"]] for b in self.raw]
        return self.blocks

    # ---------------------------------------------------------------- placement
    def place(self, fps):
        """every block part at its exact place (put there now) -> ({ref: (x, y, rot, side)} exact, {..} loose wishes)"""
        self.resolve(fps)
        exact, loose, seen = {}, {}, {}
        for b in self.blocks:
            for ref, t in b["parts"].items():
                if ref not in fps:
                    raise ValueError(f"layout block {b['name']!r}: {ref} is not on the board")
                if ref in seen:
                    raise ValueError(f"{ref} is in two layout blocks ({seen[ref]}, {b['name']})")
                seen[ref] = b["name"]
                x, y, rot, err = solve(fps[ref], b["side"], t)
                if err > TOL and ref not in b["loose"]:
                    print(f"LAYOUTBLOCK_WARN {b['name']}: {ref}'s pads cannot all land on their targets (off by "
                          f"{err:.2f} mm{'; on the bottom side the footprint is mirrored' if b['side'] == 'B' else ''})"
                          f" - placed loose")
                    b["loose"].add(ref)
                (loose if ref in b["loose"] else exact)[ref] = (round(x, 4), round(y, 4), rot, b["side"])
                put(fps[ref], x, y, rot, b["side"])
        self.exact = exact
        return exact, loose

    def via_points(self):
        """[(side of its block, x, y)] of every block via"""
        out = []
        for b in self.blocks:
            out += [(b["side"], *xy) for _, xy in b["vias"].values()] + [(b["side"], *xy) for _, xy in b["plane_vias"]]
        return out

    # ---------------------------------------------------------------- copper
    def _point(self, b, fps, p, net, prev):
        if isinstance(p, tuple) and not isinstance(p[0], str):
            return p
        hint = None
        if isinstance(p, tuple):
            p, hint = p
        if p in b["vias"]:
            return b["vias"][p][1]
        ref, _, pin = p.partition(":")
        pads = list(fps[ref].Pads())
        pads = [q for q in pads if q.GetNumber() == pin] if pin else [q for q in pads if q.GetNetname() == net]
        if not pads:
            raise ValueError(f"layout block {b['name']!r}: {p} has no pad {'on ' + net if not pin else ''}")
        near = hint or prev
        if near:
            pads.sort(key=lambda q: math.hypot(pad_xy(q)[0] - near[0], pad_xy(q)[1] - near[1]))
        return pad_xy(pads[0])

    def copper(self, board, nets):
        """the blocks' tracks and vias (locked); tracks to a part that is not at its exact place are left out"""
        fps = {f.GetReference(): f for f in board.GetFootprints()}
        out = {}
        for b in self.blocks:
            fixed = set(self.exact) | {b["anchor"]}
            side = pcbnew.B_Cu if b["side"] == "B" else pcbnew.F_Cu
            other = pcbnew.F_Cu if b["side"] == "B" else pcbnew.B_Cu
            n, left = 0, 0
            for t in b["tracks"]:
                refs = {(p[0] if isinstance(p, tuple) else p).split(":")[0] for p in t["path"]
                        if isinstance(p, str) or isinstance(p[0], str)} - set(b["vias"])
                if refs - fixed:
                    left += 1
                    continue
                lay = {"S": side, "O": other}.get(t["layer"])
                if lay is None:                     # (F.Cu is layer 0)
                    lay = board.GetLayerID(t["layer"])
                if lay < 0:
                    raise ValueError(f"layout block {b['name']!r}: no layer {t['layer']!r}")
                xy, prev = [], None
                for p in t["path"]:
                    prev = self._point(b, fps, p, t["net"], prev)
                    xy.append(prev)
                for a, c in zip(xy, xy[1:]):
                    tr = pcbnew.PCB_TRACK(board)
                    tr.SetStart(pcbnew.VECTOR2I(MM(a[0]), MM(a[1])))
                    tr.SetEnd(pcbnew.VECTOR2I(MM(c[0]), MM(c[1])))
                    tr.SetWidth(MM(t["width"]))
                    tr.SetLayer(lay)
                    tr.SetNet(nets[t["net"]])
                    tr.SetLocked(True)
                    board.Add(tr)
                    n += 1
            vs = list(b["vias"].values()) + list(b["plane_vias"])
            for net, (x, y) in vs:
                v = pcbnew.PCB_VIA(board)
                v.SetPosition(pcbnew.VECTOR2I(MM(x), MM(y)))
                ds = board.GetDesignSettings()
                v.SetWidth(ds.GetCurrentViaSize() or MM(0.4))
                v.SetDrill(ds.GetCurrentViaDrill() or MM(0.2))
                v.SetNet(nets[net])
                v.SetLocked(True)
                board.Add(v)
            print(f"LAYOUTBLOCK_COPPER {b['name']}: {n} track segments, {len(vs)} vias"
                  + (f", {left} track(s) left to the router (a loose part)" if left else ""))
            out[b["name"]] = (n, len(vs), left)
        return out

    # ---------------------------------------------------------------- the blocks' own courtyard overlaps
    def overlaps(self, fps):
        """[(block, a, b)]: courtyards of a block's parts (anchor included) that overlap, as placed"""
        def cy(fp):
            fp.BuildCourtyardCaches()
            s = fp.GetCourtyard(pcbnew.B_CrtYd if fp.GetLayer() == pcbnew.B_Cu else pcbnew.F_CrtYd)
            return s if s.OutlineCount() else None
        out = []
        for b in self.blocks:
            refs = sorted(set(b["parts"]) | {b["anchor"]})
            for i, a in enumerate(refs):
                for c in refs[i + 1:]:
                    fa, fc = fps[a], fps[c]
                    if fa.GetLayer() != fc.GetLayer():
                        continue
                    sa, sc = cy(fa), cy(fc)
                    if sa and sc and sa.Collide(sc.Outline(0), 0):
                        out.append((b["name"], a, c))
        return out

    def dru(self, fps):
        """KiCad rules: the blocks' own courtyard overlaps are intended (no courtyards_overlap error for them)"""
        pairs = self.overlaps(fps)
        if not pairs:
            return ""
        cond = " || ".join(f"(A.Reference == '{a}' && B.Reference == '{c}') || (A.Reference == '{c}' && B.Reference == '{a}')"
                           for _, a, c in pairs)
        return ('(rule "layout blocks: parts placed by hand inside each other\'s courtyard (run/layout_blocks.yaml)"\n'
                '  (constraint courtyard_clearance)\n  (severity ignore)\n'
                f'  (condition "{cond}"))\n')


# -------------------------------------------------------------------- CLI
def _board(bdir):
    return pcbnew.LoadBoard(os.path.join(bdir, "project", "board.kicad_pcb"))


def cmd_pins(bdir, ref):
    b = _board(bdir)
    fp = b.FindFootprintByReference(ref)
    if not fp:
        print(f"LAYOUTBLOCK_FAIL no part {ref}")
        return 1
    cx, cy = centre(fp)
    print(f"{ref} at {cx:.3f}, {cy:.3f} mm, {fp.GetOrientationDegrees():.0f} deg, "
          f"{'bottom' if fp.GetLayer() == pcbnew.B_Cu else 'top'} (seen from the top; x right, y down)")
    print("pad  net                 dx       dy       board x  board y  size")
    for p in sorted(fp.Pads(), key=lambda p: (int(p.GetNumber()) if p.GetNumber().isdigit() else 1e9, p.GetNumber())):
        x, y = pad_xy(p)
        bb = p.GetBoundingBox()
        print(f"{p.GetNumber():4s} {p.GetNetname()[:19]:19s} {x - cx:8.3f} {y - cy:8.3f} {x:8.3f} {y:8.3f}  "
              f"{mm(bb.GetWidth()):.2f} x {mm(bb.GetHeight()):.2f}")
    return 0


def cmd_check(bdir):
    b = _board(bdir)
    fps = {f.GetReference(): f for f in b.GetFootprints()}
    lb = Blocks(bdir)
    if not lb.raw:
        print("LAYOUTBLOCK_OK no layout blocks")
        return 0
    lb.resolve(fps)
    bad = []
    for blk in lb.blocks:
        for ref, t in blk["parts"].items():
            if ref in blk["loose"]:
                continue
            for net, (x, y) in t.items():
                d = min((math.hypot(pad_xy(p)[0] - x, pad_xy(p)[1] - y) for p in fps[ref].Pads() if p.GetNetname() == net),
                        default=1e9)
                if d > TOL:
                    bad.append(f"{blk['name']}: {ref}'s {net} pad {d:.2f} mm off its target")
        for net, (x, y) in list(blk["vias"].values()) + blk["plane_vias"]:
            if not any(isinstance(t, pcbnew.PCB_VIA) and t.GetNetname() == net
                       and math.hypot(mm(t.GetPosition().x) - x, mm(t.GetPosition().y) - y) < TOL for t in b.GetTracks()):
                bad.append(f"{blk['name']}: no {net} via at {x:.2f}, {y:.2f}")
    for s in bad:
        print("  " + s)
    print(f"LAYOUTBLOCK_FAIL {len(bad)} finding(s)" if bad else f"LAYOUTBLOCK_OK {len(lb.blocks)} block(s)")
    return 1 if bad else 0


def table_judged(table, a, c):
    """On a board that places by JLC's assembly table (erc.yaml part_spacing: jlc_table; table: {ref: part} from
    tools/asmspace.py read()): True when tools/place_check.py judges the pair a / c by that table - both parts on one
    face, populated, with a cell. Such a pair gets no waiver: at the table's spacing or more it is listed, under it it
    is a collision. A pair with a part the table has no row for (a coil, a connector) is judged by courtyards."""
    import place_check
    pa, pc = table.get(a), table.get(c)
    if not pa or not pc:
        return False
    return place_check.table_verdict(pa, pc, "F" if pa["face"] == "top" else "B") is not None


def cmd_waivers(bdir):
    """the blocks' courtyard overlaps as erc.yaml waivers (place_check's PLACE:<a>:<b>); the tool's own lines only.
    With erc.yaml part_spacing: jlc_table the pairs JLC's table judges are left out (table_judged) - a board had 82
    such waivers that nothing needed any more, and a rerun wrote them back."""
    b = _board(bdir)
    fps = {f.GetReference(): f for f in b.GetFootprints()}
    lb = Blocks(bdir)
    lb.resolve(fps)
    pairs = lb.overlaps(fps)
    path = os.path.join(bdir, "erc.yaml")
    import asmspace
    left_out = 0
    if asmspace.part_spacing(path) == "jlc_table":
        table = {p["ref"]: p for p in asmspace.read(b)}
        kept = [(name, a, c) for name, a, c in pairs if not table_judged(table, a, c)]
        left_out, pairs = len(pairs) - len(kept), kept
    text = open(path).read() if os.path.exists(path) else ""
    lines = [l for l in text.splitlines() if not (f"{WHY} " in l and '"PLACE:' in l)]
    new = [f'  - {{id: "PLACE:{a}:{c}", why: "{WHY} {name} (run/layout_blocks.yaml): placed inside each other\'s '
           f'courtyard by hand, the pads clear"}}' for name, a, c in pairs]
    if not any(re.match(r"^waive:\s*$", l) for l in lines):
        if any(re.match(r"^waive:", l) for l in lines):
            print("LAYOUTBLOCK_FAIL erc.yaml's waive is not a block list: add these by hand")
            print("\n".join(new))
            return 1
        lines.append("waive:")
    i = next(k for k, l in enumerate(lines) if re.match(r"^waive:\s*$", l))
    lines[i + 1:i + 1] = new
    open(path, "w").write("\n".join(lines) + "\n")
    print(f"LAYOUTBLOCK_OK {len(new)} courtyard waiver(s) in erc.yaml"
          + (f"; {left_out} pair(s) left to JLC's table (part_spacing: jlc_table)" if left_out else ""))
    return 0


def main(argv):
    if len(argv) < 3 or argv[1] not in ("pins", "check", "waivers") or (argv[1] == "pins" and len(argv) < 4):
        print(__doc__.split("\n\n")[1])
        return 2
    if pcbnew is None:
        print("LAYOUTBLOCK_FAIL needs KiCad's python ($KPY)")
        return 2
    bdir = argv[2]
    try:
        if argv[1] == "pins":
            return cmd_pins(bdir, argv[3])
        if argv[1] == "check":
            return cmd_check(bdir)
        return cmd_waivers(bdir)
    except ValueError as e:
        print(f"LAYOUTBLOCK_FAIL {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
