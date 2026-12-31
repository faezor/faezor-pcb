//! Same-net slots. A fab can ask more room between two tracks of ONE net that do not join than it asks between two
//! nets (JLC: "Same-net track spacing 0.25mm" beside a track spacing of 0.09): the gap between two branches that
//! leave a pad side by side, between the stubs of two stitch vias, in the wedge of an acute fork. KiCad's DRC knows
//! no such rule. The measure is tools/samenet.py's: what closing the net's tracks on a layer by half the spacing
//! adds, less the net's own copper there. A slot is filled with a track of the net: one piece of copper where the
//! fab asks for either that or a wider gap. Nets whose length is made (pairs, length groups) are the caller's to
//! leave alone - their bumps keep the spacing by construction (skew.rs), and a filler would short a bump.
//! The gaps are tools/samenet.py's (its gaps() is the reference): per layer, what closing all of the net's tracks there
//! together adds, less its copper, in pieces at least the spacing + 0.05 mm long along their smallest rectangle. Two
//! tracks that touch leave one too where they meet at a shallow angle, and a few short pieces round two vias one that
//! no two of them leave; the wedge of a 45 degree fork (0.28 mm at a spacing of 0.25) stays under the length, so a
//! junction of an octilinear route is none. Before 2026-12-09 the slots were looked for pair by pair, between two
//! tracks that do not touch, and once: on the board G's first complete route (g43b, seed 1) the gate found three
//! gaps the fill had passed - a 0.03 mm wedge 0.6 mm long between a routed and a board track that meet, a wedge among
//! short pieces round two vias, and gaps beside the fill's own fillers and ties. Now the layer is looked at again
//! after every round of fillers, and what is left is named.
use crate::geom::seg_dist;
use crate::skew::Seg;

/// raster step of a window, mm
const RES: f64 = 0.01;
/// a filler's overlap into the copper on either side of its slot, mm
const OVERLAP: f64 = 0.03;

/// one slot: its middle, its long axis (unit vector), its extent along and across that axis about the middle
#[derive(Clone, Debug)]
pub struct Slot {
    pub layer: usize,
    pub c: (f64, f64),
    pub e: (f64, f64),
    pub along: (f64, f64),
    pub across: (f64, f64),
    /// the raster step it was found on
    pub res: f64,
}

impl Slot {
    pub fn long(&self) -> f64 {
        self.along.1 - self.along.0 + self.res
    }
    pub fn wide(&self) -> f64 {
        self.across.1 - self.across.0 + self.res
    }
    /// the track that fills it: along the slot's middle line, as wide as the slot plus an overlap on either side
    /// (`wmin` at least). `inset`: its ends half its width in from the slot's ends, so its round ends stay inside
    /// the slot's length (for a slot whose end is open towards another net)
    pub fn filler(&self, wmin: f64, inset: bool) -> Seg {
        let w = (self.wide() + 2.0 * OVERLAP).max(wmin);
        let (mut a, mut b) = (self.along.0, self.along.1);
        if inset {
            let d = (w / 2.0).min((b - a) / 2.0 - 0.01).max(0.0);
            a += d;
            b -= d;
        }
        if b - a < 0.02 {
            let mid = (a + b) / 2.0;
            a = mid - 0.01;
            b = mid + 0.01;
        }
        let s = (self.across.0 + self.across.1) / 2.0;
        let n = (-self.e.1, self.e.0);
        let at = |t: f64| (self.c.0 + self.e.0 * t + n.0 * s, self.c.1 + self.e.1 * t + n.1 * s);
        let (p, q) = (at(a), at(b));
        let r = |v: f64| (v * 1e4).round() / 1e4;
        (self.layer, r(p.0), r(p.1), r(q.0), r(q.1), r(w))
    }
}

