#!/usr/bin/env python3
"""Parts the user placed by hand in the browser editor (faezor.ai): run/user_placement.yaml.

The site writes the file when the user applies a move ("Apply to the design"): per part its place in KiCad's board
coordinates (x, y mm), its orientation as the board file has it (rot, degrees) and its side (top / bottom), plus the
board version the user's edit was saved as. Those parts stay where the user put them in every later run:

  in run/build_pcb.py, after the board's own placement, before SaveBoard (KiCad python; WS = the workspace):
      import user_placement                          # tools/ (wb/ in the workspace)
      user_placement.apply(board, WS)                # USER_PLACEMENT_APPLIED <n>, or fails loudly
  CLI on a saved board (KiCad python):
      $KPY tools/user_placement.py apply <board.kicad_pcb> [--file run/user_placement.yaml]
  the gate (bin/check runs it when the file exists; plain python, no KiCad):
      python3 tools/user_placement.py check boards/<b> [--board project/board.kicad_pcb]
          -> USER_PLACEMENT_OK <n> parts | USER_PLACEMENT_FAIL <ref> ... (exit 1)
  python3 tools/user_placement.py show boards/<b>
  python3 tools/user_placement.py unfix boards/<b> <REF> [...]    only when the user asks to free a part

The placers treat these parts as fixed (tools/derive_rules.py: fixed rules that `place: free` cannot lift;
tools/blockplace.py: a block holding one stays put). Never move one unless the user asks; if one blocks the routing,
say so and ask.
"""
import argparse, math, os, sys

import yaml

FILE = os.path.join("run", "user_placement.yaml")
POS_TOL = 0.005    # mm
ROT_TOL = 0.05     # degrees

HEADER = """# Parts the user placed by hand in the browser editor on faezor.ai. The site writes this file when the user
# applies a move. The board's build applies it after its own placement (tools/user_placement.py: apply), bin/check
# fails when a part is not where the user put it, and the placers treat these parts as fixed. Never move them
# unless the user asks. x, y: mm in KiCad's board coordinates; rot: degrees as the board file has them;
# side: top or bottom; version / sha: the board version the user's edit was saved as.
"""


def load(path):
    """{ref: {x, y, rot, side, ...}} from a user_placement.yaml ({} when the file does not exist); SystemExit with
    USER_PLACEMENT_FAIL when it is malformed"""
    if not os.path.exists(path):
        return {}
    try:
        with open(path) as f:
            d = yaml.safe_load(f) or {}
    except yaml.YAMLError as e:
        raise SystemExit(f"USER_PLACEMENT_FAIL {path} is not valid YAML: {e}")
    parts = d.get("parts") if isinstance(d, dict) else None
    if parts is None:
        return {}
    if isinstance(parts, list):   # the list form: - {ref: R3, x: ..}
        parts = {str(p.get("ref")): p for p in parts if isinstance(p, dict)}
    if not isinstance(parts, dict):
        raise SystemExit(f"USER_PLACEMENT_FAIL {path}: `parts` must be a mapping of references")
    out = {}
    for ref, p in parts.items():
        try:
            side = str(p.get("side", "top")).lower()
            side = {"f": "top", "front": "top", "b": "bottom", "back": "bottom"}.get(side, side)
            if side not in ("top", "bottom"):
                raise ValueError(f"side {side!r}")
            out[str(ref)] = dict(p, x=float(p["x"]), y=float(p["y"]), rot=float(p.get("rot", 0)), side=side)
        except (KeyError, TypeError, ValueError, AttributeError) as e:
            raise SystemExit(f"USER_PLACEMENT_FAIL {path}: entry {ref} needs x, y, rot, side ({e})")
    return out


def norm_rot(a):
    a = round(a % 360.0, 4)
    return 0.0 if a >= 360.0 else a


def rot_diff(a, b):
    d = abs(norm_rot(a) - norm_rot(b))
    return min(d, 360.0 - d)


def board_places(pcb_path):
    """{ref: [(x, y, rot, side), ...]} of a .kicad_pcb, read as s-expressions (no KiCad)"""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import sexpr
    with open(pcb_path) as f:
        root = sexpr.parse(f.read())
    out = {}
    for fp in sexpr.find(root, "footprint") + sexpr.find(root, "module"):
        ref = None
        for p in sexpr.find(fp, "property"):
            if len(p) > 2 and p[1] == "Reference":
                ref = p[2]
        for t in sexpr.find(fp, "fp_text"):
            if len(t) > 2 and t[1] == "reference" and ref is None:
                ref = t[2]
        at = sexpr.get(fp, "at") or ["at", "0", "0"]
        layer = sexpr.get(fp, "layer") or ["layer", "F.Cu"]
        out.setdefault(ref, []).append((float(at[1]), float(at[2]), float(at[3]) if len(at) > 3 else 0.0,
                                        "bottom" if layer[1] == "B.Cu" else "top"))
    return out


