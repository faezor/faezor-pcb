#!/usr/bin/env python3
"""Anti-aliased copper drawing for every board picture: the site's live preview and the MCP render_board
(tools/boardq.py, no KiCad), boardview / loopcheck / place_check / cpl_check (tools/boardview.py, from pcbnew).
The look - colours, opacities, layer order - is in tools/copper_style.json (STYLE here), the one place to change it.

Shapes are filled polygons (rings of points) and capsules: a segment (x1, y1) - (x2, y2) with radius r, i.e. a line
stroked with round caps the way KiCad draws tracks (a zero-length capsule is a disc: vias, round pads, holes). Two
capsules that share an end point join with a round corner, so a track's segments run into each other without gaps
or notches; an arc is drawn as a chain of capsules along it (chords within TOL px of the arc), a rounded rectangle as
its inner rectangle plus a capsule along each side.

Everything given to one cover() call is merged (nonzero winding: each ring is turned to the same orientation, so a
KiCad zone's filled polygon - its outline with its holes joined in by zero-width cuts - keeps its holes) and turned
into coverage per pixel: 4 sub-rows per pixel row (K) and, along each sub-row, the exact covered length of every
pixel. That is anti-aliasing equal to or better than 4 x 4 supersampling at the cost of a scanline fill: the work
grows with the shapes' edges crossing sub-rows and the area they span, not with any supersampled area (a 1400 px
picture of a 10-layer board: 0.6 s in the job container). Each fill is blended in with PIL's paste(colour image,
mask), in order; the fills' coverages are worked out on WORKERS threads.
"""
import json, math, os

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(HERE, "copper_style.json")) as _f:
    STYLE = json.load(_f)

K = 4       # sub-rows per pixel row
TOL = 0.1   # px: the largest gap between a round shape and the chords drawn for it
WORKERS = 4  # threads for Canvas.fills (the job container has 8 CPUs, shared with the router)


def rgb(c):
    return tuple(int(v) for v in c[:3])


BG, BOARD, EDGE, HOLE = (rgb(STYLE[k]) for k in ("background", "board", "edge", "hole"))
HIGHLIGHT = rgb(STYLE["highlight"])


def layer_colour(layer):
    """a copper layer's colour (inner layers past the table reuse inner_cycle)"""
    c = STYLE["layers"].get(layer)
    if c is None:
        cyc = STYLE["inner_cycle"]
        n = int("".join(ch for ch in layer if ch.isdigit()) or 1)
        c = STYLE["layers"][cyc[(n - 1) % len(cyc)]]
    return rgb(c)


def layer_opacity(layer, what):
    """what: 'track' (tracks, arcs, copper graphics) or 'zone'"""
    o = STYLE["opacity"]
    return (o[layer] if layer in o else o["inner"])[what]


def pad_colour(layer):
    """pads that are only on `layer`; pads on both sides ('*.Cu', through holes) are pad_colour('through')"""
    p = STYLE["pad"]
    return rgb(p[layer] if layer in p else p["inner"])


def stack(layers):
    """copper layers in drawing order, bottom up: B.Cu, the inner layers from the last to the first, F.Cu"""
    def key(L):
        if L == "B.Cu":
            return -1
        if L == "F.Cu":
            return 10 ** 6
        return -int("".join(ch for ch in L if ch.isdigit()) or 0) + 1000
    return sorted(layers, key=key)


