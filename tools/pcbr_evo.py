#!/usr/bin/env python3
"""Generic evolutionary parallelism driver for pcbr:
  1. Successive-halving seed portfolio: launch K diverse seeds in parallel, prune lagging seeds after
     early checkpoint iterations (legalize=false), and allocate full budget only to top survivors.
  2. Spatial sub-region crossover: stitch winning disjoint sub-regions from Parent A and Parent B
     and ECO re-route only boundary/seam nets via pcbr's PCBR_REPAIR_FROM mechanism.

Usage:
  python3 tools/pcbr_evo.py run <model.json> <spec.json> <out.json>
      [--pcbr PATH] [--seeds 8] [--workers 2] [--threads 2]
      [--stages 6:0.5,16:0.5,40:1.0] [--no-crossover] [--seam-margin 1.0]
      [--work-dir DIR] [--report REPORT.json]

  python3 tools/pcbr_evo.py crossover <model.json> <spec.json> <parent_a.json> <parent_b.json> <out.json>
      [--pcbr PATH] [--seam-margin 1.0] [--cuts 3] [--work-dir DIR] [--report REPORT.json]
"""
import argparse
import concurrent.futures as cf
import copy
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import time


def default_pcbr_bin():
    if os.environ.get("PCBR_BIN"):
        return os.environ["PCBR_BIN"]
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    for rel in ("pcbr/target/release/pcbr", "pcbr/target/debug/pcbr", "bin/pcbr"):
        p = os.path.join(root, rel)
        if os.path.isfile(p) and os.access(p, os.X_OK):
            return p
    return shutil.which("pcbr") or os.path.join(root, "pcbr/target/release/pcbr")


def seg_len(s):
    return math.hypot(s[3] - s[1], s[4] - s[2])


def pt_seg_dist(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    l2 = dx * dx + dy * dy
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / l2)) if l2 > 0.0 else 0.0
    return math.hypot(px - ax - t * dx, py - ay - t * dy)


def seg_seg_dist(a, b):
    def cross(ox, oy, px, py, qx, qy):
        return (px - ox) * (qy - oy) - (py - oy) * (qx - ox)

    d1 = cross(a[0], a[1], a[2], a[3], b[0], b[1])
    d2 = cross(a[0], a[1], a[2], a[3], b[2], b[3])
    d3 = cross(b[0], b[1], b[2], b[3], a[0], a[1])
    d4 = cross(b[0], b[1], b[2], b[3], a[2], a[3])
    if ((d1 > 0.0 and d2 < 0.0) or (d1 < 0.0 and d2 > 0.0)) and ((d3 > 0.0 and d4 < 0.0) or (d3 < 0.0 and d4 > 0.0)):
        return 0.0
    return min(
        pt_seg_dist(a[0], a[1], b[0], b[1], b[2], b[3]),
        pt_seg_dist(a[2], a[3], b[0], b[1], b[2], b[3]),
        pt_seg_dist(b[0], b[1], a[0], a[1], a[2], a[3]),
        pt_seg_dist(b[2], b[3], a[0], a[1], a[2], a[3]),
    )


def groups_over_count(sol):
    over = 0
    for g in sol.get("groups") or []:
        spread = float(g.get("spread", 0.0))
        max_d = float(g.get("max_delta", 0.0))
        if spread > max_d + 1e-9:
            over += 1
    return over


def score_checkpoint(sol, via_cost=1.0):
    """Rank an intermediate un-legalized (or legalized) solution; lower tuple is better.
    Tuple: (no_path_nets, conflicting_nets, total_conflict_cells, length_mm + via_cost * vias).
    """
    no_path = 0
    conf_nets = 0
    conf_cells = 0
    length = 0.0
    vias = 0
    for n in sol.get("nets") or []:
        segs = n.get("segments") or []
        vs = n.get("vias") or []
        tvs = n.get("tvias") or []
        cf_list = n.get("conf") or []
        routed = bool(n.get("routed", False))
        if not routed and not cf_list and not segs and not vs and not tvs and int(n.get("islands", 2)) >= 2:
            no_path += 1
        if cf_list:
            conf_nets += 1
            conf_cells += len(cf_list)
        length += sum(seg_len(s) for s in segs)
        vias += len(vs) + len(tvs)
    return (no_path, conf_nets, conf_cells, round(length + via_cost * vias, 3))


