#!/usr/bin/env python3
"""Count the signal nets that are not fully connected (run inside the KiCad image).

  bin/kicad boards/<b> python3 /workspace/wb/unrouted.py --spec /workspace/run/routes.yaml \\
      [--board /workspace/project/board.kicad_pcb] [--exclude GND VDD_..] [--group NAME=GLOB,GLOB ..]

A net counts as unrouted when its copper is more than one island (router.islands: connectivity on every copper
layer; zones are not counted, so plane nets belong in --exclude). Nets are reported per --group in the given
order (first match wins), the rest under "other". Last line: UNROUTED <n> of <total>.
"""
import argparse, fnmatch, os, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbgeom as G  # noqa: E402
import router  # noqa: E402
import yaml  # noqa: E402


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=router.BOARD)
    ap.add_argument("--spec", default=router.SPEC)
    ap.add_argument("--exclude", nargs="*", default=[])
    ap.add_argument("--group", nargs="*", default=[], metavar="NAME=GLOB,GLOB")
    a = ap.parse_args()
    spec = yaml.safe_load(open(a.spec))
    router.LNAMES = list(spec.get("layers") or router.LNAMES)
    b = G.load(a.board)
    names = sorted({p.GetNetname() for fp, p in G.pads(b) if p.GetNetname()}
                   - {n for n in {p.GetNetname() for fp, p in G.pads(b)} if any(fnmatch.fnmatchcase(n, q) for q in a.exclude)})
    bad = [n for n in names if len(router.islands(b, n)) > 1]
    groups = [(g.split("=", 1)[0], g.split("=", 1)[1].split(",")) for g in a.group] + [("other", ["*"])]
    seen = set()
    for g, pats in groups:
        m = [n for n in bad if n not in seen and any(fnmatch.fnmatchcase(n, q) for q in pats)]
        seen |= set(m)
        print(f"  {g}: {len(m)}  {' '.join(m)}")
    print(f"UNROUTED {len(bad)} of {len(names)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
