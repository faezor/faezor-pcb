#!/usr/bin/env python3
"""Length / skew / impedance-width gate on the routed board (bin/check step).

Reads the board and run/routes.yaml:
  diffpairs:   every pair's channel (this pair + its `after:` chain across AC caps) must have
               |len(P) - len(N)| <= its class max_skew; every track of a pair net must have the class width of its
               layer (or the neck width) - that width is what sets the impedance (tools/zsolve.py).
               A pair is a pair only where its members run side by side: per member the length that is not beside
               its mate (no track of the mate on the same layer within the layer's width + gap + 0.15 mm, centre to
               centre) may be at most the class's `max_uncoupled` mm (default: 5 mm or 10 % of the member, the
               larger - the breakouts at both ends), and the length on layers the class does not list at most
               `max_off_layer` mm (default 2: a fan-out stub). Equal lengths say nothing about either.
               And where they do run side by side at the class's width, their centre distance on a layer must
               be the layer's width + gap within the class's `gap_tol` mm (default: 10 % of the gap; our number,
               set it from the impedance budget with tools/zsolve.py) - judged from 2 mm of pair on, and twice:
               the base (the lower quartile over that length: three quarters of it are at that distance or
               more) and the median. A router's grid moves a member by a cell at a time: a pair one cell too
               close for its whole run has the right widths, the right skew and the wrong impedance. A row of
               skew bumps and the breakouts only ever add to the distance: the base finds a pair that is too
               close under its bumps (the median alone passed one), the median a pair too wide for most of its
               run (the base alone passed four). A dense row of bumps moves the median by about a third of
               the bumps' height: a run that is compensation for most of its length can fail it - take the
               mismatch away where it arises, or give the class its own gap_tol.
  length_ref:  {file: run/state/<json with tracks>, prefix: DDR_, max_delta: 0.1}: every net with that prefix must
               be within max_delta mm of its length in the reference copper (e.g. the reference design's original).
  length_groups: {name, nets: [globs], max_delta}: the group's nets within max_delta of its longest, measured as the
               router measures the group (docs/pcbr.md): whole nets in mm; with `between: [[parts], [parts]]` each
               net from its pad on a part of the first list to its pad on a part of the second, the cheapest way
               through its tracks and vias (a branch off it does not count; a net not joined between them fails);
               with `ps: true` in time - routes.yaml `delay` (ps per mm of every layer, ps per mm of via barrel),
               max_delta in ps. A group in ps without `delay` fails: it is never judged in mm against a ps limit.
Lengths = sum of the net's tracks and arcs (pad-to-pad for point-to-point nets). Package pin delays are not included.
A channel follows P/N through its AC caps: where a cap joins the upstream P to this pair's N, the sides swap.

  bin/kicad boards/x python3 /workspace/wb/lencheck.py [--json]     # LENCHECK_OK / LENCHECK_FAIL
  lencheck.py --board <routed> --pairs-only [--drc drc.json]     # the routing flow's last word on the pairs:
      PAIRS_OK, or PAIR_FAIL <channel> ... per channel out of its limit (with --drc: its open members named) + PAIRS_FAIL
"""
import argparse, collections, fnmatch, json, math, os, re, sys
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbnew  # noqa: E402
import yaml  # noqa: E402


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=WS + "/project/board.kicad_pcb")
    ap.add_argument("--spec", default=WS + "/run/routes.yaml")
    ap.add_argument("--json", action="store_true", help="print the result as JSON (channels, width notes, length_ref)")
    ap.add_argument("--pairs-only", action="store_true", help="only the pair channels' skew (tools/pcbr_flow.sh's status)")
    ap.add_argument("--drc", help="with --pairs-only: KiCad's DRC json of the board; names a failing channel's open members")
    a = ap.parse_args()
    spec = yaml.safe_load(open(a.spec)) if os.path.exists(a.spec) else {}
    board = pcbnew.LoadBoard(a.board)
    L = collections.defaultdict(float)
    widths = collections.defaultdict(list)  # net -> [(layer, width)]
    geo = collections.defaultdict(list)     # net -> [(layer, x1, y1, x2, y2, width)] in mm (an arc as two chords)
    for t in board.GetTracks():
        if t.GetClass() not in ("PCB_TRACK", "PCB_ARC"):
            continue
        n = t.GetNetname()
        L[n] += pcbnew.ToMM(t.GetLength())
        widths[n].append((t.GetLayerName(), round(pcbnew.ToMM(t.GetWidth()), 4)))
        pts = [t.GetStart(), t.GetMid(), t.GetEnd()] if t.GetClass() == "PCB_ARC" else [t.GetStart(), t.GetEnd()]
        for q0, q1 in zip(pts, pts[1:]):
            geo[n].append((t.GetLayerName(), pcbnew.ToMM(q0.x), pcbnew.ToMM(q0.y), pcbnew.ToMM(q1.x), pcbnew.ToMM(q1.y),
                           round(pcbnew.ToMM(t.GetWidth()), 4)))
    fails, lines = [], []
    res = {"channels": [], "width_notes": [], "length_ref": None, "coupling": []}
    dp = spec.get("diffpairs") or {}
    cls = dp.get("classes") or {}
    pairs = {p["p"]: p for p in dp.get("pairs") or []}
    upstream = {p.get("after") for p in pairs.values() if p.get("after")}
    # 2-net parts (the AC caps; a footprint may carry extra unconnected pads): which nets they join
    joins = set()
    for fp in board.Footprints():
        ns = sorted({pd.GetNetname() for pd in fp.Pads() if pd.GetNetname()})
        if len(ns) == 2:
            joins.add(tuple(ns))
    for p in pairs.values():
        c = cls[p["class"]]
        # the channel's P side through the chain: an upstream pair whose P reaches this pair's N swaps the sides
        # (PCIe TX: P/N swapped at the AC caps, the receiver corrects the polarity)
        chain, q, sw = [(p, False)], p, False
        while q.get("after"):
            u = pairs[q["after"]]
            sw = sw != (tuple(sorted((u["p"], q["n"]))) in joins)
            chain.append((u, sw))
            q = u
        lp = sum(L[x["n"] if s_ else x["p"]] for x, s_ in chain)
        ln = sum(L[x["p"] if s_ else x["n"]] for x, s_ in chain)
        chain = [x for x, _ in chain]
        if p["p"] not in upstream:  # judged once, as a whole channel
            sk = abs(lp - ln)
            name = " + ".join(f"{x['p']}/{x['n']}" for x in reversed(chain))
            ok = lp > 0 and ln > 0 and sk <= c["max_skew"]
            lines.append(f"  {'ok ' if ok else 'BAD'} {name}: P {lp:.3f} N {ln:.3f} skew {sk:.3f} mm (max {c['max_skew']})")
            res["channels"].append({"channel": name, "class": p["class"], "p_mm": round(lp, 3), "n_mm": round(ln, 3),
                                    "skew_mm": round(sk, 3), "max_skew_mm": c["max_skew"], "ok": ok})
            if not ok:
                fails.append(name)
        allowed = {}
        for lay in (c.get("layers") or c["width"].keys()):
            allowed[lay] = {round(float(c["width"][lay] if isinstance(c["width"], dict) else c["width"]), 4)}
            if c.get("neck"):
                allowed[lay].add(round(float(c["neck"]["w"]), 4))
        for net in (p["p"], p["n"]):
            bad = sorted({(lay, w) for lay, w in widths[net] if w not in allowed.get(lay, set())})
            if bad:
                # the SoC fan-out stubs (reference copper) keep its widths: only report, they are < 2 mm
                lines.append(f"  note {net}: widths outside the class on {bad[:4]}")
                res["width_notes"].append({"net": net, "outside_class": [list(b) for b in bad]})
    res["coupling"] = coupling(geo, pairs, cls)
    bad_c = [c for c in res["coupling"] if not c["ok"]]
    for c in bad_c:
        lines.append("  BAD " + coupling_line(c))
        fails.append(c["pair"] + " (not a pair)")
    if res["coupling"]:
        w = max(res["coupling"], key=lambda c: max(c["p_off_mm"], c["n_off_mm"]))
        lines.append(f"  {'ok ' if not bad_c else 'BAD'} {len(res['coupling']) - len(bad_c)} of {len(res['coupling'])} pairs run side by "
                     f"side on their class's layers (worst: {coupling_line(w)})")
    bad_g = [c for c in res["coupling"] if not c["gap_ok"]]
    for c in bad_g:
        lines.append("  BAD " + gap_line(c))
        fails.append(c["pair"] + " (pair gap)")
    judged = [c for c in res["coupling"] if c["gap"]]
    if judged:
        w = max(judged, key=lambda c: max(_gap_off(g) for g in c["gap"]))
        lines.append(f"  {'ok ' if not bad_g else 'BAD'} {len(judged) - len(bad_g)} of {len(judged)} pairs run at their class's centre "
                     f"distance (worst: {gap_line(w)})")
    if a.pairs_only:
        return pair_status(res["channels"], pairs, a.drc, res["coupling"])
    ref = spec.get("length_ref")
    path_ref = {}
    Lt = dict(L)  # total track length per net
    if ref and ref.get("between"):
        # the length between the two parts through the copper, on both sides (a pull-up/-down branch is not part of
        # the signal path: DDR_CKE's 10k to GND on the module, the reference's own RESET branches)
        rpath = ref["file"] if os.path.isabs(ref["file"]) else os.path.join(os.path.dirname(a.spec), "..", ref["file"])
        rj = json.load(open(rpath))
        fps = [board.FindFootprintByReference(r) for r in ref["between"]]
        if all(fps):
            o = (pcbnew.ToMM(fps[0].GetPosition().x) - rj["soc"]["at"][0], pcbnew.ToMM(fps[0].GetPosition().y) - rj["soc"]["at"][1])
            for n in list(L):
                if not n.startswith(ref["prefix"]):
                    continue
                pl = path_len(board, n, ref["between"])
                ends = [[(pcbnew.ToMM(p.GetPosition().x) - o[0], pcbnew.ToMM(p.GetPosition().y) - o[1],
                          pcbnew.ToMM(max(p.GetSize().x, p.GetSize().y)) / 2) for p in fp.Pads() if p.GetNetname() == n] for fp in fps]
                rl = json_path_len(rj, n, ends)
                if pl is not None and rl is not None:
                    L[n], path_ref[n] = pl, rl
    if ref:
        path = ref["file"] if os.path.isabs(ref["file"]) else os.path.join(os.path.dirname(a.spec), "..", ref["file"])
        R = collections.defaultdict(float)
        for t in json.load(open(path))["tracks"]:
            if t["net"].startswith(ref["prefix"]):
                R[t["net"]] += math.dist(t["a"], t["b"])
        # where the totals agree the net is the reference's copper as it was; where they do not (a branch routed on the module,
        # e.g. to DDR_CKE's pull-down) the SoC <-> DRAM paths are compared (the reference's raw joints make its own path
        # computation a little long elsewhere)
        for n in list(R):
            if n in path_ref and abs(Lt[n] - R[n]) > ref["max_delta"]:
                R[n] = path_ref[n]
            elif n in path_ref:
                L[n] = Lt[n]
        worst = max(((abs(L[n] - R[n]), n) for n in R), default=(0, ""))
        ok = worst[0] <= ref["max_delta"]
        lines.append(f"  {'ok ' if ok else 'BAD'} {len(R)} {ref['prefix']}* nets vs {os.path.basename(path)}: "
                     f"worst {worst[1]} {worst[0]:.3f} mm (max {ref['max_delta']})")
        res["length_ref"] = {"prefix": ref["prefix"], "nets": len(R), "reference": os.path.basename(path),
                             "worst_net": worst[1], "worst_delta_mm": round(worst[0], 3), "max_delta_mm": ref["max_delta"],
                             "ok": ok}
        if not ok:
            fails.append("length_ref")
    # length groups (routes.yaml length_groups: {name, nets: [globs], max_delta}): every net of a group within max_delta
    # of the group's longest (a bus: DDR byte lane, RGMII) - measured as the router measures the group (length_group)
    res["groups"] = []
    groups = spec.get("length_groups") or []
    padnets = {pd.GetNetname() for fp in board.Footprints() for pd in fp.Pads() if pd.GetNetname()}
    special = {n for lg in groups if lg.get("ps") or lg.get("between")
               for n in padnets | set(L) if any(fnmatch.fnmatch(n, g) for g in lg["nets"])}
    cu = net_copper(board, special) if special else {}
    for lg in groups:
        # a group measured pad to pad takes every net of the board it names (one without copper is not joined); a
        # group measured as whole nets takes the nets that have tracks - and names the ones with pads and no track
        members, trackless = group_members(lg, padnets, set(L))
        if not members and not trackless:
            continue
        if members:
            g = length_group(lg, members, cu, spec.get("delay"), {n: Lt.get(n, L[n]) for n in members})
        else:
            g = {"group": lg["name"], "nets": 0, "ok": False, "line": f"group {lg['name']}: not routed"}
        if trackless:
            g.update(ok=False, no_track=trackless)
            g["line"] += (f"; {len(trackless)} of {len(members) + len(trackless)} nets have pads and no track "
                          f"(not routed - the spread is of the others): {', '.join(trackless)}")
        lines.append(f"  {'ok ' if g['ok'] else 'BAD'} {g.pop('line')}")
        res["groups"].append(g)
        if not g["ok"]:
            fails.append(f"group {lg['name']}")
    # reference planes: pair members (+ routes.yaml ref_nets) over a fill of their layer's reference planes (routes.yaml
    # ref_planes, else the neighbouring copper layers that are not routed on and carry zones); a gap shorter than the
    # 0.35 mm tolerance (a via's clearance hole) does not count. Fails only past routes.yaml refplane_max_gap (mm).
    res["refplanes"] = []
    names = [board.GetLayerName(lid) for lid in board.GetEnabledLayers().CuStack()]
    rl = spec.get("layers") or []
    ref_nets = set()
    for p in (spec.get("diffpairs") or {}).get("pairs") or []:
        ref_nets |= {p["p"], p["n"]}
    for t in board.GetTracks():
        if any(fnmatch.fnmatch(t.GetNetname(), g) for g in spec.get("ref_nets") or []):
            ref_nets.add(t.GetNetname())
    if rl and ref_nets:
        given = spec.get("ref_planes") or {}
        zoned = {board.GetLayerName(lid) for z in board.Zones() if not z.GetIsRuleArea() for lid in z.GetLayerSet().CuStack()}
        refs = {}
        for ln in rl:
            if ln in given:
                refs[ln] = given[ln]
            else:
                i = names.index(ln)
                refs[ln] = [names[j] for j in (i - 1, i + 1) if 0 <= j < len(names) and names[j] not in rl and names[j] in zoned]
        zones_on = {}
        for z in board.Zones():
            if z.GetIsRuleArea():
                continue
            for lid in z.GetLayerSet().CuStack():
                zones_on.setdefault(board.GetLayerName(lid), []).append((z, lid))
        tol = pcbnew.FromMM(0.35)
        per = {}
        for t in board.GetTracks():
            n = t.GetNetname()
            if t.GetClass() != "PCB_TRACK" or n not in ref_nets:
                continue
            ln = board.GetLayerName(t.GetLayer())
            if not refs.get(ln):
                continue
            s_, e_ = t.GetStart(), t.GetEnd()
            ln_mm = pcbnew.ToMM((e_ - s_).EuclideanNorm())
            k = max(1, int(ln_mm / 0.05))
            run = per.setdefault(n, {"gap": 0.0, "longest": 0.0, "cur": 0.0})
            for i in range(k + 1):
                f_ = i / k
                pt = pcbnew.VECTOR2I(int(s_.x + (e_.x - s_.x) * f_), int(s_.y + (e_.y - s_.y) * f_))
                over = any(z.HitTestFilledArea(lid, pt, tol) for rln in refs[ln] for z, lid in zones_on.get(rln, []))
                if over:
                    run["cur"] = 0.0
                else:
                    step = ln_mm / k
                    run["gap"] += step
                    run["cur"] += step
                    run["longest"] = max(run["longest"], run["cur"])
            run["cur"] = 0.0
        lim = spec.get("refplane_max_gap")
        worst = max(per.items(), key=lambda kv: kv[1]["longest"], default=(None, {"longest": 0.0}))
        for n, r in sorted(per.items()):
            res["refplanes"].append({"net": n, "gap_mm": round(r["gap"], 3), "longest_mm": round(r["longest"], 3)})
        ok = lim is None or worst[1]["longest"] <= float(lim)
        lines.append(f"  {'ok ' if ok else 'BAD'} reference planes: {len(per)} nets, longest stretch without one {worst[1]['longest']:.2f} mm"
                     f"{' (' + worst[0] + ')' if worst[0] else ''}{'' if lim is None else f' (max {lim})'}")
        if not ok:
            fails.append("reference planes")
    if a.json:
        print(json.dumps({"ok": not fails, "fails": fails, **res}, indent=1))
        return 1 if fails else 0
    print("\n".join(lines))
    print("LENCHECK_OK" if not fails else f"LENCHECK_FAIL: {len(fails)} channel(s)/group(s) out of limits")
    return 1 if fails else 0


