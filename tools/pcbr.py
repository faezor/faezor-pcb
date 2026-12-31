#!/usr/bin/env python3
"""Routing spec for pcbr from a board's routes.yaml + model.json (pure python).

  python3 tools/pcbr.py spec <board dir> <model.json> <spec.json> [--only GLOB..] [--exclude GLOB..] [--set k=v ..]

Routes every net of the model with >= 2 pads except the spec's plane nets (routes.yaml `planes`), the diff-pair
members (routed by the pair step) and --exclude; widths from routes.yaml `widths`. Settings routes.yaml leaves out
are worked out from the board (`derive`): a board without any pcbr settings routes with its KiCad net class.

  python3 tools/pcbr.py open-pairs <board dir> <model.json> <drc.json>   # the members of each pair channel with an open member

The stitch passes of tools/pcbr_flow.sh (`spec --stitch-only --drc`) route such a channel again as pairs: the flow
takes the routed partner's copper off first (`open-pairs`), the spec keeps those pairs.
"""
import argparse, fnmatch, json, os, re, sys

import yaml

# the settings of the first board routed completely by pcbr (10 layers, run t28); routes.yaml `pcbr:` overrides them per
# board, `--set k=v` per run. No time limit and no search budget here: a run ends on max_iters or pcbr's stall rule, and
# a search on an empty queue (pcbr's own budget is twice the board's states). The 1500 s and 30 million that stood here
# were that first board's: on a bigger board the limit cut the negotiation mid-way (counted from the program's start,
# it then left every later phase one round) and the budget ended whole-board searches early - both read as "no path".
# A board that wants a cap sets `pcbr: {time_limit_s: ..}`; pcbr reports every cut (PCBR_TIME_LIMIT_CUT).
# One budget is left in pcbr itself: `rrr_s` (300 s), the time of the rip-up / reroute step after a negotiation. The
# first round of a run's own repair gives every open net its try whatever the budget; the budget ends the later rounds,
# and pcbr names the open nets left without a further try (RRR BUDGET, PCBR_RRR_CUT) - a big board sets
# `pcbr: {rrr_s: ..}` to what its rounds take.
DEFAULT_PARAMS = {"max_iters": 50, "time_limit_s": 0, "via_cost": 1.0, "bend45": 0.1, "bend90": 0.4,
                  "pres0": 0.5, "pres_mult": 1.3, "pres_max": 100, "hist": 1.0, "astar_w": 1.2, "threads": 0,
                  "margin": 3.0, "seed": 1, "batch": 0, "gr_iters": 60, "legalize": True,
                  "grow_every": 2, "grow_max": 12}


def _area(poly):
    return abs(sum(poly[i][0] * poly[(i + 1) % len(poly)][1] - poly[(i + 1) % len(poly)][0] * poly[i][1] for i in range(len(poly)))) / 2


def derive(board, m):
    """the routing settings a board's routes.yaml leaves out, worked out from the board itself (model.json and the
    KiCad project's default net class):
      layers      every copper layer except inner layers that are planes (zone fills over >= 60 % of the board, no
                  tracks); 2-layer boards route on both
      planes      nets with zones on those plane layers (joined through them, stitched - not routed as tracks)
      yield_nets  nets whose pours on routing layers cover >= 30 % of the board: the pour gives way to the tracks and
                  is refilled round them (a 2-layer board's GND); the predicted refill reconnects what it cuts off
    Never derived, a board's own word: keep_fills (net globs) - fills that are copper the board needs as laid (planned
    supply areas, on any copper layer): no via of another net within its clearance of them. Without it a fill on a
    layer that is not routed on gives way to every via. keep_fill_edge (mm, or {glob: mm | none}) softens it per
    kept net: a via may stand in the fill where that much of the fill's copper stays between it and the fill's edge.
      width, clearance, via   the default net class (clearance at least the board's minimum)
      neck_width  the board's minimum track width (escapes between fine-pitch pads)
      grid        0.025 mm under pads closer than 0.65 mm (centre to centre within a part), else 0.05 mm"""
    names = m["layers"]
    rules = m.get("rules", {})
    nc = {}
    pro = os.path.join(board, "project", "board.kicad_pro")
    if os.path.exists(pro):
        for c in (json.load(open(pro)).get("net_settings") or {}).get("classes", []):
            if c.get("name") == "Default":
                nc = c
    board_area = sum(_area(p) for p in m["outline"]) or 1.0
    fill_area = {}
    for z in m["zones"]:
        if z.get("keepout"):
            continue
        for k, polys in z["filled"].items():
            fill_area[(int(k), z["net"])] = fill_area.get((int(k), z["net"]), 0.0) + sum(_area(p) for p in polys)
    tracked = {t[1] for t in m["tracks"]}
    plane_layers = {i for i in range(1, len(names) - 1)
                    if sum(a for (l, n), a in fill_area.items() if l == i) >= 0.6 * board_area and i not in tracked}
    layers = [names[i] for i in range(len(names)) if i not in plane_layers]
    planes = sorted({n for (l, n) in fill_area if l in plane_layers and n})
    yield_nets = sorted({n for (l, n), a in fill_area.items() if n and l not in plane_layers and a >= 0.3 * board_area})
    pitch = 9.9
    by_ref = {}
    for p in m["pads"]:
        if p["ref"] and p["net"] is not None:
            by_ref.setdefault(p["ref"], []).append(p["pos"])
    for ps in by_ref.values():
        for i in range(len(ps)):
            for j in range(i + 1, min(len(ps), i + 40)):
                d = ((ps[i][0] - ps[j][0]) ** 2 + (ps[i][1] - ps[j][1]) ** 2) ** 0.5
                if d > 1e-6:
                    pitch = min(pitch, d)
    width = float(nc.get("track_width", 0.2))
    return {"layers": layers, "planes": planes, "yield_nets": yield_nets, "width": width,
            "clearance": max(float(nc.get("clearance", 0.15)), float(rules.get("clearance", 0.0))),
            "via": {"diameter": float(nc.get("via_diameter", 0.45)), "drill": float(nc.get("via_drill", 0.25))},
            "neck_width": min(width, max(float(rules.get("min_width", 0.1)), 0.09)),
            "grid": 0.025 if pitch < 0.65 else 0.05}


def pad_hole_clearance(v):
    """routes.yaml pad_hole_clearance -> [outer layers, inner layers] mm: a number for both, or {outer:, inner:}"""
    if v is None:
        return [0.0, 0.0]
    if isinstance(v, dict):
        if not v or set(v) - {"outer", "inner"}:
            raise ValueError(f"{v} - a number (mm, every layer) or {{outer: mm, inner: mm}}")
        return [float(v.get("outer", 0.0)), float(v.get("inner", 0.0))]
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        raise ValueError(f"{v} - a number (mm, every layer) or {{outer: mm, inner: mm}}")
    return [float(v), float(v)]


