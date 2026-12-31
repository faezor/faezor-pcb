#!/usr/bin/env python3
"""What does a carrier board actually use of a module (compute module, SoM, ...)?

  python3 tools/module_usage.py NETLIST.xml --ref U20 --out usage.json

NETLIST is a KiCad XML netlist (kicad-cli sch export netlist --format kicadxml).
For every pin of --ref: pin name, net, and the parts it reaches. Series resistors
(<= 100 R) are looked through, so "GPIO12 -> R129 -> U5.13(nCS)" shows the real
peer. Pins on unconnected-* nets or with no peer are reported as unused; those are
the functions a replacement module may leave out.
"""
import argparse, collections, json, re, sys
import xml.etree.ElementTree as ET

RAILS = {"GND"}


def ohms(v):
    m = re.match(r"^\s*([\d.]+)\s*([RkKmM]?)([\d]*)", v or "")
    if not m:
        return None
    x = float(m.group(1) + ("." + m.group(3) if m.group(3) else ""))
    return x * {"": 1, "R": 1, "k": 1e3, "K": 1e3, "m": 1e-3, "M": 1e6}[m.group(2)]


def usage(path, ref, series_max=100.0):
    t = ET.parse(path).getroot()
    comps = {c.get("ref"): c.findtext("value") for c in t.iter("comp")}
    names = {}
    pins = collections.defaultdict(dict)  # ref -> pin -> net
    nets = collections.defaultdict(list)  # net -> [(ref, pin, function)]
    for n in t.iter("net"):
        for nd in n.iter("node"):
            pins[nd.get("ref")][nd.get("pin")] = n.get("name")
            nets[n.get("name")].append((nd.get("ref"), nd.get("pin"), nd.get("pinfunction") or ""))
            if nd.get("ref") == ref:
                names[nd.get("pin")] = nd.get("pinfunction") or ""
    if ref not in comps:
        sys.exit(f"{ref} not in netlist")

    def peers(net):
        out = []
        for r, p, f in nets[net]:
            if r == ref:
                continue
            v = comps.get(r, "")
            if r.startswith("R") and ohms(v) is not None and ohms(v) <= series_max and len(pins[r]) == 2:
                other = [x for q, x in pins[r].items() if q != p][0]
                far = [f"{a}.{b}({c})" for a, b, c in nets[other] if a != r]
                out.append({"via": f"{r} {v}", "net": other, "to": far})
            else:
                out.append({"to": [f"{r}.{p}({f})"], "value": v})
        return out

    rows = []
    for p in sorted(pins[ref], key=lambda s: (len(s), s)):
        net = pins[ref][p]
        unused = net.startswith("unconnected-") or not any(r != ref for r, _, _ in nets[net])
        rows.append({"pin": p, "name": names.get(p, ""), "net": net, "used": not unused,
                     "peers": [] if unused or net in RAILS else peers(net)})
    return rows


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("netlist")
    ap.add_argument("--ref", required=True)
    ap.add_argument("--out")
    a = ap.parse_args()
    rows = usage(a.netlist, a.ref)
    used = [r for r in rows if r["used"]]
    print(f"{a.ref}: {len(rows)} pins, {len(used)} used, {len(rows) - len(used)} unused")
    for r in used:
        if r["net"] in RAILS:
            continue
        s = "; ".join((f"{x['via']} -> " if "via" in x else "") + ",".join(x["to"][:3]) for x in r["peers"])
        print(f"  {r['pin']:>4} {r['name']:<22} {r['net']:<44} {s[:110]}")
    if a.out:
        json.dump(rows, open(a.out, "w"), indent=1)


if __name__ == "__main__":
    main()
