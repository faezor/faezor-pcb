"""pcbnew geometry helpers (run inside the KiCad image: bin/kicad <board> python3 ...).

Everything is returned in millimetres, board coordinates (Y down), so the
renderer, router, loop review and CPL check share one view of the copper.
"""
import math
import os
import pcbnew
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

MAXERR = pcbnew.FromMM(0.005)
LAYERS = {"F.Cu": pcbnew.F_Cu, "B.Cu": pcbnew.B_Cu,
          **{f"In{i}.Cu": getattr(pcbnew, f"In{i}_Cu") for i in range(1, 31)}}


def copper_layers(board):
    """names of the board's copper layers, top to bottom (F.Cu, In1.Cu .. In<n-2>.Cu, B.Cu)"""
    n = board.GetCopperLayerCount()
    return ["F.Cu"] + [f"In{i}.Cu" for i in range(1, n - 1)] + ["B.Cu"]


def mm(v):
    return pcbnew.ToMM(v)


def load(path=WS + "/project/board.kicad_pcb"):
    return pcbnew.LoadBoard(path)


def sps_outlines(sps, fracture=True):
    """SHAPE_POLY_SET -> [[(x, y), ...], ...] (holes merged in via fracture)."""
    if fracture:
        try:
            sps.Fracture()
        except TypeError:
            sps.Fracture(pcbnew.SHAPE_POLY_SET.PM_FAST)
    out = []
    for i in range(sps.OutlineCount()):
        ol = sps.Outline(i)
        out.append([(mm(ol.CPoint(j).x), mm(ol.CPoint(j).y)) for j in range(ol.PointCount())])
    return out


def item_polys(item, layer_id, clearance_mm=0.0):
    sps = pcbnew.SHAPE_POLY_SET()
    item.TransformShapeToPolygon(sps, layer_id, pcbnew.FromMM(clearance_mm), MAXERR, pcbnew.ERROR_OUTSIDE)
    return sps_outlines(sps)


def board_outline(board):
    sps = pcbnew.SHAPE_POLY_SET()
    try:
        board.GetBoardPolygonOutlines(sps)
    except TypeError:  # KiCad 10: (outlines, infer outline if necessary)
        board.GetBoardPolygonOutlines(sps, True)
    return sps_outlines(sps, fracture=False)


def bbox(board):
    bb = board.GetBoardEdgesBoundingBox()
    return mm(bb.GetLeft()), mm(bb.GetTop()), mm(bb.GetRight()), mm(bb.GetBottom())


def on_layer(item, layer_id):
    return item.IsOnLayer(layer_id)


def pads(board):
    for fp in board.Footprints():
        for p in fp.Pads():
            yield fp, p


def pad_info(fp, p):
    pos = p.GetPosition()
    return {"ref": fp.GetReference(), "pad": p.GetNumber(), "net": p.GetNetname(),
            "x": mm(pos.x), "y": mm(pos.y),
            "layers": [n for n, lid in LAYERS.items() if p.IsOnLayer(lid)],
            "smd": p.GetAttribute() == pcbnew.PAD_ATTRIB_SMD}


def pad_box(p):
    """(x, y, hw, hh, r) in mm: a pad's copper the way the placement rules measure it (place_export -> pcbplace,
    loopcheck): its position and its bounding box's half sizes (exact for a rectangle at a right angle, within 1 degree
    of one: <2 % of the pad's length too near); turned by any other angle (45 degrees) the radius r of its inscribed
    circle instead, hw = hh = 0 - never nearer than the real pad."""
    pos, bb = p.GetPosition(), p.GetBoundingBox()
    off = p.GetOrientationDegrees() % 90
    if min(off, 90 - off) > 1.0:
        return mm(pos.x), mm(pos.y), 0.0, 0.0, mm(min(p.GetSizeX(), p.GetSizeY())) / 2
    return mm(pos.x), mm(pos.y), mm(bb.GetWidth()) / 2, mm(bb.GetHeight()) / 2, 0.0


def pad_gap(a, b):
    """pad edge to pad edge (mm, 0 where they overlap) between two pad_box() tuples - pcbplace's Model::pad_gap"""
    gx = max(0.0, abs(a[0] - b[0]) - a[2] - b[2])
    gy = max(0.0, abs(a[1] - b[1]) - a[3] - b[3])
    return max(0.0, math.hypot(gx, gy) - a[4] - b[4])


def find_pad(board, ref, num):
    fp = board.FindFootprintByReference(ref)
    if not fp:
        raise KeyError(f"no footprint {ref}")
    for p in fp.Pads():
        if p.GetNumber() == str(num):
            return fp, p
    raise KeyError(f"{ref} has no pad {num}")


# screw heads by mounting-hole drill (mm): (thread, nominal drill, head diameter - ISO 7380 / ISO 4762 class)
SCREW_HEADS = ((2.0, 2.2, 3.8), (2.5, 2.7, 4.5), (3.0, 3.2, 5.5), (4.0, 4.3, 7.0), (5.0, 5.3, 8.5))
HEAD_MARGIN = 0.6  # beyond the head: a washer, the driver, assembly tolerance


def mounting_hole(fp):
    """A mounting hole's {"drill", "r", "screw", "x", "y"} (mm), else None: a footprint from the MountingHole library
    or with reference H<n> / MH<n>, with a hole of at least 1.5 mm. `r` is the keep-out radius around the hole's
    centre on both sides: the screw head plus HEAD_MARGIN, never less than the hole's own copper ring plus 0.15 mm."""
    import re
    if not (fp.GetFPIDAsString().startswith("MountingHole:") or re.fullmatch(r"M?H\d+", fp.GetReference())):
        return None
    holes = [p for p in fp.Pads() if p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH)]
    if not holes:
        return None
    big = max(holes, key=lambda p: min(p.GetDrillSizeX(), p.GetDrillSizeY()))
    drill = mm(min(big.GetDrillSizeX(), big.GetDrillSizeY()))
    if drill < 1.5:
        return None
    thread, nominal, head = min(SCREW_HEADS, key=lambda s: abs(s[1] - drill))
    if abs(nominal - drill) > 0.6:  # no metric size near this drill: estimate the screw from the hole
        thread, head = round(drill / 1.1, 1), 1.75 * drill / 1.1
    pos = big.GetPosition()
    ring = max(mm(p.GetBoundingBox().GetWidth()) / 2 for p in fp.Pads() if p.GetPosition() == pos)
    return {"drill": round(drill, 2), "r": round(max(head / 2 + HEAD_MARGIN, ring + 0.15), 2),
            "screw": f"M{thread:g}", "x": mm(pos.x), "y": mm(pos.y)}
