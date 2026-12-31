#!/usr/bin/env python3
"""Read an OrCAD/Allegro expanded netlist (pstxnet.dat + pstxprt.dat), e.g. chip vendors' reference designs.

  python3 tools/allegro_net.py <dir with pstxnet.dat> [--ref U1] [--net REGEX] [--part REGEX]

As a module: load(dir) -> (nets, parts)
  nets:  {net_name: [(ref, pin_number, pin_name), ...]}
  parts: {ref: part_name}   (part_name = OrCAD part string, e.g. 'C_SC0402-A_22UF/6.3V')
"""
import argparse, os, re


def load(d):
    nets, cur = {}, None
    lines = open(os.path.join(d, "pstxnet.dat"), errors="replace").read().splitlines()
    i = 0
    while i < len(lines):
        l = lines[i]
        if l.startswith("NET_NAME"):
            cur = lines[i + 1].strip().strip("'")
            nets[cur] = []
            i += 2
            continue
        m = re.match(r"NODE_NAME\s+(\S+)\s+(\S+)", l)
        if m and cur is not None:
            pname = ""
            if i + 2 < len(lines):
                mm = re.match(r"\s*'(.*)':;", lines[i + 2])
                pname = mm.group(1) if mm else ""
            nets[cur].append((m.group(1), m.group(2), pname))
            i += 3
            continue
        i += 1
    parts = {}
    p = os.path.join(d, "pstxprt.dat")
    if os.path.exists(p):
        for m in re.finditer(r"PART_NAME\s*\n\s*(\S+)\s+'([^']*)'", open(p, errors="replace").read()):
            parts[m.group(1)] = m.group(2)
    return nets, parts


def pins_of(nets, ref):
    """{pin_number: (net, pin_name)} for one part."""
    out = {}
    for n, nodes in nets.items():
        for r, p, nm in nodes:
            if r == ref:
                out[p] = (n, nm)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("dir")
    ap.add_argument("--ref")
    ap.add_argument("--net")
    ap.add_argument("--part")
    a = ap.parse_args()
    nets, parts = load(a.dir)
    if a.part:
        for r, pn in sorted(parts.items()):
            if re.search(a.part, pn, re.I):
                print(r, pn)
    if a.ref:
        for p, (n, nm) in sorted(pins_of(nets, a.ref).items()):
            print(f"{a.ref}.{p:<6} {nm:<24} {n}")
    if a.net:
        for n, nodes in sorted(nets.items()):
            if re.search(a.net, n):
                print(n, " ".join(f"{r}.{p}({nm})" for r, p, nm in nodes))
    if not (a.ref or a.net or a.part):
        print(f"{len(nets)} nets, {len(parts)} parts")


if __name__ == "__main__":
    main()