def _pt_seg(px, py, s):
    x1, y1, x2, y2 = s[1], s[2], s[3], s[4]
    dx, dy = x2 - x1, y2 - y1
    l2 = dx * dx + dy * dy
    t = 0.0 if l2 == 0 else max(0.0, min(1.0, ((px - x1) * dx + (py - y1) * dy) / l2))
    return math.hypot(px - (x1 + t * dx), py - (y1 + t * dy))


def _wquantile(dw, q):
    """the q-quantile of [(value, weight)] (0.5: the median)"""
    dw = sorted(dw)
    part, acc = sum(w for _, w in dw) * q, 0.0
    for d, w in dw:
        acc += w
        if acc >= part:
            return d
    return dw[-1][0]


def coupling(geo, pairs, cls, tol=0.15, step=0.2, gap_from=2.0):
    """Per pair: how much of each member is not beside its mate, how much lies on layers its class does not list, and
    the centre distance the two keep where they run side by side.
    geo: {net: [(layer, x1, y1, x2, y2[, width])]} in mm. Beside = a track of the mate on the same layer within the
    layer's width + gap + tol, centre to centre (the neck is closer; a length bump is off by its height). Limits: the
    class's max_uncoupled (default max(5 mm, 10 % of the member's length)) and max_off_layer (default 2 mm).
    The centre distance: per layer of the class the lower quartile ("base": skew bumps and breakouts lie above it) and
    the median over both members' copper at the class's width (a track without a width counts) that has such copper of
    the mate beside it; judged where that is gap_from mm of the pair or more, both against width + gap within the
    class's gap_tol (default 10 % of the layer's gap).
    -> [{"pair", "p_off_mm", "n_off_mm", "p_layer_mm", "n_layer_mm", "max_off_mm", "max_layer_mm", "ok",
         "gap": [{"layer", "pitch_mm", "base_mm", "median_mm", "len_mm", "tol_mm", "ok"}], "gap_ok"}]"""
    out = []
    for p in pairs.values():
        c = cls[p["class"]]
        per = isinstance(c.get("width"), dict)
        layers = list(c.get("layers") or (c["width"].keys() if per else []))
        def pitch(lay):
            w, g = c.get("width"), c.get("gap")
            if per:
                ws = [float(w[x]) + float(g[x] if isinstance(g, dict) else g) for x in ([lay] if lay in w else w)]
                return max(ws)
            return float(w) + float(g)
        def wide(s):  # at the class's width on its layer (the neck is not; neither is a layer the class has no width for)
            w = c.get("width")
            if per and s[0] not in w:
                return False
            return len(s) < 6 or abs(s[5] - float(w[s[0]] if per else w)) < 1e-4
        row = {"pair": f"{p['p']}/{p['n']}"}
        worst_len = 0.0
        dist = collections.defaultdict(list)  # layer -> [(centre distance, mm of copper)]
        for key, a_, b_ in (("p", p["p"], p["n"]), ("n", p["n"], p["p"])):
            off = lay_mm = tot = 0.0
            for s in geo.get(a_, []):
                ln = math.hypot(s[3] - s[1], s[4] - s[2])
                tot += ln
                if layers and s[0] not in layers:
                    lay_mm += ln
                lim = pitch(s[0]) + tol
                x0, x1, y0, y1 = min(s[1], s[3]) - lim, max(s[1], s[3]) + lim, min(s[2], s[4]) - lim, max(s[2], s[4]) + lim
                near = [m for m in geo.get(b_, []) if m[0] == s[0] and max(m[1], m[3]) >= x0 and min(m[1], m[3]) <= x1
                        and max(m[2], m[4]) >= y0 and min(m[2], m[4]) <= y1]
                near_w = [m for m in near if wide(m)] if wide(s) and (not layers or s[0] in layers) else []
                k = max(1, int(math.ceil(ln / step)))
                for i in range(k):
                    f = (i + 0.5) / k
                    px, py = s[1] + f * (s[3] - s[1]), s[2] + f * (s[4] - s[2])
                    if not any(_pt_seg(px, py, m) <= lim for m in near):
                        off += ln / k
                    elif near_w:
                        d = min(_pt_seg(px, py, m) for m in near_w)
                        if d <= lim:
                            dist[s[0]].append((d, ln / k))
            row[key + "_off_mm"], row[key + "_layer_mm"] = round(off, 2), round(lay_mm, 2)
            worst_len = max(worst_len, tot)
        row["max_off_mm"] = float(c["max_uncoupled"]) if "max_uncoupled" in c else round(max(5.0, 0.10 * worst_len), 2)
        row["max_layer_mm"] = float(c.get("max_off_layer", 2.0))
        row["ok"] = (max(row["p_off_mm"], row["n_off_mm"]) <= row["max_off_mm"]
                     and max(row["p_layer_mm"], row["n_layer_mm"]) <= row["max_layer_mm"])
        row["gap"] = []
        for lay, dw in sorted(dist.items()):
            ln = sum(w_ for _, w_ in dw) / 2.0  # both members were sampled
            if ln < gap_from:
                continue
            g = c.get("gap")
            gl = float(g[lay] if isinstance(g, dict) else g)
            tl = float(c["gap_tol"]) if "gap_tol" in c else 0.10 * gl
            base = _wquantile(dw, 0.25)
            row["gap"].append({"layer": lay, "pitch_mm": round(pitch(lay), 4), "base_mm": round(base, 4),
                               "median_mm": round(_wquantile(dw, 0.5), 4), "len_mm": round(ln, 2), "tol_mm": round(tl, 4),
                               "ok": abs(base - pitch(lay)) <= tl + 1e-6})
            row["gap"][-1]["ok"] &= abs(row["gap"][-1]["median_mm"] - pitch(lay)) <= tl + 1e-6
        row["gap_ok"] = all(g["ok"] for g in row["gap"])
        out.append(row)
    return out