def pad_clearance(v, refs):
    """routes.yaml pad_clearance -> (mm, [parts left out]): a number (every pad), or {mm: <mm>, except: [reference
    globs]} - the parts whose pads keep the board's clearance (ball parts: a fab that asks 0.1 mm between a pad and a
    track lets 0.09 stand at BGA pads). A glob that matches no part of the board is an error"""
    bad = "a number (mm, every pad) or {mm: <mm>, except: [part references or globs]}"
    if v is None:
        return 0.0, []
    mm_, globs = v, []
    if isinstance(v, dict):
        if "mm" not in v or set(v) - {"mm", "except"}:
            raise ValueError(f"{v} - {bad}")
        mm_, globs = v["mm"], v.get("except") or []
    if isinstance(mm_, bool) or not isinstance(mm_, (int, float)) or mm_ < 0 or not isinstance(globs, list):
        raise ValueError(f"{v} - {bad}")
    skip = set()
    for g in globs:
        hit = [r for r in refs if fnmatch.fnmatch(r, str(g))]
        if not hit:
            raise ValueError(f"except: {g} matches no part of the board")
        skip.update(hit)
    return float(mm_), sorted(skip)


def custom_pad_rules(board):
    """the clearances the board's custom rules ask between a pad and a track or via (project/board.kicad_dru): [(rule
    name, mm)] - a rule with `(constraint clearance (min <x>mm))` whose condition asks a pad of one of its two items
    (A.Type == 'Pad', B.Pad_Type == ...). A rule that asks a pad of both is pad against pad: a matter of the
    placement, the router lays no pads"""
    p = os.path.join(board, "project", "board.kicad_dru")
    if not os.path.exists(p):
        return []
    out = []
    for r in re.finditer(r'\(rule\s+"([^"]+)"(.*?)(?=\(rule\s|\Z)', open(p, encoding="utf-8").read(), re.S):
        cond = re.search(r'\(condition\s+"([^"]*)"', r.group(2))
        c = re.search(r"\(constraint\s+clearance\s+\(min\s+([\d.]+)\s*mm\)", r.group(2))
        # per alternative of the condition (a || b) the items it asks a pad of
        alts = [set(re.findall(r"\b([AB])\.(?:Type\s*==\s*'Pad'|Pad_Type\b)", alt)) for alt in cond.group(1).split("||")] if cond else []
        if c and any(len(s) == 1 for s in alts):
            out.append((r.group(1), float(c.group(1))))
    return out


def keep_fill_edge(v, kept):
    """routes.yaml keep_fill_edge -> {kept net: mm}: a number for every kept net, or {glob: mm | none} - the first glob
    that matches a kept net is its entry (none or 0: no via in that fill); a kept net no glob matches keeps the hard
    rule. A glob that matches no kept net is an error"""
    if v is None:
        return {}
    bad = "a number (mm, every kept fill) or {net glob: mm | none}"
    if isinstance(v, bool) or not isinstance(v, (int, float, dict)):
        raise ValueError(f"{v} - {bad}")
    if not isinstance(v, dict):
        return {n: float(v) for n in kept} if v > 0 else {}
    if not v:
        raise ValueError(f"{v} - {bad}")
    out, used = {}, set()
    for n in kept:
        for g, mm in v.items():
            if fnmatch.fnmatch(n, str(g)):
                used.add(g)
                if mm not in (None, 0, "none"):
                    if isinstance(mm, bool) or not isinstance(mm, (int, float)) or mm < 0:
                        raise ValueError(f"{g}: {mm} - mm or none")
                    out[n] = float(mm)
                break
    for g, mm in v.items():   # a value is checked even where an earlier glob took every net
        if mm not in (None, 0, "none") and (isinstance(mm, bool) or not isinstance(mm, (int, float)) or mm < 0):
            raise ValueError(f"{g}: {mm} - mm or none")
    unused = [str(g) for g in v if g not in used]
    if unused:
        raise ValueError(f"{unused} match no kept net that an earlier entry has not taken (keep_fills names the kept nets)")
    return out


def custom_hole_rules(board):
    """the hole distances the board's custom rules ask (project/board.kicad_dru): [(rule name, hole_clearance |
    hole_to_hole, outer | inner | None, mm)] - only `(constraint <kind> (min <x>mm))`, whatever the rule's condition"""
    p = os.path.join(board, "project", "board.kicad_dru")
    if not os.path.exists(p):
        return []
    out = []
    for r in re.finditer(r'\(rule\s+"([^"]+)"(.*?)(?=\(rule\s|\Z)', open(p, encoding="utf-8").read(), re.S):
        lay = re.search(r"\(layer\s+(outer|inner)\)", r.group(2))
        for c in re.finditer(r"\(constraint\s+(hole_clearance|hole_to_hole)\s+\(min\s+([\d.]+)\s*mm\)", r.group(2)):
            out.append((r.group(1), c.group(1), lay.group(1) if lay else None, float(c.group(2))))
    return out


def ref_layers(rs, names, route_layers, m):
    """per routing layer (in route_layers order) the copper layers that are its reference planes"""
    given = rs.get("ref_planes") or {}
    zoned = {l for z in m["zones"] if not z.get("keepout") for l in z["layers"]}
    out = []
    for li in route_layers:
        if names[li] in given:
            out.append([names.index(x) for x in given[names[li]]])
        else:
            out.append([j for j in (li - 1, li + 1) if 0 <= j < len(names) and j not in route_layers and j in zoned])
    return out


def plane_errors(planes, route_layers, m, npads):
    """A plane net (routes.yaml `planes`) gets no tracks: the routers join its pads by stitch vias into its fill on a
    layer that is NOT routed on. With its zones on routing layers only - a 2-layer board's GND "poured on both
    layers" (a hosted board: an earlier router routed 0/16 nets), an 8-layer board's DC link / PGND planes on layers
    in `layers` - nothing joins it and the board ends full of open connections. One error line per such net."""
    names = m["layers"]
    out = []
    for pn in sorted(planes):
        if not npads.get(pn):
            continue
        zl = {i for z in m["zones"] if z["net"] == pn and not z.get("keepout") for i in z["layers"]}
        if zl - set(route_layers):
            continue  # a fill on a plane layer: stitched into
        where = (f"its zones lie only on the routing layers {', '.join(names[i] for i in sorted(zl))}" if zl
                 else "it has no zone at all")
        fix = (f"on a 2-layer board {pn} is never a plane: write `planes: []` and `yield_nets: [{pn}]` in "
               f"run/routes.yaml and pour {pn} on both layers (the pours give way to the tracks), as "
               f"examples/usb-uart/run/routes.yaml does" if len(names) <= 2 else
               f"give {pn} a plane layer of its own that is not in `layers`, or take it out of `planes` and list it "
               f"in `yield_nets` (examples/usb-uart/run/routes.yaml)")
        out.append(f"SPEC_FAIL PLANE_ON_ROUTING_LAYER {pn}: `planes` lists it, but {where} - a plane net gets no "
                   f"tracks and no stitch into a routing layer's pour, so its pads would stay unconnected. Fix: {fix}.")
    return out