/// nearest point on a track's middle line
fn near_on(t: &Seg, x: f64, y: f64) -> (f64, f64) {
    let (dx, dy) = (t.3 - t.1, t.4 - t.2);
    let l2 = dx * dx + dy * dy;
    let u = if l2 > 0.0 { (((x - t.1) * dx + (y - t.2) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (t.1 + u * dx, t.2 + u * dy)
}

/// A filler runs along the middle of its slot, so its end points lie in the gap - on no copper. KiCad joins two
/// tracks where an end point of one lies in the other: a filler without that is an island to its connectivity, and a
/// placement's own check called its end "on none of its net's copper" (a 0.176 mm filler of a 1.0 V link, 2026-12-06).
/// Each end that is not inside the net's copper (`net`: its tracks on the layer, `solid`: its pads and vias) gets a
/// tie: a track of the narrowest width from that end to the nearest point on the middle line of the nearest of the
/// tracks round the gap (`near`) that the tie may reach. It runs through the filler's end and into that track, so it
/// adds next to no copper; `ok` is asked all the same. None: an end has no tie that may stand - such a filler is not
/// drawn.
fn ties_of(f: &Seg, near: &[Seg], net: &[Seg], solid: &dyn Fn(f64, f64) -> bool, wmin: f64, ok: &dyn Fn(&Seg) -> bool) -> Option<Vec<Seg>> {
    let inside = |x: f64, y: f64| solid(x, y) || net.iter().any(|t| seg_dist(x, y, t.1, t.2, t.3, t.4) <= t.5 / 2.0 - 1e-6);
    let r = |v: f64| (v * 1e4).round() / 1e4;
    let mut out = Vec::new();
    for (x, y) in [(f.1, f.2), (f.3, f.4)] {
        if inside(x, y) {
            continue;
        }
        let mut c: Vec<(f64, (f64, f64))> = near.iter().map(|t| { let q = near_on(t, x, y); ((q.0 - x).hypot(q.1 - y), q) }).collect();
        c.sort_by(|p, q| p.0.partial_cmp(&q.0).unwrap());
        let tie = c.iter().map(|&(_, q)| (f.0, r(x), r(y), r(q.0), r(q.1), wmin)).find(|t| (t.1 - t.3).hypot(t.2 - t.4) > 1e-4 && ok(t))?;
        out.push(tie);
    }
    Some(out)
}

/// a tile of the gap search, mm (its core; each is taken with the closing's reach round it)
const TILE: f64 = 1.5;
/// the buckets the tracks are found by, mm
const BK: f64 = 1.0;
/// how far past a track of the router's a gap it borders is followed, mm: the tiles reach that far beyond its copper
const REACH: f64 = 0.5;
/// rounds of fillers on a layer: a filler and its ties can leave a new gap beside them, so the layer is looked at
/// again after each round
const ROUNDS: usize = 4;

/// a gap: its slot, and the tracks round it (indices into the tracks it was found in: those with copper within the
/// closing's radius of it)
#[derive(Clone, Debug)]
pub struct Gap {
    pub slot: Slot,
    pub near: Vec<usize>,
    /// its cells on the lattice it was measured on (FINE): what a gap with a bend is split by (parts_of)
    pub cells: Vec<(i64, i64)>,
}

/// Is there a point within `r` of (px, py) farther than `r` from the copper of the tracks `near` (a free centre: the
/// closing does not reach (px, py))? The raster and the rim points do not settle it at the limit: two tracks exactly
/// the spacing apart leave free centres only on a band 0.2 um wide down their middle (the radius is the gate's, half
/// the spacing less 0.1 um), which a 10 um raster meets or misses by where its rows fall. Branch and bound on squares:
/// the distance to the copper changes no faster than the step, so a square whose middle is at d has no point above d +
/// its half diagonal; squares are split down to 5 nm.
fn free_within(px: f64, py: f64, r: f64, tr: &[Seg], near: &[usize]) -> bool {
    let f = |x: f64, y: f64| near.iter().map(|&i| { let t = &tr[i]; seg_dist(x, y, t.1, t.2, t.3, t.4) - t.5 / 2.0 }).fold(f64::INFINITY, f64::min);
    let mut st = vec![(px, py, r)];
    let mut n = 0usize;
    while let Some((x, y, a)) = st.pop() {
        let (dx, dy) = (((x - px).abs() - a).max(0.0), ((y - py).abs() - a).max(0.0));
        if dx.hypot(dy) > r {
            continue;
        }
        let v = f(x, y);
        if v > r + 1e-9 && (x - px).hypot(y - py) <= r {
            return true;
        }
        if v + a * std::f64::consts::SQRT_2 <= r + 1e-9 || a < 5e-6 {
            continue;
        }
        n += 1;
        if n > 1_000_000 {
            break;
        }
        let h = a / 2.0;
        st.extend([(x - h, y - h, h), (x + h, y - h, h), (x - h, y + h, h), (x + h, y + h, h)]);
    }
    false
}

/// convex hull of lattice points (Andrew's monotone chain), counter-clockwise, no point twice
fn hull(p: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut p = p.to_vec();
    p.sort_unstable();
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: (i64, i64), a: (i64, i64), b: (i64, i64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut h: Vec<(i64, i64)> = Vec::with_capacity(2 * p.len());
    for &q in &p {
        while h.len() >= 2 && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0 {
            h.pop();
        }
        h.push(q);
    }
    let lo = h.len() + 1;
    for &q in p.iter().rev().skip(1) {
        while h.len() >= lo && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0 {
            h.pop();
        }
        h.push(q);
    }
    h.pop();
    h
}

/// the smallest rectangle round a hull (rotating calipers): its long side's direction, its long and its short side (mm,
/// cell middles - a cell's width less than the piece)
fn min_rect(h: &[(i64, i64)], res: f64) -> ((f64, f64), f64, f64) {
    let pt = |q: (i64, i64)| (q.0 as f64 * res, q.1 as f64 * res);
    if h.len() == 1 {
        return ((1.0, 0.0), 0.0, 0.0);
    }
    let mut best = (f64::INFINITY, (1.0, 0.0), 0.0, 0.0);
    for i in 0..h.len() {
        let (a, b) = (pt(h[i]), pt(h[(i + 1) % h.len()]));
        let l = (b.0 - a.0).hypot(b.1 - a.1);
        if l < 1e-12 {
            continue;
        }
        let u = ((b.0 - a.0) / l, (b.1 - a.1) / l);
        let (mut a0, mut a1, mut c0, mut c1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for &q in h {
            let p = pt(q);
            let (t, s) = (p.0 * u.0 + p.1 * u.1, -p.0 * u.1 + p.1 * u.0);
            a0 = a0.min(t);
            a1 = a1.max(t);
            c0 = c0.min(s);
            c1 = c1.max(s);
        }
        let (lu, lv) = (a1 - a0, c1 - c0);
        if lu * lv < best.0 - 1e-15 {
            best = if lu >= lv { (lu * lv, u, lu, lv) } else { (lu * lv, (-u.1, u.0), lv, lu) };
        }
    }
    let mut e = best.1;
    if e.0 < -1e-12 || (e.0.abs() <= 1e-12 && e.1 < 0.0) {
        e = (-e.0, -e.1);
    }
    (e, best.2, best.3)
}

/// A piece's length as the gate measures it (tools/samenet.py's gap_rect): of the rectangles that lie along an edge of
/// its hull the one of smallest area - and where several are as small, the LONGEST of them. Round a three-cornered
/// wedge every rectangle along one of its sides has the same area (twice the wedge's), so "the smallest rectangle"
/// (min_rect, which gives a filler its axis and takes the first) has no one length: board G rs44i b2, 2V5 on
/// B.Cu beside C410.1 - 0.305 mm along one track's edge (the gate's pick), 0.282 along the other's (min_rect's): under
/// the length by the second, so no filler and no SAME_NET_LEFT, and the gate found it. A plain 45 degree fork's wedge
/// has two equal long sides (0.28 mm at 0.25) and stays under the length either way. TIE is wider than the gate's
/// own (0.02): on the lattice the areas of equal rectangles come out a little apart, and a gap more is a filler more.
fn gate_long(h: &[(i64, i64)], res: f64) -> f64 {
    const TIE: f64 = 0.04;
    let pt = |q: (i64, i64)| (q.0 as f64 * res, q.1 as f64 * res);
    if h.len() < 2 {
        return 0.0;
    }
    let mut rects: Vec<(f64, f64)> = Vec::new(); // (area, long side)
    for i in 0..h.len() {
        let (a, b) = (pt(h[i]), pt(h[(i + 1) % h.len()]));
        let l = (b.0 - a.0).hypot(b.1 - a.1);
        if l < 1e-12 {
            continue;
        }
        let u = ((b.0 - a.0) / l, (b.1 - a.1) / l);
        let (mut a0, mut a1, mut c0, mut c1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for &q in h {
            let p = pt(q);
            let (t, s) = (p.0 * u.0 + p.1 * u.1, -p.0 * u.1 + p.1 * u.0);
            a0 = a0.min(t);
            a1 = a1.max(t);
            c0 = c0.min(s);
            c1 = c1.max(s);
        }
        let (lu, lv) = (a1 - a0, c1 - c0);
        rects.push((lu * lv, lu.max(lv)));
    }
    let least = rects.iter().map(|r| r.0).fold(f64::INFINITY, f64::min);
    rects.iter().filter(|r| r.0 <= least * (1.0 + TIE) + 1e-15).map(|r| r.1).fold(0.0, f64::max)
}

/// the lattice step the gaps are measured on, mm: the coarse search's pieces are measured again on it
const FINE: f64 = 0.005;
/// a coarse piece from this long (mm) is measured again: the raster loses the thin ends of a piece (a wedge's tip, the
/// cusps where a closing's arc meets a track), 0.02 to 0.05 mm on 10 um - two stitch stubs the gate measures 0.309 mm
/// came out 0.27
const REFINE: f64 = 0.12;
/// round a coarse piece, how far the fine window reaches, mm (grown once more when a piece touches its edge)
const REFINE_MARGIN: f64 = 0.12;
/// The 5 um lattice loses a piece's thin ends too - where the gap runs out between a track's round end and the track
/// beside it, it is under a cell wide for 10 to 20 um, and the gate (exact outlines) counts every bit of it: the wedge
/// beside C410.1 on the board G (the gate's 0.305 mm) came out 0.283. A piece up to TIPS under the length is
/// therefore measured once more on a lattice of EXACT, and that measure decides.
const TIPS: f64 = 0.045;
const EXACT: f64 = 0.001;

/// The cells of the gap in one window of a lattice of step \`res\` (cells ix0.. ix0 + nx, iy0.. iy0 + ny of it): within
/// the radius of the copper, more than 2 um off it (the gate takes the copper grown by 2 um away), and in the closing.
/// A cell is in the closing when no point within the radius of it lies farther than the radius from the copper:
/// asked of the raster cells within the radius (per row the nearest such cell, then the rows), of 48 points on the
/// circle by their exact distance, and then exactly (free_within) - the raster alone does not reach the circle (0.12
/// of 0.125 mm along an axis, 0.113 along a diagonal), which left a skin of 5 to 12 um along every plain track edge (on
/// a routed ten-layer board 39 "slots" 0.01 mm wide along edges and at jogs, and fillers on them).
fn window_cells(tr: &[Seg], near: &[usize], r: f64, res: f64, ix0: i64, iy0: i64, nx: usize, ny: usize) -> Vec<(i64, i64)> {
    const FAR: i64 = 1 << 20;
    let kk = (r / res).floor() as i64;
    let rr2 = (r / res) * (r / res) + 1e-9;
    let halo = ((r + 2.0 * res) / res).ceil() as i64;
    let (wx0, wy0) = (ix0 - halo, iy0 - halo);
    let (n, m) = (nx + 2 * halo as usize, ny + 2 * halo as usize);
    let (x0, y0) = (wx0 as f64 * res, wy0 as f64 * res);
    let mut out: Vec<(i64, i64)> = Vec::new();
    if near.is_empty() {
        return out;
    }
    // per cell the distance to the tracks' copper (0 on it), exact up to the radius
    let mut d = vec![f64::INFINITY; n * m];
    let idx = |v: f64, o: f64, k: usize| ((v - o) / res).clamp(-1.0, k as f64) as i64;
    let r_lim = r + 1e-9;
    for &i in near {
        let t = &tr[i];
        let hw = t.5 * 0.5;
        let g = hw + r + 2.0 * res;
        let (ax, ay, bx, by) = (t.1, t.2, t.3, t.4);
        let (dx, dy) = (bx - ax, by - ay);
        let l2 = dx * dx + dy * dy;
        let inv_l2 = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
        let (ix0, ix1) = (idx(ax.min(bx) - g, x0, n).max(0), (idx(ax.max(bx) + g, x0, n) + 1).min(n as i64 - 1));
        let (iy0, iy1) = (idx(ay.min(by) - g, y0, m).max(0), (idx(ay.max(by) + g, y0, m) + 1).min(m as i64 - 1));
        for iy in iy0..=iy1 {
            let y = y0 + iy as f64 * res;
            let py = y - ay;
            let row = iy as usize * n;
            for ix in ix0..=ix1 {
                let c = row + ix as usize;
                let cur_d = d[c];
                if cur_d == 0.0 {
                    continue;
                }
                let x = x0 + ix as f64 * res;
                let px = x - ax;
                let dist2 = if l2 > 0.0 {
                    let u = ((px * dx + py * dy) * inv_l2).clamp(0.0, 1.0);
                    let ex = px - u * dx;
                    let ey = py - u * dy;
                    ex * ex + ey * ey
                } else {
                    px * px + py * py
                };
                let lim = cur_d.min(r_lim) + hw;
                if dist2 > lim * lim {
                    continue;
                }
                let v = (dist2.sqrt() - hw).max(0.0);
                if v < cur_d {
                    d[c] = v;
                }
            }
        }
    }
    // per row, how many cells to the nearest cell of the row farther than the radius from the copper (a free centre)
    let mut g = vec![FAR; n * m];
    for iy in 0..m {
        let row = iy * n;
        let mut last = -FAR;
        for ix in 0..n {
            if d[row + ix] > r {
                last = ix as i64;
            }
            g[row + ix] = ix as i64 - last;
        }
        let mut next = 2 * FAR;
        for ix in (0..n).rev() {
            if d[row + ix] > r {
                next = ix as i64;
            }
            g[row + ix] = g[row + ix].min(next - ix as i64);
        }
    }
    let rim: Vec<(f64, f64)> = (0..48).map(|i| { let a = i as f64 * std::f64::consts::TAU / 48.0; (r * a.cos(), r * a.sin()) }).collect();
    let h = halo as usize;
    for iy in h..h + ny {
        for ix in h..h + nx {
            let dv = d[iy * n + ix];
            if dv <= 0.002 || dv > r {
                continue;
            }
            let open = (-kk..=kk).any(|dy| {
                let gg = g[(iy as i64 + dy) as usize * n + ix];
                gg < FAR && ((gg * gg + dy * dy) as f64) <= rr2
            });
            if open {
                continue;
            }
            let (px, py) = (x0 + ix as f64 * res, y0 + iy as f64 * res);
            let mine: Vec<usize> = near.iter().copied().filter(|&i| { let t = &tr[i]; seg_dist(px, py, t.1, t.2, t.3, t.4) - t.5 / 2.0 <= 2.0 * r + 1e-6 }).collect();
            let free = |x: f64, y: f64| mine.iter().all(|&i| { let t = &tr[i]; seg_dist(x, y, t.1, t.2, t.3, t.4) - t.5 / 2.0 > r + 1e-9 });
            if rim.iter().any(|o| free(px + o.0, py + o.1)) || free_within(px, py, r, tr, &mine) {
                continue;
            }
            out.push((wx0 + ix as i64, wy0 + iy as i64));
        }
    }
    out
}

/// the pieces of a set of cells (sorted), cells that touch at a corner in one piece: a thin diagonal sliver is a row of
/// such cells on the raster
fn pieces(cells: &[(i64, i64)]) -> Vec<Vec<(i64, i64)>> {
    use std::collections::HashSet;
    let set: HashSet<(i64, i64)> = cells.iter().copied().collect();
    let mut seen: HashSet<(i64, i64)> = HashSet::new();
    let mut out = Vec::new();
    for &s0 in cells {
        if !seen.insert(s0) {
            continue;
        }
        let mut comp = vec![s0];
        let mut i = 0;
        while i < comp.len() {
            let (x, y) = comp[i];
            i += 1;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let q = (x + dx, y + dy);
                    if (dx, dy) != (0, 0) && set.contains(&q) && seen.insert(q) {
                        comp.push(q);
                    }
                }
            }
        }
        comp.sort_unstable();
        out.push(comp);
    }
    out
}

/// a piece's slot: the long side of its smallest rectangle (as the gate measures it), its middle and extents
fn slot_of(layer: usize, comp: &[(i64, i64)], res: f64) -> Slot {
    let (e, _, _) = min_rect(&hull(comp), res);
    let pts: Vec<(f64, f64)> = comp.iter().map(|&(x, y)| (x as f64 * res, y as f64 * res)).collect();
    let k = pts.len() as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / k, pts.iter().map(|p| p.1).sum::<f64>() / k);
    let (mut a0, mut a1, mut c0, mut c1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for p in &pts {
        let (t, s) = ((p.0 - mx) * e.0 + (p.1 - my) * e.1, -(p.0 - mx) * e.1 + (p.1 - my) * e.0);
        a0 = a0.min(t);
        a1 = a1.max(t);
        c0 = c0.min(s);
        c1 = c1.max(s);
    }
    Slot { layer, c: (mx, my), e, along: (a0, a1), across: (c0, c1), res }
}

/// The gaps of one net's tracks on one layer as tools/samenet.py's gaps() finds them: what closing the tracks' union by
/// half the spacing (grow, then shrink) adds, less the net's copper there (the tracks grown by 2 um, as there, and
/// \`solid\`: its pads and vias), in pieces whose smallest rectangle is at least \`min_long\` long. The closing is
/// local - a point it adds lies within the radius of the copper, and only copper within twice the radius decides it -
/// so it is taken in tiles on a 10 um raster, round the tracks with \`want\` set (all tracks count as copper), and every
/// piece from REFINE long is taken again on a 5 um raster round it: the length is the gate's measure, and on 10 um
/// a thin end comes out short. Known limit: a sliver under about 9 um wide between two tracks that nearly touch
/// along a run can fall between the 5 um cells (the gate sees it from 4 um on).
pub fn layer_gaps(layer: usize, tr: &[Seg], want: &[bool], solid: &dyn Fn(f64, f64) -> bool, same: f64, min_long: f64) -> Vec<Gap> {
    layer_gaps_impl(layer, tr, want, Some(solid), None, same, min_long)
}

fn layer_gaps_sync(layer: usize, tr: &[Seg], want: &[bool], solid: &(dyn Fn(f64, f64) -> bool + Sync), same: f64, min_long: f64) -> Vec<Gap> {
    layer_gaps_impl(layer, tr, want, None, Some(solid), same, min_long)
}

fn layer_gaps_impl(layer: usize, tr: &[Seg], want: &[bool], solid_seq: Option<&dyn Fn(f64, f64) -> bool>,
                   solid_par: Option<&(dyn Fn(f64, f64) -> bool + Sync)>, same: f64, min_long: f64) -> Vec<Gap> {
    use rayon::prelude::*;
    use std::collections::{HashMap, HashSet};
    let is_solid = |x: f64, y: f64| match solid_par {
        Some(f) => f(x, y),
        None => solid_seq.unwrap()(x, y),
    };
    let r = same / 2.0 - 1e-4;
    let nt = (TILE / RES).round() as i64;
    let tl = nt as f64 * RES;
    let fl = |v: f64| v.floor() as i64;
    let grow = |t: &Seg| t.5 / 2.0 + same + 2.0 * RES;
    // the tracks by bucket: each in every bucket that its copper and twice the radius reach
    let mut bk: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, t) in tr.iter().enumerate() {
        let g = grow(t);
        for bx in fl((t.1.min(t.3) - g) / BK)..=fl((t.1.max(t.3) + g) / BK) {
            for by in fl((t.2.min(t.4) - g) / BK)..=fl((t.2.max(t.4) + g) / BK) {
                bk.entry((bx, by)).or_default().push(i);
            }
        }
    }
    let near_box = |x0: f64, y0: f64, x1: f64, y1: f64| -> Vec<usize> {
        let mut v: Vec<usize> = Vec::new();
        for bx in fl(x0 / BK)..=fl(x1 / BK) {
            for by in fl(y0 / BK)..=fl(y1 / BK) {
                if let Some(l) = bk.get(&(bx, by)) {
                    v.extend_from_slice(l);
                }
            }
        }
        v.sort_unstable();
        v.dedup();
        v.retain(|&i| {
            let (t, g) = (&tr[i], grow(&tr[i]));
            t.1.min(t.3) - g <= x1 && t.1.max(t.3) + g >= x0 && t.2.min(t.4) - g <= y1 && t.2.max(t.4) + g >= y0
        });
        v
    };
    let mut tiles: HashSet<(i64, i64)> = HashSet::new();
    for (i, t) in tr.iter().enumerate() {
        if !want[i] {
            continue;
        }
        let g = t.5 / 2.0 + same + REACH;
        for tx in fl((t.1.min(t.3) - g) / tl)..=fl((t.1.max(t.3) + g) / tl) {
            for ty in fl((t.2.min(t.4) - g) / tl)..=fl((t.2.max(t.4) + g) / tl) {
                tiles.insert((tx, ty));
            }
        }
    }
    let mut tiles: Vec<(i64, i64)> = tiles.into_iter().collect();
    tiles.sort_unstable();
    // the coarse search, tile by tile
    let pad_c = r + 3.0 * RES;
    let coarse: Vec<(i64, i64)> = tiles.par_iter().flat_map_iter(|&(tx, ty)| {
        let (cx, cy) = (tx * nt, ty * nt);
        let near = near_box(cx as f64 * RES - pad_c, cy as f64 * RES - pad_c,
                            (cx + nt) as f64 * RES + pad_c, (cy + nt) as f64 * RES + pad_c);
        window_cells(tr, &near, r, RES, cx, cy, nt as usize, nt as usize).into_iter()
    }).collect();
    let mut coarse: Vec<(i64, i64)> = if let Some(sp) = solid_par {
        coarse.into_par_iter().filter(|&(ix, iy)| !sp(ix as f64 * RES, iy as f64 * RES)).collect()
    } else {
        coarse.into_iter().filter(|&(ix, iy)| !is_solid(ix as f64 * RES, iy as f64 * RES)).collect()
    };
    coarse.sort_unstable();
    coarse.dedup();
    // the windows to measure again: round every coarse piece that may be long enough
    let mut wins: Vec<(f64, f64, f64, f64)> = Vec::new();
    for comp in pieces(&coarse) {
        let lu = gate_long(&hull(&comp), RES);
        if lu + RES < REFINE {
            continue;
        }
        let (x0, x1) = (comp.iter().map(|c| c.0).min().unwrap() as f64 * RES, comp.iter().map(|c| c.0).max().unwrap() as f64 * RES);
        let (y0, y1) = (comp.iter().map(|c| c.1).min().unwrap() as f64 * RES, comp.iter().map(|c| c.1).max().unwrap() as f64 * RES);
        wins.push((x0 - REFINE_MARGIN, y0 - REFINE_MARGIN, x1 + REFINE_MARGIN, y1 + REFINE_MARGIN));
    }
    // windows that overlap are one
    loop {
        let mut merged = false;
        let mut i = 0;
        while i < wins.len() {
            let mut j = i + 1;
            while j < wins.len() {
                let (a, b) = (wins[i], wins[j]);
                if a.0 <= b.2 && b.0 <= a.2 && a.1 <= b.3 && b.1 <= a.3 {
                    wins[i] = (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3));
                    wins.swap_remove(j);
                    merged = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        if !merged {
            break;
        }
    }
    wins.sort_by(|a, b| a.partial_cmp(b).unwrap());
    // each window on the fine raster; grown when a piece touches its edge
    let fine: Vec<Vec<(i64, i64)>> = wins.par_iter().map(|&w0| {
        let mut w = w0;
        for round in 0..3 {
            let (ix0, iy0) = ((w.0 / FINE).floor() as i64, (w.1 / FINE).floor() as i64);
            let (nx, ny) = (((w.2 - w.0) / FINE).ceil() as usize + 1, ((w.3 - w.1) / FINE).ceil() as usize + 1);
            let m = r + 3.0 * FINE;
            let near = near_box(w.0 - m, w.1 - m, w.2 + m, w.3 + m);
            let mut cells = window_cells(tr, &near, r, FINE, ix0, iy0, nx, ny);
            cells.sort_unstable();
            let edge = |c: &(i64, i64)| c.0 <= ix0 || c.1 <= iy0 || c.0 >= ix0 + nx as i64 - 1 || c.1 >= iy0 + ny as i64 - 1;
            if round < 2 && pieces(&cells).iter().any(|p| p.len() > 1 && p.iter().any(edge)) {
                w = (w.0 - 0.25, w.1 - 0.25, w.2 + 0.25, w.3 + 0.25);
                continue;
            }
            return cells;
        }
        Vec::new()
    }).collect();
    // The windows' cells as one set, then its pieces. A window that grew into a neighbouring gap holds that gap cut off
    // at its own edge, and such a stump must not stand for the gap: taken window by window, with a piece dropped when
    // its first cell was seen before, a stump under the length took a whole slot with it (board G, 2026-12-09:
    // GND on B.Cu at (122.94, 100.21), a 0.15 mm slot 2.8 mm long between the stitches of two neighbouring pads -
    // the window of a wedge at its left end reached 0.25 mm into it; no filler, no SAME_NET_LEFT, the gate found it)
    let flat_fine: Vec<(i64, i64)> = fine.into_iter().flatten().collect();
    let mut all: Vec<(i64, i64)> = if let Some(sp) = solid_par {
        flat_fine.into_par_iter().filter(|&(ix, iy)| !sp(ix as f64 * FINE, iy as f64 * FINE)).collect()
    } else {
        flat_fine.into_iter().filter(|&(ix, iy)| !is_solid(ix as f64 * FINE, iy as f64 * FINE)).collect()
    };
    all.sort_unstable();
    all.dedup();
    let all_pieces = pieces(&all);
    let eval_piece = |comp: Vec<(i64, i64)>, sol_fn: &dyn Fn(f64, f64) -> bool| -> Option<Gap> {
        let lu = gate_long(&hull(&comp), FINE);
        if lu + FINE + 1e-9 < min_long {
            if lu + FINE + TIPS < min_long {
                return None;
            }
            // the piece again on the EXACT lattice, in a window round it; of its pieces there the one(s) this piece lies in
            let (x0, x1) = (comp.iter().map(|c| c.0).min().unwrap() as f64 * FINE - TIPS, comp.iter().map(|c| c.0).max().unwrap() as f64 * FINE + TIPS);
            let (y0, y1) = (comp.iter().map(|c| c.1).min().unwrap() as f64 * FINE - TIPS, comp.iter().map(|c| c.1).max().unwrap() as f64 * FINE + TIPS);
            let (ix0, iy0) = ((x0 / EXACT).floor() as i64, (y0 / EXACT).floor() as i64);
            let (nx, ny) = (((x1 - x0) / EXACT).ceil() as usize + 1, ((y1 - y0) / EXACT).ceil() as usize + 1);
            let m = r + 3.0 * EXACT;
            let near = near_box(x0 - m, y0 - m, x1 + m, y1 + m);
            let mut cells: Vec<(i64, i64)> = window_cells(tr, &near, r, EXACT, ix0, iy0, nx, ny).into_iter().filter(|&(ix, iy)| !sol_fn(ix as f64 * EXACT, iy as f64 * EXACT)).collect();
            cells.sort_unstable();
            cells.dedup();
            let k = (FINE / EXACT).round() as i64;
            let mine: HashSet<(i64, i64)> = comp.iter().map(|c| (c.0 * k, c.1 * k)).collect();
            let exact = pieces(&cells).iter().filter(|p| p.iter().any(|c| mine.contains(c))).map(|p| gate_long(&hull(p), EXACT)).fold(0.0, f64::max);
            if exact + 4.0 * EXACT + 1e-9 < min_long + FINE {
                return None;
            }
        }
        let pts: Vec<(f64, f64)> = comp.iter().map(|&(x, y)| (x as f64 * FINE, y as f64 * FINE)).collect();
        let m = r + 2.0 * FINE;
        let (bx0, by0) = (pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min), pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min));
        let (bx1, by1) = (pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max), pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max));
        let near: Vec<usize> = near_box(bx0 - m, by0 - m, bx1 + m, by1 + m).into_iter().filter(|&i| {
            let t = &tr[i];
            pts.iter().any(|p| seg_dist(p.0, p.1, t.1, t.2, t.3, t.4) - t.5 / 2.0 <= m)
        }).collect();
        Some(Gap { slot: slot_of(layer, &comp, FINE), near, cells: comp })
    };
    if let Some(sp) = solid_par {
        all_pieces.into_par_iter().filter_map(|comp| eval_piece(comp, sp)).collect()
    } else {
        all_pieces.into_iter().filter_map(|comp| eval_piece(comp, &is_solid)).collect()
    }
}

/// what counts as a gap: tools/samenet.py's default (the spacing + 0.05 mm along the smallest rectangle), less a
/// raster cell - the raster's pieces come out up to a cell short or long, and a gap the gate reports must not be
/// missed here; a 45 degree fork's wedge (0.28 mm at 0.25) stays under it
pub fn min_long(same: f64) -> f64 {
    same + 0.05 - FINE
}

/// A filler's ends lie on the gap's last raster cells, up to a cell short of the copper that closes the gap there (a
/// pad's edge): an end that is on no copper of the net but is within 0.05 mm of it along the filler is moved on into
/// it, so it needs no tie.
fn reach_in(f: Seg, inside: &dyn Fn(f64, f64) -> bool) -> Seg {
    let l = (f.3 - f.1).hypot(f.4 - f.2);
    if l < 1e-9 {
        return f;
    }
    let u = ((f.3 - f.1) / l, (f.4 - f.2) / l);
    let r4 = |v: f64| (v * 1e4).round() / 1e4;
    let on = |x: f64, y: f64, s: f64| (1..=5).map(|k| (x + s * u.0 * k as f64 * RES, y + s * u.1 * k as f64 * RES)).find(|&(a, b)| inside(a, b));
    let mut g = f;
    if !inside(f.1, f.2) {
        if let Some((x, y)) = on(f.1, f.2, -1.0) {
            (g.1, g.2) = (r4(x), r4(y));
        }
    }
    if !inside(f.3, f.4) {
        if let Some((x, y)) = on(f.3, f.4, 1.0) {
            (g.3, g.4) = (r4(x), r4(y));
        }
    }
    g
}

/// one layer's tracks (the board's first, \`fixed\` of them) and which of them are the router's
fn on_layer(tracks: &[Seg], fixed: usize, l: usize) -> (Vec<Seg>, Vec<bool>) {
    let mut cur: Vec<Seg> = tracks[..fixed].iter().filter(|t| t.0 == l).copied().collect();
    let mut new = vec![false; cur.len()];
    for t in tracks[fixed..].iter().filter(|t| t.0 == l) {
        cur.push(*t);
        new.push(true);
    }
    (cur, new)
}

/// the layers with a track of the router's
fn new_layers(tracks: &[Seg], fixed: usize) -> Vec<usize> {
    let mut layers: Vec<usize> = tracks[fixed..].iter().map(|t| t.0).collect();
    layers.sort_unstable();
    layers.dedup();
    layers
}

/// the gaps of one layer beside a track of the router's (one between the board's own tracks alone is the board's
/// matter)
fn router_gaps(l: usize, cur: &[Seg], new: &[bool], solid: &dyn Fn(f64, f64) -> bool, same: f64) -> Vec<Gap> {
    layer_gaps(l, cur, new, solid, same, min_long(same)).into_iter().filter(|g| g.near.iter().any(|&k| new[k])).collect()
}

fn router_gaps_sync(l: usize, cur: &[Seg], want: &[bool], new: &[bool], solid: &(dyn Fn(f64, f64) -> bool + Sync), same: f64) -> Vec<Gap> {
    layer_gaps_sync(l, cur, want, solid, same, min_long(same)).into_iter().filter(|g| g.near.iter().any(|&k| new[k])).collect()
}

/// Precomputed per-layer state and round-0 gaps for one net, so callers (`same_net_fill`) do not run round-0
/// gap detection twice (once to check for any gap and again inside `fill`).
pub struct LayerInit {
    pub layer: usize,
    pub cur: Vec<Seg>,
    pub new: Vec<bool>,
    pub gaps: Vec<Gap>,
}

/// Compute round-0 gaps across every layer with a routed track (returns only layers with at least one gap).
pub fn initial_gaps(tracks: &[Seg], fixed: usize, solid: &(dyn Fn(usize, f64, f64) -> bool + Sync), same: f64) -> Vec<LayerInit> {
    let fixed = fixed.min(tracks.len());
    new_layers(tracks, fixed).into_iter().filter_map(|l| {
        let (cur, new) = on_layer(tracks, fixed, l);
        let sol = |x: f64, y: f64| solid(l, x, y);
        let gaps = router_gaps_sync(l, &cur, &new, &new, &sol, same);
        if gaps.is_empty() { None } else { Some(LayerInit { layer: l, cur, new, gaps }) }
    }).collect()
}

/// does the net have a gap beside a track of the router's (`fill`'s arguments)?
pub fn any_gap(tracks: &[Seg], fixed: usize, solid: &dyn Fn(usize, f64, f64) -> bool, same: f64) -> bool {
    let fixed = fixed.min(tracks.len());
    new_layers(tracks, fixed).into_iter().any(|l| {
        let (cur, new) = on_layer(tracks, fixed, l);
        !router_gaps(l, &cur, &new, &|x, y| solid(l, x, y), same).is_empty()
    })
}

/// a gap is split into at most this many parts along its length
const PARTS_MAX: usize = 12;
/// ... and into no parts shorter than this, mm
const PART_LEN: f64 = 0.15;
/// a piece of a part under this length (mm) gets no filler of its own: a few cells a split leaves at a bend
const PART_MIN: f64 = 0.03;

/// A slot's filler with its ties, if both may stand: along the slot's whole length first, then with its ends in from
/// the slot's ends; an end that is just short of the net's copper is moved on into it (reach_in). `cur`: the net's
/// tracks on the layer, `near`: those round the gap (what a tie may join)
fn filler_for(s: &Slot, near: &[Seg], cur: &[Seg], sol: &dyn Fn(f64, f64) -> bool, wmin: f64, ok: &dyn Fn(&Seg) -> bool) -> Option<(Seg, Vec<Seg>)> {
    let inside = |x: f64, y: f64| sol(x, y) || cur.iter().any(|t| seg_dist(x, y, t.1, t.2, t.3, t.4) <= t.5 / 2.0 - 1e-6);
    [s.filler(wmin, false), s.filler(wmin, true)].into_iter().map(|f| reach_in(f, &inside)).filter(|f| ok(f))
        .find_map(|f| ties_of(&f, near, cur, sol, wmin, ok).map(|t| (f, t)))
}

/// a gap's cells in `k` parts of equal length along its long axis, each part's pieces as slots of their own (the
/// smallest rectangle round each: the parts of a gap with a bend lie along its arms)
fn parts_of(g: &Gap, k: usize) -> Vec<Slot> {
    let s = &g.slot;
    let step = (s.along.1 - s.along.0 + s.res) / k as f64;
    let mut bins: Vec<Vec<(i64, i64)>> = vec![Vec::new(); k];
    for &(ix, iy) in &g.cells {
        let t = (ix as f64 * s.res - s.c.0) * s.e.0 + (iy as f64 * s.res - s.c.1) * s.e.1;
        bins[(((t - s.along.0) / step).floor().max(0.0) as usize).min(k - 1)].push((ix, iy));
    }
    bins.iter_mut().filter(|b| !b.is_empty()).flat_map(|b| {
        b.sort_unstable();
        pieces(b)
    }).map(|c| slot_of(s.layer, &c, s.res)).collect()
}

/// A gap with a bend - two tracks side by side that turn one after the other, as the stitches of two neighbouring
/// pads do - has a smallest rectangle far wider than the gap, and the one straight filler of that width stands out of
/// the net's copper, into another net's clearance (board G, 2026-12-09: GND on B.Cu at (105.76, 75.63), a 0.1 mm
/// gap 0.9 mm long that turns 45 degrees with its tracks, "1.299 x 0.364 mm": its 0.42 mm filler came within a via
/// of the 12 V rail, and the gap was named and left on four routes in a row). Such a gap is filled in parts along
/// its length: in 2, 3, ... parts, each with the filler and the ties of its own rectangle, until every part has
/// one. If no split does that: the split that fills the most of the gap's length - what it leaves is found again in
/// the next round, or named.
fn in_parts(g: &Gap, near: &[Seg], cur: &[Seg], sol: &dyn Fn(f64, f64) -> bool, wmin: f64, ok: &dyn Fn(&Seg) -> bool) -> Vec<(Seg, Vec<Seg>)> {
    let mut best: (f64, Vec<(Seg, Vec<Seg>)>) = (0.0, Vec::new());
    for k in 2..=PARTS_MAX {
        if g.slot.long() / (k as f64) < PART_LEN {
            break;
        }
        // a part's filler is copper of the net for the parts after it: an end that lies in it needs no tie
        let mut with = cur.to_vec();
        let (mut got, mut covered, mut all) = (Vec::new(), 0.0, true);
        for s in parts_of(g, k) {
            if s.long() < PART_MIN {
                continue;
            }
            match filler_for(&s, near, &with, sol, wmin, ok) {
                Some((f, t)) => {
                    with.push(f);
                    with.extend(t.iter().copied());
                    covered += s.long();
                    got.push((f, t));
                }
                None => all = false,
            }
        }
        if all && !got.is_empty() {
            return got;
        }
        if covered > best.0 {
            best = (covered, got);
        }
    }
    best.1
}

/// Fill one net's gaps. \`tracks\`: the net's tracks on every layer, the first \`fixed\` of them the board's own - a gap
/// between those alone is the board's matter, one beside a track of the router's is filled; \`solid(layer, x, y)\`: the
/// net's pads and vias; \`wmin\`: the narrowest track the board allows; \`ok(track)\`: may this track of the net stand
/// (the other nets' clearance, areas closed to tracks)? Each gap gets a filler along its middle with ties (ties_of: a
/// filler's end points joined to the copper beside it), and the layer is looked at again, up to ROUNDS times. Returns
/// the fillers added, their ties and the gaps left after the last round (no filler may stand with its ties, or the
/// fillers made a gap the rounds did not close).
/// Fill one net's gaps starting from precomputed round-0 `LayerInit` states (avoids recomputing round 0 and
/// re-scans only tiles around previously-found gaps and newly-added fillers on rounds 1..ROUNDS).
pub fn fill_from_initial(layers: Vec<LayerInit>, solid: &(dyn Fn(usize, f64, f64) -> bool + Sync), same: f64, wmin: f64, ok: &dyn Fn(&Seg) -> bool) -> (Vec<Seg>, Vec<Seg>, Vec<Slot>) {
    let (mut added, mut ties, mut left): (Vec<Seg>, Vec<Seg>, Vec<Slot>) = (Vec::new(), Vec::new(), Vec::new());
    for LayerInit { layer: l, mut cur, mut new, mut gaps } in layers {
        let sol = |x: f64, y: f64| solid(l, x, y);
        for _ in 0..ROUNDS {
            if gaps.is_empty() {
                break;
            }
            let prev_len = cur.len();
            let mut touched: Vec<usize> = Vec::new();
            let mut any = false;
            for g in &gaps {
                touched.extend_from_slice(&g.near);
                let near: Vec<Seg> = g.near.iter().map(|&k| cur[k]).collect();
                let put = match filler_for(&g.slot, &near, &cur, &sol, wmin, ok) {
                    Some(x) => vec![x],
                    None => in_parts(g, &near, &cur, &sol, wmin, ok),
                };
                for (f, t) in put {
                    cur.push(f);
                    new.push(true);
                    added.push(f);
                    for x in &t {
                        cur.push(*x);
                        new.push(true);
                    }
                    ties.extend(t);
                    any = true;
                }
            }
            if !any {
                break;
            }
            let mut want_round = vec![false; cur.len()];
            for &k in &touched {
                want_round[k] = true;
            }
            for w in &mut want_round[prev_len..] {
                *w = true;
            }
            gaps = router_gaps_sync(l, &cur, &want_round, &new, &sol, same);
        }
        left.extend(gaps.into_iter().map(|g| g.slot));
    }
    (added, ties, left)
}

pub fn fill(tracks: &[Seg], fixed: usize, solid: &dyn Fn(usize, f64, f64) -> bool, same: f64, wmin: f64, ok: &dyn Fn(&Seg) -> bool) -> (Vec<Seg>, Vec<Seg>, Vec<Slot>) {
    let (mut added, mut ties, mut left): (Vec<Seg>, Vec<Seg>, Vec<Slot>) = (Vec::new(), Vec::new(), Vec::new());
    let fixed = fixed.min(tracks.len());
    for l in new_layers(tracks, fixed) {
        let (mut cur, mut new) = on_layer(tracks, fixed, l);
        let sol = |x: f64, y: f64| solid(l, x, y);
        let mut gaps = router_gaps(l, &cur, &new, &sol, same);
        for _ in 0..ROUNDS {
            if gaps.is_empty() {
                break;
            }
            let prev_len = cur.len();
            let mut touched: Vec<usize> = Vec::new();
            let mut any = false;
            for g in &gaps {
                touched.extend_from_slice(&g.near);
                let near: Vec<Seg> = g.near.iter().map(|&k| cur[k]).collect();
                // the first filler that may stand together with its ties; one whose end would stay on no copper is
                // not drawn (the gap is named instead). A gap no one filler may stand in is filled in parts (in_parts)
                let put = match filler_for(&g.slot, &near, &cur, &sol, wmin, ok) {
                    Some(x) => vec![x],
                    None => in_parts(g, &near, &cur, &sol, wmin, ok),
                };
                for (f, t) in put {
                    cur.push(f);
                    new.push(true);
                    added.push(f);
                    for x in &t {
                        cur.push(*x);
                        new.push(true);
                    }
                    ties.extend(t);
                    any = true;
                }
            }
            if !any {
                break;
            }
            let mut want_round = vec![false; cur.len()];
            for &k in &touched {
                want_round[k] = true;
            }
            for w in &mut want_round[prev_len..] {
                *w = true;
            }
            gaps = layer_gaps(l, &cur, &want_round, &sol, same, min_long(same))
                .into_iter().filter(|g| g.near.iter().any(|&k| new[k])).collect();
        }
        left.extend(gaps.into_iter().map(|g| g.slot));
    }
    (added, ties, left)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAME: f64 = 0.25;

    fn none(_: usize, _: f64, _: f64) -> bool {
        false
    }

    /// the slots a net's tracks have (nothing may be added: the slots come back as left)
    fn slots_of(tracks: &[Seg], solid: &dyn Fn(usize, f64, f64) -> bool) -> Vec<Slot> {
        let (added, _ties, left) = fill(tracks, 0, solid, SAME, 0.09, &|_| false);
        assert!(added.is_empty());
        left
    }

    #[test]
    fn two_branches_that_leave_a_pad_side_by_side_get_one_piece_of_copper() {
        // board G n27b11q, R3_VIO at R143.1: two 0.25 mm branches leave the pad 0.4 mm apart (0.15 between their
        // edges) and part after 0.25 / 0.4 mm - JLC asks 0.25 between two tracks of one net
        let t = vec![(0usize, 0.0, 0.0, 0.0, -0.4, 0.25), (0, 0.0, -0.4, -0.5, -0.9, 0.25),
                     (0, 0.4, 0.0, 0.4, -0.25, 0.25), (0, 0.4, -0.25, 0.9, -0.75, 0.25)];
        let pad = |_: usize, x: f64, y: f64| (-0.2..=0.6).contains(&x) && (-0.05..=0.5).contains(&y);
        assert!(!slots_of(&t, &pad).is_empty(), "the slot is there");
        let (added, _ties, left) = fill(&t, 0, &pad, SAME, 0.09, &|_| true);
        assert!(!added.is_empty() && added.len() <= 2 && left.is_empty(), "added {added:?}, left {left:?}");
        for f in &added {
            assert!(f.1.min(f.3) > -0.1 && f.1.max(f.3) < 0.5 && f.2.max(f.4) < 0.0 && f.2.min(f.4) > -0.75, "between the two branches: {f:?}");
            assert!(f.5 >= 0.09 && f.5 <= SAME + 2.0 * OVERLAP + 0.02, "as wide as the slot and an overlap at most: {}", f.5);
        }
        let mut all = t.clone();
        all.extend(added);
        assert!(slots_of(&all, &pad).is_empty(), "no slot after the fill");
    }

    #[test]
    fn bends_forks_tees_jogs_and_tracks_at_the_spacing_are_no_slot() {
        let t = vec![(0usize, 0.0, 0.0, 1.0, 0.0, 0.1), (0, 1.0, 0.0, 1.0, 1.0, 0.1),                  // a right angle
                     (0, 1.0, 1.0, 1.5, 1.5, 0.1), (0, 1.5, 1.5, 2.5, 1.5, 0.1),                            // two 45 degree turns
                     (0, 0.5, 0.0, 0.5, -1.0, 0.25),                                                         // a T
                     (0, 1.9, 1.5, 2.3, 1.9, 0.1),                                                           // a 45 degree fork off a run
                     (0, 2.5, 1.5, 2.6, 1.6, 0.1), (0, 2.6, 1.6, 2.9, 1.6, 0.1),                            // a short jog
                     (0, -1.0, -1.5, 2.0, -1.5, 0.1), (0, -1.0, -1.5 + 0.1 + SAME, 2.0, -1.5 + 0.1 + SAME, 0.1)];  // side by side at the spacing
        let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
        assert!(added.is_empty() && left.is_empty(), "added {added:?}, left {left:?}");
    }

    #[test]
    fn the_stubs_of_two_stitch_vias_are_joined() {
        // n27b11q, 1V35 at C451 / C453: two wide stubs 0.06 mm apart
        let t = vec![(0usize, 0.0, 0.0, -0.025, -0.025, 0.6), (0, 0.35, 0.4, 0.4, 0.45, 0.35)];
        assert_eq!(slots_of(&t, &none).len(), 1);
        let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
        assert!(!added.is_empty() && left.is_empty(), "added {added:?}, left {left:?}");
        let mut all = t.clone();
        all.extend(added);
        assert!(slots_of(&all, &none).is_empty(), "no slot after the fill");
    }

    #[test]
    fn a_u_turn_s_legs_are_a_slot_too_so_made_lengths_are_the_caller_s_to_leave_out() {
        // two legs 0.3 mm apart (0.2 between their edges) joined at one end: the fill makes one piece of them - right
        // for a net that only has to connect, the end of a length bump (the caller leaves pairs and groups out)
        let t = vec![(0usize, 0.0, 0.0, 0.0, 1.0, 0.1), (0, 0.0, 1.0, 0.3, 1.0, 0.1), (0, 0.3, 1.0, 0.3, 0.0, 0.1)];
        let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
        assert!(added.len() == 1 && left.is_empty(), "added {added:?}, left {left:?}");
    }

    #[test]
    fn a_track_s_own_edge_and_a_jog_are_no_slot_wherever_the_raster_falls() {
        // board G n27b11q, FPGA_TMS on In7: a run, a 45 degree jog of 0.106 mm, a run - the two runs 0.075 mm
        // offset, their copper 6 um apart at the jog. The raster's rows fall on the runs' edges (routes on a 5 um
        // grid): 39 "slots" 0.01 mm wide along edges on that board, 67 fillers
        let t = vec![(0usize, 87.575, 143.55, 88.8, 143.55, 0.1), (0, 88.8, 143.55, 88.875, 143.475, 0.1), (0, 88.875, 143.475, 90.4, 143.475, 0.1)];
        let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
        assert!(added.is_empty() && left.is_empty(), "added {added:?}, left {left:?}");
        // the same for a neck: a 0.09 mm piece in a 0.1 mm run
        let t = vec![(0usize, 106.0, 138.875, 105.95, 138.875, 0.09), (0, 105.95, 138.875, 105.775, 138.875, 0.1), (0, 105.775, 138.875, 105.75, 138.875, 0.09),
                     (0, 105.75, 138.875, 105.725, 138.9, 0.09), (0, 105.725, 138.9, 105.65, 138.9, 0.1), (0, 105.65, 138.9, 105.6, 138.9, 0.09), (0, 105.6, 138.9, 105.125, 138.9, 0.1)];
        let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
        assert!(added.is_empty() && left.is_empty(), "added {added:?}, left {left:?}");
    }

    #[test]
    fn a_filler_that_may_not_stand_leaves_the_slot_named() {
        let t = vec![(0usize, 0.0, 0.0, 0.0, -1.0, 0.25), (0, 0.4, 0.0, 0.4, -1.0, 0.25)];
        let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| false);
        assert!(added.is_empty() && left.len() == 1, "added {added:?}, left {left:?}");
        assert!((left[0].wide() - 0.15).abs() < 0.03 && left[0].long() > 0.9, "the slot's size: {} x {}", left[0].long(), left[0].wide());
        assert!((left[0].c.0 - 0.2).abs() < 0.02 && (left[0].c.1 + 0.5).abs() < 0.05, "its place: {:?}", left[0].c);
    }

    /// the ends of the added tracks that lie inside no other copper of the net (KiCad joins two tracks where an end
    /// point of one lies in the other; a placement's check asks the same of every track end)
    fn loose_ends(tracks: &[Seg], added: &[Seg], solid: &dyn Fn(usize, f64, f64) -> bool) -> Vec<(f64, f64)> {
        let all: Vec<Seg> = tracks.iter().chain(added.iter()).copied().collect();
        let mut bad = Vec::new();
        for (k, f) in added.iter().enumerate() {
            for (x, y) in [(f.1, f.2), (f.3, f.4)] {
                let on = solid(f.0, x, y) || all.iter().enumerate().any(|(q, t)| q != tracks.len() + k && t.0 == f.0 && seg_dist(x, y, t.1, t.2, t.3, t.4) <= t.5 / 2.0 - 1e-6);
                if !on {
                    bad.push((x, y));
                }
            }
        }
        bad
    }

    #[test]
    fn a_filler_s_ends_are_tied_to_the_track_beside_it() {
        // board G t25 (2026-12-06), R4_1V0 on F.Cu: a 0.176 mm filler from (134.218, 100.495) to
        // (134.446, 100.383) lay along the middle of its slot with both ends in the gap - the copper touched, but no
        // end point lay in a track, and the link placement stopped with "track end on none of its net's copper"
        let t = vec![(0usize, 0.0, 0.0, 0.0, -1.0, 0.25), (0, 0.4, 0.0, 0.4, -1.0, 0.25)];
        let (added, ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
        assert!(added.len() == 1 && left.is_empty(), "added {added:?}, left {left:?}");
        assert!(!loose_ends(&t, &added, &none).is_empty(), "the case: the filler alone ends in the gap");
        assert_eq!(ties.len(), 2, "a tie an end: {ties:?}");
        for tie in &ties {
            let len = (tie.1 - tie.3).hypot(tie.2 - tie.4);
            assert!(tie.5 == 0.09 && len > 0.1 && len < 0.3, "the narrowest width, from the slot's middle to a track's middle line: {tie:?}");
        }
        let mut new = added.clone();
        new.extend(ties.iter().copied());
        assert!(loose_ends(&t, &new, &none).is_empty(), "every end of every added track in the net's copper: {:?}", loose_ends(&t, &new, &none));
        let mut all = t.clone();
        all.extend(new);
        assert!(slots_of(&all, &none).is_empty(), "no slot after the fill, and the ties open none");
        // an end in a pad needs no tie: the two branches of the first test leave their pad side by side
        let t = vec![(0usize, 0.0, 0.0, 0.0, -0.4, 0.25), (0, 0.0, -0.4, -0.5, -0.9, 0.25), (0, 0.4, 0.0, 0.4, -0.25, 0.25), (0, 0.4, -0.25, 0.9, -0.75, 0.25)];
        let pad = |_: usize, x: f64, y: f64| (-0.2..=0.6).contains(&x) && (-0.05..=0.5).contains(&y);
        let (added, ties, _left) = fill(&t, 0, &pad, SAME, 0.09, &|_| true);
        let mut new = added.clone();
        new.extend(ties.iter().copied());
        assert!(!added.is_empty() && ties.len() < 2 * added.len() && loose_ends(&t, &new, &pad).is_empty(), "added {added:?}, ties {ties:?}");
    }

    #[test]
    fn a_filler_whose_end_may_not_be_tied_is_not_drawn() {
        // the filler itself may stand (0.21 mm wide), its ties (the narrowest width) may not: that filler is not drawn -
        // a filler that is an island to the connectivity is worse than a named slot. Where nothing but a track along
        // the gap may stand, nothing is added and the slot is named
        let t = vec![(0usize, 0.0, 0.0, 0.0, -1.0, 0.25), (0, 0.4, 0.0, 0.4, -1.0, 0.25)];
        let (added, ties, left) = fill(&t, 0, &none, SAME, 0.09, &|s| s.5 > 0.1 && (s.1 - s.3).abs() < 1e-6);
        assert!(added.is_empty() && ties.is_empty() && left.len() == 1, "added {added:?}, ties {ties:?}, left {left:?}");
        // where any wide track may stand, the parts (in_parts) fill the gap without a tie: a short filler across either
        // end of the gap, its ends in the two tracks, and one along the middle that ends in those two
        let (added, ties, left) = fill(&t, 0, &none, SAME, 0.09, &|s| s.5 > 0.1);
        assert!(added.len() == 3 && ties.is_empty() && left.is_empty(), "added {added:?}, ties {ties:?}, left {left:?}");
        assert!(loose_ends(&t, &added, &none).is_empty(), "every end in the net's copper: {:?}", loose_ends(&t, &added, &none));
        let mut all = t.clone();
        all.extend(added);
        assert!(slots_of(&all, &none).is_empty(), "no slot after the fill");
    }

    #[test]
    fn a_long_slot_is_found_whole_when_the_window_of_a_wedge_beside_it_reaches_into_it() {
        // board G, 2026-12-09, GND on B.Cu: the stitches of two neighbouring pads run side by side for 2.8 mm,
        // 0.15 mm apart; a short wedge at the slot's left end (the vertical track beside the lower stitch's start)
        // has a window of its own, which grows into the slot and holds its first 0.25 mm cut off at the window's edge
        let t: Vec<Seg> = [(125.925, 98.575, 125.925, 99.225, 0.2), (120.775, 98.6, 120.775, 101.2, 0.2), (120.775, 101.2, 120.975, 101.4, 0.2),
                           (120.975, 101.4, 120.975, 103.45, 0.2), (121.075, 99.575, 121.55, 100.05, 0.2), (121.55, 100.05, 124.4, 100.05, 0.2),
                           (124.4, 100.05, 124.625, 99.825, 0.2), (121.1, 100.4, 124.375, 100.4, 0.2), (124.375, 100.4, 126.05, 102.075, 0.2),
                           (120.7, 101.5, 120.675, 101.525, 0.1), (120.675, 101.525, 120.05, 102.15, 0.2), (121.1, 103.75, 121.75, 103.1, 0.2),
                           (121.75, 103.1, 124.775, 103.1, 0.2)].iter().map(|&(a, b, c, d, w)| (9usize, a, b, c, d, w)).collect();
        // the net's pads there (their rectangles) and its vias
        let pads = [(120.64, 98.2, 121.1, 98.6), (120.64, 99.2, 121.1, 99.6), (120.64, 100.05, 121.1, 100.45), (120.64, 101.1, 121.1, 101.5),
                    (125.275, 97.625, 126.175, 98.575), (125.11, 101.59, 126.56, 102.59), (120.2, 102.49, 120.76, 103.11)];
        let vias = [(124.625, 99.825), (125.1, 99.45), (125.925, 99.225), (126.05, 102.075), (125.55, 102.575), (126.075, 103.44)];
        let solid = |x: f64, y: f64| pads.iter().any(|p| p.0 <= x && x <= p.2 && p.1 <= y && y <= p.3) || vias.iter().any(|v| (x - v.0).hypot(y - v.1) <= 0.15);
        let gaps = layer_gaps(9, &t, &vec![true; t.len()], &solid, SAME, min_long(SAME));
        let got: Vec<(f64, f64, f64, f64)> = gaps.iter().map(|g| (g.slot.c.0, g.slot.c.1, g.slot.long(), g.slot.wide())).collect();
        assert!(gaps.iter().any(|g| (g.slot.c.0 - 122.9).abs() < 0.4 && (g.slot.c.1 - 100.225).abs() < 0.05 && g.slot.long() > 2.5), "the slot between the two stitches: {got:?}");
        let (added, _ties, left) = fill(&t, 0, &|_, x, y| solid(x, y), SAME, 0.09, &|_| true);
        assert!(added.iter().any(|f| (f.2 - 100.225).abs() < 0.05 && (f.4 - 100.225).abs() < 0.05 && (f.3 - f.1).abs() > 2.0) && left.is_empty(), "added {added:?}, left {left:?}");
    }

    #[test]
    fn two_tracks_of_the_board_itself_are_not_the_router_s_to_fill() {
        let t = vec![(0usize, 0.0, 0.0, 0.0, -1.0, 0.25), (0, 0.4, 0.0, 0.4, -1.0, 0.25)];
        let (added, _ties, left) = fill(&t, 2, &none, SAME, 0.09, &|_| true);
        assert!(added.is_empty() && left.is_empty(), "both fixed: added {added:?}, left {left:?}");
        let (added, _ties, left) = fill(&t, 1, &none, SAME, 0.09, &|_| true);
        assert!(added.len() == 1 && left.is_empty(), "one of them new: added {added:?}, left {left:?}");
        // another layer is another matter
        let t = vec![(0usize, 0.0, 0.0, 0.0, -1.0, 0.25), (2, 0.4, 0.0, 0.4, -1.0, 0.25)];
        let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
        assert!(added.is_empty() && left.is_empty());
    }

    /// the gaps the search finds on layer 0 beside the router's tracks (the first \`fixed\` are the board's)
    fn gaps_of(tracks: &[Seg], fixed: usize, solid: &dyn Fn(usize, f64, f64) -> bool) -> Vec<Gap> {
        let (cur, new) = on_layer(tracks, fixed, 0);
        router_gaps(0, &cur, &new, &|x, y| solid(0, x, y), SAME)
    }

    /// vias as the net's solid copper: (x, y, diameter)
    fn vias(v: &'static [(f64, f64, f64)]) -> impl Fn(usize, f64, f64) -> bool {
        move |_, x, y| v.iter().any(|q| (x - q.0).hypot(y - q.1) <= q.2 / 2.0)
    }

    /// fill, then the gaps left on the result - none, and none named
    fn fills_clean(t: &[Seg], fixed: usize, solid: &dyn Fn(usize, f64, f64) -> bool) -> (Vec<Seg>, Vec<Seg>) {
        let (added, ties, left) = fill(t, fixed, solid, SAME, 0.09, &|_| true);
        assert!(!added.is_empty() && left.is_empty(), "added {added:?}, left {left:?}");
        let mut all = t.to_vec();
        all.extend(added.iter().copied());
        all.extend(ties.iter().copied());
        assert!(gaps_of(&all, fixed, solid).is_empty(), "a gap after the fill: {:?}", gaps_of(&all, fixed, solid));
        (added, ties)
    }

    #[test]
    fn two_tracks_that_meet_at_a_shallow_angle_leave_a_wedge() {
        // board G g43b (s43b3 input, seed 1), GND on B.Cu at (127.034, 95.958): a routed 0.2 mm track and a 0.3 mm
        // track of the board touch at 3 degrees and both join a third (the board's vertical one at x 126.755) - a
        // 0.028 mm wedge the gate found; the search pair by pair took two tracks that touch for joined
        let t = vec![(0usize, 126.755, 95.785, 125.78, 95.985, 0.3), (0, 126.755, 95.785, 126.755, 96.235, 0.3), (0, 128.66, 95.885, 126.755, 95.785, 0.3),
                     (0, 125.6, 96.075, 127.525, 96.075, 0.2)];
        let v = vias(&[(126.755, 95.785, 0.3), (126.755, 96.235, 0.3), (127.525, 96.075, 0.3)]);
        let g = gaps_of(&t, 3, &v);
        assert!(g.iter().any(|g| (g.slot.c.0 - 127.1).abs() < 0.3 && (g.slot.c.1 - 95.96).abs() < 0.05 && g.near.contains(&2) && g.near.contains(&3)), "the wedge: {g:?}");
        fills_clean(&t, 3, &v);
        // the board's tracks alone: the board's matter, not the router's
        assert!(gaps_of(&t[..3], 3, &v).is_empty());
    }

    #[test]
    fn short_pieces_round_two_vias_leave_a_gap_no_two_of_them_leave() {
        // g43b, GND on B.Cu at (77.17, 86.197): 0.1 mm necks and 0.2 mm pieces round the vias at (77.325, 86.025) and
        // (77.375, 86.6)
        let t = vec![(0usize, 77.025, 86.25, 77.1, 86.325, 0.1), (0, 76.975, 86.2, 77.025, 86.25, 0.2), (0, 78.2, 86.35, 77.8, 86.35, 0.2),
                     (0, 77.325, 85.8, 77.325, 85.875, 0.1), (0, 77.325, 85.875, 77.325, 86.025, 0.2), (0, 77.1, 86.325, 77.375, 86.6, 0.2),
                     (0, 76.975, 86.1, 76.975, 86.175, 0.1), (0, 77.325, 85.05, 77.325, 85.8, 0.2), (0, 76.975, 86.175, 76.975, 86.2, 0.2)];
        let v = vias(&[(77.325, 86.025, 0.3), (77.8, 86.35, 0.3), (77.7, 86.0, 0.25), (77.375, 86.6, 0.3)]);
        let g = gaps_of(&t, 0, &v);
        assert!(g.iter().any(|g| (g.slot.c.0 - 77.17).abs() < 0.25 && (g.slot.c.1 - 86.2).abs() < 0.25), "the gap: {g:?}");
        fills_clean(&t, 0, &v);
    }

    #[test]
    fn the_fillers_own_gaps_are_looked_for_again() {
        // g43b, GND on F.Cu at (75.436, 105.035): the fill drew two fillers (0.222, 0.258 mm) and three 0.09 mm ties
        // there and did not look again - the gate found a gap between them and the tracks beside them
        let routed = vec![(0usize, 76.25, 105.025, 75.7, 105.025, 0.2), (0, 75.45, 104.725, 75.175, 105.0, 0.2), (0, 75.275, 105.4, 75.25, 105.375, 0.2),
                          (0, 75.25, 105.375, 74.85, 105.375, 0.2), (0, 75.45, 103.45, 75.45, 104.725, 0.2), (0, 76.75, 105.4, 75.275, 105.4, 0.2)];
        let old = [(0usize, 75.038, 105.264, 75.236, 105.198, 0.222), (0, 75.561, 105.255, 76.121, 105.196, 0.258),
                   (0, 75.561, 105.255, 75.561, 105.4, 0.09), (0, 75.038, 105.264, 75.038, 105.375, 0.09), (0, 75.236, 105.198, 75.236, 105.375, 0.09)];
        let v = vias(&[(75.175, 105.0, 0.3), (74.85, 105.375, 0.3), (75.7, 105.025, 0.3), (75.125, 105.75, 0.3)]);
        let mut was = routed.clone();
        was.extend(old);
        let g = gaps_of(&was, 0, &v);
        assert!(g.iter().any(|g| (g.slot.c.0 - 75.436).abs() < 0.3 && (g.slot.c.1 - 105.035).abs() < 0.3), "the gap beside the old fillers: {g:?}");
        fills_clean(&routed, 0, &v);
        fills_clean(&was, 0, &v);
    }

    #[test]
    fn octilinear_junctions_of_wide_tracks_are_no_gap() {
        // a 45 degree fork's wedge is 0.28 mm long at 0.25 whatever the tracks' width: under the gate's 0.30
        for w in [0.1, 0.2, 0.3] {
            let t = vec![(0usize, 0.0, 0.0, 3.0, 0.0, w), (0, 1.0, 0.0, 2.0, 1.0, w),       // a 45 degree fork off a run
                         (0, 0.0, 3.0, 1.0, 3.0, w), (0, 1.0, 3.0, 1.7, 3.7, w), (0, 1.7, 3.7, 3.0, 3.7, w)];  // two 45 degree bends
            let (added, _ties, left) = fill(&t, 0, &none, SAME, 0.09, &|_| true);
            assert!(added.is_empty() && left.is_empty(), "width {w}: added {added:?}, left {left:?}");
        }
    }

    #[test]
    fn a_gap_with_a_bend_is_filled_in_parts() {
        // board G f43d_pf_s2 (2026-12-09) and the three routes before it, GND on B.Cu at (105.76, 75.63): the
        // stitches of C239.2 and C262.2 run side by side 0.1 mm apart for 0.9 mm and turn 45 degrees one after the
        // other to their vias - one gap with a bend, "1.299 x 0.364 mm". The one filler of that rectangle (0.42 mm
        // wide) comes within a via of the 12 V rail beside the bend: the gap was named and left, and the gate failed
        let t = vec![(0usize, 106.5, 75.525, 105.85, 75.525, 0.2), (0, 105.85, 75.525, 105.75, 75.525, 0.1), (0, 105.75, 75.525, 105.625, 75.525, 0.2),
                     (0, 105.625, 75.525, 105.525, 75.425, 0.2), (0, 105.525, 75.425, 105.475, 75.375, 0.1), (0, 105.475, 75.375, 105.125, 75.025, 0.2),
                     (0, 107.5, 75.825, 105.375, 75.825, 0.2), (0, 105.375, 75.825, 105.15, 75.6, 0.2)];
        // the net's two vias and the two capacitor pads
        let solid = |_: usize, x: f64, y: f64| (x - 105.125).hypot(y - 75.025) <= 0.15 || (x - 105.15).hypot(y - 75.6) <= 0.15
            || ((106.5..=106.9).contains(&x) && (75.45..=75.91).contains(&y)) || ((107.5..=107.9).contains(&x) && (75.55..=76.01).contains(&y));
        // the other net's copper there: its via (0.3 / 0.15 mm; clearance 0.09, hole clearance 0.2) and the track to it
        let ok = |f: &Seg| -> bool {
            let k = ((f.3 - f.1).hypot(f.4 - f.2) / 0.01).ceil() as usize + 1;
            (0..=k).all(|i| {
                let q = i as f64 / k as f64;
                let (x, y) = (f.1 + (f.3 - f.1) * q, f.2 + (f.4 - f.2) * q);
                (x - 105.8).hypot(y - 75.15) >= f.5 / 2.0 + 0.275 && seg_dist(x, y, 106.38, 74.7, 105.8, 75.15) >= f.5 / 2.0 + 0.1 + 0.09
            })
        };
        let g = gaps_of(&t, 0, &solid);
        let slots: Vec<&Slot> = g.iter().map(|g| &g.slot).collect();
        assert!(g.len() == 1 && g[0].slot.long() > 1.2 && g[0].slot.wide() > 0.3, "the case - one gap with a bend: {slots:?}");
        let near: Vec<Seg> = g[0].near.iter().map(|&k| t[k]).collect();
        assert!(filler_for(&g[0].slot, &near, &t, &|x, y| solid(0, x, y), 0.09, &ok).is_none(), "the case: its one filler may not stand");
        let (added, ties, left) = fill(&t, 0, &solid, SAME, 0.09, &ok);
        assert!(added.len() >= 2 && left.is_empty(), "added {added:?}, left {left:?}");
        assert!(added.iter().all(|f| f.5 < 0.36), "a part's filler is as wide as its part, not as the bent gap's rectangle: {added:?}");
        let mut new = added.clone();
        new.extend(ties.iter().copied());
        assert!(new.iter().all(|f| ok(f)), "every filler and tie keeps the other net's clearance: {new:?}");
        assert!(loose_ends(&t, &new, &solid).is_empty(), "every end in the net's copper: {:?}", loose_ends(&t, &new, &solid));
        let mut all = t.clone();
        all.extend(new);
        let after = gaps_of(&all, 0, &solid);
        assert!(after.is_empty(), "a gap after the fill: {:?}", after.iter().map(|g| &g.slot).collect::<Vec<_>>());
    }

    /// a pad (its outline) and vias (x, y, diameter) as the net's solid copper
    fn pad_and_vias(poly: &'static [(f64, f64)], v: &'static [(f64, f64, f64)]) -> impl Fn(usize, f64, f64) -> bool {
        move |_, x, y| {
            let mut inside = false;
            let mut j = poly.len() - 1;
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[j]);
                if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 {
                    inside = !inside;
                }
                j = i;
            }
            inside || v.iter().any(|q| (x - q.0).hypot(y - q.1) <= q.2 / 2.0)
        }
    }

    #[test]
    fn the_wedge_beside_a_pad_is_as_long_as_the_gate_measures_it() {
        // board G rs44i b2, 2V5 on B.Cu: a 0.3 mm track leaves the corner of C410.1 at 45 degrees to a via, a
        // second one ends on the pad 0.3 mm beside it. The wedge between them has three corners: every rectangle along
        // one of its sides has the same area. The gate took the one 0.305 mm long, the fill's own smallest rectangle
        // was the one 0.282 long - the fill passed it and the gate found it
        const PAD: &[(f64, f64)] = &[(95.2246, 138.7081), (95.2709, 138.7391), (95.3019, 138.7854), (95.31, 138.8262), (95.31, 139.1338), (95.3019, 139.1746),
            (95.2709, 139.2209), (95.2246, 139.2519), (95.1838, 139.26), (94.8162, 139.26), (94.7754, 139.2519), (94.7291, 139.2209), (94.6981, 139.1746),
            (94.69, 139.1338), (94.69, 138.8262), (94.6981, 138.7854), (94.7291, 138.7391), (94.7754, 138.7081), (94.8162, 138.7), (95.1838, 138.7)];
        let t = vec![(0usize, 95.275, 138.75, 95.525, 138.5, 0.3), (0, 98.05, 139.05, 95.3, 139.05, 0.3)];
        let s = pad_and_vias(PAD, &[(95.525, 138.5, 0.3)]);
        let g = gaps_of(&t, 0, &s);
        assert!(g.len() == 1 && (g[0].slot.c.0 - 95.47).abs() < 0.05 && (g[0].slot.c.1 - 138.83).abs() < 0.05, "the wedge: {g:?}");
        // on the 5 um lattice alone it is 0.283 (its two thin ends are lost): under the length
        let l = gate_long(&hull(&g[0].cells), FINE);
        assert!(l + FINE < min_long(SAME) && l + FINE + TIPS >= min_long(SAME), "its length on the 5 um lattice {l}");
        fills_clean(&t, 0, &s);
    }
}