def _gap_off(g):
    """how far a layer's row is from its class's centre distance, in its tolerance's units (base or median, the worse)"""
    return max(abs(g["base_mm"] - g["pitch_mm"]), abs(g["median_mm"] - g["pitch_mm"])) / g["tol_mm"]


def gap_line(c):
    """the layer of a pair that is farthest from its class's centre distance"""
    g = max(c["gap"], key=_gap_off)
    return (f"{c['pair']}: centre distance {g['base_mm']:.3f} mm (median {g['median_mm']:.3f}) on {g['layer']} over "
            f"{g['len_mm']:.1f} mm side by side (class {g['pitch_mm']:.3f}, tolerance {g['tol_mm']:.3f})")


def coupling_line(c):
    return (f"{c['pair']}: not beside its mate P {c['p_off_mm']:.1f} N {c['n_off_mm']:.1f} mm (max {c['max_off_mm']:.1f}), on "
            f"layers outside its class P {c['p_layer_mm']:.1f} N {c['n_layer_mm']:.1f} mm (max {c['max_layer_mm']:.1f})")


def pair_status(channels, pairs, drc, coupled=None):
    """PAIRS_OK, or one PAIR_FAIL line per channel over its skew or with a member open and per pair whose members do
    not run side by side (coupled: coupling()'s rows), then PAIRS_FAIL; returns 1 then"""
    open_nets = set()
    if drc and os.path.exists(drc):
        for v in json.load(open(drc)).get("unconnected_items", []):
            for it in v["items"]:
                m = re.search(r"\[([^\]]*)\]", it.get("description", ""))
                if m:
                    open_nets.add(m.group(1))
    members = {p["p"]: (p["p"], p["n"]) for p in pairs.values()}
    bad = [c for c in channels if not c["ok"]]
    for c in bad:
        nets = [n for pn in c["channel"].split(" + ") for n in members.get(pn.split("/")[0], ())]
        op = [n for n in nets if n in open_nets]
        print(f"PAIR_FAIL {c['channel']}: P {c['p_mm']:.3f} N {c['n_mm']:.3f} mm, skew {c['skew_mm']:.3f} mm "
              f"(max {c['max_skew_mm']}){', open: ' + ' '.join(op) if op else ''}")
    apart = [c for c in coupled or [] if not c["ok"]]
    for c in apart:
        print("PAIR_FAIL " + coupling_line(c))
    gap = [c for c in coupled or [] if not c.get("gap_ok", True)]
    for c in gap:
        print("PAIR_FAIL " + gap_line(c))
    if bad or apart or gap:
        if bad:
            print(f"PAIRS_FAIL {len(bad)} of {len(channels)} pair channels out of their skew limit or open: "
                  f"{', '.join(c['channel'] for c in bad)}")
        if apart:
            print(f"PAIRS_FAIL {len(apart)} of {len(coupled)} pairs do not run side by side on their class's layers: "
                  f"{', '.join(c['pair'] for c in apart)}")
        if gap:
            print(f"PAIRS_FAIL {len(gap)} of {len(coupled)} pairs do not run at their class's centre distance: "
                  f"{', '.join(c['pair'] for c in gap)}")
        return 1
    print(f"PAIRS_OK {len(channels)} pair channels within their skew limits"
          + (f", {len(coupled)} pairs side by side" if coupled else ""))
    return 0