def open_pairs(rs, drc, npads=None):
    """the declared pairs (routes.yaml diffpairs) of every channel - a pair and the pairs its `after:` chain runs
    through (AC caps), as tools/lencheck.py judges it - that has a member KiCad's DRC (json) reports unconnected.
    Joined as a lone net in a stitch pass, such a member misses the pair's skew (a 10-layer board: the PCIe ref clock's N
    member 0.6 mm over, CM_USB3_RX 10.8 mm); the stitch pass routes the whole channel again as pairs instead.
    A multi-pad pair needs explicit stations to identify the intended endpoints."""
    pairs = (rs.get("diffpairs") or {}).get("pairs") or []
    if not pairs or not drc or not os.path.exists(drc):
        return []
    open_nets = set()
    for v in json.load(open(drc)).get("unconnected_items", []):
        for it in v["items"]:
            mm = re.search(r"\[([^\]]*)\]", it.get("description", ""))
            if mm:
                open_nets.add(mm.group(1))
    # channels: pairs joined by `after:` links (union-find over the P member's name)
    up = {p["p"]: p["p"] for p in pairs}

    def root(x):
        while up[x] != x:
            x = up[x]
        return x
    for p in pairs:
        if p.get("after") in up:
            up[root(p["p"])] = root(p["after"])
    hit = {root(p["p"]) for p in pairs if {p["p"], p["n"]} & open_nets}
    if npads is not None:
        hit -= {root(p["p"]) for p in pairs if not p.get("stations") and (npads.get(p["p"], 0) != 2 or npads.get(p["n"], 0) != 2)}
    return [p for p in pairs if root(p["p"]) in hit]