def score_final(sol, via_cost=1.0):
    """Rank a finalized legal solution; lower tuple is better.
    Tuple: (unrouted_nets, length_groups_over, length_mm + via_cost * vias).
    """
    unrouted = int(sol.get("unrouted", sum(1 for n in sol.get("nets") or [] if not n.get("routed", False))))
    g_over = groups_over_count(sol)
    length = float(sol.get("length_mm", sum(seg_len(s) for n in sol.get("nets") or [] for s in (n.get("segments") or []))))
    vias = int(sol.get("vias", sum(len(n.get("vias") or []) + len(n.get("tvias") or []) for n in sol.get("nets") or [])))
    return (unrouted, g_over, round(length + via_cost * vias, 3))


def parse_stages(spec_str):
    """Parse '6:0.5,16:0.5,40:1.0' -> [(6, 0.5), (16, 0.5), (40, 1.0)]."""
    out = []
    for tok in spec_str.split(","):
        tok = tok.strip()
        if not tok:
            continue
        it_s, _, frac_s = tok.partition(":")
        iters = int(it_s)
        frac = float(frac_s) if frac_s else 1.0
        if iters <= 0 or not (0.0 < frac <= 1.0):
            raise ValueError(f"invalid stage {tok!r}: expect ITERS:FRAC with ITERS > 0 and 0 < FRAC <= 1")
        out.append((iters, frac))
    if not out:
        raise ValueError("at least one stage is required")
    return out


