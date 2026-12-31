#!/usr/bin/env python3
"""Fast 2D PNG render of a board (well under a second) so every placement or routing change can be looked at.

Run inside the KiCad image:
  bin/kicad boards/<board> python3 /workspace/wb/boardview.py            # top+bottom
  ... boardview.py --side top --highlight BUCK_SW +5V --out /workspace/run/out/sw.png
  ... boardview.py --overlay /workspace/run/out/loops.json                  # draw review overlays

Drawn by tools/copperdraw.py in the look of tools/copper_style.json (the site's live preview, tools/boardq.py, looks
the same): anti-aliased; tracks and arcs stroked with round caps and joins at their width; pads in their real shapes
(KiCad's own polygons), through-hole pads gold; zones from their filled polygons; F.Cu red over B.Cu blue; vias as
rings with their holes; highlighted nets yellow; overlays on top.
Overlay JSON: [{"type": "poly"|"line"|"circle"|"text", "pts": [[x,y],...] | "c": [x,y], "r": mm,
                "text": str, "color": [r,g,b,a], "width": px}]
"""
import argparse, json, math, os, sys
WS = os.environ.get("PCB_WS", "/workspace")  # bin/kicad: /workspace; tools/ws.sh: the board's workspace dir

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np  # noqa: E402
import pcbnew  # noqa: E402
from PIL import Image, ImageDraw, ImageFont  # noqa: E402
import boardq  # noqa: E402  (the frame: the site's live preview frames boards the same way)
import copperdraw as CD  # noqa: E402  (the drawing and its colours)
import pcbgeom as G  # noqa: E402

COL = {"bg": CD.BG + (255,), "ref": (235, 235, 235, 255)}


class View:
    """board mm -> picture pixels (the same mapping as the copperdraw.Canvas it is made from)"""
    def __init__(self, cv):
        self.x0, self.y0, self.s, self.mirror = cv.x0, cv.y0, cv.s, cv.mirror
        self.size = (cv.W, cv.H)

    def px(self, x, y):
        X = (x - self.x0) * self.s
        if self.mirror:
            X = self.size[0] - X
        return (X, (y - self.y0) * self.s)


def _xy(v):
    return (G.mm(v.x), G.mm(v.y))


def _outline(board):
    """the board's outline as rings: each outline and its holes (cut-outs) - the board is filled even-odd"""
    sps = pcbnew.SHAPE_POLY_SET()
    try:
        board.GetBoardPolygonOutlines(sps)
    except TypeError:  # KiCad 10: (outlines, infer outline if necessary)
        board.GetBoardPolygonOutlines(sps, True)
    rings = []
    for i in range(sps.OutlineCount()):
        for ch in [sps.Outline(i)] + [sps.Hole(i, j) for j in range(sps.HoleCount(i))]:
            rings.append([(G.mm(ch.CPoint(k).x), G.mm(ch.CPoint(k).y)) for k in range(ch.PointCount())])
    return rings


def _drill(p):
    """a pad's hole as a capsule (x1, y1, x2, y2, r) in mm, or None"""
    ds = p.GetDrillSize()
    dw, dh = G.mm(ds.x), G.mm(ds.y)
    if dw <= 0 or dh <= 0:
        return None
    x, y = _xy(p.GetPosition())
    r, d = min(dw, dh) / 2, abs(dw - dh) / 2
    a = math.radians(p.GetOrientationDegrees())
    ux, uy = (math.cos(a), -math.sin(a)) if dw >= dh else (math.sin(a), math.cos(a))  # KiCad: y down, angles CCW
    return (x - ux * d, y - uy * d, x + ux * d, y + uy * d, r)