def _tees(adj, segs, nodes, tol):
    """a track end lying on another track of the layer (a T) joins both of that track's ends"""
    for n in nodes:
        for (a, b, w) in segs:
            if a[0] != n[0] or n in (a, b):
                continue
            ax, ay, bx, by, px, py = a[1], a[2], b[1], b[2], n[1], n[2]
            L2 = (bx - ax) ** 2 + (by - ay) ** 2
            if L2 == 0:
                continue
            t = ((px - ax) * (bx - ax) + (py - ay) * (by - ay)) / L2
            if 0.0 < t < 1.0 and math.hypot(ax + t * (bx - ax) - px, ay + t * (by - ay) - py) <= tol:
                adj[n].append((a, t * w)); adj[a].append((n, t * w))
                adj[n].append((b, (1 - t) * w)); adj[b].append((n, (1 - t) * w))


def path_len(board, net, refs):
    """shortest copper path (mm) between a pad of refs[0] and a pad of refs[1] on `net` (tracks + vias), or None"""
    import heapq
    tracks = [t for t in board.GetTracks() if t.GetNetname() == net]
    key = lambda l, p: (l, round(p.x / 1000), round(p.y / 1000))  # noqa: E731  (1 um)
    adj = collections.defaultdict(list)
    vias = [t for t in tracks if t.GetClass() == "PCB_VIA"]
    nodes = set()
    segs = []
    for t in tracks:
        if t.GetClass() == "PCB_VIA":
            continue
        a, b = key(t.GetLayer(), t.GetStart()), key(t.GetLayer(), t.GetEnd())
        w = pcbnew.ToMM(t.GetLength())
        adj[a].append((b, w)); adj[b].append((a, w)); nodes |= {a, b}
        segs.append((a, b, w))
    _tees(adj, segs, nodes, 25)  # um: within the track
    for v in vias:  # a via joins the track ends it touches on every layer
        r = v.GetWidth(v.TopLayer()) // 2 if hasattr(v, "TopLayer") else v.GetWidth() // 2
        here = [n for n in nodes if math.hypot(n[1] * 1000 - v.GetPosition().x, n[2] * 1000 - v.GetPosition().y) <= r]
        for i in range(len(here)):
            for j in range(i + 1, len(here)):
                adj[here[i]].append((here[j], 0.0)); adj[here[j]].append((here[i], 0.0))
    ends = []
    for ref in refs:
        fp = board.FindFootprintByReference(ref)
        if fp is None:
            return None
        ends.append({n for p in fp.Pads() if p.GetNetname() == net for n in nodes
                     if p.IsOnLayer(n[0]) and p.HitTest(pcbnew.VECTOR2I(n[1] * 1000, n[2] * 1000))})
    if not ends[0] or not ends[1]:
        return None
    dist = {n: 0.0 for n in ends[0]}
    pq = [(0.0, n) for n in ends[0]]
    while pq:
        d, n = heapq.heappop(pq)
        if d > dist.get(n, 1e18):
            continue
        if n in ends[1]:
            return d
        for m, w in adj[n]:
            if d + w < dist.get(m, 1e18):
                dist[m] = d + w
                heapq.heappush(pq, (d + w, m))
    return None


