#!/usr/bin/env python3
"""Write run/out/cpl_jlc.csv from the board (run inside the KiCad image).

  bin/kicad boards/x python3 /workspace/wb/gen_cpl.py [--check]

JLC convention used by every board here (verified by tools/cpl_check.py):
Mid X/Y = pad-bbox centre (not the KiCad anchor: stock pin headers anchor on
pin 1), relative to the drill/aux origin, Y up; Rotation = KiCad orientation
plus a per-footprint-library correction (KiCad's stock PinHeader 0 deg is a
vertical row, JLC's is horizontal) and optional per-board fixes from run/cpl_rotfix.yaml
(found by cpl_check.py "ROTATED" findings; an entry with `mid: anchor` uses the footprint's anchor as Mid X/Y instead
of the pad-bbox centre - for JLC land patterns with a lopsided custom pad, e.g. the SOT-669 / LFPAK56 tab, where
cpl_check finds them "SHIFTED"). An entry may also carry `dx` / `dy` (mm): a shift of Mid X/Y for a JLC part whose
land pattern sits off the board footprint's pad centre (cpl_check "SHIFTED" with an offset it names). dx / dy are in
the part's own frame - the footprint as drawn in its library at 0 deg, seen from the top, x right, y up as in the CPL -
so one entry holds at any rotation: the shift turns with the part, and on a part on the back it is mirrored the way
KiCad turns the footprint over (y of the library frame reversed, then turned by the part's orientation). Example:
  - {match: "^J9$", dy: 0.17, why: "cpl_check SHIFTED (+0.17, +0.00) at 270 deg: +0.17 along the part's own y"}
An entry may name the face its turn was measured on, `face: top` or `face: back`: a part on the OTHER face then gets
the negative turn. JLC and KiCad both mirror a part on the back, and a mirror turns +d into -d - so a 90 / 270 deg
correction found by cpl_check on one face is 180 deg off on the other (a ten-layer board: an oscillator, a flash and a
SOIC-8 moved to the other face after their turn was measured, and the CPL had all three the wrong way round; a 180 deg
turn is the same on both faces). An entry without `face` is applied as it is on either side, as before:
  - {match: "TG2520SMN", deg: 270, face: top, why: "fits at +270 on the top (cpl_check); on the back -270 = +90"}
Several matching entries add up. Only parts in bom_jlc.csv are listed; DNP
parts are skipped with them.
On the bottom the Rotation column is 180 deg minus that angle (cpl_check.jlc_rotation): that is how JLC reads a
bottom part's rotation. With KiCad's own angle in the file, JLC's assembly preview of a ten-layer board (2026-12-12)
showed every bottom part at 0 / 180 deg turned round (a tantalum reversed, SOIC / SOT-23 pin 1 in the far corner) and
every one at 45 / 225 deg lying across its pads; the ones at 90 / 270 deg were right, and with 180 - angle all were.
cpl_rotfix.yaml turns (deg, face) stay in KiCad's frame: they are added before this last step.
--check: compare with the existing cpl_jlc.csv instead of writing it.
"""
import argparse, csv, math, os, re, sys
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbnew  # noqa: E402
import pcbgeom as G  # noqa: E402
from cpl_check import jlc_rotation  # noqa: E402

ROT_FIX = [(r"(^|:)PinHeader_1x", -90)]  # KiCad stock pin headers (with or without library prefix)
BOARD_ROT_FIX = WS + "/run/cpl_rotfix.yaml"  # optional per board: [{match: <regex on fpid or ref>, deg: 180, why: ...}]


def board_fixes():
    import yaml
    return (yaml.safe_load(open(BOARD_ROT_FIX)) or []) if os.path.exists(BOARD_ROT_FIX) else []


def rot_fixes():
    """[(regex, deg, face)] - face: the side the entry's turn was measured on ("top" / "back"), None: as it is"""
    return [(rx, d, None) for rx, d in ROT_FIX] + [(e["match"], e.get("deg", 0), e.get("face")) for e in board_fixes()]


def turn_of(deg, face, back):
    """the turn an entry gives a part on this side: with `face` (the side it was measured on) the negative on the other
    side - a mirror turns +d into -d; without it the entry's deg on either side"""
    if face is None:
        return deg
    if face not in ("top", "back"):
        raise ValueError(f"cpl_rotfix.yaml: face must be top or back, not {face!r}")
    return deg if (face == "back") == bool(back) else -deg


