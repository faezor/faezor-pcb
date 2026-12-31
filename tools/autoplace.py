#!/usr/bin/env python3
"""Place + route: derive the placement rules, anneal one placement per seed, route each with pcbr (and the current
placement too), rank by the routed result. Runs where tools/ws.sh runs (KiCad: $KPY, kicad-cli: $KCLI), as a job:

  python3 tools/jobs.py start --board <b> --label autoplace -- tools/ws.sh run boards/<b> \\
      'cd $PCB_WS && $KPY wb/autoplace.py [--seeds 1,2,3,4,5,6] [--parallel 4] [--apply]'

Steps: place_export (8 rotations per part, 45-degree steps) -> derive_rules -> pcbplace once per seed (its best legal
placement; --rot-step from erc.yaml `place: {rot_step: 90}`, default 45) -> per placement a scratch board in run/state
(all tracks and vias off, the project's rules next to it, zones refilled) -> the whole pcbr flow on each
(tools/pcbr_flow.sh, PCBR_INPUT / PCBR_MODEL, `--parallel` side by side; same router settings for all, so the ranking
compares placements). Parts the user placed by hand (run/user_placement.yaml) are fixed, like connectors and locked
parts; the board must have them at the user's places before it starts (AUTOPLACE_FAIL otherwise). -> rank: unconnected, routed nets, DRC errors, then length + via cost + rule penalty.
Report: run/out/autoplace.md (+ PNGs of the winner and the current placement); --apply copies the winner's routed
board to project/board.kicad_pcb (backup in run/state/place/). The committed board is not touched otherwise.

--route-search: the router inside the placer's search (pcbplace --route): from half way on, every 5th epoch each
chain runs pcbr on the moved pads. The router caps negotiation at 12 rounds and skips rip-up rounds.
--quick N: rank all placements using the same quick mode, then run the full KiCad flow on the N best
candidates and the current placement.
"""
import argparse, json, os, re, shutil, subprocess, sys, time

import yaml

WB = os.path.dirname(os.path.realpath(__file__))
R = os.path.dirname(WB)
W = os.environ.get("PCB_WS", os.getcwd())
ST = os.path.join(W, "run", "state")
PL = os.path.join(ST, "place")
OUT = os.path.join(W, "run", "out")
PCB = os.path.join(W, "project", "board.kicad_pcb")
PLACE_BIN = os.environ.get("PCBPLACE", os.path.join(R, "placer", "target", "release", "pcbplace"))
KPY = os.environ.get("KPY", sys.executable)
KCLI = os.environ.get("KCLI", "kicad-cli")
sys.path.insert(0, WB)