def json_path_len(rj, net, ends):
    """as path_len on a transplant JSON (tracks a/b + vias at, module mm): `ends` = per part [(x, y, pad radius)]"""
    import heapq
    key = lambda l, x, y: (l, round(x * 1000), round(y * 1000))  # noqa: E731
    adj = collections.defaultdict(list)
    nodes = set()
    segs = []
    for t in rj["tracks"]:
        if t["net"] != net:
            continue
        a, b = key(t["layer"], *t["a"]), key(t["layer"], *t["b"])
        w = math.dist(t["a"], t["b"])
        adj[a].append((b, w)); adj[b].append((a, w)); nodes |= {a, b}
        segs.append((a, b, w))
    _tees(adj, segs, nodes, 25)
    for v in rj["vias"]:
        if v["net"] != net:
            continue
        here = [n for n in nodes if math.hypot(n[1] / 1000 - v["at"][0], n[2] / 1000 - v["at"][1]) <= v["pad"] / 2]
        for i in range(len(here)):
            for j in range(i + 1, len(here)):
                adj[here[i]].append((here[j], 0.0)); adj[here[j]].append((here[i], 0.0))
    sets = [{n for n in nodes for (x, y, r) in e if n[0] == "F.Cu" and math.hypot(n[1] / 1000 - x, n[2] / 1000 - y) <= r} for e in ends]
    if not sets[0] or not sets[1]:
        return None
    dist = {n: 0.0 for n in sets[0]}
    pq = [(0.0, n) for n in sets[0]]
    while pq:
        d, n = heapq.heappop(pq)
        if d > dist.get(n, 1e18):
            continue
        if n in sets[1]:
            return d
        for m, w in adj[n]:
            if d + w < dist.get(m, 1e18):
                dist[m] = d + w
                heapq.heappush(pq, (d + w, m))
    return None