def cap_rings(c, tol=TOL):
    """capsules (n, 5): x1 y1 x2 y2 r in pixels -> [array (g, m, 2)] rings, positive orientation, a few groups by
    how many chords their round ends need"""
    if not len(c):
        return []
    r = c[:, 4]
    half = np.arccos(np.clip(1 - tol / np.maximum(r, 1e-9), -1.0, 1.0))  # half the angle one chord may span
    m = np.clip(np.ceil(np.pi / (2 * np.maximum(half, 1e-3))), 2, 96).astype(np.int64)  # chords per half circle
    out = []
    for n in np.unique(m):
        g = c[m == n]
        x1, y1, x2, y2, rr = (g[:, i:i + 1] for i in range(5))
        th = np.arctan2(y2 - y1, x2 - x1)
        a = th + np.linspace(-np.pi / 2, np.pi / 2, n + 1)[None, :]  # round end at (x2, y2), then at (x1, y1)
        xs = np.concatenate([x2 + rr * np.cos(a), x1 - rr * np.cos(a)], axis=1)
        ys = np.concatenate([y2 + rr * np.sin(a), y1 - rr * np.sin(a)], axis=1)
        out.append(np.stack([xs, ys], axis=-1))
    return out


def _edges(rings, batches, orient=True):
    """rings: list of (n, 2) arrays, batches: list of (g, m, 2) arrays (capsules, already positive) -> start and end
    points of every edge; with `orient` each ring's edges run so that its signed area is positive (reversing a ring is
    swapping its edges' ends)"""
    P0, P1 = [], []
    if rings:
        lens = np.fromiter((len(r) for r in rings), np.int64, len(rings))
        P = np.concatenate(rings)
        ends = np.cumsum(lens)
        nxt = np.arange(1, len(P) + 1)
        nxt[ends - 1] = ends - lens
        Q = P[nxt]
        if orient:
            area = np.add.reduceat(P[:, 0] * Q[:, 1] - Q[:, 0] * P[:, 1], ends - lens)
            flip = np.repeat(area < 0, lens)
            P, Q = np.where(flip[:, None], Q, P), np.where(flip[:, None], P, Q)
        P0.append(P)
        P1.append(Q)
    for b in batches:
        P0.append(b.reshape(-1, 2))
        P1.append(np.roll(b, -1, axis=1).reshape(-1, 2))
    if not P0:
        return None, None
    return np.concatenate(P0), np.concatenate(P1)


def coverage(P0, P1, W, H, evenodd=False, level=255.0, k=K):
    """coverage of the region the edges P0 -> P1 (pixel coordinates, closed rings) enclose: (x0, y0, block) with block
    a uint8 array (rows, cols), the covered fraction of each pixel times `level` (<= 255), rounded, placed at column
    x0, row y0 - or None if nothing is inside the picture"""
    if P0 is None or not len(P0):
        return None
    x0, y0, x1, y1 = P0[:, 0], P0[:, 1], P1[:, 0], P1[:, 1]
    dy = y1 - y0
    keep = dy != 0
    if not keep.all():
        x0, y0, x1, y1, dy = x0[keep], y0[keep], x1[keep], y1[keep], dy[keep]
    # sub-row j samples y = (j + 0.5) / k; an edge crosses those with lo <= y < hi
    lo, hi = np.minimum(y0, y1), np.maximum(y0, y1)
    j0 = np.clip(np.ceil(lo * k - 0.5), 0, H * k).astype(np.int64)
    j1 = np.clip(np.ceil(hi * k - 0.5), 0, H * k).astype(np.int64)
    n = j1 - j0
    tot = int(n.sum())
    if tot == 0:
        return None
    e = np.repeat(np.arange(len(n)), n)
    j = np.arange(tot, dtype=np.int64) - np.repeat(np.cumsum(n) - n - j0, n)
    xs = x0[e] + ((j + 0.5) / k - y0[e]) * ((x1 - x0) / dy)[e]
    w = np.where(dy > 0, 1, -1).astype(np.int32)[e]
    o = np.argsort(j * (W + 4.0) + np.clip(xs, -1.0, W + 1.0))
    j, xs, w = j[o], np.clip(xs[o], 0.0, float(W)), np.cumsum(w[o])
    inside = (w[:-1] & 1).astype(bool) if evenodd else w[:-1] != 0  # every sub-row sums to 0: spans stay in a row
    a, b, r = xs[:-1][inside], xs[1:][inside], j[:-1][inside] // k
    keep = b > a
    a, b, r = a[keep], b[keep], r[keep]
    if not len(a):
        return None
    # a span [a, b) covers pixel c by clamp(b - c, 0, 1) - clamp(a - c, 0, 1): along the row that is the running sum of
    # +(1 - frac a) at floor a, +frac a after it, and the same for b with the opposite sign (scaled to level / k, plus
    # 0.5 at each row's start for rounding; spans never overlap, so the sum stays within 0 .. level)
    ia, ib = np.floor(a).astype(np.int64), np.floor(b).astype(np.int64)
    c0, c1 = int(ia.min()), int(min(ib.max(), W - 1))
    r0, r1 = int(r.min()), int(r.max())
    nc, nr = c1 - c0 + 3, r1 - r0 + 1  # two spare columns for the steps past a span's end
    base = (r - r0) * nc - c0
    q = level / k
    fa, fb = (a - ia) * q, (b - ib) * q
    acc = np.bincount(np.concatenate([base + ia, base + ia + 1, base + ib, base + ib + 1]),
                      weights=np.concatenate([q - fa, fa, fb - q, -fb]), minlength=nr * nc).reshape(nr, nc)
    acc[:, 0] += 0.5
    block = np.cumsum(acc, axis=1, out=acc)[:, :c1 - c0 + 1].astype(np.uint8)  # in place: 3x faster than to float32
    return c0, r0, block


