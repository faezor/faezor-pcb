#!/usr/bin/env python3
"""List the nets of a BGA whose copper at the part never leaves it: no escape yet (run inside the KiCad image).

  bin/kicad boards/<b> python3 /workspace/wb/escape_list.py --ref U1 [--margin 0.3] [--exclude GLOB..]

A net is listed when it is not connected yet (router.islands > 1) and its island at REF (the one with a REF pad)
lies inside REF's pad field grown by --margin: its ball has no escape track, or one that stops among the balls.
Such a net is walled in once its neighbours are routed; router.py --fanout gives it an exit via first.
Prints the net names on one line.
"""
import argparse, fnmatch, os, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbnew  # noqa: E402
import pcbgeom as G  # noqa: E402
import router  # noqa: E402
import yaml  # noqa: E402


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=router.BOARD)
    ap.add_argument("--spec", default=router.SPEC)
    ap.add_argument("--ref", required=True)
    ap.add_argument("--margin", type=float, default=0.3)
    ap.add_argument("--exclude", nargs="*", default=[])
    a = ap.parse_args()
    spec = yaml.safe_load(open(a.spec))
    router.LNAMES = list(spec.get("layers") or router.LNAMES)
    b = G.load(a.board)
    fp = next(f for f in b.GetFootprints() if f.GetReference() == a.ref)
    xs = [G.mm(p.GetPosition().x) for p in fp.Pads()]
    ys = [G.mm(p.GetPosition().y) for p in fp.Pads()]
    x0, x1, y0, y1 = min(xs) - a.margin, max(xs) + a.margin, min(ys) - a.margin, max(ys) + a.margin
    nets = sorted({p.GetNetname() for p in fp.Pads() if p.GetNetname()})
    out = []
    for n in nets:
        if any(fnmatch.fnmatchcase(n, q) for q in a.exclude):
            continue
        isl = router.islands(b, n)
        if len(isl) < 2:
            continue
        for g in isl:
            if not any(isinstance(it, pcbnew.PAD) and it.GetParentFootprint().GetReference() == a.ref for it, _ in g):
                continue
            inside = True
            for it, _ in g:
                bb = it.GetBoundingBox()
                if G.mm(bb.GetLeft()) < x0 or G.mm(bb.GetRight()) > x1 or G.mm(bb.GetTop()) < y0 or G.mm(bb.GetBottom()) > y1:
                    inside = False
                    break
            if inside:
                out.append(n)
                break
    print(" ".join(out))
    return 0


if __name__ == "__main__":
    sys.exit(main())
