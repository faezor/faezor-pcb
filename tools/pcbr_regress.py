#!/usr/bin/env python3
"""pcbr against the repo's boards: each routed from its placed state by the whole flow (tools/pcbr_flow.sh), then
judged by KiCad - nets routed, DRC violations by type, unconnected items, pair skew - next to the committed board's
own DRC. Runs where tools/ws.sh runs (this machine or the remote in .pcbw.env); one board after the other.

  python3 tools/pcbr_regress.py [boards..] [--tag t90] [--set k=v ..] [--summary-only]     # REGRESS_OK / REGRESS_FAIL
Use the placed board from run/state when available. Otherwise strip a copy of the committed
board and refill the zones. Compare the result against the original KiCad DRC.

  python3 tools/pcbr_regress.py strip <in.kicad_pcb> <out.kicad_pcb> [--every 6] [--routes routes.yaml]
"""
import argparse, json, os, re, shlex, subprocess, sys, time

WB = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WS = os.path.join(WB, "tools", "ws.sh")


def ws(board, cmd, timeout=None):
    r = subprocess.run([WS, "run", f"boards/{board}", cmd], cwd=WB, capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


def pull(*paths):
    subprocess.run([WS, "pull", *paths], cwd=WB, capture_output=True)


def drc_counts(path):
    d = json.load(open(path))
    by = {}
    for v in d.get("violations", []):
        k = f"{v['type']} ({v['severity']})"
        by[k] = by.get(k, 0) + 1
    return by, len(d.get("unconnected_items", []))


def strip_every(src, dst, every, routes):
    """the copper of every <every>-th signal net (sorted by name; not the planes or the nets with own widths) taken
    off - text level (pcbedit), no KiCad needed"""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import pcbedit
    import yaml
    rs = (yaml.safe_load(open(routes)) or {}) if routes and os.path.exists(routes) else {}
    skip = set(rs.get("planes") or []) | set((rs.get("widths") or {}).keys())
    txt = open(src).read()
    nn = {num: name for name, num in pcbedit.net_numbers(txt).items()}
    rx = re.compile(r'\(net (\d+)\)|\(net "([^"]*)"\)')

    def net_of(node):
        m = rx.search(node)
        return (nn.get(m.group(1), "") if m.group(1) else m.group(2)) if m else ""
    have = sorted({net_of(node) for _, _, node in pcbedit.nodes(txt, ["segment", "arc"])} - skip - {""})
    want = set(have[::every])
    txt, n = pcbedit.strip(txt, lambda node: net_of(node) in want)
    open(dst, "w").write(txt)
    print(f"STRIP_OK {n} items of {len(want)} of {len(have)} signal nets taken off -> {dst}")


def main():
    if sys.argv[1:2] == ["strip"]:
        sp = argparse.ArgumentParser()
        sp.add_argument("cmd"); sp.add_argument("src"); sp.add_argument("dst")
        sp.add_argument("--every", type=int, default=6); sp.add_argument("--routes")
        s = sp.parse_args()
        return strip_every(s.src, s.dst, s.every, s.routes)
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("boards", nargs="*")
    ap.add_argument("--tag", default="t90")
    ap.add_argument("--set", nargs="+", default=[], metavar="K=V", help="router params for every board")
    ap.add_argument("--summary-only", action="store_true", help="only read the results of an earlier run")
    ap.add_argument("--router", default="pcbr", choices=["pcbr"], help="which router the flow runs (same inputs / output)")
    a = ap.parse_args()
    root = os.path.join(WB, "boards")
    boards = a.boards or sorted(b for b in (os.listdir(root) if os.path.isdir(root) else [])
                                if os.path.exists(os.path.join(WB, "boards", b, "project", "board.kicad_pcb")))
    if not boards or not re.fullmatch(r"[A-Za-z0-9_.-]+", a.tag):
        ap.error("select a board and use a simple tag")
    tag = a.tag
    setarg = (" --set " + shlex.join(a.set)) if a.set else ""
    crate = a.router
    if not a.summary_only and not os.environ.get("PCBR_BIN"):
        subprocess.run([WS, "push", f"{crate}/src", f"{crate}/Cargo.toml", f"{crate}/Cargo.lock", "tools", "specs", f"boards/{boards[0]}"],
                       cwd=WB, check=True, capture_output=True)
        rc, out = ws(boards[0], "cd $R/pcbr && cargo build --release --locked")
        if rc:
            print(out[-2000:])
            raise SystemExit(f"REGRESS_FAIL {crate} does not build")
    rows = []
    for b in boards:
        rel = f"boards/{b}"
        has_pre = os.path.exists(os.path.join(WB, rel, "run", "state", "board_prerouting.kicad_pcb"))
        own_pre = not has_pre and os.path.exists(os.path.join(WB, rel, "run", "prerouting.py"))
        inp = "run/state/board_prerouting.kicad_pcb" if has_pre else "run/state/regress_t0.kicad_pcb"
        t0 = time.time()
        if not a.summary_only:
            subprocess.run([WS, "push", rel, "tools", "specs"], cwd=WB, capture_output=True)
            prep = ("" if has_pre else
                    f'$KPY run/prerouting.py | tail -1 && python3 wb/pcbr_regress.py strip run/state/board_prerouting.kicad_pcb {inp} '
                    f'--routes run/routes.yaml && python3 wb/drc_rules.py --beside project/board.kicad_pcb {inp} > /dev/null && ' if own_pre else
                    f'python3 -c "import sys; sys.path.insert(0, \'wb\'); import pcbedit; '
                    f't = open(\'project/board.kicad_pcb\').read(); t, n = pcbedit.strip(t, lambda node: True); '
                    f'open(\'{inp}\', \'w\').write(t); print(\'stripped\', n)" && '
                    # the board's rules next to the copy before KiCad first saves it (a save writes its defaults there)
                    f'python3 wb/drc_rules.py --beside project/board.kicad_pcb {inp} > /dev/null && $KPY wb/refill_zones.py {inp} | tail -1 && ')
            # the workbench's DRC severities on the committed board too (the run's copy gets them from refill_zones.py):
            # otherwise silk_overlap (error) would count as new against silk_overlap (warning)
            base = ("python3 wb/drc_rules.py project/board.kicad_pro > /dev/null && "
                    "$KCLI pcb drc --format json --severity-all -o run/state/regress_base_t0.json project/board.kicad_pcb > /dev/null && ")
            rc, out = ws(b, f'set -o pipefail; cd $PCB_WS && mkdir -p run/state && {prep}{base}PCBR_INPUT={inp} bash wb/pcbr_flow.sh {tag}{setarg} 2>&1 | tail -40')
            print(f"=== {b} ({time.time() - t0:.0f} s, exit {rc})\n" + "\n".join(out.splitlines()[-12:]), flush=True)
        pull(f"{rel}/run/state/drc_{tag}.json", f"{rel}/run/state/pcbr_{tag}.log", f"{rel}/run/state/regress_base_t0.json")
        st = os.path.join(WB, rel, "run", "state")
        row = {"board": b, "input": inp, "seconds": round(time.time() - t0), "router": crate}
        if not a.summary_only and rc:
            row["error"] = f"flow exited {rc}"
        try:
            log = open(os.path.join(st, f"pcbr_{tag}.log")).read()
            m = re.search(r"PCBR_DONE (\d+) of (\d+) nets routed, (\d+) unrouted .*?, ([0-9.]+) mm, (\d+) vias.*?([0-9.]+) GB", log)
            if m:
                row.update(routed=int(m.group(1)), nets=int(m.group(2)), length_mm=float(m.group(4)), vias=int(m.group(5)),
                           peak_gb=float(m.group(6)))
            tm = re.findall(r"^\[ *([0-9.]+)s\]", log, re.M)
            row["router_s"] = float(tm[-1]) if tm else None
            row["skew_over"] = len(re.findall(r"skew [0-9.]+ mm \(max [0-9.]+\)  OVER", log))
            row["channels"] = len(re.findall(r"^\[ *[0-9.]+s\] channel ", log, re.M))
        except OSError:
            row["error"] = "no router log"
        try:
            by, unc = drc_counts(os.path.join(st, f"drc_{tag}.json"))
            row.update(drc=by, unconnected=unc)
        except (OSError, ValueError):
            row["error"] = row.get("error", "") + " no DRC report"
        try:
            bby, bunc = drc_counts(os.path.join(st, "regress_base_t0.json"))
            row.update(base_drc=bby, base_unconnected=bunc)
        except (OSError, ValueError):
            pass
        new = {k: v for k, v in row.get("drc", {}).items() if v > row.get("base_drc", {}).get(k, 0)}
        row["new_drc"] = new
        row["ok"] = ("error" not in row and "routed" in row and row["routed"] == row["nets"] and row.get("unconnected") == 0 and not new
                     and not row.get("skew_over"))
        rows.append(row)
    os.makedirs(os.path.join(WB, "cache", "regress"), exist_ok=True)
    json.dump(rows, open(os.path.join(WB, "cache", "regress", f"{tag}.json"), "w"), indent=1)
    print(f"\n{'board':20} {'nets':>9} {'unconn':>6} {'DRC (committed)':>16} {'new DRC types':30} {'router s':>8} {'GB':>5}  ok")
    for r in rows:
        nd = sum(r.get("drc", {}).values())
        bd = sum(r.get("base_drc", {}).values())
        print(f"{r['board']:20} {str(r.get('routed', '?')) + '/' + str(r.get('nets', '?')):>9} {str(r.get('unconnected', '?')):>6} "
              f"{f'{nd} ({bd})':>16} {', '.join(f'{k} {v}' for k, v in r['new_drc'].items())[:30]:30} "
              f"{str(r.get('router_s', '?')):>8} {str(r.get('peak_gb', '?')):>5}  {'yes' if r['ok'] else 'NO ' + r.get('error', '')}")
    ok = all(r["ok"] for r in rows)
    print("REGRESS_OK" if ok else "REGRESS_FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