def check(board_dir, pcb=None):
    """the gate: every user-fixed part sits where the user put it; returns the problems"""
    want = load(os.path.join(board_dir, FILE))
    pcb = pcb or os.path.join(board_dir, "project", "board.kicad_pcb")
    if not os.path.isabs(pcb) and not os.path.exists(pcb):
        pcb = os.path.join(board_dir, pcb)
    if not want:
        return [], 0
    if not os.path.exists(pcb):
        return [f"{os.path.relpath(pcb, board_dir)} does not exist"], len(want)
    have = board_places(pcb)
    problems = []
    for ref, w in sorted(want.items()):
        got = have.get(ref, [])
        if not got:
            problems.append(f"{ref} is not on the board (the user placed it at ({w['x']:g}, {w['y']:g}))")
            continue
        if len(got) > 1:
            problems.append(f"{ref} is on the board {len(got)} times")
            continue
        x, y, rot, side = got[0]
        what = []
        if math.hypot(x - w["x"], y - w["y"]) > POS_TOL:
            what.append(f"at ({x:g}, {y:g}), the user put it at ({w['x']:g}, {w['y']:g})")
        if rot_diff(rot, w["rot"]) > ROT_TOL:
            what.append(f"turned {norm_rot(rot):g} deg, the user turned it {norm_rot(w['rot']):g} deg")
        if side != w["side"]:
            what.append(f"on the {side} side, the user put it on the {w['side']}")
        if what:
            problems.append(f"{ref} " + "; ".join(what))
    return problems, len(want)


def apply(board, ws=None, path=None):
    """move the user-fixed parts of a pcbnew BOARD to the user's places (after the board's own placement); returns
    how many; SystemExit (USER_PLACEMENT_FAIL) when one of them is not on the board"""
    import pcbnew
    path = path or os.path.join(ws or os.environ.get("PCB_WS", os.getcwd()), FILE)
    want = load(path)
    if not want:
        return 0
    flip_dir = getattr(pcbnew, "FLIP_DIRECTION_LEFT_RIGHT", False)
    n = 0
    for ref, w in sorted(want.items()):
        fps = [f for f in board.GetFootprints() if f.GetReference() == ref]
        if len(fps) != 1:
            raise SystemExit(f"USER_PLACEMENT_FAIL {ref}: {'not on' if not fps else f'{len(fps)} times on'} the board "
                             f"(run/user_placement.yaml fixes it at ({w['x']:g}, {w['y']:g}); ask the user before "
                             f"un-fixing it: tools/user_placement.py unfix)")
        fp = fps[0]
        if fp.IsFlipped() != (w["side"] == "bottom"):
            fp.Flip(fp.GetPosition(), flip_dir)
        fp.SetPosition(pcbnew.VECTOR2I(pcbnew.FromMM(w["x"]), pcbnew.FromMM(w["y"])))
        fp.SetOrientationDegrees(w["rot"])
        n += 1
    print(f"USER_PLACEMENT_APPLIED {n} part{'s' if n != 1 else ''} the user placed: {', '.join(sorted(want))}")
    return n


def save(path, parts):
    lines = [HEADER, "parts:" if parts else "parts: {}"]
    for ref in sorted(parts, key=lambda r: (r.rstrip("0123456789"), int(r[len(r.rstrip("0123456789")):] or 0))):
        p = parts[ref]
        extra = "".join(f", {k}: {yaml.safe_dump(p[k], default_style=None).strip().splitlines()[0]}"
                        for k in ("version", "sha", "at") if k in p and p[k] is not None)
        lines.append(f"  {ref}: {{x: {p['x']:g}, y: {p['y']:g}, rot: {p['rot']:g}, side: {p['side']}{extra}}}")
    with open(path, "w") as f:
        f.write("\n".join(lines) + "\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("board")
    c.add_argument("--board-file", "--board", dest="pcb")
    s = sub.add_parser("show")
    s.add_argument("board")
    a = sub.add_parser("apply")
    a.add_argument("pcb")
    a.add_argument("--file")
    u = sub.add_parser("unfix")
    u.add_argument("board")
    u.add_argument("refs", nargs="+")
    o = ap.parse_args()
    if o.cmd == "check":
        problems, n = check(o.board, o.pcb)
        if problems:
            for p in problems:
                print(f"  {p}")
            print(f"USER_PLACEMENT_FAIL {len(problems)} of {n} part{'s' if n != 1 else ''} the user placed "
                  f"{'is' if len(problems) == 1 else 'are'} not where the user put "
                  f"{'it' if len(problems) == 1 else 'them'}: {'; '.join(problems)} (run/user_placement.yaml: the "
                  f"board's build must apply it - tools/user_placement.py)")
            return 1
        print(f"USER_PLACEMENT_OK {n} part{'s' if n != 1 else ''} where the user put {'it' if n == 1 else 'them'}")
        return 0
    if o.cmd == "show":
        for ref, p in sorted(load(os.path.join(o.board, FILE)).items()):
            print(f"{ref}: ({p['x']:g}, {p['y']:g}) {p['rot']:g} deg, {p['side']}"
                  + (f" (v{p['version']})" if p.get("version") is not None else ""))
        return 0
    if o.cmd == "apply":
        import pcbnew
        b = pcbnew.LoadBoard(o.pcb)
        apply(b, os.path.dirname(os.path.dirname(os.path.abspath(o.pcb))), o.file)
        pcbnew.SaveBoard(o.pcb, b)
        return 0
    if o.cmd == "unfix":
        path = os.path.join(o.board, FILE)
        parts = load(path)
        missing = [r for r in o.refs if r not in parts]
        if missing:
            raise SystemExit(f"USER_PLACEMENT_FAIL not fixed: {', '.join(missing)}")
        for r in o.refs:
            del parts[r]
        save(path, parts)
        print(f"USER_PLACEMENT_UNFIXED {', '.join(o.refs)}")
        return 0


if __name__ == "__main__":
    sys.exit(main())