def render(board, side="top", scale=20.0, highlight=(), overlay=None, show_refs=True, zones=True):
    """side: top | bottom | both. Returns a PIL image (RGBA)."""
    mirror = side == "bottom"
    cv = CD.Canvas(boardq.frame(G.bbox(board)), scale=scale, mirror=mirror)
    v = View(cv)
    outline = _outline(board)
    jobs = [cv.board_job(outline)]
    order = {"top": ["F.Cu"], "bottom": ["B.Cu"], "both": ["B.Cu", "F.Cu"]}[side]  # one side: that layer (+ TH pads)
    hl = set(highlight)
    hrings, hcaps = [], []
    minr = CD.STYLE["min_track_px"] / 2
    op = CD.STYLE["pad"]["opacity"]
    tracks = list(board.GetTracks())
    for lname in order:
        lid = G.LAYERS[lname]
        col = CD.layer_colour(lname)
        zr, hz = [], []  # highlighted nets' zones in their layer's place, under the tracks
        if zones:
            for z in board.Zones():
                if z.GetIsRuleArea() or not z.IsOnLayer(lid):
                    continue
                fp = z.GetFilledPolysList(lid)
                rings = G.sps_outlines(fp.CloneDropTriangulation() if hasattr(fp, "CloneDropTriangulation") else fp)
                (hz if z.GetNetname() in hl else zr).extend(rings)
        tcaps, htr = [], []
        for t in tracks:
            if t.GetClass() == "PCB_VIA" or not t.IsOnLayer(lid):
                continue
            w = G.mm(t.GetWidth()) / 2
            if t.GetClass() == "PCB_ARC":
                q = CD.arc_points(_xy(t.GetStart()), _xy(t.GetMid()), _xy(t.GetEnd()), CD.TOL / cv.s)
            else:
                q = [_xy(t.GetStart()), _xy(t.GetEnd())]
            (htr if t.GetNetname() in hl else tcaps).extend((a[0], a[1], c[0], c[1], w) for a, c in zip(q, q[1:]))
        pr, thr = [], []
        for fp, p in G.pads(board):
            if not p.IsOnLayer(lid):
                continue
            th = p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH)
            if th and lname != order[-1]:
                continue  # a through-hole pad is drawn once, with the top layer of the view
            rings = G.item_polys(p, lid)
            (hrings if p.GetNetname() in hl else thr if th else pr).extend(rings)
        hcaps += cv.caps(htr, minr).tolist() if htr else []
        jobs += [(col, CD.layer_opacity(lname, "zone"), dict(rings=zr)),
                 (CD.HIGHLIGHT, CD.STYLE["highlight_zone_opacity"], dict(rings=hz)),
                 (col, CD.layer_opacity(lname, "track"), dict(px_caps=cv.caps(tcaps, minr) if tcaps else None)),
                 (CD.pad_colour(lname), op, dict(rings=pr)),
                 (CD.pad_colour("through"), op, dict(rings=thr))]
    vias, hvias, holes = [], [], []
    for t in tracks:
        if t.GetClass() == "PCB_VIA":
            x, y = _xy(t.GetPosition())
            r = G.mm(t.GetWidth(pcbnew.F_Cu) if hasattr(t, "GetWidth") else t.GetWidth()) / 2
            (hvias if t.GetNetname() in hl else vias).append((x, y, x, y, r))
            holes.append((x, y, x, y, G.mm(t.GetDrillValue()) / 2))
    for fp, p in G.pads(board):
        h = _drill(p) if p.GetAttribute() in (pcbnew.PAD_ATTRIB_PTH, pcbnew.PAD_ATTRIB_NPTH) else None
        if h:
            holes.append(h)
    jobs.append((CD.STYLE["via"]["ring"], CD.STYLE["via"]["opacity"], dict(caps=vias)))
    if hl:
        jobs.append((CD.HIGHLIGHT, 1.0, dict(rings=hrings, caps=hvias, px_caps=hcaps or None)))
    jobs += [(CD.HOLE, 1.0, dict(caps=holes)), cv.outline_job([(ol, True) for ol in outline])]
    cv.fills(jobs + (overlay_jobs(cv, overlay) if overlay else []))
    img = cv.img.convert("RGBA")
    d = ImageDraw.Draw(img)
    font = _font(max(9, int(scale * 0.55)))
    if show_refs:
        for fp in board.Footprints():
            back = fp.GetLayer() == pcbnew.B_Cu
            if side == "top" and back or side == "bottom" and not back:
                continue
            ref = fp.GetReference()
            if ref.startswith("H") or ref.startswith("#"):
                continue
            X, Y = v.px(*_xy(fp.GetPosition()))
            d.text((X, Y), ref, fill=COL["ref"], font=font, anchor="mm", stroke_width=2, stroke_fill=(0, 0, 0, 255))
    if overlay:
        overlay_text(img, v, overlay, font)
    tag = {"top": "TOP (viewed from top)", "bottom": "BOTTOM (mirrored, viewed from below)",
           "both": "F.Cu red / B.Cu blue"}[side]
    d = ImageDraw.Draw(img)
    d.text((6, 4), tag, fill=(255, 255, 255, 255), font=font)
    return img