def spec(a):
    rp = a.routes or os.path.join(a.board, "run", "routes.yaml")
    rs = (yaml.safe_load(open(rp)) or {}) if os.path.exists(rp) or a.routes else {}  # none: everything from the board
    m = json.load(open(a.model))
    names = m["layers"]
    derived = derive(a.board, m)
    if "layers" in rs:  # a board with its own routing settings keeps its pours as they are
        derived.pop("yield_nets")
    for k, v in derived.items():  # what routes.yaml does not say, from the board
        rs.setdefault(k, v)
    route_layers = [names.index(l) for l in rs["layers"]]
    planes = set(rs.get("planes") or []) | set(a.planes or [])
    npads = {}
    for p in m["pads"]:
        if p["net"]:
            npads[p["net"]] = npads.get(p["net"], 0) + 1
    bad = plane_errors(planes, route_layers, m, npads)
    if bad:  # stop before routing: the flow (pcbr_flow.sh, MCP route_board) ends here with the reason
        print("\n".join(bad), file=sys.stderr)
        sys.exit(2)
    pairs = set()
    for p in (rs.get("diffpairs") or {}).get("pairs", []):
        pairs |= {p["p"], p["n"]}
    widths = rs.get("widths") or {}
    # per-net necks: routes.yaml `necks: {NET: {neck, neck_len}}` and / or `necks_from: <file in the board folder>` (the
    # same top key, for a generated list; an inline entry wins) - a net whose way out lies farther from its own copper
    # than neck_len, or that must stay wider there than wide_neck
    necks = {}
    if rs.get("necks_from"):
        necks.update((yaml.safe_load(open(os.path.join(a.board, rs["necks_from"]))) or {}).get("necks") or {})
    necks.update(rs.get("necks") or {})
    gone = sorted(n for n in necks if n not in npads)
    if gone:  # a stale or mistyped list must not pass silently
        print(f"SPEC_FAIL NECKS_UNKNOWN_NET {', '.join(gone)}: routes.yaml necks / necks_from name nets the board does "
              f"not have", file=sys.stderr)
        sys.exit(2)
    # per-net via groups: routes.yaml `via_groups: {NET: {n: 4, pitch: 0.41}}` - a net whose current one via does not
    # carry changes layer through n default vias (2 to 9) round the path's point, `pitch` mm centre to centre (left out:
    # as close as the board's hole-to-hole distance lets them be). For routed nets: a plane net's pads are stitched with
    # one via each (its source pad's vias come from the board's build). `between: [L4.2, R30.1]`: the pads the net's
    # current flows between - only the paths that join those change layer through a group, the net's other pads (a sense
    # divider, a capacitor) are joined after with one via per layer change
    vgroups = rs.get("via_groups") or {}
    bad = sorted(n for n in vgroups if n not in npads or n in planes or n in pairs)
    if bad:  # a stale or mistyped list must not pass silently
        print(f"SPEC_FAIL VIA_GROUPS_NET {', '.join(bad)}: routes.yaml via_groups is for routed nets of the board - "
              f"not a net it does not have, a plane net or a pair's member", file=sys.stderr)
        sys.exit(2)
    for n, vg in sorted(vgroups.items()):
        if (not isinstance(vg, dict) or set(vg) - {"n", "pitch", "between"} or type(vg.get("n")) is not int
                or not 1 <= vg["n"] <= 9 or not isinstance(vg.get("between", []), list)):
            print(f"SPEC_FAIL VIA_GROUPS_ENTRY {n}: {vg} - an entry is {{n: 1 to 9, pitch: mm (optional), between: "
                  f"[REF.PAD, ...] (optional)}}", file=sys.stderr)
            sys.exit(2)
        own = {f'{p["ref"]}.{p["num"]}' for p in m["pads"] if p["net"] == n}
        gone = [str(rp) for rp in vg.get("between", []) if rp not in own]
        if gone:
            print(f"SPEC_FAIL VIA_GROUPS_BETWEEN {n}: {', '.join(gone)} - not pads of the net", file=sys.stderr)
            sys.exit(2)
    # per-net via price: routes.yaml `via_cost_mult: {glob: factor}` - a new via of the nets a glob matches costs that
    # many times via_cost: a number >= 1, or inf for no new via at all (the net then changes layer only at the vias it
    # already has, those the board's build put in or beside its pads). For a bus between two ball parts: its layer
    # changes belong at its balls, a via in the lane between the parts takes its disc on every layer there. A number
    # leaves the net a via to trade in a negotiation, inf does not. The first glob that matches a net is its factor
    vmult = rs.get("via_cost_mult") or {}
    if not isinstance(vmult, dict):
        print(f"SPEC_FAIL VIA_COST_MULT_ENTRY {vmult!r} - routes.yaml via_cost_mult is {{net glob: factor}}", file=sys.stderr)
        sys.exit(2)
    for g, f in vmult.items():
        if f != "inf" and (isinstance(f, bool) or not isinstance(f, (int, float)) or not f >= 1):
            print(f"SPEC_FAIL VIA_COST_MULT_ENTRY {g}: {f!r} - a factor is a number >= 1, or inf for no new via",
                  file=sys.stderr)
            sys.exit(2)
    # per-net length price: routes.yaml `length_cost: {glob: factor}` - a step of the nets a glob matches costs that
    # many times an ordinary net's (spec nets[].length_cost, default 1): a number > 0. Above 1 a net pays more for a
    # detour and gives way less in the negotiation - for the nets of a length group, where one net's detour costs the
    # whole group its limit. The first glob that matches a net is its factor
    lcost = rs.get("length_cost") or {}
    if not isinstance(lcost, dict):
        print(f"SPEC_FAIL LENGTH_COST_ENTRY {lcost!r} - routes.yaml length_cost is {{net glob: factor}}", file=sys.stderr)
        sys.exit(2)
    for g, f in lcost.items():
        if isinstance(f, bool) or not isinstance(f, (int, float)) or not 0 < f < float("inf"):
            print(f"SPEC_FAIL LENGTH_COST_ENTRY {g}: {f!r} - a factor is a number > 0", file=sys.stderr)
            sys.exit(2)
    # per-net layers: routes.yaml `net_layers: {glob: [layer names]}` - every name has to be one of `layers`. The
    # router takes from a list only the layers it routes on: a mistyped name or a copper layer that is not routed on
    # dropped out without a word, and a net whose whole list was such ended as "no path" in the first round with
    # nothing that pointed at the list
    nlayers = rs.get("net_layers") or {}
    if not isinstance(nlayers, dict):
        print(f"SPEC_FAIL NET_LAYERS_ENTRY {nlayers!r} - routes.yaml net_layers is {{net glob: [layer names]}}",
              file=sys.stderr)
        sys.exit(2)
    for g, ls in nlayers.items():
        bad = [str(l) for l in ls if l not in rs["layers"]] if isinstance(ls, list) else []
        if not isinstance(ls, list) or not ls or bad:
            print(f"SPEC_FAIL NET_LAYERS_ENTRY {g}: {ls!r} - an entry is a list of routing layers (`layers`: "
                  f"{', '.join(rs['layers'])})" + (f"; not one of them: {', '.join(bad)}" if bad else ""), file=sys.stderr)
            sys.exit(2)
    vmult_used = set()
    lcost_used = set()

    def via_factor(n, ent):
        """the first via_cost_mult glob that matches the net is its factor (and that glob is used): for the routed nets
        and for a diff pair's members, whose entries come in the pairs loop below"""
        for g, f in vmult.items():
            if fnmatch.fnmatch(n, str(g)):
                vmult_used.add(g)
                if f == "inf" or f == float("inf"):
                    ent["via_cost_mult"] = "inf"   # JSON has no infinity: pcbr reads the word
                elif f != 1:
                    ent["via_cost_mult"] = float(f)
                return

    nets = []
    for n in sorted(npads):
        if npads[n] < 2 or n in planes or (n in pairs and not a.with_pairs):
            continue
        if a.only and not any(fnmatch.fnmatch(n, g) for g in a.only):
            continue
        if a.exclude and any(fnmatch.fnmatch(n, g) for g in a.exclude):
            continue
        w = float(widths.get(n, rs["width"]))
        # neck-down within neck_len of the net's own copper: signals to the minimum width, current-carrying nets to
        # routes.yaml wide_neck (default 0.2 mm; short, at the pad: a fine-pitch PMIC / SoC pad cannot take 0.5-1 mm)
        neck = float(rs.get("neck_width", 0.0)) if w <= rs["width"] else min(w, float(rs.get("wide_neck", 0.2)))
        ent = {"name": n, "width": w, "neck": neck, "priority": 0.0}
        if n in necks:
            if "neck" in necks[n]:
                ent["neck"] = min(w, float(necks[n]["neck"]))
            if "neck_len" in necks[n]:
                ent["neck_len"] = float(necks[n]["neck_len"])
        if vgroups.get(n, {}).get("n", 1) > 1:
            ent["via_n"] = vgroups[n]["n"]
            if "pitch" in vgroups[n]:
                ent["via_pitch"] = float(vgroups[n]["pitch"])
            if vgroups[n].get("between"):
                ent["via_between"] = list(vgroups[n]["between"])
        # routes.yaml net_layers: {glob: [layer names]} - e.g. signals that must stay next to a reference plane
        for g, ls in (rs.get("net_layers") or {}).items():
            if fnmatch.fnmatch(n, g):
                ent["layers"] = [names.index(l) for l in ls]
                break
        via_factor(n, ent)
        for g, f in lcost.items():
            if fnmatch.fnmatch(n, str(g)):
                lcost_used.add(g)
                if f != 1:
                    ent["length_cost"] = float(f)
                break
        nets.append(ent)
    gone = sorted(str(g) for g in lcost if g not in lcost_used)
    if gone:
        print(f"SPEC_FAIL LENGTH_COST_NET {', '.join(gone)}: routes.yaml length_cost is for routed nets - these match "
              f"no net the router gets (not on the board, a plane net, or taken by an earlier entry)", file=sys.stderr)
        sys.exit(2)
    # differential pairs: per routing layer width / gap (0 = layer not allowed), neck at both ends; the members are
    # routed as nets too (their breakouts, at the neck width)
    pairs_out = []
    dp = rs.get("diffpairs") or {}
    names_rl = [names[i] for i in route_layers]
    for p in dp.get("pairs", []) if not a.with_pairs else []:
        c = dp["classes"][p["class"]]
        ls = c.get("layers", names_rl)
        w = [float(c["width"][l]) if l in ls else 0.0 for l in names_rl]
        gp = [float(c["gap"][l]) if l in ls else 0.0 for l in names_rl]
        nk = c.get("neck") or {"w": min(x for x in w if x > 0), "gap": min(x for x in gp if x > 0), "len": 0.0}
        pairs_out.append({"p": p["p"], "n": p["n"], "w": w, "gap": gp, "via_pitch": float(c.get("via_pitch", 0.5)),
                          "max_skew": float(c.get("max_skew", 0.1)), "neck_w": float(nk["w"]), "neck_gap": float(nk["gap"]),
                          "neck_len": float(nk["len"]), "after": p.get("after")})
        # the class's max_uncoupled (what lencheck.py allows a member to run apart from its mate on the routed board):
        # pcbr asks the same of the members after phase 0b - its gate stops there, before the long run
        if "max_uncoupled" in c:
            pairs_out[-1]["max_uncoupled"] = float(c["max_uncoupled"])
        # `neck_at: {U1: 6.9}` on a pair: the neck's length at the end that stands at that part. A port deep in a ball
        # field needs a neck as long as the field is deep there (at its full width a pair does not pass a ball gap), and
        # the pair's other end none of it: that end keeps the class's `neck.len`
        nat = p.get("neck_at") or {}
        if not isinstance(nat, dict):
            bad = ["neck_at is no mapping of part to length"]
        else:
            at = {q["ref"] for q in m["pads"] if q["net"] == p["p"]}
            bad = [f"{r}: {p['p']} has no pad at that part" for r in nat if str(r) not in at]
            bad += [f"{r}: {v!r} is no length in mm" for r, v in nat.items()
                    if isinstance(v, bool) or not isinstance(v, (int, float)) or v <= 0]
        if bad:  # a neck asked for at a part the pair does not reach is missed late: stop here
            print(f"SPEC_FAIL PAIR_NECK_AT {p['p']}/{p['n']}: {'; '.join(bad)}", file=sys.stderr)
            sys.exit(2)
        if nat:
            pairs_out[-1]["neck_at"] = {str(r): float(v) for r, v in nat.items()}
        # `stations: [J1, "C1+C2"]` on a pair: the parts its line runs from and to, in order ("C1+C2": a station of two parts,
        # one per member). Where the members have more than two pads each (a connector's second pair of pins, a clamp or a
        # bias resistor beside the line) the router plans the pair from station to station; the other pads stay islands
        # of their members, joined by the members' own routes. A part the board does not have stops the router, not the spec
        sts = p.get("stations")
        if sts is not None:
            if (not isinstance(sts, list) or len(sts) < 2 or len(set(map(str, sts))) != len(sts)
                    or any(not isinstance(r, str) or not r for r in sts)):
                print(f"SPEC_FAIL PAIR_STATIONS {p['p']}/{p['n']}: stations is no list of two or more different parts", file=sys.stderr)
                sys.exit(2)
            pairs_out[-1]["stations"] = list(sts)
        for net in (p["p"], p["n"]):
            if npads.get(net, 0) >= 1 and not any(x["name"] == net for x in nets):
                nets.append({"name": net, "width": float(nk["w"]), "neck": float(nk["w"]), "priority": 0.0,
                             "layers": [names.index(l) for l in ls]})
                # a member's via price: the router's plan for the pair takes the larger factor of its two members.
                # The members skip the per-net loop above, so their globs were neither applied nor counted:
                # via_cost_mult inf on a pair's members stopped the spec as matching no routed net, and without that
                # check the plan would have had factor 1 (a ten-layer board's USB 3 pair, 2026-12-10)
                via_factor(net, nets[-1])
    gone = sorted(str(g) for g in vmult if g not in vmult_used)
    if gone:  # a stale or mistyped list must not pass silently
        print(f"SPEC_FAIL VIA_COST_MULT_NET {', '.join(gone)}: routes.yaml via_cost_mult is for routed nets - these match "
              f"no net the router gets (not on the board, a plane net, or taken by an earlier entry)", file=sys.stderr)
        sys.exit(2)
    # plane nets: pcbr finds their copper islands without a via into the plane itself (spec `planes`); explicit
    # stitches only on request (--stitch-fail: the pads the build found no stitching via for)
    stitches = []
    ps_path = os.path.join(a.board, "run", "state", "placement_status.json")
    if os.path.exists(ps_path) and a.stitch_fail:
        pads_by = {(p["ref"], p["num"]): p for p in m["pads"]}
        for rp in json.load(open(ps_path)).get("stitch_fail", []):
            ref, num = rp.split(".", 1)
            p = pads_by.get((ref, num))
            if p and p["net"]:
                stitches.append({"net": p["net"], "pad": rp, "width": float((rs.get("widths") or {}).get(p["net"], 0.0))})
    # escape fan-outs (routes.yaml `fanout: {ref, nets: [prefixes]}`): the listed nets' pads on that part (a BGA whose
    # transplanted escapes end side by side) each get a via of their own before the main negotiation
    fanout = []
    fo = rs.get("fanout") or {}
    routed = {x["name"] for x in nets}
    for p in m["pads"]:
        if p["ref"] == fo.get("ref") and p["net"] in routed and any(p["net"].startswith(q) for q in fo.get("nets", [])):
            fanout.append({"net": p["net"], "pad": f'{p["ref"]}.{p["num"]}'})
    # nets routed with the pair members (phase 0b): routes.yaml early_nets, plus (early_neighbours: REF) every net whose
    # pad on that part neighbours (<= 0.75 mm, the BGA's diagonal) a pair member's or an early net's pad - routed
    # afterwards, the pairs wall such escapes in (run 24: PMIC_STBY_REQ at A26, next to the PCIe ref clock)
    early = [n for n in rs.get("early_nets") or [] if n in routed]
    eref = rs.get("early_neighbours")
    if eref:
        seeds = pairs | set(early)
        ref_pads = [p for p in m["pads"] if p["ref"] == eref and p["net"]]
        hot = [p["pos"] for p in ref_pads if p["net"] in seeds]
        for p in ref_pads:
            if p["net"] in routed and p["net"] not in seeds and p["net"] not in early and \
                    any(abs(p["pos"][0] - q[0]) <= 0.75 and abs(p["pos"][1] - q[1]) <= 0.75 for q in hot):
                early.append(p["net"])
    params = dict(DEFAULT_PARAMS, **(rs.get("pcbr") or {}))
    for kv in a.set or []:
        k, v = kv.split("=", 1)
        params[k] = yaml.safe_load(v)
    # pairs that have to be longer than other nets by a margin (routes.yaml pair_lengths: {name, pair: <one of its nets>,
    # over: [globs], by: mm, aim: mm}): pcbr bends both members together where they run side by side, up to `aim`
    # (default `by`), and says SHORT under `by`. DDR3: the clock has to reach the memory after the strobes
    pair_len = []
    for pl in rs.get("pair_lengths") or []:
        pr_ = next((p for p in pairs_out if pl["pair"] in (p["p"], p["n"])), None)
        over = sorted(n for n in npads if any(fnmatch.fnmatch(n, g) for g in pl["over"]))
        if pr_ is None or not over:  # a stale or mistyped rule must not pass silently
            print(f"SPEC_FAIL PAIR_LENGTHS {pl.get('name')}: "
                  + (f"no pair has the net {pl['pair']}" if pr_ is None else f"no net of the board matches {pl['over']}")
                  + " (routes.yaml pair_lengths)", file=sys.stderr)
            sys.exit(2)
        entry = {"name": pl["name"], "p": pr_["p"], "n": pr_["n"], "over": over, "by": float(pl["by"]),
                 "aim": float(pl.get("aim", pl["by"]))}
        # the rule measured as a length group is (ps: true - by / aim in ps, needs delay; between: [[parts], [parts]] -
        # pad to pad; offsets: {<net>: number} - what each net carries besides its copper, a part's package trace). A
        # clock that has to arrive 150 ps after the strobes AT the memory is a rule in time, ball to ball, package
        # traces counted: in mm over whole nets a ten-layer board's clock came out 85 ps after where 150 was meant
        rule_nets = [pr_["p"], pr_["n"]] + over
        if pl.get("ps"):
            entry["ps"] = True
        bt = pl.get("between")
        if bt is not None:
            ok = (isinstance(bt, list) and len(bt) == 2
                  and all(isinstance(s, list) and s and all(isinstance(r, str) for r in s) for s in bt))
            refs = {n: {p["ref"] for p in m["pads"] if p["net"] == n} for n in rule_nets}
            bad = [n for n in rule_nets if any(not (refs[n] & set(side)) for side in bt)] if ok else []
            if not ok or bad:
                print(f"SPEC_FAIL PAIR_LENGTH_BETWEEN {pl['name']}: "
                      + (f"no pad on one of the two sides {bt} for {bad}" if ok else
                         "between takes two lists of part references, [[U1], [U2, U3]]")
                      + " (routes.yaml pair_lengths)", file=sys.stderr)
                sys.exit(2)
            entry["between"] = bt
        off = pl.get("offsets")
        if off is not None:
            ok = isinstance(off, dict) and off and all(isinstance(v, (int, float)) and not isinstance(v, bool) for v in off.values())
            missing = [n for n in rule_nets if n not in off] if ok else []
            extra = sorted(k for k in off if k not in rule_nets) if ok else []
            if not ok or missing or extra:
                print(f"SPEC_FAIL PAIR_LENGTH_OFFSETS {pl['name']}: "
                      + ("offsets takes {<net>: number} for every net of the rule (the pair's two and over's)" if not ok else
                         "; ".join(filter(None, [f"no offset for {missing}" if missing else "",
                                                 f"offsets for nets that are not in the rule {extra}" if extra else ""])))
                      + " (routes.yaml pair_lengths)", file=sys.stderr)
                sys.exit(2)
            entry["offsets"] = {n: float(v) for n, v in off.items()}
        if any(k in entry for k in ("ps", "between", "offsets")):
            # a router built before these keys skips them (serde) and would read `by: 155` ps as 155 mm over whole
            # nets: the margin of such a rule goes out as by_<unit> / aim_<unit>, so an old binary finds no `by` and
            # stops on the spec (pcbr's model reads both names)
            u_ = "ps" if entry.get("ps") else "mm"
            entry[f"by_{u_}"], entry[f"aim_{u_}"] = entry.pop("by"), entry.pop("aim")
        pair_len.append(entry)
    # length groups measured in time (length_groups[].ps: true) need the signal's speed: routes.yaml
    # delay: {via_ps_mm: <ps per mm of via barrel>, layers: {<copper layer>: {ps_mm: <ps per mm of track>, z: <depth mm>}}}
    # with every copper layer of the board named (a via's barrel between two layers is the difference of their depths)
    delay, dl = None, rs.get("delay")
    ps_groups = [lg["name"] for lg in rs.get("length_groups") or [] if lg.get("ps")]
    ps_pairs = [pl["name"] for pl in rs.get("pair_lengths") or [] if pl.get("ps")]
    if dl:
        lay = dl.get("layers") or {}
        bad = [n for n in names if n not in lay] + [n for n in lay if n not in names]
        if bad or "via_ps_mm" not in dl or any(set(lay[n]) != {"ps_mm", "z"} for n in names if n in lay):
            print(f"SPEC_FAIL DELAY: routes.yaml delay takes via_ps_mm and layers with {{ps_mm, z}} for each copper layer "
                  f"of the board {names}" + (f"; missing or unknown: {bad}" if bad else ""), file=sys.stderr)
            sys.exit(2)
        delay = {"layer_ps_mm": [float(lay[n]["ps_mm"]) for n in names], "layer_z": [float(lay[n]["z"]) for n in names],
                 "via_ps_mm": float(dl["via_ps_mm"])}
    elif ps_groups:
        print(f"SPEC_FAIL DELAY: length groups {ps_groups} are measured in time (ps: true) and routes.yaml has no delay "
              "({via_ps_mm, layers: {<copper layer>: {ps_mm, z}}})", file=sys.stderr)
        sys.exit(2)
    elif ps_pairs:
        print(f"SPEC_FAIL DELAY: pair lengths {ps_pairs} are measured in time (ps: true) and routes.yaml has no delay "
              "({via_ps_mm, layers: {<copper layer>: {ps_mm, z}}})", file=sys.stderr)
        sys.exit(2)
    kept_fills = sorted(n for n in npads if n not in planes and any(fnmatch.fnmatch(n, g) for g in rs.get("keep_fills") or []))
    try:
        kf_edge = keep_fill_edge(rs.get("keep_fill_edge"), kept_fills)
    except ValueError as e:
        print(f"SPEC_FAIL KEEP_FILL_EDGE: routes.yaml keep_fill_edge: {e}", file=sys.stderr)
        sys.exit(2)
    try:
        phc = pad_hole_clearance(rs.get("pad_hole_clearance"))
    except (ValueError, TypeError) as e:
        print(f"SPEC_FAIL PAD_HOLE_CLEARANCE: routes.yaml pad_hole_clearance: {e}", file=sys.stderr)
        sys.exit(2)
    try:
        pcl, pcl_skip = pad_clearance(rs.get("pad_clearance"), {p["ref"] for p in m["pads"]})
    except (ValueError, TypeError) as e:
        print(f"SPEC_FAIL PAD_CLEARANCE: routes.yaml pad_clearance: {e}", file=sys.stderr)
        sys.exit(2)
    # a group measured pad to pad (length_groups[].between: [[parts], [parts]]): every net of it needs a pad on a part of
    # each list - the way between the two is what is measured and bent, a branch off it does not count
    net_refs = {}
    for p in m["pads"]:
        net_refs.setdefault(p["net"], set()).add(p["ref"])
    for lg in rs.get("length_groups") or []:
        bt = lg.get("between")
        if bt is None:
            continue
        ok = (isinstance(bt, list) and len(bt) == 2
              and all(isinstance(s, list) and s and all(isinstance(r, str) for r in s) for s in bt))
        gn = sorted(n for n in npads if any(fnmatch.fnmatch(n, g) for g in lg["nets"]))
        bad = [n for n in gn if any(not (net_refs.get(n, set()) & set(side)) for side in bt)] if ok else []
        if not ok or bad:
            print(f"SPEC_FAIL LENGTH_GROUP_BETWEEN {lg['name']}: "
                  + (f"no pad on one of the two sides {bt} for {bad}" if ok else
                     "between takes two lists of part references, [[U1], [U2, U3]]")
                  + " (routes.yaml length_groups)", file=sys.stderr)
            sys.exit(2)
    # a group's offsets (length_groups[].offsets: {<net>: mm, or ps with ps: true}): what each member carries besides its
    # copper on the board - a part's package trace. Every member gets one, and only members: a bus matched "with its
    # package delays" where one line's was left out would be matched to a number that means nothing
    for lg in rs.get("length_groups") or []:
        off = lg.get("offsets")
        if off is None:
            continue
        gn = sorted(n for n in npads if any(fnmatch.fnmatch(n, g) for g in lg["nets"]))
        ok = isinstance(off, dict) and off and all(isinstance(v, (int, float)) and not isinstance(v, bool) for v in off.values())
        missing = [n for n in gn if n not in off] if ok else []
        extra = sorted(k for k in off if k not in gn) if ok else []
        if not ok or missing or extra:
            print(f"SPEC_FAIL LENGTH_GROUP_OFFSETS {lg['name']}: "
                  + ("offsets takes {<net>: number} for every net of the group" if not ok else
                     "; ".join(filter(None, [f"no offset for {missing}" if missing else "",
                                             f"offsets for nets that are not in the group {extra}" if extra else ""])))
                  + " (routes.yaml length_groups)", file=sys.stderr)
            sys.exit(2)
    out = {"res": float(rs["grid"]), "route_layers": route_layers, "layer_cost": [1.0] * len(route_layers),
           "clearance": float(rs["clearance"]), "quant": float(rs.get("quant", 0.008)),
           "neck_len": float(rs.get("neck_len", 1.0)), "via_d": float(rs["via"]["diameter"]),
           "via_drill": float(rs["via"]["drill"]), "nets": nets, "params": params, "pairs": pairs_out,
           "stitches": stitches, "stitch_width": float(rs.get("stitch_width", 0.2)), "fanout": fanout,
           "early": early, "fanout_keep": float(fo.get("keep", 0.0)),
           "planes": sorted(p for p in planes if npads.get(p, 0) >= 1),
           "plane_widths": {p: float(widths[p]) for p in planes if p in widths},
           "yield_nets": [n for n in rs.get("yield_nets") or [] if n not in planes],
           # fills no other net's via may cut (routes.yaml keep_fills: [globs]); a plane's fill gives way by design
           "keep_fills": kept_fills,
           # a kept fill lets another net's via in where that many mm of its own copper stay between the via's keep-out
           # and the fill's edge (routes.yaml keep_fill_edge: a number, or {glob: mm | none}); no entry: no via at all
           "keep_fill_edge": kf_edge,
           # reference planes per routing layer (routes.yaml ref_planes {layer: [layers]}, else the neighbouring copper layers
           # that are not routed on and carry zones) and the nets that must stay over one (pair members always,
           # routes.yaml ref_nets: [globs])
           "ref_layers": ref_layers(rs, names, route_layers, m),
           # via types besides the through via (routes.yaml vias: [{name, diameter, drill, from, to, cost}])
           "via_types": [{"name": v.get("name", ""), "d": float(v["diameter"]), "drill": float(v["drill"]),
                          "top": names.index(v["from"]), "bottom": names.index(v["to"]), "cost": float(v.get("cost", 1.0))}
                         for v in rs.get("vias") or []],
           "ref_nets": sorted(n for n in npads if any(fnmatch.fnmatch(n, g) for g in rs.get("ref_nets") or [])),
           # vias in / touching SMD pads (filled and capped: free at JLC on 6+ copper layers, a paid process on 2 / 4);
           # allowed unless routes.yaml says no - the board-f adapters' inner connector row has no other way out
           "via_in_pad": bool(rs.get("via_in_pad", True)),
           # hole rim to hole rim between a new via and a pad's hole, mm (routes.yaml pad_hole_to_hole; JLC lists "Pad
           # Hole-to-Hole Spacing 0.45 mm" beside "Via Hole-to-Hole Spacing 0.2 mm"); 0: the board's hole-to-hole rule
           "pad_hole_to_hole": float(rs.get("pad_hole_to_hole", 0.0)),
           # other nets' copper to the hole rim of a plated pad, mm, [outer layers, inner layers] (routes.yaml
           # pad_hole_clearance: a number or {outer:, inner:}; JLC lists "PTH to Track 0.28mm" and "Inner layer PTH pad
           # hole to copper clearance 0.3mm" beside "Via hole to Track 0.2mm"); a new via's hole keeps the same from a
           # plated pad's copper, as KiCad's custom rule for these holes reads. 0: the board's hole clearance
           "pad_hole_clearance": phc,
           # another net's track or new via to a pad's copper, mm (routes.yaml pad_clearance: a number, or {mm:,
           # except: [parts]}; JLC lists "Pad to track clearance 0.1mm ... Min. 0.09 mm locally for BGA pads" beside a
           # track spacing of 0.09): the pads of the parts left out keep the clearance. 0: the clearance at every pad
           "pad_clearance": pcl, "pad_clearance_skip": pcl_skip,
           # a fab's same-net track spacing, mm (routes.yaml same_net_spacing; JLC lists 0.25): the least gap between
           # two tracks of one net that do not join - the length bumps' legs keep it. bin/check judges the routed
           # board with tools/samenet.py when the key is set. 0: no rule
           "same_net_spacing": float(rs.get("same_net_spacing") or 0.0),
           # nets whose slots the router does not fill with copper (routes.yaml same_net_no_fill: [globs] - a sense
           # line that runs beside its own supply track is to stay apart from it); the check names them instead
           "same_net_no_fill": sorted(n for n in npads if any(fnmatch.fnmatch(n, g) for g in rs.get("same_net_no_fill") or [])),
           # length matching of groups (routes.yaml length_groups: {name, nets: [globs], max_delta mm})
           # `reserve` mm: short nets are brought to the longest - max_delta + reserve (left out: only nets outside
           # the tolerance, to its middle) - for a bus measured against its clock pair, named among the nets
           "length_groups": [dict({"name": lg["name"], "max_delta": float(lg["max_delta"]),
                                   "nets": sorted(n for n in npads if any(fnmatch.fnmatch(n, g) for g in lg["nets"]))},
                                  **({"reserve": float(lg["reserve"])} if "reserve" in lg else {}),
                                  # ps: true - the group is measured in time (routes.yaml delay), max_delta and reserve in ps
                                  **({"ps": True} if lg.get("ps") else {}),
                                  # between: [[parts], [parts]] - measured pad to pad between a part of each list
                                  **({"between": lg["between"]} if lg.get("between") else {}),
                                  # offsets: {net: mm or ps} - added to each member's measure (a part's package trace)
                                  **({"offsets": {n: float(v) for n, v in lg["offsets"].items()}} if lg.get("offsets") else {}))
                             for lg in rs.get("length_groups") or []],
           "pair_lengths": pair_len}
    if delay:
        out["delay"] = delay
    # a hole distance the board's custom rules ask beyond what the router keeps: said here, before hours of routing -
    # KiCad's DRC of the routed board finds each case, the router cannot know a rule it was not given
    brules = m.get("rules", {})
    hc, hh = float(brules.get("hole_clearance", 0.0)), float(brules.get("hole_to_hole", 0.0))
    for name, kind, lay, mm_ in custom_hole_rules(a.board):
        if kind == "hole_clearance":
            key, have = "pad_hole_clearance", max(hc, phc[{"outer": 0, "inner": 1}[lay]] if lay else min(phc))
        else:
            key, have = "pad_hole_to_hole", max(hh, out["pad_hole_to_hole"])
        if mm_ > have + 1e-9:
            print(f'SPEC_WARN CUSTOM_RULE "{name}": {kind} {mm_:g} mm'
                  + (f" ({lay} layers)" if lay else "") + f", the router keeps {have:g} mm - routes.yaml {key} "
                  + ("is not set" if rs.get(key) is None else f"is {rs.get(key)}")
                  + ": new vias and tracks can break this rule of project/board.kicad_dru")
    # the same for a clearance the custom rules ask at pads (a fab's "pad to track clearance" above its track spacing)
    for name, mm_ in custom_pad_rules(a.board):
        have = max(out["clearance"], pcl)
        if mm_ > have + 1e-9:
            print(f'SPEC_WARN CUSTOM_RULE "{name}": clearance {mm_:g} mm at pads, the router keeps {have:g} mm - '
                  "routes.yaml pad_clearance " + ("is not set" if rs.get("pad_clearance") is None else f"is {rs.get('pad_clearance')}")
                  + ": new tracks can break this rule of project/board.kicad_dru")
    if rs.get("pad_clearance") is not None and pcl <= out["clearance"] + 1e-9:
        print(f"SPEC_WARN PAD_CLEARANCE: routes.yaml pad_clearance {pcl:g} mm is not more than the clearance "
              f"{out['clearance']:g} - the clearance holds at every pad")
    # the routes against the board's own minimums (its project file, as the model carries them). Copper under them
    # never passes the board's DRC - and a board copy that lost its project file carries KiCad's defaults: the router
    # then also keeps the defaults' hole distances and reports nets "without a path" that have one by the board's
    # rules (a ten-layer board's step ran 33 minutes at 0.25 mm hole clearance for the board's 0.2). Said here, in
    # seconds: put the board's rule files next to the copy (tools/drc_rules.py --beside)
    under = []
    narrow = min(((min(float(n["width"]), float(n.get("neck", n["width"]))), n["name"]) for n in nets), default=None)
    if narrow and narrow[0] < float(brules.get("min_width", 0.0)) - 1e-9:
        under.append(f"tracks down to {narrow[0]:g} mm ({narrow[1]}) under the minimum track width {brules['min_width']:g}")
    vd = min([out["via_d"]] + [v["d"] for v in out["via_types"]])
    vdr = min([out["via_drill"]] + [v["drill"] for v in out["via_types"]])
    if vd < float(brules.get("min_via_d", 0.0)) - 1e-9:
        under.append(f"vias of {vd:g} mm under the minimum via diameter {brules['min_via_d']:g}")
    if vdr < float(brules.get("min_drill", 0.0)) - 1e-9:
        under.append(f"via holes of {vdr:g} mm under the minimum hole {brules['min_drill']:g}")
    if under:
        print("SPEC_FAIL BOARD_RULES: the routes ask for " + "; ".join(under) + " - the board's own rules (its project "
              "file, as the model carries them). A copy of a board without the board's .kicad_pro next to it carries "
              "KiCad's defaults (tools/drc_rules.py --beside <board> <copy> puts the rule files there); else the "
              "board's rules or routes.yaml are to change", file=sys.stderr)
        sys.exit(2)
    bcl = max(float(brules.get("clearance", 0.0)), float(brules.get("netclass_clearance", 0.0)))
    if out["clearance"] < bcl - 1e-9:
        print(f"SPEC_WARN BOARD_RULES: routes.yaml clearance {out['clearance']:g} mm, the board's rules ask {bcl:g} "
              f"(minimum clearance {float(brules.get('clearance', 0.0)):g}, Default net class "
              f"{float(brules.get('netclass_clearance', 0.0)):g}) - KiCad's DRC of the routed board judges by the board's")
    json.dump(out, open(a.spec, "w"), indent=1)
    if a.stitch_only:
        # pairs: only the channels with an open member (the flow has taken their routed copper off): routed again as
        # pairs, the rest of the board their walls; every other pair member is a lone net here (complete, so left alone)
        again = {p["p"] for p in open_pairs(rs, a.drc, npads)}
        out.update({"pairs": [p for p in pairs_out if p["p"] in again], "fanout": [], "early": []})
        # a clean-up pass, not the main routing: short (a 10-layer board: 224 s re-negotiating a net phase 1 left open)
        out["params"].update(max_iters=min(int(params["max_iters"]), 15), trials=0, rrr_s=min(float(params.get("rrr_s", 300)), 30.0),
                             candidates=1)
        # KiCad's word: every plane-net pad its DRC reports unconnected gets an explicit stitch (pcbr's island merge
        # through the outer-layer pours is more generous than KiCad's connectivity: DRAM VDD_1V8 balls, run 28)
        if a.drc and os.path.exists(a.drc):
            have = {s_["pad"] for s_ in out["stitches"]}
            for v in json.load(open(a.drc)).get("unconnected_items", []):
                for it in v["items"]:
                    mm = re.match(r"Pad (\S+) \[([^\]]*)\] of (\S+)", it.get("description", ""))
                    if mm and mm.group(2) in planes and f"{mm.group(3)}.{mm.group(1)}" not in have:
                        pid = f"{mm.group(3)}.{mm.group(1)}"
                        out["stitches"].append({"net": mm.group(2), "pad": pid, "width": float(widths.get(mm.group(2), 0.0))})
                        have.add(pid)
        json.dump(out, open(a.spec, "w"), indent=1)
    print(f"SPEC_OK {len(nets)} nets, {len(out['pairs'])} pairs, {len(stitches)} stitches, {len(fanout)} fan-outs, layers {[names[i] for i in route_layers]}, "
          f"grid {out['res']}, width {rs['width']}, clearance {out['clearance']}, planes {out['planes']}, yield {out['yield_nets']}, "
          + (f"kept fills of {len(out['keep_fills'])} nets" + (f" ({len(out['keep_fill_edge'])} with an edge width)" if out["keep_fill_edge"] else "")
             + ", " if out["keep_fills"] else "") +
          f"via-in-pad {'yes' if out['via_in_pad'] else 'no'} -> {a.spec}")


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("spec")
    s.add_argument("board"); s.add_argument("model"); s.add_argument("spec")
    s.add_argument("--only", nargs="+"); s.add_argument("--exclude", nargs="+")
    s.add_argument("--planes", nargs="+", help="extra plane nets (not routed)")
    s.add_argument("--with-pairs", action="store_true", help="route diff-pair members as single nets too")
    s.add_argument("--set", nargs="+", metavar="K=V", help="router params")
    s.add_argument("--stitch-fail", action="store_true", help="explicit stitches for placement_status.json stitch_fail pads")
    s.add_argument("--stitch-only", action="store_true", help="a routed board: no fan-outs / early nets, only what is not joined yet; pairs only where a member is open (--drc)")
    s.add_argument("--drc", help="with --stitch-only: KiCad DRC json; its unconnected plane-net pads get explicit stitches, the channels of its unconnected pair members are routed as pairs")
    s.add_argument("--routes", help="a routes.yaml other than the board's run/routes.yaml (tests)")
    o = sub.add_parser("open-pairs", help="the members of every pair channel with a member the DRC reports unconnected")
    o.add_argument("board"); o.add_argument("model"); o.add_argument("drc")
    o.add_argument("--routes", help="a routes.yaml other than the board's run/routes.yaml (tests)")
    a = ap.parse_args()
    if a.cmd == "spec":
        spec(a)
    elif a.cmd == "open-pairs":
        rp = a.routes or os.path.join(a.board, "run", "routes.yaml")
        rs = (yaml.safe_load(open(rp)) or {}) if os.path.exists(rp) else {}
        npads = {}
        for p in json.load(open(a.model))["pads"]:
            if p["net"]:
                npads[p["net"]] = npads.get(p["net"], 0) + 1
        print(" ".join(n for p in open_pairs(rs, a.drc, npads) for n in (p["p"], p["n"])))


if __name__ == "__main__":
    main()
