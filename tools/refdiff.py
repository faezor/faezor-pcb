#!/usr/bin/env python3
"""Compare our circuit around one IC with a reference design's (a vendor's evaluation board), pin by pin.

  python3 tools/refdiff.py --graph boards/b/run/state/circuit_graph.json --ref-dir <pstxnet dir> \\
      --ours U1 --theirs U1 [--bom ref_bom.xls] [--out diff.md]

Pins are matched by NAME (ball names are package-independent). For each pin: the effective net
(following populated 0R links), the parts hanging on it (value + which of their pins) and, for
rails, just the rail. DNP parts (from the reference BOM) are dropped. The report lists pins whose
circuit differs, so a reviewer only reads the differences.
"""
import argparse, collections, json, os, re, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import allegro_net  # noqa: E402

RAIL_MIN = 12  # nets with this many nodes are rails: compare by name only


def populated_from_bom(path):
    if not path:
        return None
    import xlrd
    s = xlrd.open_workbook(path).sheet_by_index(0)
    pop = set()
    for i in range(s.nrows):
        row = [str(c).strip() for c in s.row_values(i)]
        refs = [c for c in row if re.fullmatch(r"([A-Z]+\d+,)*[A-Z]+\d+", c)]
        if refs and "DNP" not in row:
            pop |= set(refs[0].split(","))
    return pop


def zero_ohm(val):
    return bool(re.search(r"(^|_)0R(/|$|_)|^0$|^0R0?$", val or ""))


class Design:
    def __init__(self, nets, parts, pop=None):
        """nets: {net: [(ref, pin, pinname)]}, parts: {ref: value}"""
        self.parts = parts
        self.pop = pop
        # union-find over nets joined by populated 0R resistors
        parent = {n: n for n in nets}

        def f(a):
            while parent[a] != a:
                parent[a] = parent[parent[a]]
                a = parent[a]
            return a
        byref = collections.defaultdict(list)
        for n, nodes in nets.items():
            for r, p, nm in nodes:
                byref[r].append(n)
        for r, ns in byref.items():
            if r.startswith("R") and zero_ohm(parts.get(r, "")) and self.fitted(r) and len(set(ns)) == 2:
                a, b = map(f, set(ns))
                parent[a] = b
        self.eff = collections.defaultdict(list)
        self.name = {}
        for n, nodes in nets.items():
            root = f(n)
            self.eff[root] += [x for x in nodes if not (x[0].startswith("R") and zero_ohm(parts.get(x[0], "")))]
            self.name.setdefault(root, set()).add(n)
        self.root = {n: f(n) for n in nets}

    def fitted(self, ref):
        return self.pop is None or ref in self.pop

    def pin_sig(self, ic, pinname_to_net):
        out = {}
        for pname, net in pinname_to_net.items():
            root = self.root.get(net)
            if root is None:
                out[pname] = "NC"
                continue
            nodes = [x for x in self.eff[root] if x[0] != ic and self.fitted(x[0])]
            if not nodes:
                out[pname] = "NC"
            elif len(nodes) >= RAIL_MIN:
                out[pname] = "RAIL"
            else:
                out[pname] = " + ".join(sorted(desc(r, self.parts.get(r, ""), nm) for r, p, nm in nodes))
        return out


def desc(ref, value, pinname):
    """passives by value (R 10K, C 100NF), everything else by kind + pin name (U:SDA)"""
    kind = re.match(r"[A-Z]+", ref).group()
    if kind in ("R", "C", "L", "FB"):
        return f"{kind} {normval(value)}"
    return f"{kind}:{pinname}"


def normval(v):
    v = str(v).upper()
    m = re.search(r"_(\d[\d.]*[KMRUNP]?F?)(?:/|$)", v) or re.match(r"^(\d[\d.]*\s*[KMRUNP]?)", v)
    x = (m.group(1) if m else v).replace(" ", "").replace("F", "").rstrip("R") or "0"
    x = re.sub(r"^(\d+)U$", r"\1U", x)
    return x.replace(".0K", "K")


def norm(v):
    v = str(v)
    m = re.search(r"_(\d[\d.]*[KMRUNP]?[A-Z]*)(/|$)", v.upper())
    return m.group(1) if m else v


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--graph", required=True)
    ap.add_argument("--ref-dir", required=True)
    ap.add_argument("--ours", default="U1")
    ap.add_argument("--theirs", default="U1")
    ap.add_argument("--pinnames", help="json {pin_number: pin_name} for OUR ic (else taken from the reference by number)")
    ap.add_argument("--bom")
    ap.add_argument("--out")
    a = ap.parse_args()
    rnets, rparts = allegro_net.load(a.ref_dir)
    ref = Design(rnets, rparts, populated_from_bom(a.bom))
    their = {}
    for n, nodes in rnets.items():
        for r, p, nm in nodes:
            if r == a.theirs:
                their.setdefault(nm, n)
    g = json.load(open(a.graph))
    gnets = collections.defaultdict(list)
    names = json.load(open(a.pinnames)) if a.pinnames else {}
    vals = {c["ref"]: c.get("value", "") for c in g["components"]}
    for n in g["nets"]:
        for p in n["pins"]:
            r, pin = p.split(".", 1)
            gnets[n["name"]].append((r, pin, names.get(pin, pin) if r == a.ours else pin))
    ours = Design(gnets, vals)
    mine = {}
    for n, nodes in gnets.items():
        for r, p, nm in nodes:
            if r == a.ours:
                mine.setdefault(nm, n)
    s_ref = ref.pin_sig(a.theirs, their)
    s_our = ours.pin_sig(a.ours, mine)
    rows = []
    for pn in sorted(set(s_ref) | set(s_our)):
        x, y = s_ref.get(pn, "NC"), s_our.get(pn, "NC")
        if x != y:
            rows.append((pn, x, y))
    L = [f"# {a.ours} vs reference {a.theirs}: {len(rows)} pins differ (of {len(set(s_ref) | set(s_our))})", "",
         "| pin | reference | ours |", "|---|---|---|"] + [f"| {p} | {x} | {y} |" for p, x, y in rows]
    txt = "\n".join(L) + "\n"
    if a.out:
        open(a.out, "w").write(txt)
    print(txt if len(txt) < 20000 else txt[:20000] + "\n...")


if __name__ == "__main__":
    main()
