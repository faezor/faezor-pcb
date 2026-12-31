#!/usr/bin/env python3
"""Fail the build when circuit_graph.json, board.kicad_sch and board.kicad_pcb disagree.

  netaudit.py boards/<board>               # exports the sch netlist via bin/kicad
  netaudit.py boards/<board> --sch-net run/out/sch.net   # use an existing export

Checks, per pin (ref.pin):
  * same connectivity (net partitions) in all three  -> ERROR otherwise
  * same net NAME (after stripping KiCad's sheet path, '/Power/VBUS' -> 'VBUS') -> WARN otherwise
  * same component set, value, footprint and LCSC number -> ERROR / WARN
Unconnected pads (KiCad 'unconnected-(...)' nets) count as no net.
"""
import argparse, os, re, subprocess, sys
from collections import defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import graphlib  # noqa: E402
from verc import parse_sexpr  # noqa: E402

WB = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def norm_net(n, sheets=()):
    """KiCad's net name without the sheet path a local label gets ("/Power/VBUS" -> "VBUS"; sheets: the schematic's
    sheet paths, longest first)"""
    if n is None or n.startswith("unconnected-") or n == "":
        return None
    for sp in sheets:
        if sp != "/" and n.startswith(sp):
            return n[len(sp):]
    return n.lstrip("/")


def find(node, tag):
    return [c for c in node if isinstance(c, list) and c and c[0] == tag]


def first(node, tag, default=None):
    f = find(node, tag)
    return f[0][1] if f and len(f[0]) > 1 else default


def sch_from_netlist(path):
    tree = parse_sexpr(open(path).read())[0]
    pins, comps = {}, {}
    sheets = sorted({first(sh, "name") for sh in find(first_node(tree, "design"), "sheet")} - {None},
                    key=len, reverse=True)
    for comp in find(first_node(tree, "components"), "comp"):
        ref = first(comp, "ref")
        props = {p[1][1]: p[2][1] for p in find(comp, "property") if len(p) > 2}
        comps[ref] = {"value": first(comp, "value"), "footprint": first(comp, "footprint"),
                      "lcsc": props.get("LCSC") or props.get("LCSC Part #") or props.get("JLCPCB Part #")}
    for net in find(first_node(tree, "nets"), "net"):
        name = norm_net(first(net, "name"), sheets)
        for node in find(net, "node"):
            ref, pin = first(node, "ref"), first(node, "pin")
            if ref.startswith("#"):
                continue
            if name:
                pins[(ref, pin)] = name
    return pins, {r: c for r, c in comps.items() if not r.startswith("#")}


def first_node(tree, tag):
    f = find(tree, tag)
    return f[0] if f else []


def pcb_from_board(path):
    tree = parse_sexpr(open(path).read())[0]
    pins, comps, mech = {}, {}, set()
    for fp in find(tree, "footprint"):
        props = {p[1]: p[2] for p in find(fp, "property") if len(p) > 2}
        ref = props.get("Reference")
        if not ref or ref.startswith("#") or ref.startswith("REF"):
            continue
        comps[ref] = {"value": props.get("Value"), "footprint": fp[1],
                      "lcsc": props.get("LCSC") or props.get("LCSC Part #")}
        for pad in find(fp, "pad"):
            num = pad[1]
            if not num:
                continue
            netn = find(pad, "net")
            name = norm_net(netn[0][-1]) if netn else None
            if name:
                if (ref, num) in pins and pins[(ref, num)] != name:
                    pins[(ref, num)] = pins[(ref, num)] + "|" + name
                else:
                    pins[(ref, num)] = name
        if not any((ref, p[1]) in pins for p in find(fp, "pad")):
            mech.add(ref)
    return pins, comps, mech


def partition(pins):
    groups = defaultdict(set)
    for k, n in pins.items():
        groups[n].add(k)
    return {frozenset(v): n for n, v in groups.items()}