def overlay_jobs(cv, items):
    """review marks (see the module doc) as copperdraw fills on top of the copper: lines, outlines, circles and crosses
    anti-aliased like the copper, each first in a dark edge 2 px wider on every side (a red mark still reads on red
    copper), polygons filled faintly"""
    halo, marks = [], []
    for it in items:
        c = tuple(it.get("color", [0, 255, 200, 200]))
        r = int(it.get("width", 3)) / 2  # px
        t = it["type"]
        lines = []
        if t == "poly":
            ring = [tuple(p) for p in it["pts"]]
            marks.append((c[:3], min(c[3], 70) / 255, dict(rings=[ring])))
            lines.append(ring + ring[:1])
        elif t == "line":
            lines.append([tuple(p) for p in it["pts"]])
        elif t == "circle":
            (x, y), R = it["c"], it["r"]
            n = max(16, int(2 * math.pi * R * cv.s / 3))
            lines.append([(x + R * math.cos(2 * math.pi * k / n), y + R * math.sin(2 * math.pi * k / n)) for k in range(n + 1)])
        elif t == "cross":
            (x, y), R = it["c"], it.get("r", 0.4)
            lines += [[(x - R, y - R), (x + R, y + R)], [(x - R, y + R), (x + R, y - R)]]
        for ln in lines:
            q = cv.P(ln)
            if len(q) == 1:
                q = np.concatenate([q, q])
            seg = np.column_stack([q[:-1], q[1:]])
            halo.append(np.column_stack([seg, np.full(len(seg), r + 2)]))
            marks.append((c[:3], c[3] / 255, dict(px_caps=np.column_stack([seg, np.full(len(seg), r)]))))
    return ([((0, 0, 0), 0.66, dict(px_caps=np.concatenate(halo)))] if halo else []) + marks


def overlay_text(img, v, items, font=None):
    """the marks' labels (white-edged text in their colour)"""
    d = ImageDraw.Draw(img)
    for it in items:
        if it.get("text"):
            c = tuple(it.get("color", [0, 255, 200, 200]))
            at = it.get("at") or (it.get("c") or it["pts"][0])
            d.text(v.px(*at), it["text"], fill=c[:3] + (255,), font=font or _font(12),
                   stroke_width=2, stroke_fill=(0, 0, 0, 255))


def _font(size):
    for f in ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
              "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"):
        if os.path.exists(f):
            return ImageFont.truetype(f, size)
    return ImageFont.load_default()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--board", default=WS + "/project/board.kicad_pcb")
    ap.add_argument("--side", default="all", choices=["top", "bottom", "both", "all"])
    ap.add_argument("--scale", type=float, default=20.0, help="pixels per mm")
    ap.add_argument("--highlight", nargs="*", default=[])
    ap.add_argument("--overlay", help="overlay JSON file")
    ap.add_argument("--no-zones", action="store_true")
    ap.add_argument("--out", default=WS + "/run/out/view.png")
    a = ap.parse_args()
    b = G.load(a.board)
    ov = json.load(open(a.overlay)) if a.overlay else None
    sides = ["top", "bottom"] if a.side == "all" else [a.side]
    imgs = [render(b, s, a.scale, a.highlight, ov, zones=not a.no_zones) for s in sides]
    if len(imgs) == 1:
        out = imgs[0]
    else:
        w = max(i.width for i in imgs); h = sum(i.height for i in imgs) + 6
        out = Image.new("RGBA", (w, h), COL["bg"]); y = 0
        for i in imgs:
            out.paste(i, (0, y)); y += i.height + 6
    out.convert("RGB").save(a.out)
    print(a.out)


if __name__ == "__main__":
    main()