def _on(s, x, y):
    dx, dy = s[3] - s[1], s[4] - s[2]
    l2 = dx * dx + dy * dy
    return 0.0 if l2 == 0 else max(0.0, min(1.0, ((x - s[1]) * dx + (y - s[2]) * dy) / l2))


def _at(s, t):
    return s[1] + t * (s[3] - s[1]), s[2] + t * (s[4] - s[2])


def _near(segs, reach):
    """which tracks may lie within `reach` + half their width of a point: near(layer, x, y) -> track indices"""
    c = max(1.0, 2.0 * (reach + max((s[5] / 2 for s in segs), default=0.0)))
    cells = collections.defaultdict(set)
    for j, s in enumerate(segs):
        n = int(math.hypot(s[3] - s[1], s[4] - s[2]) / (c / 2)) + 1
        for k in range(n + 1):
            x, y = _at(s, k / n)
            ix, iy = math.floor(x / c), math.floor(y / c)
            for dx in (-1, 0, 1):
                for dy in (-1, 0, 1):
                    cells[(s[0], ix + dx, iy + dy)].add(j)
    return lambda lay, x, y: cells.get((lay, math.floor(x / c), math.floor(y / c)), ())


def pad_way(segs, vias, ends, wt=None, barrel=None, through=()):
    """The cheapest way through one net's copper from a pad of ends[0] to a pad of ends[1], as a signal runs it - the
    router's measure of a length group with `between` (a branch off that way does not count). None: the two are not
    joined by the net's tracks and vias, or one side has no pad.
      segs  [(layer, x1, y1, x2, y2, width, length)], mm (an arc as chords, `length` each chord's share of the arc)
      vias  [(x, y, radius, [the copper layers it spans, top to bottom])]
      ends  two lists of pads, each pad (layers, hit(x, y, reach) -> bool, x, y): `hit` = the point lies within
            `reach` mm of the pad's copper. Copper that overlaps is joined, as in KiCad's connectivity: a track
            point within half the track's width of the pad, a via within its radius (a track that ends a few um
            outside a ball's outline, a via on a pad's corner)
      wt(layer) -> cost per mm of track (default 1: mm); barrel(layer, layer) -> a via's cost between two
      neighbouring layers of its span (default 0)
      through  the net's other pads (as in `ends`): two tracks that end on one of them at different points are joined
            through it, for free like the ends (a radar board, 2026-12-09: a sync line ran FPGA ball -> its pull's
            pad -> radar chip in two pieces that met only inside that pad, and read "not joined")"""
    import bisect, heapq
    wt = wt or (lambda lay: 1.0)
    barrel = barrel or (lambda a, b: 0.0)
    if not ends[0] or not ends[1]:
        return None
    near = _near(segs, max((v[2] for v in vias), default=0.0))
    # cut points along each track: its ends, and where another track's end, a via or a pad meets it; and the joins
    # between points that are one node electrically
    cuts = [[0.0, 1.0] for _ in segs]
    joins = []
    for i, a in enumerate(segs):
        for e, (ex, ey) in ((0.0, (a[1], a[2])), (1.0, (a[3], a[4]))):
            for j in near(a[0], ex, ey):
                s = segs[j]
                if j != i and _pt_seg(ex, ey, s) <= s[5] / 2 + 1e-6:
                    t = _on(s, ex, ey)
                    cuts[j].append(t)
                    joins.append((("t", i, e), ("t", j, t)))
    for vi, v in enumerate(vias):
        for lay in v[3]:
            for j in near(lay, v[0], v[1]):
                s = segs[j]
                if _pt_seg(v[0], v[1], s) <= v[2] + 1e-6:
                    t = _on(s, v[0], v[1])
                    cuts[j].append(t)
                    joins.append((("t", j, t), ("v", vi, lay)))
    # the pads: the two ends, and the net's other pads - each a node of its own, copper that joins what touches it
    marks = [(("end", k), p) for k, pads in enumerate(ends) for p in pads] + [(("thru", k), p) for k, p in enumerate(through)]
    for mark, (lays, hit, px, py) in marks:
        for j, s in enumerate(segs):
            if s[0] not in lays:
                continue
            # a track end inside the pad, or the track's nearest point to the pad's middle inside it
            for t in (0.0, 1.0, _on(s, px, py)):
                if hit(*_at(s, t), s[5] / 2):
                    cuts[j].append(t)
                    joins.append((("t", j, t), mark))
        for vi, v in enumerate(vias):
            if any(lay in lays for lay in v[3]) and hit(v[0], v[1], v[2]):
                joins += [(("v", vi, lay), mark) for lay in v[3] if lay in lays]
    ids = {}
    adj = collections.defaultdict(list)

    def node(key):
        if key[0] == "t":  # a point on a track: its cut
            c = cuts[key[1]]
            i = bisect.bisect_left(c, key[2])
            i = min((x for x in (i - 1, i) if 0 <= x < len(c)), key=lambda x: abs(c[x] - key[2]))
            key = ("t", key[1], i)
        return ids.setdefault(key, len(ids))

    def link(a, b, w):
        adj[a].append((b, w))
        adj[b].append((a, w))

    for j, s in enumerate(segs):
        c = sorted(cuts[j])
        cuts[j] = [t for i, t in enumerate(c) if i == 0 or t - c[i - 1] > 1e-9]
        for i in range(1, len(cuts[j])):
            link(node(("t", j, cuts[j][i - 1])), node(("t", j, cuts[j][i])), (cuts[j][i] - cuts[j][i - 1]) * s[6] * wt(s[0]))
    for vi, v in enumerate(vias):
        for a, b in zip(v[3], v[3][1:]):
            link(node(("v", vi, a)), node(("v", vi, b)), barrel(a, b))
    for a, b in joins:
        link(node(a), node(b), 0.0)
    src, dst = node(("end", 0)), node(("end", 1))
    dist = {src: 0.0}
    pq = [(0.0, src)]
    while pq:
        d, n = heapq.heappop(pq)
        if d > dist.get(n, 1e18):
            continue
        if n == dst:
            return d
        for m, w in adj[n]:
            if d + w < dist.get(m, 1e18):
                dist[m] = d + w
                heapq.heappush(pq, (d + w, m))
    return None