def compare(label, a, b, out):
    """a, b: {(ref,pin): net}. Returns number of errors added."""
    errs = 0
    pa, pb = partition(a), partition(b)
    by_pin_b = {}
    for s, n in pb.items():
        for k in s:
            by_pin_b[k] = s
    for s, n in sorted(pa.items(), key=lambda kv: kv[1]):
        if s in pb:
            if pb[s] != n:
                out.append(("WARN", f"{label}: net {n!r} is named {pb[s]!r}"))
            continue
        # find how it differs
        others = {frozenset(by_pin_b.get(k, ())) for k in s}
        missing = sorted(f"{r}.{p}" for r, p in s if (r, p) not in b)
        detail = []
        if missing:
            detail.append(f"unconnected in 2nd: {', '.join(missing)}")
        for o in others:
            if o:
                extra = sorted(f"{r}.{p}" for r, p in o - s)
                lost = sorted(f"{r}.{p}" for r, p in s - o)
                if extra:
                    detail.append(f"merged with {pb[o]!r} (+{', '.join(extra)})")
                if lost and len(others) > 1:
                    detail.append(f"split: {pb[o]!r} lacks {', '.join(lost)}")
        out.append(("ERROR", f"{label}: net {n!r} differs — " + "; ".join(detail)))
        errs += 1
    for k in sorted(set(b) - set(a)):
        out.append(("ERROR", f"{label}: {k[0]}.{k[1]} on {b[k]!r} only in 2nd"))
        errs += 1
    return errs


def compare_comps(label, a, b, out, fields=("value", "footprint", "lcsc"), mech=()):
    for r in sorted(set(a) - set(b)):
        out.append(("ERROR", f"{label}: {r} missing in 2nd"))
    for r in sorted(set(b) - set(a)):
        if r in mech:
            continue  # PCB-only mechanical part (mounting hole, fiducial, logo)
        out.append(("ERROR", f"{label}: {r} only in 2nd"))
    for r in sorted(set(a) & set(b)):
        for f in fields:
            x, y = a[r].get(f), b[r].get(f)
            if f == "footprint" and x and y:
                x, y = x.split(":")[-1], y.split(":")[-1]
            if x and y and x != y:
                out.append(("WARN", f"{label}: {r} {f} {x!r} vs {y!r}"))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--sch-net", help="existing kicadsexpr netlist of the schematic")
    ap.add_argument("--strict", action="store_true", help="warnings fail too")
    a = ap.parse_args()
    bd = os.path.abspath(a.board)
    g = graphlib.load(os.path.join(bd, "run", "state", "circuit_graph.json"))
    gp = {(r, p): n for r, pins in graphlib.pad_nets(g).items() for p, n in pins.items()}
    gc = {r: {"value": c.get("value"), "footprint": c.get("footprint"), "lcsc": c.get("lcsc")}
          for r, c in graphlib.components(g).items()}

    net = a.sch_net
    if not net:
        net = os.path.join(bd, "run", "out", "sch.net")
        os.makedirs(os.path.dirname(net), exist_ok=True)
        # no schematic, or one KiCad cannot export: a verdict, not a traceback (a routed board's gate run on a machine
        # whose build writes no schematic ended this step with CalledProcessError and no status)
        if not os.path.isfile(os.path.join(bd, "project", "board.kicad_sch")):
            print("NETAUDIT_FAIL: no schematic (project/board.kicad_sch) - the board's netlist generator writes it "
                  "(tools/schgen.py); graph = schematic = pcb cannot be shown without it")
            return 1
        r = subprocess.run([os.path.join(WB, "bin", "kicad"), bd, "kicad-cli", "sch", "export", "netlist",
                            "--format", "kicadsexpr", "-o", "/workspace/run/out/sch.net",
                            "/workspace/project/board.kicad_sch"], capture_output=True, text=True)
        if r.returncode:
            print((r.stdout or "")[-400:], (r.stderr or "")[-400:])
            print(f"NETAUDIT_FAIL: kicad-cli could not export the schematic's netlist (exit {r.returncode})")
            return 1
        # exported where tools/ws.sh runs KiCad (here: nothing to fetch; the remote: fetch it)
        subprocess.run([os.path.join(WB, "tools", "ws.sh"), "pull", os.path.relpath(net, WB)], check=True)
    sp, sc = sch_from_netlist(net)
    pp, pc, mech = pcb_from_board(os.path.join(bd, "project", "board.kicad_pcb"))

    out = []
    compare("graph->sch", gp, sp, out)
    compare("graph->pcb", gp, pp, out)
    compare_comps("graph->sch", gc, sc, out)
    # PCB value text is silkscreen shorthand (build_pcb VALUES) -> compare footprints only
    compare_comps("graph->pcb", gc, pc, out, fields=("footprint",), mech=mech)
    for sev, msg in out:
        print(f"{sev:5} {msg}")
    errs = sum(1 for s, _ in out if s == "ERROR")
    warns = sum(1 for s, _ in out if s == "WARN")
    print(f"graph {len(gp)} pins / sch {len(sp)} / pcb {len(pp)}")
    if errs or (a.strict and warns):
        print(f"NETAUDIT_FAIL: {errs} error(s), {warns} warning(s)")
        return 1
    print(f"NETAUDIT_OK ({warns} warning(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