class Canvas:
    """a picture of the board region box = (x0, y0, x1, y1) mm (KiCad's frame, y down): `px` pixels on its longer side
    or `scale` pixels per mm; `mirror` draws it seen from below (x flipped)"""

    def __init__(self, box, px=None, scale=None, mirror=False, bg=BG):
        x0, y0, x1, y1 = box
        self.s = scale if scale else px / max(x1 - x0, y1 - y0)
        self.W, self.H = max(1, round((x1 - x0) * self.s)), max(1, round((y1 - y0) * self.s))
        self.x0, self.y0, self.mirror = x0, y0, mirror
        self.img = Image.new("RGB", (self.W, self.H), rgb(bg))

    def P(self, pts):
        """mm -> pixel coordinates (any array of points, last axis x y)"""
        a = np.asarray(pts, dtype=np.float64)
        out = np.empty(a.shape)
        out[..., 0] = (a[..., 0] - self.x0) * self.s
        if self.mirror:
            out[..., 0] = self.W - out[..., 0]
        out[..., 1] = (a[..., 1] - self.y0) * self.s
        return out

    def caps(self, c, min_r_px=0.0):
        """capsules (n, 5) in mm: x1 y1 x2 y2 r -> pixels (radius at least min_r_px)"""
        c = np.asarray(c, dtype=np.float64).reshape(-1, 5)
        out = np.empty(c.shape)
        out[:, 0:2] = self.P(c[:, 0:2])
        out[:, 2:4] = self.P(c[:, 2:4])
        out[:, 4] = np.maximum(c[:, 4] * self.s, min_r_px)
        return out

    def cover(self, rings=(), caps=None, evenodd=False, px_rings=(), px_caps=None, level=255.0):
        """coverage (see coverage) of polygons (rings in mm) and capsules (n, 5 in mm), merged; px_*: the same in
        pixels"""
        rs = [self.P(r) for r in rings if len(r) > 2] + [np.asarray(r, np.float64) for r in px_rings if len(r) > 2]
        cs = []
        if caps is not None and len(caps):
            cs.append(self.caps(caps))
        if px_caps is not None and len(px_caps):
            cs.append(np.asarray(px_caps, np.float64).reshape(-1, 5))
        batches = cap_rings(np.concatenate(cs)) if cs else []
        return coverage(*_edges(rs, batches, orient=not evenodd), self.W, self.H, evenodd, level)

    def paint(self, cov, colour):
        """blend `colour` in where the coverage mask says (its level is the opacity)"""
        if cov is not None:
            c0, r0, block = cov
            mask = Image.fromarray(block)
            self.img.paste(Image.new("RGB", mask.size, rgb(colour)), (c0, r0), mask)  # faster than paste(colour, ...)

    def fill(self, colour, opacity=1.0, **shapes):
        """the shapes (cover's arguments) in `colour` at `opacity`"""
        if opacity > 0:
            self.paint(self.cover(level=255.0 * min(opacity, 1.0), **shapes), colour)

    def fills(self, jobs):
        """several fills [(colour, opacity, shapes)] painted in that order, their coverages worked out side by side
        (numpy lets go of the GIL in its array work: a 10-layer board's picture 25 % faster than one at a time)"""
        jobs = [(c, o, sh) for c, o, sh in jobs if o > 0]
        if len(jobs) > 1 and WORKERS > 1:
            from concurrent.futures import ThreadPoolExecutor
            with ThreadPoolExecutor(min(WORKERS, len(jobs))) as ex:
                covs = list(ex.map(lambda j: self.cover(level=255.0 * min(j[1], 1.0), **j[2]), jobs))
        else:
            covs = [self.cover(level=255.0 * min(o, 1.0), **sh) for _, o, sh in jobs]
        for (colour, _, _), cov in zip(jobs, covs):
            self.paint(cov, colour)

    def board_job(self, loops):
        """the board's shape (outline loops in mm: the board, its cut-outs, islands in those - even-odd) in board
        colour, as a job for fills"""
        return BOARD, 1.0, dict(rings=[np.asarray(lp, np.float64) for lp in loops], evenodd=True)

    def outline_job(self, polylines):
        """the outline's lines [(points mm, closed)] in edge colour, edge_width_px wide, as a job for fills"""
        c = []
        for pts, closed in polylines:
            q = self.P(list(pts) + list(pts[:1]) if closed else pts)
            if len(q) == 1:
                q = np.concatenate([q, q])
            c.append(np.column_stack([q[:-1], q[1:], np.full(len(q) - 1, STYLE["edge_width_px"] / 2)]))
        return EDGE, 1.0, dict(px_caps=np.concatenate(c) if c else None)

    def save(self, out):
        """written to a temporary file and renamed: a reader never sees half a picture"""
        root, ext = os.path.splitext(out)
        tmp = f"{root}.tmp{ext or '.png'}"
        self.img.save(tmp, format="PNG", compress_level=1, compress_type=3)  # zlib's RLE: 2x faster than the default
        os.replace(tmp, out)


