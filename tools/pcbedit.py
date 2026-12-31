#!/usr/bin/env python3
"""Safe text-level edits of .kicad_pcb (pcbnew's SWIG Remove() corrupts bindings in
the pcb-agent-kicad image, so deletions are done on the s-expression instead).

  pcbedit.py board.kicad_pcb --strip-nets SCLK MISO CS     # remove their tracks/vias/arcs
  pcbedit.py board.kicad_pcb --strip-unlocked              # keep only locked copper
  pcbedit.py board.kicad_pcb --strip-nets A B --only-unlocked   # their router copper, not locked escapes
"""
import argparse, re, sys


def nodes(txt, tags):
    """Yield (start, end, text) of top-level-ish nodes whose tag is in tags."""
    i = 0
    pat = re.compile(r"\((%s)[\s(]" % "|".join(tags))
    while True:
        m = pat.search(txt, i)
        if not m:
            return
        j, depth = m.start(), 0
        k = j
        while True:
            c = txt[k]
            if c == '"':
                k = txt.index('"', k + 1)
            elif c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
                if depth == 0:
                    break
            k += 1
        yield j, k + 1, txt[j:k + 1]
        i = k + 1


def net_numbers(txt):
    # KiCad 9 board header: (net 3 "MISO")
    return {name: num for num, name in re.findall(r'^\s*\(net (\d+) "([^"]*)"\)', txt, re.M)}


def strip(txt, pred):
    out, last, n = [], 0, 0
    for s, e, node in nodes(txt, ["segment", "via", "arc"]):
        if pred(node):
            out.append(txt[last:s]); last = e; n += 1
            # swallow the rest of the line
            while last < len(txt) and txt[last] in " \t":
                last += 1
            if last < len(txt) and txt[last] == "\n":
                last += 1
    out.append(txt[last:])
    return "".join(out), n


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("board")
    ap.add_argument("--strip-nets", nargs="+")
    ap.add_argument("--strip-unlocked", action="store_true")
    ap.add_argument("--only-unlocked", action="store_true", help="with --strip-nets: keep their locked copper")
    ap.add_argument("--new-vs", metavar="BASE", help="with --strip-nets: only copper that BASE (e.g. the pre-routing "
                    "snapshot) does not have, by uuid - keeps transplanted/escape copper")
    ap.add_argument("--strip-zones", action="store_true", help="remove copper zones (keeps rule areas / keepouts)")
    a = ap.parse_args()
    txt = open(a.board).read()
    nn = net_numbers(txt)
    if a.strip_nets:
        want = set()
        for n in a.strip_nets:
            if nn and n not in nn or not nn and f'(net "{n}")' not in txt:  # KiCad 10: no net table, names inline
                sys.exit(f"no net {n}")
            if n in nn:
                want.add(nn[n])
        rx = re.compile(r'\(net (\d+)\)|\(net "([^"]*)"\)')
        base_ids = set(re.findall(r'\(uuid "([^"]+)"\)', open(a.new_vs).read())) if a.new_vs else None

        def pred(node):
            m = rx.search(node)
            if a.only_unlocked and ("(locked yes)" in node or node.startswith("(segment locked")):
                return False
            if base_ids is not None:
                u = re.search(r'\(uuid "([^"]+)"\)', node)
                if u and u.group(1) in base_ids:
                    return False
            return bool(m) and (m.group(1) in want or m.group(2) in a.strip_nets)
        txt, n = strip(txt, pred)
        print(f"stripped {n} copper item(s) of {', '.join(a.strip_nets)}")
    if a.strip_unlocked:
        txt, n = strip(txt, lambda node: "(locked yes)" not in node and not node.startswith("(segment locked"))
        print(f"stripped {n} unlocked copper item(s)")
    if a.strip_zones:
        out, last, n = [], 0, 0
        for s, e, node in nodes(txt, ["zone"]):
            if "(keepout" in node or "(rule_area" in node or "(placement" in node and "(net " not in node:
                continue
            out.append(txt[last:s]); last = e; n += 1
        out.append(txt[last:]); txt = "".join(out)
        print(f"stripped {n} copper zone(s)")
    open(a.board, "w").write(txt)


if __name__ == "__main__":
    main()