def anchor_mid():
    """the regexes of footprints / refs whose Mid X/Y is the anchor (cpl_rotfix.yaml `mid: anchor`)"""
    return [e["match"] for e in board_fixes() if e.get("mid") == "anchor"]


def part_shift(dx, dy, rot, back):
    """(dx, dy) in the part's own frame (library footprint at 0 deg, top view, y up) -> the shift of Mid X / Mid Y
    in the CPL frame (y up). `rot` is the footprint's KiCad orientation (counter-clockwise), `back` its side: KiCad
    keeps a footprint on the back with its library y reversed and turns it by the orientation as on the front."""
    if back:
        dy = -dy
    a = math.radians(rot)
    c, s = math.cos(a), math.sin(a)
    return dx * c - dy * s, dx * s + dy * c


def shift_of(ref, lib, rot, back, fixes):
    """the summed Mid X / Mid Y shift (CPL frame) of every cpl_rotfix entry with dx / dy that matches the part"""
    sx = sy = 0.0
    for e in fixes:
        if ("dx" in e or "dy" in e) and (re.search(e["match"], lib) or re.fullmatch(e["match"], ref)):
            ex, ey = part_shift(float(e.get("dx", 0)), float(e.get("dy", 0)), rot, back)
            sx, sy = sx + ex, sy + ey
    return sx, sy


def rows(board_path, bom_path):
    b = G.load(board_path)
    refs = set()
    for r in csv.DictReader(open(bom_path)):
        refs |= {x.strip() for x in r["Designator"].split(",")}
    aux = b.GetDesignSettings().GetAuxOrigin()
    ax, ay = G.mm(aux.x), G.mm(aux.y)
    out = []
    anchored = anchor_mid()
    fixes = board_fixes()
    for fp in b.Footprints():
        ref = fp.GetReference()
        if ref not in refs:
            continue
        xs, ys = [], []
        for p in fp.Pads():
            bb = p.GetBoundingBox()
            xs += [G.mm(bb.GetLeft()), G.mm(bb.GetRight())]
            ys += [G.mm(bb.GetTop()), G.mm(bb.GetBottom())]
        cx, cy = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
        rot = fp.GetOrientationDegrees()
        lib = fp.GetFPIDAsString()
        back = fp.GetLayer() == pcbnew.B_Cu
        if any(re.search(rx, lib) or re.fullmatch(rx, ref) for rx in anchored):
            cx, cy = G.mm(fp.GetPosition().x), G.mm(fp.GetPosition().y)
        sx, sy = shift_of(ref, lib, rot, back, fixes)   # the footprint's own orientation, before the CPL turn
        for rx, d, face in rot_fixes():
            if re.search(rx, lib) or re.fullmatch(rx, ref):
                rot += turn_of(d, face, back)
        out.append([ref, f"{cx - ax + sx:.4f}mm", f"{-(cy - ay) + sy:.4f}mm", "Bottom" if back else "Top",
                    f"{jlc_rotation(rot, back):.6f}"])
    key = lambda r: [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", r[0])]
    return sorted(out, key=key)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=WS + "/project/board.kicad_pcb")
    ap.add_argument("--check", action="store_true")
    a = ap.parse_args()
    bom = WS + "/run/out/bom_jlc.csv"
    cpl = WS + "/run/out/cpl_jlc.csv"
    new = rows(a.board, bom)
    if a.check:
        old = {r["Designator"]: r for r in csv.DictReader(open(cpl))}
        bad = 0
        for ref, x, y, layer, rot in new:
            o = old.get(ref)
            if not o:
                print(f"{ref}: missing in existing CPL"); bad += 1; continue
            d = max(abs(float(x[:-2]) - float(o["Mid X"][:-2])), abs(float(y[:-2]) - float(o["Mid Y"][:-2])))
            dr = (float(rot) - float(o["Rotation"])) % 360
            if d > 0.01 or min(dr, 360 - dr) > 0.01 or layer != o["Layer"]:
                print(f"{ref}: new {x} {y} {layer} {rot} vs old {o['Mid X']} {o['Mid Y']} {o['Layer']} {o['Rotation']}"); bad += 1
        print("CPL_MATCH" if not bad else f"CPL_DIFF: {bad}")
        return 1 if bad else 0
    with open(cpl, "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Designator", "Mid X", "Mid Y", "Layer", "Rotation"])
        w.writerows(new)
    print(f"wrote {cpl}: {len(new)} parts")


if __name__ == "__main__":
    sys.exit(main())
