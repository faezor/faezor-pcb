#!/usr/bin/env python3
"""Rip-up and retry for nets the staged passes left unrouted (run inside the KiCad image).

  bin/kicad boards/<b> python3 /workspace/wb/ripup.py --spec /workspace/run/routes.yaml --only 'VDD_*' ...
      [--exclude GLOB..] [--radius 1.5] [--rs KEY=VAL ..]

The unrouted nets (more than one island) among --only are the targets. Router copper (unlocked) of other nets within
--radius of a target's pins is ripped, then targets and ripped nets are routed together (router.py --accept --gate).
The result is kept only if more of them end up connected than before; otherwise the board is restored. Locked
copper (escapes, transplants, pairs) and plane nets are never ripped.
"""
import argparse, fnmatch, os, shutil, subprocess, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbgeom as G  # noqa: E402
import pcbedit  # noqa: E402
import router  # noqa: E402
import yaml  # noqa: E402

PLANES = ["GND", "VDD_SOC", "VDD_ARM", "VDDQ_DDR", "VDD2_DDR", "VDD_0V8", "VDD_1V8", "VDD_3V3"]


def unrouted(board, names):
    return {n for n in names if len(router.islands(board, n)) > 1}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=router.BOARD)
    ap.add_argument("--spec", default=router.SPEC)
    ap.add_argument("--only", nargs="+", required=True)
    ap.add_argument("--exclude", nargs="*", default=[])
    ap.add_argument("--radius", type=float, default=1.5)
    ap.add_argument("--layers", help="routing layers for the re-route (router.py --layers), e.g. with In3/In4")
    ap.add_argument("--rs", nargs="*", default=["trials=2", "threads=4", "time_limit_s=900", "live=false"])
    a = ap.parse_args()
    spec = yaml.safe_load(open(a.spec))
    router.LNAMES = a.layers.split(",") if a.layers else list(spec.get("layers") or router.LNAMES)
    paired = {q for p in (spec.get("diffpairs") or {}).get("pairs") or [] for q in (p["p"], p["n"])}
    keep_out = set(PLANES) | paired
    board = G.load(a.board)
    names = sorted({p.GetNetname() for fp, p in G.pads(board) if p.GetNetname()})
    match = lambda n, pats: any(fnmatch.fnmatchcase(n, q) for q in pats)  # noqa: E731
    cand = [n for n in names if match(n, a.only) and not match(n, a.exclude) and n not in keep_out]
    targets = unrouted(board, cand)
    if not targets:
        print("RIPUP_OK (nothing unrouted)"); return 0
    # pins of the targets
    pts = []
    for fp, p in G.pads(board):
        if p.GetNetname() in targets:
            pts.append((G.mm(p.GetPosition().x), G.mm(p.GetPosition().y)))
    nb = set()
    R = a.radius
    for t in board.GetTracks():
        n = t.GetNetname()
        if not n or n in targets or n in keep_out or t.IsLocked():
            continue
        bb = t.GetBoundingBox()
        x0, y0, x1, y1 = G.mm(bb.GetLeft()), G.mm(bb.GetTop()), G.mm(bb.GetRight()), G.mm(bb.GetBottom())
        if any(x0 - R <= x <= x1 + R and y0 - R <= y <= y1 + R for x, y in pts):
            nb.add(n)
    group = sorted(targets | nb)
    before = unrouted(board, group)
    print(f"  targets {len(targets)}: {' '.join(sorted(targets))}")
    print(f"  ripping {len(nb)} neighbour net(s): {' '.join(sorted(nb))}")
    backup = a.board + ".ripup_backup"
    shutil.copy(a.board, backup)
    txt = open(a.board).read()
    nn = pcbedit.net_numbers(txt)
    want = {nn[n] for n in nb if n in nn}
    import re
    rx = re.compile(r'\(net (\d+)\)|\(net "([^"]*)"\)')

    def pred(node):
        if "(locked yes)" in node or node.startswith("(segment locked"):
            return False
        m = rx.search(node)
        return bool(m) and (m.group(1) in want or m.group(2) in nb)
    txt, k = pcbedit.strip(txt, pred)
    open(a.board, "w").write(txt)
    print(f"  stripped {k} item(s)")
    cmd = [sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), "router.py"), "--board", a.board,
           "--spec", a.spec, "--all", "--only", *group, "--accept", "--gate", "--rs", *a.rs] + \
          (["--layers", a.layers] if a.layers else [])
    pr = subprocess.run(cmd, capture_output=True, text=True)
    for line in pr.stdout.splitlines():
        if any(k_ in line for k_ in ("legalize", "best:", "accepted", "DRC gate")):
            print("  " + line.strip()[:300])
    after = unrouted(G.load(a.board), group)
    if len(after) > len(before):
        shutil.copy(backup, a.board)
        print(f"RIPUP_FAIL: {len(after)} unrouted after vs {len(before)} before - board restored")
        os.remove(backup)
        return 1
    os.remove(backup)
    print(f"RIPUP_OK: unrouted in the group {len(before)} -> {len(after)}: {' '.join(sorted(after))}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