def sh(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    if r.returncode != 0:
        print(r.stdout[-1500:], r.stderr[-1500:])
        raise SystemExit(f"AUTOPLACE_FAIL {' '.join(cmd[:3])}")
    return r.stdout + r.stderr


def make_board(name, parts):
    """scratch board run/state/ap_<name>.kicad_pcb: the placement, no tracks / vias except locked ones, zones refilled"""
    import pcbedit
    path = os.path.join(ST, f"ap_{name}.kicad_pcb")
    # the rules live next to the board (.kicad_pro, and the board's custom rules in the .kicad_dru): next to the copy
    # before KiCad first saves it (a save writes defaults)
    import drc_rules
    drc_rules.beside(PCB, path)
    # locked copper stays (a fixed power cell's own wiring, a kept fan-out); everything else is routed from scratch
    txt, _ = pcbedit.strip(open(PCB).read(), lambda node: "(locked yes)" not in node)
    open(path, "w").write(txt)
    if parts:
        import pcbnew
        b = pcbnew.LoadBoard(path)
        for p in parts:
            if p.get("obstacle") or p["ref"].startswith("_CU_"):
                continue                       # locked copper (place_export), not a footprint
            fp = b.FindFootprintByReference(p["ref"])
            fp.SetPosition(pcbnew.VECTOR2I(pcbnew.FromMM(p["x"]), pcbnew.FromMM(p["y"])))
            fp.SetOrientationDegrees(p["rot"])
        pcbnew.SaveBoard(path, b)
    sh([KPY, os.path.join(WB, "refill_zones.py"), path])
    return path


def router_result(tag):
    """routed nets, nets, length, vias, seconds from a router log (pcbr_<tag>.log), or {} when it has none"""
    try:
        log = open(os.path.join(ST, f"pcbr_{tag}.log")).read()
    except OSError:
        return {}
    m = re.search(r"\[\s*([0-9.]+)s\] PCBR_DONE (\d+) of (\d+) nets routed.*?, ([0-9.]+) mm, (\d+) vias", log)
    if not m:
        return {}
    return {"secs": float(m.group(1)), "routed": int(m.group(2)), "nets": int(m.group(3)), "length_mm": float(m.group(4)),
            "vias": int(m.group(5))}


def kpis(name):
    """the flow's result: routed nets, length, vias (router log), DRC errors / warnings, unconnected (KiCad)"""
    k = {"name": name}
    try:
        log = open(os.path.join(ST, f"pcbr_ap_{name}.log")).read()
        m = re.search(r"PCBR_DONE (\d+) of (\d+) nets routed.*?, ([0-9.]+) mm, (\d+) vias", log)
        if m:
            k.update(routed=int(m.group(1)), nets=int(m.group(2)), length_mm=float(m.group(3)), vias=int(m.group(4)))
        d = json.load(open(os.path.join(ST, f"drc_ap_{name}.json")))
        k["errors"] = sum(1 for v in d["violations"] if v["severity"] == "error")
        k["warnings"] = sum(1 for v in d["violations"] if v["severity"] != "error")
        k["unconnected"] = len(d["unconnected_items"])
    except (OSError, ValueError, KeyError) as e:
        k["error"] = str(e)[:120]
    return k


def stale_place_bin():
    """the pcbplace binary is older than its source (e.g. edge rules unknown to it): placements would be optimised
    against misread rules"""
    src = os.path.join(R, "placer", "src", "main.rs")  # absent where the binary is prebuilt
    return os.path.exists(src) and os.path.exists(PLACE_BIN) and os.path.getmtime(PLACE_BIN) < os.path.getmtime(src)


def main():
    if stale_place_bin():
        print(f"AUTOPLACE_FAIL: {PLACE_BIN} is older than placer/src/main.rs: cd placer && "
              "cargo build --release")
        return 1
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--seeds", default="1,2,3,4,5,6", help="one placement per seed")
    ap.add_argument("--chains", type=int, default=36)
    ap.add_argument("--moves", type=int, default=150000)
    ap.add_argument("--select", type=float, default=0.5)
    ap.add_argument("--gap", type=float, default=0.25, help="mm of routing room kept around every footprint")
    ap.add_argument("--parallel", type=int, default=4, help="pcbr flows side by side (a 4-layer board: ~2 GB each)")
    ap.add_argument("--via-cost", type=float, default=1.5, help="mm of track one via is worth in the ranking")
    ap.add_argument("--apply", action="store_true")
    ap.add_argument("--quick", type=int, default=0, metavar="N",
                    help="rank all placements by a quick pcbr route first, then the whole flow only for the N best + current")
    ap.add_argument("--quick-parallel", type=int, default=max(1, (os.cpu_count() or 2) // 2), help="quick routes side by side")
    ap.add_argument("--router", default="pcbr", choices=["pcbr"], help="the router of the whole flows")
    ap.add_argument("--route-search", action="store_true",
                    help="the router in the placer's search (pcbplace --route): chains selected by quick pcbr routes")
    a = ap.parse_args()
    pcbr_bin = os.environ.get("PCBR_BIN") or os.path.join(R, "pcbr", "target", "release", "pcbr")
    if not os.access(pcbr_bin, os.X_OK):
        raise SystemExit(f"AUTOPLACE_FAIL no pcbr binary at {pcbr_bin} (run scripts/build.sh)")
    # parts the user placed by hand (run/user_placement.yaml) are fixed for the placer (derive_rules) at their place on
    # the board: the board must have them there first (its build applies the file), else they would be kept elsewhere
    import user_placement
    bad, n_user = user_placement.check(W, PCB)
    if bad:
        raise SystemExit("AUTOPLACE_FAIL the board does not have the parts the user placed where the user put them "
                         f"({'; '.join(bad)}): rebuild it first (run/build_pcb.py applies run/user_placement.yaml)")
    if n_user:
        print(f"autoplace: {n_user} part{'s' if n_user != 1 else ''} the user placed stay where they are")
    t0 = time.time()
    os.makedirs(PL, exist_ok=True)
    os.makedirs(OUT, exist_ok=True)
    print(sh([KPY, os.path.join(WB, "place_export.py")]).strip().splitlines()[-1])
    print(sh([KPY, os.path.join(WB, "derive_rules.py"), W]).strip().splitlines()[-1])
    cfg = {}
    if os.path.exists(os.path.join(W, "erc.yaml")):
        cfg = (yaml.safe_load(open(os.path.join(W, "erc.yaml"))) or {}).get("place") or {}
    rot_step = str(cfg.get("rot_step", 45))
    problem, rules = os.path.join(ST, "place_problem.json"), os.path.join(ST, "place_rules.json")
    # --route-search: the router's model of the current placement (moved per placement inside pcbplace) and the spec
    route_args = []
    if a.route_search:
        make_board("current", None)
        rmodel, rspec = os.path.join(ST, "model_apr_current.json"), os.path.join(ST, "spec_apr_current.json")
        print(sh([KPY, os.path.join(WB, "board_export.py"), os.path.join(ST, "ap_current.kicad_pcb"), rmodel]).strip().splitlines()[-1])
        print(sh([KPY, os.path.join(WB, "pcbr.py"), "spec", W, rmodel, rspec]).strip().splitlines()[-1])
        route_args = ["--route", rmodel, rspec, "--via-cost", str(a.via_cost)]
    # one placement per seed
    cands = []  # (name, parts or None, placer meta)
    seen = []
    cur_meta = None
    for s in [int(x) for x in a.seeds.split(",") if x.strip()]:
        sol = os.path.join(PL, f"seed{s}.json")
        # PCBW_LIVE=1 (the web site's job image): the placer's live view (docs/pcbr.md "Live view")
        live = ["--live", os.path.join(W, "run", "live", f"place-seed{s}")] if os.environ.get("PCBW_LIVE") == "1" else []
        out = sh([PLACE_BIN, problem, rules, sol, "--chains", str(a.chains), "--moves", str(a.moves), "--top", "1",
                  "--select", str(a.select), "--gap", str(a.gap), "--seed", str(s), "--rot-step", rot_step] + route_args + live)
        S = json.load(open(sol))
        cur_meta = S["current"]
        best = next((c for c in S["candidates"] if c["legal"]), None)
        line = [l for l in out.splitlines() if "best cost" in l]
        print(f"seed {s}: {line[-1].strip() if line else '?'}{'' if best else '  (no legal placement - skipped)'}")
        if best and all(sum(abs(p["x"] - q["x"]) + abs(p["y"] - q["y"]) for p, q in zip(best["parts"], k)) > 1.0 for k in seen):
            seen.append(best["parts"])
            cands.append((f"seed{s}", best["parts"], best))
    cands.insert(0, ("current", None, cur_meta))
    # the scratch boards, then the flows side by side
    for name, parts, _ in cands:
        make_board(name, parts)
    env = dict(os.environ)

    def flows(names, prefix, extra, parallel, what):
        running, todo = [], list(names)
        tr = time.time()
        while todo or running:
            while todo and len(running) < max(1, parallel):
                name = todo.pop(0)
                e = dict(env, PCBR_INPUT=os.path.join(ST, f"ap_{name}.kicad_pcb"), PCBR_MODEL=os.path.join(ST, f"model_{prefix}_{name}.json"), **extra)
                lf = open(os.path.join(PL, f"flow_{prefix}_{name}.log"), "w")
                running.append((name, subprocess.Popen(["bash", os.path.join(WB, "pcbr_flow.sh"), f"{prefix}_{name}"], cwd=W, env=e,
                                                       stdout=lf, stderr=subprocess.STDOUT), lf))
            time.sleep(0.5)
            for item in list(running):
                if item[1].poll() is not None:
                    item[2].close()
                    running.remove(item)
                    print(f"{what} {item[0]} (exit {item[1].returncode}, {time.time() - tr:.0f} s)", flush=True)
        return time.time() - tr

    meta_of = {n: m for n, _, m in cands}
    quick, quick_s = {}, None
    full = [n for n, _, _ in cands]
    if a.quick:
        quick_s = flows(full, "apq", {"PCBR_BIN": pcbr_bin, "PCBR_ROUTE_ONLY": "1", "PCBR_QUICK": "1"},
                        a.quick_parallel, "quick route")
        for n in full:
            q = router_result(f"apq_{n}")
            if not q:
                raise SystemExit(f"AUTOPLACE_FAIL quick route of {n} gave no result (run/state/pcbr_apq_{n}.log)")
            q["score"] = (-q["routed"], round(q["length_mm"] + a.via_cost * q["vias"] + meta_of[n]["cost"]["rules"], 1))
            quick[n] = q
        best_q = sorted(full, key=lambda n: quick[n]["score"])
        full = [n for n in best_q if n != "current"][:a.quick] + ["current"]
        print("quick ranking: " + ", ".join(f"{n} {quick[n]['length_mm']:.0f} mm {quick[n]['vias']} vias" for n in best_q), flush=True)
    route_s = flows(full, "ap", {"PCBR_BIN": pcbr_bin},
                    a.parallel, "routed")
    rows = []
    for name, parts, meta in cands:
        if name not in full:
            continue
        k = kpis(name)
        k.update(place_cost=round(meta["cost"]["total"], 1), rules_penalty=round(meta["cost"]["rules"], 1),
                 rules_violated=sum(1 for x in meta["rules"] if not x["ok"]), rules_total=len(meta["rules"]),
                 crossings=meta["cost"]["crossings"], angled=meta["cost"].get("angled_parts", 0))
        k["score"] = (k.get("unconnected", 999), -(k.get("routed") or 0), k.get("errors", 999),
                      round(k.get("length_mm", 1e9) + a.via_cost * k.get("vias", 0) + k["rules_penalty"], 1))
        rows.append(k)

    # does the placer's estimate rank the placements as the router does? (Spearman)
    def ranks(v):
        o = sorted(range(len(v)), key=lambda i: v[i])
        r = [0] * len(v)
        for j, i in enumerate(o):
            r[i] = j
        return r
    ok = [r for r in rows if "length_mm" in r]
    rho = None
    if len(ok) >= 3:
        pc = ranks([r["place_cost"] for r in ok])
        rc = ranks([r["length_mm"] + a.via_cost * r["vias"] for r in ok])
        n = len(ok)
        rho = round(1 - 6 * sum((x - y) ** 2 for x, y in zip(pc, rc)) / (n * (n * n - 1)), 2)
    rho_q = rho_pq = None
    if quick:
        # the quick routes vs the whole flows (the placements that got both), and the placer vs the quick routes (all)
        both = [r for r in ok if r["name"] in quick]
        if len(both) >= 3:
            qc = ranks([quick[r["name"]]["length_mm"] + a.via_cost * quick[r["name"]]["vias"] for r in both])
            rc = ranks([r["length_mm"] + a.via_cost * r["vias"] for r in both])
            n = len(both)
            rho_q = round(1 - 6 * sum((x - y) ** 2 for x, y in zip(qc, rc)) / (n * (n * n - 1)), 2)
        names = list(quick)
        if len(names) >= 3:
            pc = ranks([meta_of[x]["cost"]["total"] for x in names])
            qc = ranks([quick[x]["length_mm"] + a.via_cost * quick[x]["vias"] for x in names])
            n = len(names)
            rho_pq = round(1 - 6 * sum((x - y) ** 2 for x, y in zip(pc, qc)) / (n * (n * n - 1)), 2)
    rows.sort(key=lambda r: r["score"])
    best, cur = rows[0], next(r for r in rows if r["name"] == "current")
    for tag, r in (("best", best), ("current", cur)):
        routed = os.path.join(ST, f"routed_ap_{r['name']}.kicad_pcb")
        if os.path.exists(routed):
            subprocess.run([KPY, os.path.join(WB, "boardview.py"), "--board", routed, "--side", "both", "--no-zones",
                            "--out", os.path.join(OUT, f"autoplace_{tag}.png")], capture_output=True)
    L = ["# Autoplace report", "", f"winner: **{best['name']}** (rotation step {rot_step} deg; seeds {a.seeds}; "
         f"{len(rows)} placements routed by {a.router}, {a.parallel} side by side, {route_s:.0f} s; total {time.time() - t0:.0f} s)", "",
         f"Placer score vs routed result (length + {a.via_cost} x vias), rank correlation: {rho} "
         "(1: the placer's quick estimate orders the placements as the router does).", ""]
    if quick:
        L += [f"Quick routes (pcbr, limited rounds, no KiCad checks; {a.quick_parallel} side by side, {quick_s:.0f} s for "
              f"{len(quick)} placements): rank correlation with the whole flows {rho_q}, placer score vs quick routes {rho_pq}.", "",
              "| placement | quick: routed | mm | vias | s | whole flow |", "|---|---|---|---|---|---|"]
        for n in sorted(quick, key=lambda x: quick[x]["score"]):
            q = quick[n]
            L.append(f"| {n} | {q['routed']}/{q['nets']} | {q['length_mm']} | {q['vias']} | {q['secs']:.1f} | {'yes' if n in full else '-'} |")
        L += [""]
    L += [
         "| placement | routed | unconnected | DRC errors | warnings | length mm | vias | rules violated | rule penalty | "
         "airwire crossings | parts at 45 deg | placer score |", "|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for r in rows:
        L.append(f"| {r['name']} | {r.get('routed', '?')}/{r.get('nets', '?')} | {r.get('unconnected', '?')} | {r.get('errors', '?')} | "
                 f"{r.get('warnings', '?')} | {r.get('length_mm', '?')} | {r.get('vias', '?')} | {r['rules_violated']}/{r['rules_total']} | "
                 f"{r['rules_penalty']} | {r['crossings']} | {r['angled']} | {r['place_cost']} |")
    bm = next(m for n, _, m in cands if n == best["name"])
    L += ["", "## Rules the winner still violates", ""]
    L += [f"- {x['why']}: {x['value']} (limit {x['limit']}{', pad edge to edge' if x.get('edge') else ''})"
          for x in bm["rules"] if not x["ok"]] or ["- none"]
    open(os.path.join(OUT, "autoplace.md"), "w").write("\n".join(L) + "\n")
    json.dump(rows, open(os.path.join(PL, "results.json"), "w"), indent=1, default=str)
    if a.apply and best["name"] != "current":
        shutil.copy(PCB, os.path.join(PL, "board.before-autoplace.kicad_pcb"))
        shutil.copy(os.path.join(ST, f"routed_ap_{best['name']}.kicad_pcb"), PCB)
        print(f"applied {best['name']} to project/board.kicad_pcb (backup: run/state/place/board.before-autoplace.kicad_pcb)")
    print(f"AUTOPLACE_OK winner {best['name']}: {best.get('routed')}/{best.get('nets')} routed, {best.get('unconnected')} unconnected, "
          f"{best.get('errors')} DRC errors, {best.get('length_mm')} mm, {best.get('vias')} vias (current: {cur.get('length_mm')} mm, "
          f"{cur.get('vias')} vias); rank correlation {rho}; report run/out/autoplace.md")


if __name__ == "__main__":
    sys.exit(main())