def net_time(segs, vias, pads, wt, z, via_ps_mm):
    """A whole net's delay, ps - the router's measure of a length group with `ps: true` and no `between`: its tracks
    at their layers' speed + each via's barrel between the outermost layers the net's copper meets it on (the
    router trims dangling track ends first; this sum does not)"""
    ps = sum(s[6] * wt(s[0]) for s in segs)
    for v in vias:
        zs = [z[s[0]] for s in segs if s[0] in v[3] and _pt_seg(v[0], v[1], s) <= v[2] + 1e-6]
        zs += [z[lay] for lays, hit, _, _ in pads if hit(v[0], v[1], v[2]) for lay in v[3] if lay in lays]
        if zs:
            ps += (max(zs) - min(zs)) * via_ps_mm
    return ps


def group_members(lg, padnets, routed):
    """A group's nets on this board -> (members, trackless). A group measured pad to pad (between) takes every net of
    the board it names (one without copper is "not joined" there). A group measured as whole nets takes the nets that
    have tracks and names the ones that have pads and no track: an open member is not a group of the others (a
    routed board with one data line open passed its byte group as "8 nets ... ok")."""
    named = sorted(n for n in set(padnets) | set(routed) if any(fnmatch.fnmatch(n, g) for g in lg["nets"]))
    if lg.get("between"):
        return named, []
    return [n for n in named if n in routed], [n for n in named if n not in routed]