def make_portfolio(base_params, num_seeds):
    """Build K diverse seed parameter overlays around base_params."""
    base_seed = int(base_params.get("seed", 1))
    pres_mult = float(base_params.get("pres_mult", 1.3))
    hist = float(base_params.get("hist", 1.0))
    astar_w = float(base_params.get("astar_w", 1.2))
    pm_factors = (1.0, 1.08, 0.92, 1.16)
    h_factors = (1.0, 0.75, 1.25, 0.9)
    aw_deltas = (0.0, 0.05, -0.05, 0.0)
    out = []
    for i in range(num_seeds):
        cfg = {
            "id": i,
            "seed": base_seed + i * 1009,
            "pres_mult": round(max(1.05, pres_mult * pm_factors[i % len(pm_factors)]), 4),
            "hist": round(max(0.2, hist * h_factors[(i // 2) % len(h_factors)]), 4),
            "astar_w": round(max(1.0, astar_w + aw_deltas[i % len(aw_deltas)]), 4),
        }
        out.append(cfg)
    return out


def run_pcbr_once(pcbr_bin, model_path, spec_dict, out_path, log_path, extra_env=None, timeout=None):
    spec_path = out_path + ".spec.json"
    with open(spec_path, "w") as f:
        json.dump(spec_dict, f)
    env = dict(os.environ)
    if extra_env:
        env.update({k: str(v) for k, v in extra_env.items()})
    if timeout is None:
        tl = float((spec_dict.get("params") or {}).get("time_limit_s", 60.0))
        timeout = max(60.0, 2.0 * tl) if tl > 0 else 300.0
    t0 = time.monotonic()
    with open(log_path, "w") as lf:
        try:
            proc = subprocess.run(
                [pcbr_bin, model_path, spec_path, out_path],
                stdout=subprocess.DEVNULL, stderr=lf, env=env, timeout=timeout,
            )
        except subprocess.TimeoutExpired as exc:
            raise RuntimeError(f"pcbr timed out after {timeout:.1f}s ({log_path})") from exc
    elapsed = time.monotonic() - t0
    if proc.returncode != 0 or not os.path.exists(out_path):
        tail = ""
        if os.path.exists(log_path):
            with open(log_path, errors="replace") as lf:
                tail = "\n".join(lf.read().splitlines()[-12:])
        raise RuntimeError(f"pcbr exited with code {proc.returncode} ({log_path}):\n{tail}")
    with open(out_path) as f:
        sol = json.load(f)
    return sol, elapsed


# ---------------------------------------------------------------------------
# Spatial sub-region crossover (stitching disjoint regions + ECO seam repair)
# ---------------------------------------------------------------------------

def _outline_bbox(model):
    xs, ys = [], []
    for poly in model.get("outline") or []:
        for pt in poly:
            xs.append(float(pt[0]))
            ys.append(float(pt[1]))
    if not xs:
        for p in model.get("pads") or []:
            xs.append(float(p["pos"][0]))
            ys.append(float(p["pos"][1]))
    return (min(xs), min(ys), max(xs), max(ys)) if xs else (0.0, 0.0, 10.0, 10.0)


def _pair_channels(spec):
    """Map diff-pair net name -> set of all nets in its pair/channel."""
    pairs = spec.get("pairs") or []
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
    for g in groups:
        for nm in g:
            out.setdefault(nm, set()).update(g)
    return out


def _net_pad_coords(model):
    out = {}
    for p in model.get("pads") or []:
        nm = p.get("net") or ""
        if nm:
            out.setdefault(nm, []).append((float(p["pos"][0]), float(p["pos"][1])))
    return out


def _net_span(net_entry, pad_pts, axis_idx):
    vals = [pt[axis_idx] for pt in pad_pts]
    if net_entry is not None:
        for s in net_entry.get("segments") or []:
            vals.append(float(s[1 + axis_idx]))
            vals.append(float(s[3 + axis_idx]))
        for v in net_entry.get("vias") or []:
            vals.append(float(v[axis_idx]))
        for v in net_entry.get("tvias") or []:
            vals.append(float(v[axis_idx]))
    if not vals:
        return None
    return (min(vals), max(vals))


def _net_copper_items(sol, net_entry, ncu):
    """Extract (segs, vias) in mm for exact clearance checking."""
    vts = []
    for t in sol.get("via_types") or []:
        vts.append((float(t["d"]) / 2.0, float(t["drill"]) / 2.0, int(t.get("top", 0)), int(t.get("bottom", ncu - 1))))
    via_cfg = sol.get("via") or {}
    thru = vts[0] if vts else (float(via_cfg.get("d", 0.45)) / 2.0, float(via_cfg.get("drill", 0.25)) / 2.0, 0, ncu - 1)
    segs = []
    for s in (net_entry.get("segments") or []):
        segs.append((int(s[0]), float(s[1]), float(s[2]), float(s[3]), float(s[4]), float(s[5]) / 2.0))
    vias = []
    for v in (net_entry.get("vias") or []):
        vias.append((float(v[0]), float(v[1]), thru[0], thru[1], thru[2], thru[3]))
    for v in (net_entry.get("tvias") or []):
        idx = int(v[2])
        vt = vts[idx] if 0 <= idx < len(vts) else thru
        vias.append((float(v[0]), float(v[1]), vt[0], vt[1], vt[2], vt[3]))
    return segs, vias


def _copper_bbox(segs, vias):
    if not segs and not vias:
        return None
    x0 = y0 = float("inf")
    x1 = y1 = float("-inf")
    for _, ax, ay, bx, by, hw in segs:
        x0 = min(x0, ax - hw, bx - hw)
        y0 = min(y0, ay - hw, by - hw)
        x1 = max(x1, ax + hw, bx + hw)
        y1 = max(y1, ay + hw, by + hw)
    for vx, vy, vr, _, _, _ in vias:
        x0 = min(x0, vx - vr)
        y0 = min(y0, vy - vr)
        x1 = max(x1, vx + vr)
        y1 = max(y1, vy + vr)
    return (x0, y0, x1, y1)


def _copper_collides(cu_a, cu_b, clearance, hole_clearance, hole_to_hole):
    segs_a, vias_a = cu_a
    segs_b, vias_b = cu_b
    bb_a = _copper_bbox(segs_a, vias_a)
    bb_b = _copper_bbox(segs_b, vias_b)
    if bb_a is None or bb_b is None:
        return False
    pad = max(clearance, hole_clearance, hole_to_hole) + 0.01
    if bb_a[0] - pad > bb_b[2] or bb_b[0] - pad > bb_a[2] or bb_a[1] - pad > bb_b[3] or bb_b[1] - pad > bb_a[3]:
        return False
    for la, ax0, ay0, ax1, ay1, hwa in segs_a:
        for lb, bx0, by0, bx1, by1, hwb in segs_b:
            if la == lb and seg_seg_dist((ax0, ay0, ax1, ay1), (bx0, by0, bx1, by1)) < hwa + hwb + clearance - 1e-6:
                return True
        for vx, vy, vr, vdr, vtop, vbot in vias_b:
            if vtop <= la <= vbot:
                d = pt_seg_dist(vx, vy, ax0, ay0, ax1, ay1)
                if d < max(hwa + vr + clearance, hwa + vdr + hole_clearance) - 1e-6:
                    return True
    for vx, vy, vr, vdr, vtop, vbot in vias_a:
        for lb, bx0, by0, bx1, by1, hwb in segs_b:
            if vtop <= lb <= vbot:
                d = pt_seg_dist(vx, vy, bx0, by0, bx1, by1)
                if d < max(hwb + vr + clearance, hwb + vdr + hole_clearance) - 1e-6:
                    return True
        for wx, wy, wr, wdr, wtop, wbot in vias_b:
            if wtop <= vbot and vtop <= wbot:
                d = math.hypot(vx - wx, vy - wy)
                if d < max(vr + wr + clearance, vdr + wdr + hole_to_hole, vr + wdr + hole_clearance, wr + vdr + hole_clearance) - 1e-6:
                    return True
    return False


def propose_cuts(model, sol_a, sol_b, cuts_per_axis=3):
    """Propose candidate spatial cuts (axis, coord) prioritizing cuts that separate A's and B's open nets."""
    x0, y0, x1, y1 = _outline_bbox(model)
    pad_pts = _net_pad_coords(model)
    open_a = {n["name"] for n in sol_a.get("nets") or [] if not n.get("routed", False)}
    open_b = {n["name"] for n in sol_b.get("nets") or [] if not n.get("routed", False)}
    only_a = open_a - open_b
    only_b = open_b - open_a

    def centroid(names):
        pts = [pt for nm in names for pt in pad_pts.get(nm, ())]
        if not pts:
            return None
        return (sum(p[0] for p in pts) / len(pts), sum(p[1] for p in pts) / len(pts))

    cands = []
    ca, cb = centroid(only_a), centroid(only_b)
    if ca and cb:
        if abs(ca[0] - cb[0]) > 1e-3:
            cands.append(("x", round((ca[0] + cb[0]) / 2.0, 3)))
        if abs(ca[1] - cb[1]) > 1e-3:
            cands.append(("y", round((ca[1] + cb[1]) / 2.0, 3)))
    for axis, lo, hi in (("x", x0, x1), ("y", y0, y1)):
        for k in range(1, cuts_per_axis + 1):
            frac = k / (cuts_per_axis + 1)
            cands.append((axis, round(lo + frac * (hi - lo), 3)))
    seen = set()
    uniq = []
    for c in cands:
        if c not in seen:
            seen.add(c)
            uniq.append(c)
    return uniq


def classify_spatial_cut(model, spec, sol_a, sol_b, axis, coord, seam_margin=1.0, via_cost=1.0):
    """Partition routed nets into Region L, Region R, and SEAM along `axis == coord`.
    Returns a dict describing the region assignment, winners per region, and seam nets.
    """
    axis_idx = 0 if axis == "x" else 1
    pad_pts = _net_pad_coords(model)
    planes = set(spec.get("planes") or [])
    chans = _pair_channels(spec)
    map_a = {n["name"]: n for n in sol_a.get("nets") or []}
    map_b = {n["name"]: n for n in sol_b.get("nets") or []}
    all_names = sorted((set(map_a) | set(map_b)) - planes)

    region = {}
    for nm in all_names:
        sa = _net_span(map_a.get(nm), pad_pts.get(nm, ()), axis_idx)
        sb = _net_span(map_b.get(nm), pad_pts.get(nm, ()), axis_idx)
        if sa is None and sb is None:
            region[nm] = "SEAM"
            continue
        lo = min(x[0] for x in (sa, sb) if x is not None)
        hi = max(x[1] for x in (sa, sb) if x is not None)
        if hi < coord - seam_margin:
            region[nm] = "L"
        elif lo > coord + seam_margin:
            region[nm] = "R"
        else:
            region[nm] = "SEAM"

    # Keep differential-pair channels atomic: any channel split across regions moves to SEAM
    for nm, mates in chans.items():
        sides = {region.get(m, "SEAM") for m in mates if m in region}
        if len(sides) > 1:
            for m in mates:
                if m in region:
                    region[m] = "SEAM"

    def reg_score(sol_map, names):
        op = 0
        cost = 0.0
        for nm in names:
            e = sol_map.get(nm)
            if not e or not e.get("routed", False):
                op += 1
            else:
                cost += sum(seg_len(s) for s in e.get("segments") or [])
                cost += via_cost * (len(e.get("vias") or []) + len(e.get("tvias") or []))
        return (op, round(cost, 3))

    left_nets = sorted(nm for nm, r in region.items() if r == "L")
    right_nets = sorted(nm for nm, r in region.items() if r == "R")
    seam_nets = sorted(nm for nm, r in region.items() if r == "SEAM")

    score_l_a, score_l_b = reg_score(map_a, left_nets), reg_score(map_b, left_nets)
    score_r_a, score_r_b = reg_score(map_a, right_nets), reg_score(map_b, right_nets)

    win_l = "A" if score_l_a <= score_l_b else "B"
    win_r = "A" if score_r_a <= score_r_b else "B"

    return {
        "axis": axis,
        "coord": coord,
        "seam_margin": seam_margin,
        "left_nets": left_nets,
        "right_nets": right_nets,
        "seam_nets": seam_nets,
        "win_l": win_l,
        "win_r": win_r,
        "score_l": {"A": score_l_a, "B": score_l_b},
        "score_r": {"A": score_r_a, "B": score_r_b},
        "complementary": bool(left_nets and right_nets and win_l != win_r),
    }


def build_hybrid_solution(model, spec, sol_a, sol_b, cut_info):
    """Construct a DRC-clean pre-repair hybrid solution taking Region L from `win_l` and Region R from `win_r`.
    Any pair of cross-region nets colliding within board clearances, or any unrouted net in its winning region,
    is demoted to `seam_nets` for pcbr ECO repair.
    """
    ncu = len(model.get("layers") or []) or 2
    rules = model.get("rules") or {}
    clr = max(float(spec.get("clearance", 0.1)), float(rules.get("clearance", 0.1))) + float(spec.get("quant", 0.008))
    hclr = float(rules.get("hole_clearance", 0.0))
    hh = float(rules.get("hole_to_hole", 0.2))
    planes = set(spec.get("planes") or [])
    chans = _pair_channels(spec)
    map_a = {n["name"]: n for n in sol_a.get("nets") or []}
    map_b = {n["name"]: n for n in sol_b.get("nets") or []}

    src_l = (sol_a, map_a) if cut_info["win_l"] == "A" else (sol_b, map_b)
    src_r = (sol_a, map_a) if cut_info["win_r"] == "A" else (sol_b, map_b)

    seam = set(cut_info["seam_nets"])
    keep_l = []
    for nm in cut_info["left_nets"]:
        e = src_l[1].get(nm)
        if e and e.get("routed", False):
            keep_l.append(nm)
        else:
            seam.add(nm)
    keep_r = []
    for nm in cut_info["right_nets"]:
        e = src_r[1].get(nm)
        if e and e.get("routed", False):
            keep_r.append(nm)
        else:
            seam.add(nm)

    # Cross-region clearance check: demote any colliding kept nets to seam
    cu_l = {nm: _net_copper_items(src_l[0], src_l[1][nm], ncu) for nm in keep_l}
    cu_r = {nm: _net_copper_items(src_r[0], src_r[1][nm], ncu) for nm in keep_r}
    collided = set()
    for nl in keep_l:
        for nr in keep_r:
            if _copper_collides(cu_l[nl], cu_r[nr], clr, hclr, hh):
                collided.add(nl)
                collided.add(nr)
    if collided:
        seam.update(collided)
        keep_l = [nm for nm in keep_l if nm not in collided]
        keep_r = [nm for nm in keep_r if nm not in collided]

    # Maintain diff-pair channel atomicity after collision demotions
    expanded = True
    while expanded:
        expanded = False
        for nm in list(seam):
            for mate in chans.get(nm, ()):
                if mate not in seam and mate not in planes:
                    seam.add(mate)
                    expanded = True
    keep_l = [nm for nm in keep_l if nm not in seam]
    keep_r = [nm for nm in keep_r if nm not in seam]

    base = copy.deepcopy(src_l[0])
    out_nets = []
    for nm in sorted(planes):
        e = map_a.get(nm) or map_b.get(nm)
        if e is not None:
            out_nets.append(copy.deepcopy(e))
    for nm in keep_l:
        out_nets.append(copy.deepcopy(src_l[1][nm]))
    for nm in keep_r:
        out_nets.append(copy.deepcopy(src_r[1][nm]))
    for nm in sorted(seam):
        e = map_a.get(nm) or map_b.get(nm) or {"name": nm, "islands": 2}
        out_nets.append({
            "name": nm,
            "routed": False,
            "segments": [],
            "vias": [],
            "tvias": [],
            "islands": e.get("islands", 2),
            "conf": [],
        })
    base["nets"] = out_nets
    base["unrouted"] = len(seam)
    base["unrouted_nets"] = sorted(seam)
    # Keep only board fixed-copper drops common to both parents to avoid dropping copper needed by the opposite region
    for dk in ("drop_tracks", "drop_vias"):
        da = {json.dumps(x, sort_keys=True): x for x in (sol_a.get(dk) or [])}
        db = {json.dumps(x, sort_keys=True) for x in (sol_b.get(dk) or [])}
        base[dk] = [v for k, v in da.items() if k in db]
    return base, sorted(seam), len(keep_l), len(keep_r), sorted(collided)


def run_crossover(pcbr_bin, model_path, spec_dict, sol_a, sol_b, out_path, work_dir,
                  seam_margin=1.0, cuts_per_axis=3, threads=2):
    """Attempt spatial sub-region crossover between Parent A and Parent B via pcbr ECO seam repair."""
    os.makedirs(work_dir, exist_ok=True)
    with open(model_path) as f:
        model = json.load(f)
    via_cost = float((spec_dict.get("params") or {}).get("via_cost", 1.0))
    sc_a = score_final(sol_a, via_cost)
    sc_b = score_final(sol_b, via_cost)
    best_parent_score = min(sc_a, sc_b)

    cuts = propose_cuts(model, sol_a, sol_b, cuts_per_axis=cuts_per_axis)
    evaluated_cuts = [classify_spatial_cut(model, spec_dict, sol_a, sol_b, ax, c, seam_margin, via_cost) for ax, c in cuts]
    comp = [c for c in evaluated_cuts if c["complementary"]]
    if not comp:
        return None, {"attempted": 0, "reason": "no complementary spatial cut between parents", "cuts_checked": len(evaluated_cuts)}

    # Prioritize cuts with fewest seam nets and largest expected open-net improvement
    def cut_key(c):
        exp_open = c["score_l"][c["win_l"]][0] + c["score_r"][c["win_r"]][0]
        return (exp_open, len(c["seam_nets"]))

    comp.sort(key=cut_key)
    trials = []
    best_child = None
    best_child_score = best_parent_score

    for idx, c in enumerate(comp[:2]):
        hybrid, seam_nets, kl, kr, collided = build_hybrid_solution(model, spec_dict, sol_a, sol_b, c)
        if not seam_nets:
            # Zero seam nets means the disjoint regions already combine cleanly without re-routing!
            child_sol = hybrid
            child_sol["length_mm"] = sum(seg_len(s) for n in child_sol["nets"] for s in (n.get("segments") or []))
            child_sol["vias"] = sum(len(n.get("vias") or []) + len(n.get("tvias") or []) for n in child_sol["nets"])
            elapsed = 0.0
        else:
            pre_path = os.path.join(work_dir, f"xover_{idx}_pre.json")
            child_path = os.path.join(work_dir, f"xover_{idx}_child.json")
            log_path = os.path.join(work_dir, f"xover_{idx}.log")
            with open(pre_path, "w") as f:
                json.dump(hybrid, f)
            sp_c = copy.deepcopy(spec_dict)
            sp_c.setdefault("params", {})["threads"] = threads
            sp_c["params"]["legalize"] = True
            sp_c["params"]["candidates"] = 1
            extra_env = {
                "PCBR_REPAIR_FROM": pre_path,
                "PCBR_REPAIR_NETS": " ".join(seam_nets),
                "PCBR_REPAIR_RING": "1.0",
                "PCBR_REPAIR_PASSES": "2",
                "PCBR_REPAIR_CANDIDATES": "1",
            }
            child_sol, elapsed = run_pcbr_once(pcbr_bin, model_path, sp_c, child_path, log_path, extra_env=extra_env)
        sc = score_final(child_sol, via_cost)
        rec = {
            "cut": f"{c['axis']}={c['coord']}",
            "win_l": c["win_l"],
            "win_r": c["win_r"],
            "kept_l": kl,
            "kept_r": kr,
            "seam_nets": seam_nets,
            "collided_demoted": collided,
            "score": list(sc),
            "seconds": round(elapsed, 2),
        }
        trials.append(rec)
        if sc < best_child_score:
            best_child_score = sc
            best_child = (child_sol, rec)

    if best_child is not None:
        with open(out_path, "w") as f:
            json.dump(best_child[0], f)
        return best_child[0], {
            "attempted": len(trials),
            "improved": True,
            "parent_a_score": list(sc_a),
            "parent_b_score": list(sc_b),
            "child_score": list(best_child_score),
            "winner": best_child[1],
            "trials": trials,
        }
    return None, {
        "attempted": len(trials),
        "improved": False,
        "parent_a_score": list(sc_a),
        "parent_b_score": list(sc_b),
        "trials": trials,
    }


def run_successive_halving(pcbr_bin, model_path, spec_dict, out_path, work_dir,
                           num_seeds=8, workers=2, threads=2, stages=None,
                           enable_crossover=True, seam_margin=1.0, cuts_per_axis=3):
    """Run a successive-halving seed portfolio followed by optional spatial sub-region crossover."""
    if stages is None:
        max_it = int((spec_dict.get("params") or {}).get("max_iters", 40))
        stages = [(max(4, max_it // 6), 0.5), (max(10, max_it // 2), 0.5), (max_it, 1.0)]
    via_cost = float((spec_dict.get("params") or {}).get("via_cost", 1.0))
    portfolio = make_portfolio(spec_dict.get("params") or {}, num_seeds)
    survivors = list(portfolio)
    stage_reports = []
    final_results = []
    total_iters_run = 0
    full_budget_iters = stages[-1][0] * num_seeds
    t_start = time.monotonic()

    for si, (stage_iters, keep_frac) in enumerate(stages):
        is_final = si == len(stages) - 1
        stage_dir = os.path.join(work_dir, f"stage_{si + 1}")
        os.makedirs(stage_dir, exist_ok=True)

        def _eval_one(cfg):
            sp = copy.deepcopy(spec_dict)
            pr = sp.setdefault("params", {})
            pr["seed"] = cfg["seed"]
            pr["pres_mult"] = cfg["pres_mult"]
            pr["hist"] = cfg["hist"]
            pr["astar_w"] = cfg["astar_w"]
            pr["max_iters"] = stage_iters
            pr["threads"] = threads
            pr["candidates"] = 1
            if not is_final:
                pr["legalize"] = False
                pr["rrr_rounds"] = 0
                pr["local_rounds"] = 0
                pr["trials"] = 0
            else:
                pr["legalize"] = True
            sol_p = os.path.join(stage_dir, f"seed_{cfg['id']}.json")
            log_p = os.path.join(stage_dir, f"seed_{cfg['id']}.log")
            sol, secs = run_pcbr_once(pcbr_bin, model_path, sp, sol_p, log_p)
            sc = score_final(sol, via_cost) if is_final else score_checkpoint(sol, via_cost)
            return {"cfg": cfg, "sol": sol, "sol_path": sol_p, "log_path": log_p, "score": sc, "seconds": round(secs, 2)}

        with cf.ThreadPoolExecutor(max_workers=max(1, workers)) as ex:
            results = list(ex.map(_eval_one, survivors))

        total_iters_run += stage_iters * len(survivors)
        results.sort(key=lambda r: (r["score"], r["cfg"]["id"]))
        min_keep = 2 if (enable_crossover and num_seeds >= 2 and not is_final) else 1
        keep_n = len(results) if is_final else max(min_keep, min(len(results), math.ceil(len(results) * keep_frac)))
        kept_ids = [r["cfg"]["id"] for r in results[:keep_n]]
        stage_reports.append({
            "stage": si + 1,
            "max_iters": stage_iters,
            "final": is_final,
            "evaluated": len(results),
            "kept": keep_n,
            "kept_ids": kept_ids,
            "rankings": [{"id": r["cfg"]["id"], "seed": r["cfg"]["seed"], "score": list(r["score"]), "seconds": r["seconds"]}
                         for r in results],
        })
        if is_final:
            final_results = results
        else:
            survivors = [r["cfg"] for r in results[:keep_n]]

    best = final_results[0]
    best_sol = best["sol"]
    best_score = best["score"]
    source = f"seed_{best['cfg']['id']} (seed={best['cfg']['seed']})"

    xover_report = None
    if enable_crossover and len(final_results) >= 2:
        xover_dir = os.path.join(work_dir, "crossover")
        os.makedirs(xover_dir, exist_ok=True)
        xover_out = os.path.join(xover_dir, "best_child.json")
        # Try crossover between #1 and the highest-ranked survivor with a distinct unrouted set or route cost
        p_a = final_results[0]["sol"]
        p_b = final_results[1]["sol"]
        child_sol, xover_report = run_crossover(
            pcbr_bin, model_path, spec_dict, p_a, p_b, xover_out, xover_dir,
            seam_margin=seam_margin, cuts_per_axis=cuts_per_axis, threads=threads,
        )
        if child_sol is not None:
            sc_c = score_final(child_sol, via_cost)
            if sc_c < best_score:
                best_sol = child_sol
                best_score = sc_c
                source = f"crossover({xover_report['winner']['cut']})"

    with open(out_path, "w") as f:
        json.dump(best_sol, f)

    report = {
        "seeds": num_seeds,
        "stages": stage_reports,
        "total_iters_run": total_iters_run,
        "full_budget_iters": full_budget_iters,
        "iter_savings_pct": round(100.0 * max(0, full_budget_iters - total_iters_run) / max(1, full_budget_iters), 1),
        "crossover": xover_report,
        "winner": source,
        "best_score": list(best_score),
        "seconds": round(time.monotonic() - t_start, 2),
    }
    return best_sol, report


def main(argv=None):
    ap = argparse.ArgumentParser(description="Generic evolutionary multi-seed & spatial crossover driver for pcbr")
    sub = ap.add_subparsers(dest="cmd", required=True)

    r = sub.add_parser("run", help="run successive-halving seed portfolio + optional spatial crossover")
    r.add_argument("model")
    r.add_argument("spec")
    r.add_argument("out")
    r.add_argument("--pcbr", default=default_pcbr_bin())
    r.add_argument("--seeds", type=int, default=6)
    r.add_argument("--workers", type=int, default=2)
    r.add_argument("--threads", type=int, default=2)
    r.add_argument("--stages", help="comma-separated ITERS:KEEP_FRAC list (e.g. 6:0.5,16:0.5,40:1.0)")
    r.add_argument("--no-crossover", action="store_true")
    r.add_argument("--seam-margin", type=float, default=1.0)
    r.add_argument("--cuts", type=int, default=3)
    r.add_argument("--work-dir")
    r.add_argument("--report")

    x = sub.add_parser("crossover", help="stitch winning spatial sub-regions of two parent solutions via pcbr ECO")
    x.add_argument("model")
    x.add_argument("spec")
    x.add_argument("parent_a")
    x.add_argument("parent_b")
    x.add_argument("out")
    x.add_argument("--pcbr", default=default_pcbr_bin())
    x.add_argument("--seam-margin", type=float, default=1.0)
    x.add_argument("--cuts", type=int, default=3)
    x.add_argument("--threads", type=int, default=2)
    x.add_argument("--work-dir")
    x.add_argument("--report")

    a = ap.parse_args(argv)
    with open(a.spec) as f:
        spec_dict = json.load(f)
    tmp_dir = None
    work_dir = a.work_dir
    if not work_dir:
        tmp_dir = tempfile.mkdtemp(prefix="pcbr_evo_")
        work_dir = tmp_dir
    else:
        os.makedirs(work_dir, exist_ok=True)
    try:
        if a.cmd == "run":
            stages = parse_stages(a.stages) if a.stages else None
            _sol, rep = run_successive_halving(
                a.pcbr, a.model, spec_dict, a.out, work_dir,
                num_seeds=a.seeds, workers=a.workers, threads=a.threads, stages=stages,
                enable_crossover=not a.no_crossover, seam_margin=a.seam_margin, cuts_per_axis=a.cuts,
            )
            if a.report:
                with open(a.report, "w") as f:
                    json.dump(rep, f, indent=2)
            print(f"EVO_OK winner={rep['winner']} score={rep['best_score']} "
                  f"iters={rep['total_iters_run']}/{rep['full_budget_iters']} (-{rep['iter_savings_pct']}%) "
                  f"in {rep['seconds']}s -> {a.out}")
            return 0
        else:
            with open(a.parent_a) as f:
                sol_a = json.load(f)
            with open(a.parent_b) as f:
                sol_b = json.load(f)
            child, rep = run_crossover(
                a.pcbr, a.model, spec_dict, sol_a, sol_b, a.out, work_dir,
                seam_margin=a.seam_margin, cuts_per_axis=a.cuts, threads=a.threads,
            )
            if a.report:
                with open(a.report, "w") as f:
                    json.dump(rep, f, indent=2)
            if child is None:
                best_p = sol_a if score_final(sol_a) <= score_final(sol_b) else sol_b
                with open(a.out, "w") as f:
                    json.dump(best_p, f)
                print(f"EVO_CROSSOVER_KEEP_PARENT report={rep.get('reason', 'no better child')} -> {a.out}")
                return 0
            print(f"EVO_CROSSOVER_OK cut={rep['winner']['cut']} parent_a={rep['parent_a_score']} "
                  f"parent_b={rep['parent_b_score']} child={rep['child_score']} -> {a.out}")
            return 0
    finally:
        if tmp_dir:
            shutil.rmtree(tmp_dir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