def arc_points(p0, pm, p1, tol):
    """a KiCad arc (start, mid, end) as points with chords within tol of it (straight: its two ends)"""
    ax, ay = pm[0] - p0[0], pm[1] - p0[1]
    bx, by = p1[0] - p0[0], p1[1] - p0[1]
    d = 2 * (ax * by - ay * bx)
    if abs(d) < 1e-12:
        return [tuple(p0), tuple(p1)]
    ux = (by * (ax * ax + ay * ay) - ay * (bx * bx + by * by)) / d
    uy = (ax * (bx * bx + by * by) - bx * (ax * ax + ay * ay)) / d
    c, r = (p0[0] + ux, p0[1] + uy), math.hypot(ux, uy)
    a0, am, a1 = (math.atan2(p[1] - c[1], p[0] - c[0]) for p in (p0, pm, p1))
    tau = 2 * math.pi
    sweep = (a1 - a0) % tau if (am - a0) % tau < (a1 - a0) % tau else -((a0 - a1) % tau)
    n = 2 if r <= tol else max(2, min(4096, math.ceil(abs(sweep) / (2 * math.acos(1 - tol / r)))))
    pts = [(c[0] + r * math.cos(a0 + sweep * t / n), c[1] + r * math.sin(a0 + sweep * t / n)) for t in range(n + 1)]
    return [tuple(p0)] + pts[1:-1] + [tuple(p1)]