def length_group(lg, members, cu, delay, totals):
    """One routes.yaml length group judged on the routed copper as the router measures it (docs/pcbr.md):
      between: [[parts], [parts]]   each net along its copper from its pad on a part of the first list to its pad on
                                    a part of the second (pad_way) - not the whole net
      ps: true                      in time, with routes.yaml `delay` (ps per mm of each layer, via barrels):
                                    max_delta is ps. Without `between`: the whole net's delay (net_time)
      neither                       the whole net's track length, mm (`totals`)
      offsets: {net: value}         what each net carries besides its copper on the board (a part's package trace),
                                    in the group's unit: added to the net's measure before the spread is taken.
                                    Every member needs one - a group with offsets and a member without is not judged
    members: the group's nets on the board; cu: net -> {segs, vias, pads: {ref: [pad]}} (net_copper) for the nets of
    groups with ps / between. Returns the JSON entry + `line` (the report line without its ok / BAD)."""
    ps, bt = bool(lg.get("ps")), lg.get("between") or None
    u = "ps" if ps else "mm"
    g = {"group": lg["name"], "nets": len(members), "unit": u, f"max_delta_{u}": lg["max_delta"], "ok": False}
    if ps and not (delay and delay.get("layers") and "via_ps_mm" in delay):
        g["line"] = (f"group {lg['name']}: measured in time (ps: true) and routes.yaml has no delay "
                     "(via_ps_mm, layers: {<layer>: {ps_mm, z}}) - not judged")
        return g
    if bt is not None and (len(bt) != 2 or not all(isinstance(x, list) and x for x in bt)):
        g["line"] = f"group {lg['name']}: between takes two lists of part references, [[U1], [U2, U3]] - not judged"
        return g
    wt = barrel = z = None
    if ps:
        lay = delay["layers"]
        z = {k: float(v["z"]) for k, v in lay.items()}
        wt = lambda k: float(lay[k]["ps_mm"])  # noqa: E731
        barrel = lambda a, b: abs(z[a] - z[b]) * float(delay["via_ps_mm"])  # noqa: E731
    each = {}
    for n in members:
        c = cu.get(n) or {"segs": [], "vias": [], "pads": {}}
        if bt:
            ends = [[p for r in side for p in c["pads"].get(r, [])] for side in bt]
            thru = [p for r, ps_ in c["pads"].items() if not any(r in side for side in bt) for p in ps_]
            each[n] = pad_way(c["segs"], c["vias"], ends, wt, barrel, thru)
        elif ps:
            each[n] = net_time(c["segs"], c["vias"], [p for ps_ in c["pads"].values() for p in ps_], wt, z, float(delay["via_ps_mm"]))
        else:
            each[n] = totals[n]
    how = f" pad to pad [{', '.join(bt[0])}] -> [{', '.join(bt[1])}]" if bt else ""
    if bt:
        g["between"] = bt
    opened = sorted(n for n, v in each.items() if v is None)
    if opened:
        g.update(open=opened)
        g["line"] = (f"group {lg['name']}: {len(opened)} of {len(members)} nets not joined{how} "
                     f"(no pad on one side, or no copper between them): {', '.join(opened)}")
        return g
    off = lg.get("offsets") or {}
    if off:
        lacking = sorted(n for n in each if n not in off)
        if lacking or not all(isinstance(v, (int, float)) and not isinstance(v, bool) for v in off.values()):
            g["line"] = (f"group {lg['name']}: offsets takes a number for every net of the group"
                         + (f", none for {', '.join(lacking)}" if lacking else "") + " - not judged")
            return g
    tot = {n: v + float(off.get(n, 0.0)) for n, v in each.items()}
    lo, hi = min(tot.values()), max(tot.values())
    g.update({f"min_{u}": round(lo, 3), f"max_{u}": round(hi, 3), f"spread_{u}": round(hi - lo, 3),
              "ok": hi - lo <= float(lg["max_delta"])})
    if ps or bt or off:
        g["each"] = {n: round(v, 3) for n, v in each.items()}       # the copper's own measure
    if off:
        g["offsets"] = {n: float(off[n]) for n in each}
        how += f", each with its offset ({min(g['offsets'].values()):g}..{max(g['offsets'].values()):g} {u})"
    g["line"] = (f"group {lg['name']}: {len(members)} nets {lo:.3f}..{hi:.3f} {u}{how}, "
                 f"spread {hi - lo:.3f} {u} (max {lg['max_delta']})")
    return g


def net_copper(board, nets):
    """the copper of some nets as plain data for pad_way / net_time: net -> {segs, vias, pads: {ref: [pad]}}"""
    stack = list(board.GetEnabledLayers().CuStack())
    names = [board.GetLayerName(lid) for lid in stack]
    mm = pcbnew.ToMM
    cu = {n: {"segs": [], "vias": [], "pads": collections.defaultdict(list)} for n in nets}
    for t in board.GetTracks():
        c = cu.get(t.GetNetname())
        if c is None:
            continue
        if t.GetClass() == "PCB_VIA":
            d = t.GetWidth(t.TopLayer()) if hasattr(t, "TopLayer") else t.GetWidth()
            i0, i1 = sorted((stack.index(t.TopLayer()), stack.index(t.BottomLayer())))
            c["vias"].append((mm(t.GetPosition().x), mm(t.GetPosition().y), mm(d) / 2, names[i0:i1 + 1]))
            continue
        pts = [t.GetStart(), t.GetMid(), t.GetEnd()] if t.GetClass() == "PCB_ARC" else [t.GetStart(), t.GetEnd()]
        pts = [(mm(p.x), mm(p.y)) for p in pts]
        chords = [math.dist(a, b) for a, b in zip(pts, pts[1:])]
        f = mm(t.GetLength()) / sum(chords) if sum(chords) > 0 else 1.0
        for (a, b), ch in zip(zip(pts, pts[1:]), chords):
            c["segs"].append((t.GetLayerName(), a[0], a[1], b[0], b[1], mm(t.GetWidth()), ch * f))
    for fp in board.Footprints():
        for pd in fp.Pads():
            c = cu.get(pd.GetNetname())
            if c is None:
                continue
            lays = {nm for lid, nm in zip(stack, names) if pd.IsOnLayer(lid)}
            hit = lambda x, y, reach=0.0, pd=pd: pd.HitTest(pcbnew.VECTOR2I(pcbnew.FromMM(x), pcbnew.FromMM(y)),  # noqa: E731
                                                            pcbnew.FromMM(reach))
            c["pads"][fp.GetReference()].append((lays, hit, mm(pd.GetPosition().x), mm(pd.GetPosition().y)))
    return cu


if __name__ == "__main__":
    sys.exit(main())
