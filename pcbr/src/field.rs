//! Grid, exact distance fields of the fixed copper, own-net islands.
//!
//! For every routing-layer cell the field keeps the nearest copper's label (net index), the distance to it (d1) and
//! the distance to the nearest copper of any *other* label (d2), both from the cell centre to the exact copper outline
//! (capsules for tracks, disks for vias, polygons for pads / zone fills), capped at `dmax`. A net may put a track
//! centre on a cell when the nearest foreign copper is at least its keep-out radius away: `lab == me ? d2 : d1`.

use crate::geom::seg_seg_dist;
use crate::model::{Model, Poly, Pt, Spec};
use rayon::prelude::*;
use std::collections::HashMap;

pub const HARD: u16 = 0xFFFF; // board edge / outside / keep-out: foreign to every net
pub const NONE: u16 = 0xFFFE; // no copper within dmax
pub const NONET: u16 = 0xFFFD; // copper without a net (unconnected pads): foreign to every net
pub const DQ: f64 = 64.0; // distance units per cell

#[derive(Clone, Copy)]
pub struct Grid {
    pub w: usize,
    pub h: usize,
    pub res: f64,
    pub x0: f64,
    pub y0: f64,
}

impl Grid {
    #[inline]
    pub fn n(&self) -> usize {
        self.w * self.h
    }
    #[inline]
    pub fn xy(&self, i: usize) -> (f64, f64) {
        (self.x0 + (i % self.w) as f64 * self.res, self.y0 + (i / self.w) as f64 * self.res)
    }
    #[inline]
    pub fn mm(&self, x: i32, y: i32) -> (f64, f64) {
        (self.x0 + x as f64 * self.res, self.y0 + y as f64 * self.res)
    }
    /// inclusive cell range covering [a - r, b + r] on the x axis
    pub fn span_x(&self, a: f64, b: f64, r: f64) -> (usize, usize) {
        let lo = (((a.min(b) - r - self.x0) / self.res).floor().max(0.0)) as usize;
        let hi = (((a.max(b) + r - self.x0) / self.res).ceil().max(0.0) as usize).min(self.w - 1);
        (lo.min(self.w - 1), hi)
    }
    /// tiles per grid row (8 x 8 cell tiles)
    #[inline]
    pub fn tw(&self) -> usize {
        (self.w + 7) >> 3
    }
    /// cells of the tiled layout: the grid padded to whole tiles
    #[inline]
    pub fn tn(&self) -> usize {
        self.tw() * ((self.h + 7) >> 3) * 64
    }
    /// a cell's place in the tiled layout of the per-cell arrays (Fields, State): 8 x 8 cell tiles, tile after tile -
    /// the search's neighbours above and below are near in memory (same cache lines and pages more often than with
    /// rows of the whole board width); per-layer arrays keep a cell's layers side by side at t * nl + l
    #[inline]
    pub fn t(&self, x: usize, y: usize) -> usize {
        (((y >> 3) * self.tw() + (x >> 3)) << 6) | ((y & 7) << 3) | (x & 7)
    }
    pub fn span_y(&self, a: f64, b: f64, r: f64) -> (usize, usize) {
        let lo = (((a.min(b) - r - self.y0) / self.res).floor().max(0.0)) as usize;
        let hi = (((a.max(b) + r - self.y0) / self.res).ceil().max(0.0) as usize).min(self.h - 1);
        (lo.min(self.h - 1), hi)
    }
}

/// the least overlap (mm) that joins two items of one net: a touch at a point, or a gap too small for the raster to
/// see, is no joint - KiCad counts copper as connected where it overlaps
pub const TOUCH_MIN: f64 = 0.001;

/// is the point inside the fractured polygon set (even-odd)?
fn in_polys(polys: &[Poly], x: f64, y: f64) -> bool {
    let mut inside = false;
    for p in polys {
        let m = p.len();
        for k in 0..m {
            let (a, b) = (p[k], p[(k + 1) % m]);
            if (a[1] <= y) != (b[1] <= y) && a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]) > x {
                inside = !inside;
            }
        }
    }
    inside
}

/// distance from the segment a0-a1 (or a point) to the polygon set's copper: 0 with an end in it or across an edge
fn seg_polys_dist(polys: &[Poly], a0: Pt, a1: Pt) -> f64 {
    if in_polys(polys, a0[0], a0[1]) || in_polys(polys, a1[0], a1[1]) {
        return 0.0;
    }
    let mut d = f64::INFINITY;
    for p in polys {
        let m = p.len();
        for k in 0..m {
            d = d.min(seg_seg_dist(a0, a1, p[k], p[(k + 1) % m]));
        }
    }
    d
}

/// distance between the copper of two polygon sets: 0 where they overlap or touch
fn polys_dist(p: &[Poly], q: &[Poly]) -> f64 {
    if p.iter().flatten().any(|v| in_polys(q, v[0], v[1])) || q.iter().flatten().any(|v| in_polys(p, v[0], v[1])) {
        return 0.0;
    }
    let mut d = f64::INFINITY;
    for a in p {
        for i in 0..a.len() {
            for b in q {
                for j in 0..b.len() {
                    d = d.min(seg_seg_dist(a[i], a[(i + 1) % a.len()], b[j], b[(j + 1) % b.len()]));
                }
            }
        }
    }
    d
}

/// Do two items of one net touch, by their exact outlines? A track, a via land or a drill against a track, a via land,
/// a drill or a pad outline: their copper overlaps by TOUCH_MIN at least; two pad outlines: they overlap or touch.
/// None where only the raster can say (raster copper: a predicted fill).
/// The raster alone (cells grown by half a cell) took a gap of up to a cell for a touch: board G rs44i b2, a
/// 0.6 mm track end 0.0007 mm from a via land of its own net - "every pour and plane piece joined", KiCad: unconnected.
pub fn touch_exact(a: &Shape, b: &Shape) -> Option<bool> {
    fn axis(s: &Shape) -> Option<(Pt, Pt, f64)> {
        match s {
            Shape::Seg { a, b, hw } => Some((*a, *b, *hw)),
            Shape::Disk { c, r } => Some((*c, *c, *r)),
            _ => None,
        }
    }
    match (axis(a), axis(b), a, b) {
        (Some((a0, a1, ra)), Some((b0, b1, rb)), _, _) => Some(seg_seg_dist(a0, a1, b0, b1) <= ra + rb - TOUCH_MIN),
        (Some((a0, a1, ra)), None, _, Shape::Poly { polys }) | (None, Some((a0, a1, ra)), Shape::Poly { polys }, _) => {
            Some(seg_polys_dist(polys, a0, a1) <= ra - TOUCH_MIN)
        }
        (None, None, Shape::Poly { polys: p }, Shape::Poly { polys: q }) => Some(polys_dist(p, q) <= 1e-9),
        _ => None,
    }
}

fn uf_find(p: &mut [usize], mut a: usize) -> usize {
    while p[a] != a {
        p[a] = p[p[a]];
        a = p[a];
    }
    a
}

/// islands() / islands_routing(): the items that reached a cell after its first one, and the pairs judged so far
#[derive(Default)]
struct Meets {
    more: HashMap<u64, Vec<u32>>,
    seen: HashMap<(u32, u32), bool>,
}

impl Meets {
    /// `item` reaches the cell `key` that `first` reached before it: `item` is joined to every earlier item at the
    /// cell that it touches - by touch_exact where both are exact shapes (`sh`: the item's shape, and whether it is a
    /// pad, track, via or drill, not a zone fill), else by the shared cell. Every earlier item is asked, not only the
    /// first: two that touch may share none but cells a third one reached before them
    fn at<'a>(&mut self, key: u64, first: usize, item: usize, parent: &mut [usize], sh: &dyn Fn(usize) -> (&'a Shape, bool)) {
        if first == item {
            return;
        }
        let n = self.more.get(&key).map_or(0, |v| v.len());
        let mut known = false;
        for k in 0..=n {
            let e = if k == 0 { first } else { self.more[&key][k - 1] as usize };
            if e == item {
                known = true;
                continue;
            }
            let pair = (e.min(item) as u32, e.max(item) as u32);
            let t = match self.seen.get(&pair) {
                Some(&t) => t,
                None => {
                    let ((sa, ea), (sb, eb)) = (sh(e), sh(item));
                    let t = if ea && eb { touch_exact(sa, sb).unwrap_or(true) } else { true };
                    self.seen.insert(pair, t);
                    t
                }
            };
            if t {
                let (a, b) = (uf_find(parent, e), uf_find(parent, item));
                if a != b {
                    parent[a] = b;
                }
            }
        }
        // a zone fill is not kept at a cell another item holds: it meets what comes later on the cells it holds itself
        if !known && sh(item).1 {
            self.more.entry(key).or_default().push(item as u32);
        }
    }
}

/// one layer's field
#[derive(Clone)]
pub struct LayerField {
    pub lab: Vec<u16>,
    pub d1: Vec<u16>,
    pub d2: Vec<u16>,
}

impl LayerField {
    pub fn new(n: usize, dmax: u16) -> LayerField {
        LayerField { lab: vec![NONE; n], d1: vec![dmax; n], d2: vec![dmax; n] }
    }
    #[inline]
    fn update(&mut self, c: usize, lab: u16, d: u16) {
        let l1 = self.lab[c];
        if l1 == lab {
            if d < self.d1[c] {
                self.d1[c] = d;
            }
        } else if d < self.d1[c] {
            // the old nearest becomes the nearest other label (every other label was farther than it)
            self.d2[c] = if l1 == NONE { self.d2[c] } else { self.d1[c] };
            self.d1[c] = d;
            self.lab[c] = lab;
        } else if d < self.d2[c] {
            self.d2[c] = d;
        }
    }
    /// distance (units) from the cell to the nearest copper not of `me`
    #[inline]
    pub fn foreign(&self, c: usize, me: u16) -> u16 {
        if self.lab[c] == me { self.d2[c] } else { self.d1[c] }
    }
}

/// a copper item on one layer
#[derive(Clone)]
pub enum Shape {
    Seg { a: Pt, b: Pt, hw: f64 },
    Disk { c: Pt, r: f64 },
    Poly { polys: Vec<Poly> }, // fractured outlines (even-odd)
    /// raster copper: the grid cells whose centre lies in it (a predicted zone fill, fill.rs), sorted; its bbox (mm)
    Cells { cells: std::sync::Arc<Vec<u32>>, bb: (f64, f64, f64, f64) },
}

impl Shape {
    /// raster copper from a sorted cell list
    pub fn cells(g: &Grid, cells: Vec<u32>) -> Shape {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for &c in &cells {
            let (x, y) = (c as usize % g.w, c as usize / g.w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let h = g.res / 2.0;
        let bb = if cells.is_empty() { (0.0, 0.0, 0.0, 0.0) } else {
            let (a, b) = g.mm(x0 as i32, y0 as i32);
            let (c, d) = g.mm(x1 as i32, y1 as i32);
            (a - h, b - h, c + h, d + h)
        };
        Shape::Cells { cells: std::sync::Arc::new(cells), bb }
    }
}

impl Shape {
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        match self {
            Shape::Seg { a, b, hw } => (a[0].min(b[0]) - hw, a[1].min(b[1]) - hw, a[0].max(b[0]) + hw, a[1].max(b[1]) + hw),
            Shape::Disk { c, r } => (c[0] - r, c[1] - r, c[0] + r, c[1] + r),
            Shape::Cells { bb, .. } => *bb,
            Shape::Poly { polys } => {
                let mut bb = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for p in polys {
                    for q in p {
                        bb = (bb.0.min(q[0]), bb.1.min(q[1]), bb.2.max(q[0]), bb.3.max(q[1]));
                    }
                }
                bb
            }
        }
    }
}

/// cells whose centre lies inside a fractured polygon set (even-odd), grown by `grow` mm (only via a distance test).
/// The grown rim is found edge by edge inside each edge's own box: testing every cell of the set's box against every
/// edge took half an hour for one pour with a long outline (a supply net's fill reaching over the board).
pub fn poly_cells(g: &Grid, polys: &[Poly], grow: f64, out: &mut Vec<usize>) {
    let mut bb = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut n_edges = 0usize;
    for p in polys {
        n_edges += p.len();
        for q in p {
            bb = (bb.0.min(q[0]), bb.1.min(q[1]), bb.2.max(q[0]), bb.3.max(q[1]));
        }
    }
    let (x0, y0, x1, y1) = bb;
    if !x0.is_finite() {
        return;
    }
    let (ix0, ix1) = g.span_x(x0, x1, grow);
    let (iy0, iy1) = g.span_y(y0, y1, grow);
    let bw = ix1 - ix0 + 1;
    let mut near: Vec<u64> = Vec::new();
    if grow > 0.0 {
        let grow2 = grow * grow;
        near = vec![0u64; (bw * (iy1 - iy0 + 1)).div_ceil(64)];
        for p in polys {
            let m = p.len();
            for k in 0..m {
                let (a, b) = (p[k], p[(k + 1) % m]);
                let (ex0, ex1) = g.span_x(a[0], b[0], grow);
                let (ey0, ey1) = g.span_y(a[1], b[1], grow);
                let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
                let l2 = abx * abx + aby * aby;
                let inv_l2 = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
                for iy in ey0.max(iy0)..=ey1.min(iy1) {
                    let y = g.y0 + iy as f64 * g.res;
                    let pay = y - a[1];
                    let row_i = (iy - iy0) * bw;
                    for ix in ex0.max(ix0)..=ex1.min(ix1) {
                        let x = g.x0 + ix as f64 * g.res;
                        let pax = x - a[0];
                        let t = if l2 > 0.0 { ((pax * abx + pay * aby) * inv_l2).clamp(0.0, 1.0) } else { 0.0 };
                        let (qx, qy) = (t * abx - pax, t * aby - pay);
                        if qx * qx + qy * qy <= grow2 {
                            let i = row_i + (ix - ix0);
                            near[i >> 6] |= 1 << (i & 63);
                        }
                    }
                }
            }
        }
    }
    // Active edge list sorted by ymin: O(total edge height) instead of O(edges * rows)
    struct Edge {
        ymin: f64,
        ymax: f64,
        ax: f64,
        ay: f64,
        dx: f64,
        dy: f64,
    }
    let mut edges: Vec<Edge> = Vec::with_capacity(n_edges);
    for p in polys {
        let m = p.len();
        for k in 0..m {
            let (a, b) = (p[k], p[(k + 1) % m]);
            if a[1] != b[1] {
                edges.push(Edge {
                    ymin: a[1].min(b[1]),
                    ymax: a[1].max(b[1]),
                    ax: a[0],
                    ay: a[1],
                    dx: b[0] - a[0],
                    dy: b[1] - a[1],
                });
            }
        }
    }
    edges.sort_unstable_by(|a, b| a.ymin.total_cmp(&b.ymin));
    let mut active: Vec<usize> = Vec::new();
    let mut next_edge = 0usize;
    let mut xs: Vec<f64> = Vec::new();
    let inv_res = 1.0 / g.res;
    for iy in iy0..=iy1 {
        let y = g.y0 + iy as f64 * g.res;
        while next_edge < edges.len() && edges[next_edge].ymin <= y {
            if y < edges[next_edge].ymax {
                active.push(next_edge);
            }
            next_edge += 1;
        }
        xs.clear();
        let mut wi = 0usize;
        for ri in 0..active.len() {
            let ei = active[ri];
            let e = &edges[ei];
            if y < e.ymax {
                xs.push(e.ax + (y - e.ay) * e.dx / e.dy);
                active[wi] = ei;
                wi += 1;
            }
        }
        active.truncate(wi);
        xs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
        let row = iy * g.w;
        if grow <= 0.0 {
            let n_xs = xs.len();
            let mut k = 0usize;
            while k + 1 < n_xs {
                let (a, b) = (xs[k], xs[k + 1]);
                k += 2;
                if b <= a {
                    continue;
                }
                let mut ix = ((a - g.x0) * inv_res).floor() as isize;
                if ix < ix0 as isize {
                    ix = ix0 as isize;
                }
                while (ix as usize) <= ix1 && g.x0 + ix as f64 * g.res <= a {
                    ix += 1;
                }
                let mut jx = ((b - g.x0) * inv_res).ceil() as isize;
                if jx > ix1 as isize {
                    jx = ix1 as isize;
                }
                while jx >= ix && g.x0 + jx as f64 * g.res > b {
                    jx -= 1;
                }
                if ix <= jx {
                    for x_i in ix as usize..=jx as usize {
                        out.push(row + x_i);
                    }
                }
            }
            if n_xs & 1 == 1 {
                let a = xs[n_xs - 1];
                let mut ix = ((a - g.x0) * inv_res).floor() as isize;
                if ix < ix0 as isize {
                    ix = ix0 as isize;
                }
                while (ix as usize) <= ix1 && g.x0 + ix as f64 * g.res <= a {
                    ix += 1;
                }
                for x_i in ix as usize..=ix1 {
                    out.push(row + x_i);
                }
            }
        } else {
            let mut ci = 0usize;
            let row_i = (iy - iy0) * bw;
            for ix in ix0..=ix1 {
                let x = g.x0 + ix as f64 * g.res;
                while ci < xs.len() && xs[ci] < x {
                    ci += 1;
                }
                let inside = (ci & 1) == 1;
                let ok = inside || {
                    let i = row_i + (ix - ix0);
                    (near[i >> 6] >> (i & 63)) & 1 == 1
                };
                if ok {
                    out.push(row + ix);
                }
            }
        }
    }
}

/// cells whose centre lies inside the shape (+ grow)
pub fn shape_cells(g: &Grid, s: &Shape, grow: f64, out: &mut Vec<usize>) {
    match s {
        Shape::Seg { a, b, hw } => {
            let r = hw + grow;
            let r2 = r * r;
            let (ix0, ix1) = g.span_x(a[0], b[0], r);
            let (iy0, iy1) = g.span_y(a[1], b[1], r);
            let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
            let l2 = abx * abx + aby * aby;
            let inv_l2 = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
            for iy in iy0..=iy1 {
                let y = g.y0 + iy as f64 * g.res;
                let pay = y - a[1];
                let row = iy * g.w;
                for ix in ix0..=ix1 {
                    let x = g.x0 + ix as f64 * g.res;
                    let pax = x - a[0];
                    let t = if l2 > 0.0 { ((pax * abx + pay * aby) * inv_l2).clamp(0.0, 1.0) } else { 0.0 };
                    let (qx, qy) = (t * abx - pax, t * aby - pay);
                    if qx * qx + qy * qy <= r2 {
                        out.push(row + ix);
                    }
                }
            }
        }
        Shape::Disk { c, r } => {
            let r = r + grow;
            let r2 = r * r;
            let (ix0, ix1) = g.span_x(c[0], c[0], r);
            let (iy0, iy1) = g.span_y(c[1], c[1], r);
            for iy in iy0..=iy1 {
                let dy = g.y0 + iy as f64 * g.res - c[1];
                let dy2 = dy * dy;
                if dy2 > r2 {
                    continue;
                }
                let row = iy * g.w;
                for ix in ix0..=ix1 {
                    let dx = g.x0 + ix as f64 * g.res - c[0];
                    if dx * dx + dy2 <= r2 {
                        out.push(row + ix);
                    }
                }
            }
        }
        Shape::Poly { polys } => poly_cells(g, polys, grow, out),
        Shape::Cells { cells, .. } => {
            let k = (grow / g.res).floor() as i32;
            if k <= 0 {
                out.extend(cells.iter().map(|&c| c as usize));
            } else {
                for &c in cells.iter() {
                    let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                    for dy in -k..=k {
                        for dx in -k..=k {
                            let (xx, yy) = (x + dx, y + dy);
                            if xx >= 0 && yy >= 0 && (xx as usize) < g.w && (yy as usize) < g.h && dx * dx + dy * dy <= k * k {
                                out.push(yy as usize * g.w + xx as usize);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// stamp one shape's distance into a layer field (offset: mm subtracted from the distance, e.g. extra edge clearance)
pub fn stamp(g: &Grid, f: &mut LayerField, s: &Shape, lab: u16, dmax: f64, offset: f64) {
    let scale = DQ / g.res;
    match s {
        Shape::Seg { a, b, hw } => {
            let rmax = hw + dmax + offset;
            let rmax2 = rmax * rmax;
            let r0 = (hw + offset).max(0.0);
            let r02 = r0 * r0;
            let (ix0, ix1) = g.span_x(a[0], b[0], rmax);
            let (iy0, iy1) = g.span_y(a[1], b[1], rmax);
            let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
            let l2 = abx * abx + aby * aby;
            let inv_l2 = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
            let len = l2.sqrt();
            let seg_xlo = a[0].min(b[0]) - rmax;
            let seg_xhi = a[0].max(b[0]) + rmax;
            for iy in iy0..=iy1 {
                let y = g.y0 + iy as f64 * g.res;
                let pay = y - a[1];
                let pby = y - b[1];
                // Tight conservative horizontal chord of the capsule at height `y`
                let (mut xlo, mut xhi) = (f64::INFINITY, f64::NEG_INFINITY);
                if pay * pay < rmax2 {
                    let hx = (rmax2 - pay * pay).sqrt();
                    xlo = xlo.min(a[0] - hx);
                    xhi = xhi.max(a[0] + hx);
                }
                if pby * pby < rmax2 {
                    let hx = (rmax2 - pby * pby).sqrt();
                    xlo = xlo.min(b[0] - hx);
                    xhi = xhi.max(b[0] + hx);
                }
                if aby.abs() > 1e-9 {
                    let xc = a[0] + pay * (abx / aby);
                    let hstrip = rmax * len / aby.abs();
                    let slo = (xc - hstrip).max(seg_xlo);
                    let shi = (xc + hstrip).min(seg_xhi);
                    if slo <= shi {
                        xlo = xlo.min(slo);
                        xhi = xhi.max(shi);
                    }
                }
                if xlo > xhi {
                    continue;
                }
                let lx0_i = (((xlo - g.x0) / g.res).floor() as isize - 1).max(ix0 as isize);
                let lx1_i = (((xhi - g.x0) / g.res).ceil() as isize + 1).min(ix1 as isize);
                if lx0_i > lx1_i {
                    continue;
                }
                let (lx0, lx1) = (lx0_i as usize, lx1_i as usize);
                let row = iy * g.w;
                crate::simd::stamp_seg_row(
                    &mut f.lab, &mut f.d1, &mut f.d2, row, lx0, lx1,
                    g.x0, a[0], pay, g.res, abx, aby, inv_l2,
                    *hw, offset, scale, rmax2, r02, lab,
                );
            }
        }
        Shape::Disk { c, r } => {
            let rmax = r + dmax + offset;
            let rmax2 = rmax * rmax;
            let r0 = (r + offset).max(0.0);
            let r02 = r0 * r0;
            let (ix0, ix1) = g.span_x(c[0], c[0], rmax);
            let (iy0, iy1) = g.span_y(c[1], c[1], rmax);
            for iy in iy0..=iy1 {
                let dy = g.y0 + iy as f64 * g.res - c[1];
                let dy2 = dy * dy;
                if dy2 >= rmax2 {
                    continue;
                }
                let hx = (rmax2 - dy2).sqrt();
                let lx0_i = (((c[0] - hx - g.x0) / g.res).floor() as isize - 1).max(ix0 as isize);
                let lx1_i = (((c[0] + hx - g.x0) / g.res).ceil() as isize + 1).min(ix1 as isize);
                if lx0_i > lx1_i {
                    continue;
                }
                let (lx0, lx1) = (lx0_i as usize, lx1_i as usize);
                let row = iy * g.w;
                crate::simd::stamp_disk_row(
                    &mut f.lab, &mut f.d1, &mut f.d2, row, lx0, lx1,
                    g.x0, c[0], dy2, g.res, *r, offset, scale, rmax2, r02, lab,
                );
            }
        }
        Shape::Cells { cells, .. } => {
            if cells.is_empty() {
                return;
            }
            // inside: distance 0; the rim's cells as disks of half a cell (raster copper is that exact)
            let mut bits = vec![0u64; g.n().div_ceil(64)];
            for &c in cells.iter() {
                let cu = c as usize;
                bits[cu >> 6] |= 1u64 << (cu & 63);
                f.update(cu, lab, 0);
            }
            let r = g.res * 0.5;
            let rmax = r + dmax + offset;
            let kr = (rmax / g.res).ceil() as i32;
            let side = (2 * kr + 1) as usize;
            let mut lut = vec![u16::MAX; side * side];
            let rmax2 = rmax * rmax;
            for dy in -kr..=kr {
                for dx in -kr..=kr {
                    let (fx, fy) = (dx as f64 * g.res, dy as f64 * g.res);
                    let d2 = fx * fx + fy * fy;
                    if d2 < rmax2 {
                        let d = d2.sqrt() - r;
                        if d < dmax + offset {
                            let u = ((d - offset).max(0.0) * scale).min(65000.0) as u16;
                            lut[(dy + kr) as usize * side + (dx + kr) as usize] = u;
                        }
                    }
                }
            }
            let (gw, gh) = (g.w as i32, g.h as i32);
            let has = |x: i32, y: i32| -> bool {
                x >= 0 && y >= 0 && x < gw && y < gh && {
                    let c = y as usize * g.w + x as usize;
                    (bits[c >> 6] >> (c & 63)) & 1 != 0
                }
            };
            for &c in cells.iter() {
                let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                let rim = !has(x + 1, y) || !has(x - 1, y) || !has(x, y + 1) || !has(x, y - 1);
                if !rim {
                    continue;
                }
                let y0 = (y - kr).max(0);
                let y1 = (y + kr).min(gh - 1);
                let x0 = (x - kr).max(0);
                let x1 = (x + kr).min(gw - 1);
                for yy in y0..=y1 {
                    let lrow = (yy - y + kr) as usize * side;
                    let grow = yy as usize * g.w;
                    for xx in x0..=x1 {
                        let k = grow + xx as usize;
                        if f.lab[k] == lab && f.d1[k] == 0 {
                            continue;
                        }
                        let u = lut[lrow + (xx - x + kr) as usize];
                        if u != u16::MAX {
                            f.update(k, lab, u);
                        }
                    }
                }
            }
        }
        Shape::Poly { polys } => {
            let mut inside = Vec::new();
            poly_cells(g, polys, 0.0, &mut inside);
            for c in inside {
                f.update(c, lab, 0);
            }
            for p in polys {
                let m = p.len();
                for k in 0..m {
                    let (a, b) = (p[k], p[(k + 1) % m]);
                    stamp(g, f, &Shape::Seg { a, b, hw: 0.0 }, lab, dmax, offset);
                }
            }
        }
    }
}

/// every copper item of the model: (copper layer, shape, net name)
#[derive(Clone)]
pub struct Items {
    pub by_layer: Vec<Vec<(Shape, String)>>, // per copper layer: pads, tracks, vias
    /// per copper layer the zone fills: (shape, net, zone index) - the exported ones, or predicted ones (fill.rs)
    pub fills: Vec<Vec<(Shape, String, usize)>>,
    pub holes: Vec<(Pt, f64, String)>,       // drill centre, drill radius, net
}

impl Items {
    /// the same copper with other zone fills: per (zone, layer) a sorted cell list (predicted fills)
    pub fn with_fills(&self, g: &Grid, fills: &[(usize, usize, Vec<u32>)], m: &Model) -> Items {
        let mut out = Items { by_layer: self.by_layer.clone(), fills: vec![Vec::new(); self.fills.len()], holes: self.holes.clone() };
        // one item per piece: a zone's fill on a layer that the routing cut apart is several pieces, and islands() joins
        // everything inside one item (board-d: 18 F.Cu GND pieces counted as one, KiCad: 17 unconnected).
        // Parallelized per fill using a bbox-local scratch buffer (preserving exact deterministic order).
        let split_all: Vec<(usize, usize, Vec<Shape>)> = fills.par_iter().map(|(z, l, cells)| {
            if cells.is_empty() {
                return (*z, *l, Vec::new());
            }
            let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
            for &c in cells {
                let (x, y) = (c as usize % g.w, c as usize / g.w);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
            let mut mark = vec![0u8; bw * bh];
            for &c in cells {
                let (x, y) = (c as usize % g.w, c as usize / g.w);
                mark[(y - y0) * bw + (x - x0)] = 1;
            }
            let mut shapes = Vec::new();
            for &c in cells {
                let (sx, sy) = (c as usize % g.w - x0, c as usize / g.w - y0);
                if mark[sy * bw + sx] != 1 {
                    continue;
                }
                let mut piece = vec![c];
                mark[sy * bw + sx] = 2;
                let mut i = 0;
                while i < piece.len() {
                    let q = piece[i] as usize;
                    i += 1;
                    let (lx, ly) = ((q % g.w - x0) as i64, (q / g.w - y0) as i64);
                    for dy in -1..=1 {
                        let ny = ly + dy;
                        if ny < 0 || ny >= bh as i64 {
                            continue;
                        }
                        let mrow = ny as usize * bw;
                        let grow = (ny as usize + y0) * g.w;
                        for dx in -1..=1 {
                            let nx = lx + dx;
                            if nx < 0 || nx >= bw as i64 {
                                continue;
                            }
                            let mi = mrow + nx as usize;
                            if mark[mi] == 1 {
                                mark[mi] = 2;
                                piece.push((grow + nx as usize + x0) as u32);
                            }
                        }
                    }
                }
                piece.sort_unstable();
                shapes.push(Shape::cells(g, piece));
            }
            (*z, *l, shapes)
        }).collect();
        for (z, l, shapes) in split_all {
            let net = &m.zones[z].net;
            for sh in shapes {
                out.fills[l].push((sh, net.clone(), z));
            }
        }
        out
    }
}

pub fn items(m: &Model) -> Items {
    items_opt(m, true)
}

/// the model's copper as items; `zones` false: without the zone fills (a pad's own copper group)
pub fn items_opt(m: &Model, zones: bool) -> Items {
    let nl = m.layers.len();
    let mut by_layer: Vec<Vec<(Shape, String)>> = vec![Vec::new(); nl];
    let mut fills: Vec<Vec<(Shape, String, usize)>> = vec![Vec::new(); nl];
    let mut holes = Vec::new();
    for p in &m.pads {
        for (ls, polys) in &p.polys {
            for &l in ls {
                by_layer[l].push((Shape::Poly { polys: polys.clone() }, p.net.clone()));
            }
        }
        if let Some(d) = p.drill {
            holes.push((p.pos, d[0].max(d[1]) / 2.0, p.net.clone()));
        }
    }
    for t in &m.tracks {
        by_layer[t.1].push((Shape::Seg { a: [t.2, t.3], b: [t.4, t.5], hw: t.6 / 2.0 }, t.0.clone()));
    }
    for v in &m.vias {
        for l in v.5..=v.6 {
            by_layer[l].push((Shape::Disk { c: [v.1, v.2], r: v.3 / 2.0 }, v.0.clone()));
        }
        holes.push(([v.1, v.2], v.4 / 2.0, v.0.clone()));
    }
    for (zi, z) in m.zones.iter().enumerate() {
        if z.keepout.is_some() || !zones {
            continue;
        }
        // one item per piece (KiCad exports a fill as its fractured pieces, one outline each): islands() joins
        // everything inside one item, so a fill the routing cut apart must stay apart (board-d: 19 F.Cu GND pieces
        // counted as one in the stitch-only passes)
        for (k, polys) in &z.filled {
            let l: usize = k.parse().unwrap();
            for poly in polys {
                fills[l].push((Shape::Poly { polys: vec![poly.clone()] }, z.net.clone(), zi));
            }
        }
    }
    Items { by_layer, fills, holes }
}

/// a cell's fixed-copper distances on one routing layer (LayerField's three values side by side: one memory access)
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Fd {
    pub lab: u16,
    pub d1: u16,
    pub d2: u16,
}

/// Undo log for an incremental local-bbox `Fields::patch_add_segs` update.
pub struct FieldPatch {
    pub saved: Vec<(usize, Fd)>,
    pub bbox: (i32, i32, i32, i32),
}

impl Fd {
    /// distance (units) to the nearest copper not of `me`
    #[inline]
    pub fn foreign(&self, me: u16) -> u16 {
        if self.lab == me { self.d2 } else { self.d1 }
    }
    /// apply one distance update `(lab, d)` in place, matching `LayerField::update` verbatim; returns true if changed
    #[inline]
    pub fn update_in_place(&mut self, lab: u16, d: u16) -> bool {
        let l1 = self.lab;
        if l1 == lab {
            if d < self.d1 {
                self.d1 = d;
                return true;
            }
            false
        } else if d < self.d1 {
            self.d2 = if l1 == NONE { self.d2 } else { self.d1 };
            self.d1 = d;
            self.lab = lab;
            true
        } else if d < self.d2 {
            self.d2 = d;
            true
        } else {
            false
        }
    }
}

/// Tile-per-layer index from tiled cell `t = g.t(x, y)` and layer `l` (`0..nl`):
/// `(((t >> 6) * nl + l) << 6) | (t & 63)`.
/// Keeps all 64 cells of an 8x8 tile on layer `l` contiguous (5x fewer cache lines for planar steps in
/// `Fields::fd`, `State::occ`, and `State::hist`) while keeping all `nl` layers of a tile adjacent on the same page.
#[inline(always)]
pub const fn tile_layer_idx(t: usize, nl: usize, l: usize) -> usize {
    (((t >> 6) * nl + l) << 6) | (t & 63)
}

#[inline(always)]
pub const fn tile_layer_base(t: usize, nl: usize) -> usize {
    (((t >> 6) * nl) << 6) | (t & 63)
}

pub struct Fields {
    /// per cell and routing layer in 8x8 tile-per-layer layout: `tile_layer_idx(Grid::t(x, y), nl, l)`
    pub fd: Vec<Fd>,
    pub nl: usize,
    pub hole: Vec<u16>, // distance (units) to the nearest drill edge, any net (tiled: Grid::t)
    pub dmax: f64,
    /// without via-in-pad (spec `via_in_pad` false): distance (units) to the nearest SMD pad of any net (tiled); a new
    /// via keeps the clearance (`smd_gap` mm) from it. Empty: vias may sit in pads.
    pub smd: Vec<u16>,
    pub smd_gap: f64,
    /// per routing layer: distance (units, tiled) to the nearest keep-out area for tracks that lets vias through (a
    /// KiCad rule area "no tracks" with vias allowed). Empty: the layer has none. Only track steps read it.
    pub keep_tr: Vec<Vec<u16>>,
    /// the kept fills (spec keep_fills): per cell and kept layer (tiled like fd, ng layers side by side) the distances
    /// to those fills alone, for every copper layer that has one - a routing layer or not. Only new vias read it
    /// (off_kept). Empty: nothing is kept. A copper layer that is no routing layer of this run stands here too with
    /// all its pads, tracks and vias (no routing layer's field holds them, and a via passes that layer all the same).
    pub kept: Vec<Fd>,
    pub ng: usize,
    /// the copper layer of each kept layer
    pub kept_cu: Vec<usize>,
    /// those of them that stand here (also) for their tracks: copper layers this run does not route on
    pub kept_tracks: Vec<usize>,
    /// spec keep_fill_edge: per cell and kept layer (as `kept`), for a cell inside a kept fill with an edge value: how
    /// far (units) the cell lies inside the fill beyond that edge width - another net's via may stand there when
    /// its keep-out radius is not more. 0: outside a kept fill, or a fill that lets no via in
    pub kept_in: Vec<u16>,
    /// spec pad_hole_clearance: per cell (tiled) the distances to the plated pads' copper, grown so that a via centre
    /// which keeps its hole reach (as from `hole`) from it has its hole rim that clearance from the copper. Only new
    /// vias read it (off_pth). Empty: the rule is off.
    pub pth: Vec<Fd>,
    /// the net name of each label (empty: a label without copper here) - for the why report's lines
    pub names: Vec<String>,
}

impl Fields {
    /// a via of the net labelled me, keep-out radius r (units), centred on the tiled cell t and passing the copper
    /// layers cu0..=cu1, keeps its clearance from every kept fill of another net
    #[inline]
    pub fn off_kept(&self, t: usize, me: u16, r: u16, cu0: usize, cu1: usize) -> bool {
        self.ng == 0 || (0..self.ng).all(|k| {
            self.kept_cu[k] < cu0 || self.kept_cu[k] > cu1 || self.kept[t * self.ng + k].foreign(me) >= r || self.kept_in[t * self.ng + k] >= r
        })
    }
    /// the same for any net: no kept fill within r (global routing's count of via places)
    #[inline]
    pub fn off_kept_any(&self, t: usize, r: u16) -> bool {
        self.ng == 0 || (0..self.ng).all(|k| self.kept[t * self.ng + k].d1 >= r || self.kept_in[t * self.ng + k] >= r)
    }
    /// a new via of net `me` at tiled cell t, hole reach h (units, as read from `hole`): its hole keeps the plated
    /// pads' clearance (spec pad_hole_clearance) from every plated pad of another net
    #[inline]
    pub fn off_pth(&self, t: usize, me: u16, h: u16) -> bool {
        self.pth.is_empty() || self.pth[t].foreign(me) >= h
    }
    /// the same for any net (global routing's count of via places)
    #[inline]
    pub fn off_pth_any(&self, t: usize, h: u16) -> bool {
        self.pth.is_empty() || self.pth[t].d1 >= h
    }
    /// distance (units) from tiled cell t on routing layer l to the nearest keep-out for tracks alone
    #[inline]
    pub fn keep(&self, l: usize, t: usize) -> u16 {
        let k = &self.keep_tr[l];
        if k.is_empty() { u16::MAX } else { k[t] }
    }
    /// precomputed integer threshold for `off_smd(g, t, r)` (`None` when `self.smd` is empty)
    #[inline]
    pub fn smd_thresh(&self, g: &Grid, r: f64) -> Option<u32> {
        if self.smd.is_empty() {
            return None;
        }
        let v = ((r + self.smd_gap) / g.res * DQ).ceil();
        Some(if v <= 0.0 { 0 } else if v > 65536.0 { 65536 } else { v as u32 })
    }
    /// a via of copper radius `r` (mm) centred on the cell at tiled index t keeps off every SMD pad (or via-in-pad is
    /// allowed)
    #[inline]
    pub fn off_smd(&self, g: &Grid, t: usize, r: f64) -> bool {
        self.smd.is_empty() || self.smd[t] as f64 >= (r + self.smd_gap) / g.res * DQ
    }
    /// the distances at (x, y) on routing layer l
    #[inline]
    pub fn at(&self, g: &Grid, l: usize, x: usize, y: usize) -> Fd {
        self.fd[tile_layer_idx(g.t(x, y), self.nl, l)]
    }
    /// the distances at tiled cell `t = g.t(x, y)` on routing layer `l`
    #[inline(always)]
    pub fn at_t(&self, t: usize, l: usize) -> Fd {
        self.fd[tile_layer_idx(t, self.nl, l)]
    }
    /// Incrementally stamp added track segments `(a, b, hw, lab)` onto routing layer `ri` in place,
    /// returning a `FieldPatch` undo log and the exact inclusive modified fine-cell bbox.
    pub fn patch_add_segs(&mut self, g: &Grid, ri: usize, segs: &[([f64; 2], [f64; 2], f64, u16)], dmax: f64) -> FieldPatch {
        let scale = DQ / g.res;
        let nl = self.nl;
        let mut saved: Vec<(usize, Fd)> = Vec::new();
        let (mut bx0, mut by0, mut bx1, mut by1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &(a, b, hw, lab) in segs {
            let rmax = hw + dmax;
            let rmax2 = rmax * rmax;
            let r0 = hw.max(0.0);
            let r02 = r0 * r0;
            let (ix0, ix1) = g.span_x(a[0], b[0], rmax);
            let (iy0, iy1) = g.span_y(a[1], b[1], rmax);
            let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
            let l2 = abx * abx + aby * aby;
            let inv_l2 = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
            for iy in iy0..=iy1 {
                let y = g.y0 + iy as f64 * g.res;
                let pay = y - a[1];
                for ix in ix0..=ix1 {
                    let idx = tile_layer_idx(g.t(ix, iy), nl, ri);
                    let cur = self.fd[idx];
                    if cur.lab == lab && cur.d1 == 0 {
                        continue;
                    }
                    let x = g.x0 + ix as f64 * g.res;
                    let pax = x - a[0];
                    let t = if l2 > 0.0 { ((pax * abx + pay * aby) * inv_l2).clamp(0.0, 1.0) } else { 0.0 };
                    let (qx, qy) = (t * abx - pax, t * aby - pay);
                    let d2 = qx * qx + qy * qy;
                    if d2 < rmax2 {
                        let u = if d2 <= r02 {
                            0
                        } else {
                            let d = d2.sqrt() - hw;
                            (d.max(0.0) * scale).min(65000.0) as u16
                        };
                        let mut next = cur;
                        if next.update_in_place(lab, u) {
                            saved.push((idx, cur));
                            self.fd[idx] = next;
                            bx0 = bx0.min(ix as i32);
                            by0 = by0.min(iy as i32);
                            bx1 = bx1.max(ix as i32);
                            by1 = by1.max(iy as i32);
                        }
                    }
                }
            }
        }
        FieldPatch { saved, bbox: (bx0, by0, bx1, by1) }
    }

    /// Roll back an incremental `FieldPatch` in exact reverse order (restores `fd` bit-for-bit).
    pub fn undo_patch(&mut self, patch: FieldPatch) {
        for (idx, old) in patch.saved.into_iter().rev() {
            self.fd[idx] = old;
        }
    }

    /// Exact local-bbox recomputation of routing layer `ri` inside inclusive cell box `(bx0..=bx1, by0..=by1)`,
    /// matching full `field::build` bit-for-bit (uses identical global cell coordinates and stamping order).
    #[allow(clippy::too_many_arguments)]
    pub fn patch_layer_bbox(&mut self, g: &Grid, m: &Model, sp: &Spec, it: &Items,
                            label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, ri: usize,
                            bbox: (usize, usize, usize, usize)) {
        let (bx0, by0, bx1, by1) = (bbox.0.min(g.w - 1), bbox.1.min(g.h - 1), bbox.2.min(g.w - 1), bbox.3.min(g.h - 1));
        if bx0 > bx1 || by0 > by1 {
            return;
        }
        let bw = bx1 - bx0 + 1;
        let bh = by1 - by0 + 1;
        let dq = (dmax / g.res * DQ) as u16;
        let mut f = LayerField::new(bw * bh, dq);
        let cl = sp.route_layers[ri];
        let edge_extra = (m.rules.edge_clearance - sp.clearance).max(0.0);
        let ignore: std::collections::HashSet<&str> = sp.ignore_nets.iter().map(|s| s.as_str()).collect();
        let yield_: std::collections::HashSet<&str> = sp.yield_nets.iter().map(|s| s.as_str()).collect();
        let pad_skip: std::collections::HashSet<&str> = sp.pad_clearance_skip.iter().map(|s| s.as_str()).collect();
        let wx0 = g.x0 + bx0 as f64 * g.res;
        let wy0 = g.y0 + by0 as f64 * g.res;
        let wx1 = g.x0 + bx1 as f64 * g.res;
        let wy1 = g.y0 + by1 as f64 * g.res;
        let inv_res = 1.0 / g.res;
        let scale = DQ / g.res;

        // Exact even-odd polygon fill inside [bx0..=bx1] x [by0..=by1] using exact global coordinates
        let fill_poly_box = |polys: &[Poly], out_inside: &mut [bool]| {
            let mut xs: Vec<f64> = Vec::new();
            for iy in by0..=by1 {
                let y = g.y0 + iy as f64 * g.res;
                xs.clear();
                for p in polys {
                    let mp = p.len();
                    for k in 0..mp {
                        let (a, b) = (p[k], p[(k + 1) % mp]);
                        if (a[1] <= y) != (b[1] <= y) {
                            xs.push(a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
                        }
                    }
                }
                if xs.is_empty() {
                    continue;
                }
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let row = (iy - by0) * bw;
                let mut k = 0usize;
                while k + 1 < xs.len() {
                    let (a, b) = (xs[k], xs[k + 1]);
                    k += 2;
                    if b < wx0 || a >= wx1 {
                        continue;
                    }
                    let mut ix = ((a - g.x0) * inv_res).floor() as isize;
                    if ix < bx0 as isize {
                        ix = bx0 as isize;
                    }
                    while (ix as usize) <= bx1 && g.x0 + ix as f64 * g.res <= a {
                        ix += 1;
                    }
                    let mut jx = ((b - g.x0) * inv_res).ceil() as isize;
                    if jx > bx1 as isize {
                        jx = bx1 as isize;
                    }
                    while jx >= ix && g.x0 + jx as f64 * g.res > b {
                        jx -= 1;
                    }
                    if ix <= jx {
                        for x_i in ix as usize..=jx as usize {
                            out_inside[row + (x_i - bx0)] = true;
                        }
                    }
                }
                if xs.len() & 1 == 1 {
                    let a = xs[xs.len() - 1];
                    let mut ix = ((a - g.x0) * inv_res).floor() as isize;
                    if ix < bx0 as isize {
                        ix = bx0 as isize;
                    }
                    while (ix as usize) <= bx1 && g.x0 + ix as f64 * g.res <= a {
                        ix += 1;
                    }
                    if ix <= bx1 as isize {
                        for x_i in ix as usize..=bx1 {
                            out_inside[row + (x_i - bx0)] = true;
                        }
                    }
                }
            }
        };

        let stamp_seg_box = |f: &mut LayerField, a: Pt, b: Pt, hw: f64, lab: u16, offset: f64| {
            let rmax = hw + dmax + offset;
            if a[0].max(b[0]) + rmax < wx0 || a[0].min(b[0]) - rmax > wx1
                || a[1].max(b[1]) + rmax < wy0 || a[1].min(b[1]) - rmax > wy1
            {
                return;
            }
            let rmax2 = rmax * rmax;
            let r0 = (hw + offset).max(0.0);
            let r02 = r0 * r0;
            let (s_ix0, s_ix1) = g.span_x(a[0], b[0], rmax);
            let (s_iy0, s_iy1) = g.span_y(a[1], b[1], rmax);
            let (ix0, ix1) = (s_ix0.max(bx0), s_ix1.min(bx1));
            let (iy0, iy1) = (s_iy0.max(by0), s_iy1.min(by1));
            if ix0 > ix1 || iy0 > iy1 {
                return;
            }
            let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
            let l2 = abx * abx + aby * aby;
            let inv_l2 = if l2 > 0.0 { 1.0 / l2 } else { 0.0 };
            for iy in iy0..=iy1 {
                let y = g.y0 + iy as f64 * g.res;
                let pay = y - a[1];
                let row = (iy - by0) * bw;
                for ix in ix0..=ix1 {
                    let k = row + (ix - bx0);
                    if f.lab[k] == lab && f.d1[k] == 0 {
                        continue;
                    }
                    let x = g.x0 + ix as f64 * g.res;
                    let pax = x - a[0];
                    let t = if l2 > 0.0 { ((pax * abx + pay * aby) * inv_l2).clamp(0.0, 1.0) } else { 0.0 };
                    let (qx, qy) = (t * abx - pax, t * aby - pay);
                    let d2 = qx * qx + qy * qy;
                    if d2 < rmax2 {
                        let u = if d2 <= r02 {
                            0
                        } else {
                            let d = d2.sqrt() - hw;
                            ((d - offset).max(0.0) * scale).min(65000.0) as u16
                        };
                        f.update(k, lab, u);
                    }
                }
            }
        };

        let stamp_disk_box = |f: &mut LayerField, c: Pt, r: f64, lab: u16, offset: f64| {
            let rmax = r + dmax + offset;
            if c[0] + rmax < wx0 || c[0] - rmax > wx1 || c[1] + rmax < wy0 || c[1] - rmax > wy1 {
                return;
            }
            let rmax2 = rmax * rmax;
            let r0 = (r + offset).max(0.0);
            let r02 = r0 * r0;
            let (s_ix0, s_ix1) = g.span_x(c[0], c[0], rmax);
            let (s_iy0, s_iy1) = g.span_y(c[1], c[1], rmax);
            let (ix0, ix1) = (s_ix0.max(bx0), s_ix1.min(bx1));
            let (iy0, iy1) = (s_iy0.max(by0), s_iy1.min(by1));
            if ix0 > ix1 || iy0 > iy1 {
                return;
            }
            for iy in iy0..=iy1 {
                let dy = g.y0 + iy as f64 * g.res - c[1];
                let dy2 = dy * dy;
                if dy2 >= rmax2 {
                    continue;
                }
                let row = (iy - by0) * bw;
                for ix in ix0..=ix1 {
                    let k = row + (ix - bx0);
                    if f.lab[k] == lab && f.d1[k] == 0 {
                        continue;
                    }
                    let dx = g.x0 + ix as f64 * g.res - c[0];
                    let d2 = dx * dx + dy2;
                    if d2 < rmax2 {
                        let u = if d2 <= r02 {
                            0
                        } else {
                            let d = d2.sqrt() - r;
                            ((d - offset).max(0.0) * scale).min(65000.0) as u16
                        };
                        f.update(k, lab, u);
                    }
                }
            }
        };

        let mut inside_buf = vec![false; bw * bh];
        let stamp_shape_box = |f: &mut LayerField, s: &Shape, lab: u16, offset: f64, inside_buf: &mut [bool]| {
            let (sx0, sy0, sx1, sy1) = s.bbox();
            let pad = dmax + offset;
            if !sx0.is_finite() || sx1 + pad < wx0 || sx0 - pad > wx1 || sy1 + pad < wy0 || sy0 - pad > wy1 {
                return;
            }
            match s {
                Shape::Seg { a, b, hw } => stamp_seg_box(f, *a, *b, *hw, lab, offset),
                Shape::Disk { c, r } => stamp_disk_box(f, *c, *r, lab, offset),
                Shape::Poly { polys } => {
                    inside_buf.fill(false);
                    fill_poly_box(polys, inside_buf);
                    for (k, &in_) in inside_buf.iter().enumerate() {
                        if in_ {
                            f.update(k, lab, 0);
                        }
                    }
                    for p in polys {
                        let mp = p.len();
                        for k in 0..mp {
                            stamp_seg_box(f, p[k], p[(k + 1) % mp], 0.0, lab, offset);
                        }
                    }
                }
                Shape::Cells { cells, .. } => {
                    if cells.is_empty() {
                        return;
                    }
                    let r = g.res * 0.5;
                    let rmax = r + dmax + offset;
                    let kr = (rmax / g.res).ceil() as i32;
                    let side = (2 * kr + 1) as usize;
                    let mut lut = vec![u16::MAX; side * side];
                    let rmax2 = rmax * rmax;
                    for dy in -kr..=kr {
                        for dx in -kr..=kr {
                            let (fx, fy) = (dx as f64 * g.res, dy as f64 * g.res);
                            let d2 = fx * fx + fy * fy;
                            if d2 < rmax2 {
                                let d = d2.sqrt() - r;
                                if d < dmax + offset {
                                    lut[(dy + kr) as usize * side + (dx + kr) as usize] =
                                        ((d - offset).max(0.0) * scale).min(65000.0) as u16;
                                }
                            }
                        }
                    }
                    let (bxi0, byi0, bxi1, byi1) = (bx0 as i32, by0 as i32, bx1 as i32, by1 as i32);
                    let (ex0, ey0, ex1, ey1) = ((bxi0 - kr - 1).max(0), (byi0 - kr - 1).max(0), (bxi1 + kr + 1).min(g.w as i32 - 1), (byi1 + kr + 1).min(g.h as i32 - 1));
                    let ew = (ex1 - ex0 + 1) as usize;
                    let eh = (ey1 - ey0 + 1) as usize;
                    let mut bits = vec![0u64; (ew * eh).div_ceil(64)];
                    for &c in cells.iter() {
                        let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                        if x >= ex0 && x <= ex1 && y >= ey0 && y <= ey1 {
                            let bi = (y - ey0) as usize * ew + (x - ex0) as usize;
                            bits[bi >> 6] |= 1u64 << (bi & 63);
                            if x >= bxi0 && x <= bxi1 && y >= byi0 && y <= byi1 {
                                f.update((y - byi0) as usize * bw + (x - bxi0) as usize, lab, 0);
                            }
                        }
                    }
                    let has = |x: i32, y: i32| -> bool {
                        x >= ex0 && x <= ex1 && y >= ey0 && y <= ey1 && {
                            let bi = (y - ey0) as usize * ew + (x - ex0) as usize;
                            (bits[bi >> 6] >> (bi & 63)) & 1 != 0
                        }
                    };
                    for &c in cells.iter() {
                        let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                        if x < bxi0 - kr || x > bxi1 + kr || y < byi0 - kr || y > byi1 + kr {
                            continue;
                        }
                        if has(x + 1, y) && has(x - 1, y) && has(x, y + 1) && has(x, y - 1) {
                            continue;
                        }
                        let y0 = (y - kr).max(byi0);
                        let y1 = (y + kr).min(byi1);
                        let x0 = (x - kr).max(bxi0);
                        let x1 = (x + kr).min(bxi1);
                        for yy in y0..=y1 {
                            let lrow = (yy - y + kr) as usize * side;
                            let frow = (yy - byi0) as usize * bw;
                            for xx in x0..=x1 {
                                let k = frow + (xx - bxi0) as usize;
                                if f.lab[k] == lab && f.d1[k] == 0 {
                                    continue;
                                }
                                let u = lut[lrow + (xx - x + kr) as usize];
                                if u != u16::MAX {
                                    f.update(k, lab, u);
                                }
                            }
                        }
                    }
                }
            }
        };

        // 1. Board outline (matches outline_base verbatim)
        inside_buf.fill(false);
        fill_poly_box(&m.outline, &mut inside_buf);
        for (k, &in_) in inside_buf.iter().enumerate() {
            if !in_ {
                f.update(k, HARD, 0);
            }
        }
        for p in &m.outline {
            let mp = p.len();
            for i in 0..mp {
                stamp_seg_box(&mut f, p[i], p[(i + 1) % mp], 0.0, HARD, edge_extra);
            }
        }
        // 2. Layer copper items
        for (s, net) in &it.by_layer[cl] {
            if ignore.contains(net.as_str()) {
                continue;
            }
            stamp_shape_box(&mut f, s, label(net), 0.0, &mut inside_buf);
        }
        // 3. Pad clearance extra
        let pad_extra = (sp.pad_clearance + 0.002 - sp.clearance - sp.quant).max(0.0);
        if pad_extra > 0.0 {
            for p in m.pads.iter().filter(|p| !pad_skip.contains(p.refdes.as_str()) && !ignore.contains(p.net.as_str())) {
                for (ls, polys) in &p.polys {
                    if ls.contains(&cl) {
                        stamp_shape_box(&mut f, &Shape::Poly { polys: polys.clone() }, label(&p.net), pad_extra, &mut inside_buf);
                    }
                }
            }
        }
        // 4. Non-yielding zone fills
        for (s, net, _) in &it.fills[cl] {
            if ignore.contains(net.as_str()) || yield_.contains(net.as_str()) {
                continue;
            }
            stamp_shape_box(&mut f, s, label(net), 0.0, &mut inside_buf);
        }
        // 5. Track+via keepout zones
        for z in &m.zones {
            if let Some(k) = &z.keepout {
                if k.tracks && k.vias && z.layers.contains(&cl) {
                    stamp_shape_box(&mut f, &Shape::Poly { polys: z.outline.clone() }, HARD, 0.0, &mut inside_buf);
                }
            }
        }
        // 6. Drilled holes without copper on this layer
        let hole_extra = (m.rules.hole_clearance - sp.clearance).max(0.0);
        for p in &m.pads {
            if let Some(d) = p.drill {
                if p.net.is_empty() || !p.polys.iter().any(|(ls, _)| ls.contains(&cl)) {
                    let slot = !p.plated && (d[0] - d[1]).abs() > 1e-6;
                    stamp_disk_box(&mut f, p.pos, d[0].max(d[1]) / 2.0, HARD, if slot { hole_extra.max(edge_extra) } else { hole_extra });
                }
            }
        }
        // 7. Plated holes of other nets
        let hole_extra_p = (m.rules.hole_clearance + 0.002 - sp.clearance - sp.quant).max(0.0);
        if hole_extra_p > 0.0 {
            for (c, r, net) in &it.holes {
                if net.is_empty() || ignore.contains(net.as_str()) {
                    continue;
                }
                stamp_disk_box(&mut f, *c, *r, label(net), hole_extra_p);
            }
        }
        // 8. Plated pad hole clearance
        let phc = sp.pad_hole_clearance[if cl == 0 || cl + 1 == m.layers.len() { 0 } else { 1 }];
        if phc > m.rules.hole_clearance {
            let extra = (phc + 0.002 - sp.clearance - sp.quant).max(0.0);
            for p in m.pads.iter().filter(|p| p.plated && !ignore.contains(p.net.as_str())) {
                if let Some(d) = p.drill {
                    let lab = if p.net.is_empty() { HARD } else { label(&p.net) };
                    stamp_disk_box(&mut f, p.pos, d[0].max(d[1]) / 2.0, lab, extra);
                }
            }
        }
        // Copy local field into tiled self.fd (tile-per-layer layout)
        let nl = self.nl;
        for iy in by0..=by1 {
            let row = (iy - by0) * bw;
            for ix in bx0..=bx1 {
                let k = row + (ix - bx0);
                self.fd[tile_layer_idx(g.t(ix, iy), nl, ri)] = Fd { lab: f.lab[k], d1: f.d1[k], d2: f.d2[k] };
            }
        }
    }
}

/// distance (cells, cell centre to cell centre, exact) from every cell of `inside` to the nearest cell that is not
/// inside; 0 for the others. A sweep down and up the columns, then along each row the lower envelope of the parabolas
/// (x - q)^2 + g[q]^2 (Felzenszwalb and Huttenlocher). Rows beyond the grid count as not inside
pub fn depth_cells(w: usize, h: usize, inside: &[bool]) -> Vec<f32> {
    const CAP: u32 = 4000;
    let mut gcol = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            let c = y * w + x;
            if inside[c] {
                gcol[c] = if y == 0 { 1 } else { (gcol[c - w] + 1).min(CAP) };
            }
        }
    }
    for y in (0..h).rev() {
        for x in 0..w {
            let c = y * w + x;
            if inside[c] {
                let below = if y + 1 == h { 1 } else { (gcol[c + w] + 1).min(CAP) };
                if below < gcol[c] {
                    gcol[c] = below;
                }
            }
        }
    }
    let mut out = vec![0f32; w * h];
    out.par_chunks_mut(w).zip(gcol.par_chunks(w)).for_each_init(
        || (vec![0usize; w], vec![0f64; w + 1]),
        |(v, z), (o, gr)| {
            if gr.iter().all(|&d| d == 0) {
                return;
            }
            let f = |q: usize| (gr[q] as f64) * (gr[q] as f64);
            let mut k = 0usize;
            v[0] = 0;
            z[0] = f64::NEG_INFINITY;
            z[1] = f64::INFINITY;
            for q in 1..w {
                loop {
                    let p = v[k];
                    let s = ((f(q) + (q * q) as f64) - (f(p) + (p * p) as f64)) / (2.0 * (q as f64 - p as f64));
                    if s <= z[k] {
                        k -= 1;
                    } else {
                        k += 1;
                        v[k] = q;
                        z[k] = s;
                        z[k + 1] = f64::INFINITY;
                        break;
                    }
                }
            }
            k = 0;
            for (q, oq) in o.iter_mut().enumerate() {
                while z[k + 1] < q as f64 {
                    k += 1;
                }
                let dx = q as f64 - v[k] as f64;
                *oq = (dx * dx + f(v[k])).sqrt() as f32;
            }
        },
    );
    out
}

/// the fixed-copper fields on the routing layers; `label` maps a net name to its label
pub fn build(g: &Grid, m: &Model, sp: &Spec, it: &Items, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64) -> Fields {
    build_kept(g, m, sp, it, label, dmax, &[])
}

/// like `build`, with extra hard per-layer via keep-outs: `(copper_layer, net_label, cells, grow_mm)`.
/// Another net's new via passing `copper_layer` keeps its via radius + `grow_mm` from `cells` (not softened by `keep_fill_edge`).
pub fn build_kept(g: &Grid, m: &Model, sp: &Spec, it: &Items, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64,
                  extra_kept: &[(usize, u16, Vec<u32>, f64)]) -> Fields {
    let n = g.n();
    let tn = g.tn();
    let dq = (dmax / g.res * DQ) as u16;
    let edge_extra = (m.rules.edge_clearance - sp.clearance).max(0.0);
    let ignore: std::collections::HashSet<&str> = sp.ignore_nets.iter().map(|s| s.as_str()).collect();
    let yield_: std::collections::HashSet<&str> = sp.yield_nets.iter().map(|s| s.as_str()).collect();
    let pad_skip: std::collections::HashSet<&str> = sp.pad_clearance_skip.iter().map(|s| s.as_str()).collect();
    let keep: std::collections::HashSet<&str> = sp.keep_fills.iter().map(|s| s.as_str()).collect();
    let tile = |v: &[u16], fill: u16| -> Vec<u16> {
        let mut o = vec![fill; tn];
        let tw = g.tw();
        o.par_chunks_mut(64).enumerate().for_each(|(ti, chunk)| {
            let (tx, ty) = ((ti % tw) * 8, (ti / tw) * 8);
            for yy in 0..8 {
                let y = ty + yy;
                if y >= g.h {
                    continue;
                }
                let row = y * g.w;
                let dst = yy * 8;
                for xx in 0..8 {
                    let x = tx + xx;
                    if x < g.w {
                        chunk[dst + xx] = v[row + x];
                    }
                }
            }
        });
        o
    };
    // Precompute board outline base field once (shared across all routing layers) while independent fields build in parallel
    let outline_base = || -> LayerField {
        let mut f = LayerField::new(n, dq);
        let mut inside = vec![false; n];
        let mut cells = Vec::new();
        poly_cells(g, &m.outline, 0.0, &mut cells);
        for c in cells {
            inside[c] = true;
        }
        for c in 0..n {
            if !inside[c] {
                f.update(c, HARD, 0);
            }
        }
        for p in &m.outline {
            let k = p.len();
            for i in 0..k {
                stamp(g, &mut f, &Shape::Seg { a: p[i], b: p[(i + 1) % k], hw: 0.0 }, HARD, dmax, edge_extra);
            }
        }
        f
    };
    let build_layers = || -> (Vec<Fd>, Vec<Vec<u16>>, usize) {
        let obase = outline_base();
        let layers: Vec<(LayerField, Option<Vec<u16>>)> = sp
            .route_layers
            .par_iter()
            .map(|&cl| {
                let mut f = obase.clone();
                for (s, net) in &it.by_layer[cl] {
                    if ignore.contains(net.as_str()) {
                        continue;
                    }
                    stamp(g, &mut f, s, label(net), dmax, 0.0);
                }
                // a pad asks more than the clearance where the spec says so (pad_clearance: JLC lists "Pad to track
                // clearance 0.1mm", "Min. 0.09 mm locally for BGA pads" - pad_clearance_skip names those parts): its copper
                // stands that much farther out for every other net's copper on this layer. A pad is fixed copper and
                // stands in the field exactly, as a plated hole does: the routes keep clearance + quant from it, less the
                // chord of a step (board G n27b11q, clearance 0.09, quant 0.008: 80 tracks 0.0972 to 0.0999 mm from
                // a pad of a part that is no ball part, none nearer), so the difference plus 2 um
                let pad_extra = (sp.pad_clearance + 0.002 - sp.clearance - sp.quant).max(0.0);
                if pad_extra > 0.0 {
                    for p in m.pads.iter().filter(|p| !pad_skip.contains(p.refdes.as_str()) && !ignore.contains(p.net.as_str())) {
                        for (ls, polys) in &p.polys {
                            if ls.contains(&cl) {
                                stamp(g, &mut f, &Shape::Poly { polys: polys.clone() }, label(&p.net), dmax, pad_extra);
                            }
                        }
                    }
                }
                // zone fills, except the zones that yield to the routing (spec `yield_nets`: refilled round the tracks)
                for (s, net, _) in &it.fills[cl] {
                    if ignore.contains(net.as_str()) || yield_.contains(net.as_str()) {
                        continue;
                    }
                    stamp(g, &mut f, s, label(net), dmax, 0.0);
                }
                // keep-out areas for tracks. With vias kept out too they are an obstacle like copper. For tracks alone (a
                // rule area "no tracks", vias allowed) they go into a field of their own that only the track steps read:
                // stamped into the copper field they kept every via out as well (board G: In5 tracks have to stay out
                // of the chips' supply areas, the vias through those areas have to stay possible)
                let mut kf: Option<LayerField> = None;
                for z in &m.zones {
                    if let Some(k) = &z.keepout {
                        if k.tracks && z.layers.contains(&cl) {
                            let s = Shape::Poly { polys: z.outline.clone() };
                            if k.vias {
                                stamp(g, &mut f, &s, HARD, dmax, 0.0);
                            } else {
                                stamp(g, kf.get_or_insert_with(|| LayerField::new(n, dq)), &s, HARD, dmax, 0.0);
                            }
                        }
                    }
                }
                // drilled holes without copper on this layer (NPTH, plated holes without an inner pad): hole clearance
                // (an NPTH has no copper - board-c routes t20/t21 ran tracks through the X3/X6 jackscrew holes)
                let hole_extra = (m.rules.hole_clearance - sp.clearance).max(0.0);
                for p in &m.pads {
                    if let Some(d) = p.drill {
                        // a netless drilled pad is an NPTH (KiCad exports a zero-size "pad" on every layer for it)
                        if p.net.is_empty() || !p.polys.iter().any(|(ls, _)| ls.contains(&cl)) {
                            // an unplated slot is milled, not drilled: KiCad's DRC takes it for board edge (edge clearance).
                            // board G b7i: J7's 0.95 x 0.65 peg slot, tracks and a via 0.18 to 0.25 mm from it for 0.25
                            let slot = !p.plated && (d[0] - d[1]).abs() > 1e-6;
                            stamp(g, &mut f, &Shape::Disk { c: p.pos, r: d[0].max(d[1]) / 2.0 }, HARD, dmax, if slot { hole_extra.max(edge_extra) } else { hole_extra });
                        }
                    }
                }
                // a plated hole of another net: the hole clearance, where it reaches farther than the clearance to the copper
                // round the hole (a via 0.25 / 0.15 with clearance 0.09 and hole clearance 0.15: 0.10 mm from its pad, not
                // 0.09 - board G b7i: 5 hole-clearance errors in KiCad's DRC at the chips' escape vias, 0.148 to 0.149)
                // KiCad measures to the hole's circle exactly (b7i's five: its 0.1493 is the exact 0.14926), and a fixed hole
                // stands in the fields exactly; the raster margin `quant` in every keep-out radius is for the routes'
                // rasterised keep-outs. With it on top the 0.34 mm envelope of a pair no longer passed between two escape vias
                // 0.8 mm apart - 0.105 mm from each ring, 0.108 asked (n27b9j: chip 1's four LVDS pairs had no plan). 2 um
                // stay, for the chord of a step between two cells
                let hole_extra_p = (m.rules.hole_clearance + 0.002 - sp.clearance - sp.quant).max(0.0);
                if hole_extra_p > 0.0 {
                    for (c, r, net) in &it.holes {
                        if net.is_empty() || ignore.contains(net.as_str()) {
                            continue;
                        }
                        stamp(g, &mut f, &Shape::Disk { c: *c, r: *r }, label(net), dmax, hole_extra_p);
                    }
                }
                // a plated pad's hole (a connector pin, a plated screw hole) asks more where the spec says so
                // (pad_hole_clearance [outer, inner]: JLC lists "PTH to Track 0.28mm" and "Inner layer PTH pad hole to copper
                // clearance 0.3mm" beside "Via hole to Track 0.2mm"): its rim stands that much farther out for every other
                // net's copper on this layer. A slot counts as the circle round it
                let phc = sp.pad_hole_clearance[if cl == 0 || cl + 1 == m.layers.len() { 0 } else { 1 }];
                if phc > m.rules.hole_clearance {
                    let extra = (phc + 0.002 - sp.clearance - sp.quant).max(0.0);
                    for p in m.pads.iter().filter(|p| p.plated && !ignore.contains(p.net.as_str())) {
                        if let Some(d) = p.drill {
                            let lab = if p.net.is_empty() { HARD } else { label(&p.net) };
                            stamp(g, &mut f, &Shape::Disk { c: p.pos, r: d[0].max(d[1]) / 2.0 }, lab, dmax, extra);
                        }
                    }
                }
                (f, kf.map(|k| k.d1))
            })
            .collect();
        let nl = layers.len();
        let keep_tr: Vec<Vec<u16>> = layers.iter().map(|(_, k)| k.as_ref().map_or(Vec::new(), |v| tile(v, 0))).collect();
        let mut fd = vec![Fd { lab: HARD, d1: 0, d2: 0 }; tn * nl];
        let tw = g.tw();
        fd.par_chunks_mut(64 * nl).enumerate().for_each(|(ti, chunk)| {
            let (tx, ty) = ((ti % tw) * 8, (ti / tw) * 8);
            for (l, (lf, _)) in layers.iter().enumerate() {
                let ldst = &mut chunk[l * 64..(l + 1) * 64];
                for yy in 0..8 {
                    let y = ty + yy;
                    if y >= g.h {
                        break;
                    }
                    let row = y * g.w;
                    let drow = yy * 8;
                    let x_lim = (g.w - tx).min(8);
                    for xx in 0..x_lim {
                        let c = row + tx + xx;
                        ldst[drow + xx] = Fd { lab: lf.lab[c], d1: lf.d1[c], d2: lf.d2[c] };
                    }
                }
            }
        });
        (fd, keep_tr, nl)
    };
    let build_hole = || -> Vec<u16> {
        // holes: distance to the drill edge (hole-to-hole for new vias of every net)
        let mut hole = vec![dq; n];
        // a pad's hole asks more than a via's where the spec says so (pad_hole_to_hole: JLC lists "Pad Hole-to-Hole Spacing
        // 0.45 mm" beside "Via Hole-to-Hole Spacing 0.2 mm"): its rim stands that much farther out in this field, which only
        // new vias read. The model's pads; the items' holes are theirs and the vias' alike
        let pad_extra = (sp.pad_hole_to_hole - m.rules.hole_to_hole.max(0.2)).max(0.0);
        let pad_holes = m.pads.iter().filter(|_| pad_extra > 0.0).filter_map(|p| p.drill.map(|d| (p.pos, d[0].max(d[1]) / 2.0 + pad_extra)));
        let scale = DQ / g.res;
        for (c, r) in it.holes.iter().map(|(c, r, _)| (*c, *r)).chain(pad_holes) {
            let rmax = r + dmax;
            let rmax2 = rmax * rmax;
            let r2 = r * r;
            let (ix0, ix1) = g.span_x(c[0], c[0], rmax);
            let (iy0, iy1) = g.span_y(c[1], c[1], rmax);
            for iy in iy0..=iy1 {
                let dy = g.y0 + iy as f64 * g.res - c[1];
                let dy2 = dy * dy;
                if dy2 >= rmax2 {
                    continue;
                }
                let hx = (rmax2 - dy2).sqrt();
                let lx0_i = (((c[0] - hx - g.x0) / g.res).floor() as isize - 1).max(ix0 as isize);
                let lx1_i = (((c[0] + hx - g.x0) / g.res).ceil() as isize + 1).min(ix1 as isize);
                if lx0_i > lx1_i {
                    continue;
                }
                let (lx0, lx1) = (lx0_i as usize, lx1_i as usize);
                let row = iy * g.w;
                crate::simd::stamp_min_disk_row(&mut hole, row, lx0, lx1, g.x0, c[0], dy2, g.res, r, scale, rmax2, r2);
            }
        }
        // via keep-out areas: hole distance 0. KiCad's DRC tests the via's copper against the area ("Items not allowed"),
        // not its middle: the area grows by the via's radius (the smallest type's, so none is kept out that would pass).
        // flex board v1 (2026-12-22): 14 vias stood with their middle just outside areas of a flex board's coverlay rule
        let via_r = sp.via_types.iter().map(|v| v.d).fold(sp.via_d, f64::min) / 2.0;
        for z in &m.zones {
            if let Some(k) = &z.keepout {
                if k.vias {
                    let mut cells = Vec::new();
                    poly_cells(g, &z.outline, via_r, &mut cells);
                    for c in cells {
                        hole[c] = 0;
                    }
                }
            }
        }
        tile(&hole, 0)
    };
    let build_smd = || -> Vec<u16> {
        // SMD pads: a via in one takes the solder away (and a filled, capped via-in-pad is a paid process on 2 / 4 layers
        // at JLC), so without via_in_pad new vias keep the clearance from every SMD pad, their own net's too
        if sp.via_in_pad {
            Vec::new()
        } else {
            let mut f = LayerField::new(n, dq);
            for p in m.pads.iter().filter(|p| p.drill.is_none()) {
                for (_, polys) in &p.polys {
                    stamp(g, &mut f, &Shape::Poly { polys: polys.clone() }, 0, dmax, 0.0);
                }
            }
            tile(&f.d1, 0)
        }
    };
    let build_pth = || -> Vec<Fd> {
        // spec pad_hole_clearance, the other way round: KiCad's custom rule for the holes of plated pads cannot say which
        // of its two items has the hole, so its DRC asks the same distance between a via's hole and a plated pad's copper
        let pv = if m.layers.len() > 2 { sp.pad_hole_clearance[0].max(sp.pad_hole_clearance[1]) } else { sp.pad_hole_clearance[0] };
        if pv > m.rules.hole_clearance {
            let grow = (pv - m.rules.hole_to_hole.max(0.2)).max(0.0);
            let mut f = LayerField::new(n, dq);
            for p in m.pads.iter().filter(|p| p.plated && p.drill.is_some() && !ignore.contains(p.net.as_str())) {
                let lab = if p.net.is_empty() { HARD } else { label(&p.net) };
                for (_, polys) in &p.polys {
                    stamp(g, &mut f, &Shape::Poly { polys: polys.clone() }, lab, dmax, grow);
                }
            }
            let mut out = vec![Fd { lab: HARD, d1: 0, d2: 0 }; tn];
            let tw = g.tw();
            out.par_chunks_mut(64).enumerate().for_each(|(ti, chunk)| {
                let (tx, ty) = ((ti % tw) * 8, (ti / tw) * 8);
                for yy in 0..8 {
                    let y = ty + yy;
                    if y >= g.h {
                        continue;
                    }
                    let row = y * g.w;
                    let dst = yy * 8;
                    for xx in 0..8 {
                        let x = tx + xx;
                        if x < g.w {
                            let c = row + x;
                            chunk[dst + xx] = Fd { lab: f.lab[c], d1: f.d1[c], d2: f.d2[c] };
                        }
                    }
                }
            });
            out
        } else {
            Vec::new()
        }
    };
    let build_kept_fields = || -> (Vec<Fd>, usize, Vec<usize>, Vec<usize>, Vec<u16>) {
        // the kept fills, each copper layer that has one a field of its own (a fill on In4 of a board routed on
        // F / In2 / In7 / B stands in no routing layer's field: every via went through it, and KiCad's refill cut the
        // area round the holes - board G n27b11q: 676 of 1904 new vias in the planned supply areas, 12 of 28 fills in
        // pieces, 8 supply nets open)
        let off_route = |cl: usize| !sp.route_layers.contains(&cl)
            && it.by_layer[cl].iter().any(|(s, net)| matches!(s, Shape::Seg { .. }) && !ignore.contains(net.as_str()));
        let mut kept_cu: Vec<usize> = (0..it.fills.len())
            .filter(|&cl| it.fills[cl].iter().any(|(_, net, _)| keep.contains(net.as_str())) || off_route(cl)).collect();
        let kept_tracks: Vec<usize> = kept_cu.iter().copied().filter(|&cl| off_route(cl)).collect();
        let mut kl: Vec<LayerField> = kept_cu.par_iter().map(|&cl| {
            let mut f = LayerField::new(n, dq);
            for (s, net, _) in &it.fills[cl] {
                if keep.contains(net.as_str()) {
                    stamp(g, &mut f, s, label(net), dmax, 0.0);
                }
            }
            if kept_tracks.contains(&cl) {
                for (s, net) in &it.by_layer[cl] {
                    if !ignore.contains(net.as_str()) {
                        stamp(g, &mut f, s, label(net), dmax, 0.0);
                    }
                }
            }
            f
        }).collect();
        let edge_of: std::collections::HashMap<u16, f64> = sp.keep_fill_edge.iter().filter(|(_, e)| **e > 0.0).map(|(net, e)| (label(net), *e)).collect();
        let mut kin: Vec<Vec<u16>> = kl.par_iter().map(|lf| {
            if edge_of.is_empty() {
                return Vec::new();
            }
            let inside: Vec<bool> = lf.d1.iter().map(|&d| d == 0).collect();
            let dep = depth_cells(g.w, g.h, &inside);
            // one cell off the depth: the fill's edge lies somewhere between the last cell inside and the first outside
            (0..n).map(|c| match (inside[c], edge_of.get(&lf.lab[c])) {
                (true, Some(&e)) => ((((dep[c] as f64 - 1.0) * g.res - e).max(0.0) / g.res * DQ).min(65000.0)) as u16,
                _ => 0,
            }).collect()
        }).collect();
        if !extra_kept.is_empty() {
            let mut extra_cu: Vec<usize> = extra_kept.iter().map(|e| e.0).collect();
            extra_cu.sort_unstable();
            extra_cu.dedup();
            let extra_lf: Vec<LayerField> = extra_cu.par_iter().map(|&cl| {
                let mut f = LayerField::new(n, dq);
                for (l, lab, cells, grow) in extra_kept {
                    if *l == cl && !cells.is_empty() {
                        stamp(g, &mut f, &Shape::cells(g, cells.clone()), *lab, dmax, *grow);
                    }
                }
                f
            }).collect();
            kept_cu.extend(extra_cu);
            kin.resize(kl.len() + extra_lf.len(), Vec::new());
            kl.extend(extra_lf);
        }
        let ng = kl.len();
        let mut kept_in = vec![0u16; tn * ng];
        let mut kept = vec![Fd { lab: HARD, d1: 0, d2: 0 }; tn * ng];
        if ng > 0 {
            let tw = g.tw();
            let has_kin = kin.iter().any(|a| !a.is_empty());
            kept.par_chunks_mut(64 * ng)
                .zip(kept_in.par_chunks_mut(64 * ng))
                .enumerate()
                .for_each(|(ti, (kchunk, ichunk))| {
                    let (tx, ty) = ((ti % tw) * 8, (ti / tw) * 8);
                    for yy in 0..8 {
                        let y = ty + yy;
                        if y >= g.h {
                            continue;
                        }
                        let row = y * g.w;
                        for xx in 0..8 {
                            let x = tx + xx;
                            if x >= g.w {
                                continue;
                            }
                            let c = row + x;
                            let base = (yy * 8 + xx) * ng;
                            for (k, lf) in kl.iter().enumerate() {
                                kchunk[base + k] = Fd { lab: lf.lab[c], d1: lf.d1[c], d2: lf.d2[c] };
                            }
                            if has_kin {
                                for (k, a) in kin.iter().enumerate() {
                                    if !a.is_empty() {
                                        ichunk[base + k] = a[c];
                                    }
                                }
                            }
                        }
                    }
                });
        }
        (kept, ng, kept_cu, kept_tracks, kept_in)
    };
    let (((fd, keep_tr, nl), hole), ((smd, pth), (kept, ng, kept_cu, kept_tracks, kept_in))) = rayon::join(
        || rayon::join(build_layers, build_hole),
        || rayon::join(|| rayon::join(build_smd, build_pth), build_kept_fields),
    );
    let mut names: Vec<String> = Vec::new();
    {
        let mut put = |s: &str| {
            let l = if s.is_empty() { NONET } else { label(s) } as usize;
            if l >= NONET as usize { return; }
            if names.len() <= l { names.resize(l + 1, String::new()); }
            if names[l].is_empty() { names[l] = s.to_string(); }
        };
        for p in &m.pads { put(&p.net); }
        for z in &m.zones { put(&z.net); }
        for t in &m.tracks { put(&t.0); }
        for v in &m.vias { put(&v.0); }
    }
    Fields { fd, nl, hole, dmax, smd, smd_gap: sp.clearance, keep_tr, kept, ng, kept_cu, kept_tracks, kept_in, pth, names }
}

/// Own-copper islands of a net: groups of its items that touch (on a shared layer, or through a via / plated hole).
/// Returns per island the cells on each routing layer where a route may end (centre inside the exact copper).
pub fn islands(g: &Grid, it: &Items, net: &str, route_layers: &[usize]) -> Vec<Vec<(u8, u32)>> {
    // collect the net's items: (copper layers, shape)
    let nl = it.by_layer.len();
    // (copper layer, shape, exact outline: a pad, track or via - not a zone fill)
    let mut shapes: Vec<(usize, &Shape, bool)> = Vec::new();
    for l in 0..nl {
        for (s, nn) in &it.by_layer[l] {
            if nn == net {
                shapes.push((l, s, true));
            }
        }
        for (s, nn, _) in &it.fills[l] {
            if nn == net {
                shapes.push((l, s, false));
            }
        }
    }
    // holes of the net join every layer at their centre: a disk of the drill radius on every layer
    let holes: Vec<Shape> = it.holes.iter().filter(|h| h.2 == net).map(|h| Shape::Disk { c: h.0, r: h.1 }).collect();
    let ns = shapes.len();
    let k = ns + holes.len();
    let mut parent: Vec<usize> = (0..k).collect();
    let mut owner: HashMap<u64, usize> = HashMap::new();
    let mut cells = Vec::new();
    let n = g.n() as u64;
    // the cells two items share (grown by half a cell: no touch is missed) name the pairs; whether such a pair touches
    // is asked of their outlines (Meets::at, touch_exact)
    let grow = 0.5 * g.res;
    let sh = |i: usize| -> (&Shape, bool) { if i < ns { (shapes[i].1, shapes[i].2) } else { (&holes[i - ns], true) } };
    let mut meets = Meets::default();
    let mut touch = |item: usize, l: usize, cells: &[usize], parent: &mut Vec<usize>| {
        for &c in cells {
            let key = l as u64 * n + c as u64;
            match owner.get(&key) {
                Some(&o) => meets.at(key, o, item, parent, &sh),
                None => {
                    owner.insert(key, item);
                }
            }
        }
    };
    for (i, (l, s, _)) in shapes.iter().enumerate() {
        cells.clear();
        shape_cells(g, s, grow, &mut cells);
        touch(i, *l, &cells, &mut parent);
    }
    for (j, h) in holes.iter().enumerate() {
        cells.clear();
        shape_cells(g, h, grow, &mut cells);
        for l in 0..nl {
            touch(ns + j, l, &cells, &mut parent);
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..ns {
        let r = uf_find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut out = Vec::new();
    let mut keys: Vec<usize> = groups.keys().copied().collect();
    keys.sort();
    for key in keys {
        let mut cs: Vec<(u8, u32)> = Vec::new();
        for &i in &groups[&key] {
            let (l, s, _) = shapes[i];
            if let Some(ri) = route_layers.iter().position(|&x| x == l) {
                cells.clear();
                shape_cells(g, s, 0.0, &mut cells);
                cs.extend(cells.iter().map(|&c| (ri as u8, c as u32)));
            }
        }
        cs.sort();
        cs.dedup();
        out.push(cs);
    }
    // islands without any routing-layer cell (e.g. copper only on plane layers) cannot be reached: keep them empty
    out
}

/// islands of a (large) net's copper on the routing layers only, joined through its holes: as `islands`, with dense
/// per-cell owner arrays instead of a hash map (plane nets: pours of millions of cells). Copper on the other layers
/// does not join anything here (the caller asks which islands reach the plane).
pub fn islands_routing(g: &Grid, it: &Items, net: &str, route_layers: &[usize]) -> Vec<Vec<(u8, u32)>> {
    let n = g.n();
    let nr = route_layers.len();
    // (routing layer index, shape, exact outline: a pad, track or via - not a zone fill)
    let mut shapes: Vec<(usize, &Shape, bool)> = Vec::new();
    for (ri, &l) in route_layers.iter().enumerate() {
        for (s, nn) in &it.by_layer[l] {
            if nn == net {
                shapes.push((ri, s, true));
            }
        }
        for (s, nn, _) in &it.fills[l] {
            if nn == net {
                shapes.push((ri, s, false));
            }
        }
    }
    let holes: Vec<Shape> = it.holes.iter().filter(|h| h.2 == net).map(|h| Shape::Disk { c: h.0, r: h.1 }).collect();
    let ns = shapes.len();
    let k = ns + holes.len();
    let mut parent: Vec<usize> = (0..k).collect();
    const FREE: u32 = u32::MAX;
    let mut owner: Vec<u32> = vec![FREE; nr * n];
    let mut cells = Vec::new();
    // as islands(): shared cells name the pairs, their outlines say whether they touch
    let grow = 0.5 * g.res;
    let sh = |i: usize| -> (&Shape, bool) { if i < ns { (shapes[i].1, shapes[i].2) } else { (&holes[i - ns], true) } };
    let mut meets = Meets::default();
    let mut touch = |item: usize, ri: usize, cells: &[usize], parent: &mut Vec<usize>, owner: &mut Vec<u32>| {
        for &c in cells {
            let key = ri * n + c;
            let o = owner[key];
            if o == FREE {
                owner[key] = item as u32;
            } else {
                meets.at(key as u64, o as usize, item, parent, &sh);
            }
        }
    };
    for (i, (ri, s, _)) in shapes.iter().enumerate() {
        cells.clear();
        shape_cells(g, s, grow, &mut cells);
        touch(i, *ri, &cells, &mut parent, &mut owner);
    }
    for (j, h) in holes.iter().enumerate() {
        cells.clear();
        shape_cells(g, h, grow, &mut cells);
        for ri in 0..nr {
            touch(ns + j, ri, &cells, &mut parent, &mut owner);
        }
    }
    // cells per root (the owner arrays hold every cell of the net's copper: read the islands off them)
    let mut root_idx: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<Vec<(u8, u32)>> = Vec::new();
    for ri in 0..nr {
        for c in 0..n {
            let o = owner[ri * n + c];
            if o == FREE {
                continue;
            }
            let r = uf_find(&mut parent, o as usize);
            let idx = *root_idx.entry(r).or_insert_with(|| {
                out.push(Vec::new());
                out.len() - 1
            });
            out[idx].push((ri as u8, c as u32));
        }
    }
    // shape_cells with grow: trim the half-cell margin back off (islands are the copper itself)
    let _ = grow;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::seg_dist;

    /// the definition: inside (even-odd), or within `grow` of any edge (the earlier implementation)
    fn poly_cells_ref(g: &Grid, polys: &[Poly], grow: f64, out: &mut Vec<usize>) {
        let sh = Shape::Poly { polys: polys.to_vec() };
        let (x0, y0, x1, y1) = sh.bbox();
        if !x0.is_finite() {
            return;
        }
        let (ix0, ix1) = g.span_x(x0, x1, grow);
        let (iy0, iy1) = g.span_y(y0, y1, grow);
        let mut xs: Vec<f64> = Vec::new();
        for iy in iy0..=iy1 {
            let y = g.y0 + iy as f64 * g.res;
            xs.clear();
            for p in polys {
                let m = p.len();
                for k in 0..m {
                    let (a, b) = (p[k], p[(k + 1) % m]);
                    if (a[1] <= y) != (b[1] <= y) {
                        xs.push(a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
                    }
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for ix in ix0..=ix1 {
                let x = g.x0 + ix as f64 * g.res;
                let inside = xs.iter().filter(|&&q| q < x).count() % 2 == 1;
                let ok = inside
                    || (grow > 0.0
                        && polys.iter().any(|p| {
                            let m = p.len();
                            (0..m).any(|k| seg_dist(x, y, p[k][0], p[k][1], p[(k + 1) % m][0], p[(k + 1) % m][1]) <= grow)
                        }));
                if ok {
                    out.push(iy * g.w + ix);
                }
            }
        }
    }

    fn one_layer(shapes: Vec<Shape>, holes: Vec<(Pt, f64)>) -> Items {
        Items { by_layer: vec![shapes.into_iter().map(|s| (s, "N".to_string())).collect()], fills: vec![Vec::new()],
                holes: holes.into_iter().map(|(c, r)| (c, r, "N".to_string())).collect() }
    }

    fn sq(x: f64, y: f64, h: f64) -> Shape {
        Shape::Poly { polys: vec![vec![[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]]] }
    }

    #[test]
    fn a_track_end_a_micron_short_of_a_via_land_is_not_joined_to_it() {
        // board G rs44i b2, 1V35 at U34.A1: a via land (0.3 mm) at (117.775, 144.2) and the 0.6 mm wide end of a
        // track at (118.2, 144.05) - centres 0.4507 mm apart, the copper 0.0007 mm. On the raster (cells grown by half
        // a cell) the two shared cells and counted as one island: "every pour and plane piece joined", KiCad: open
        let g = Grid { w: 120, h: 80, res: 0.025, x0: 116.5, y0: 143.5 };
        let via = Shape::Disk { c: [117.775, 144.2], r: 0.15 };
        let end = |x: f64| Shape::Seg { a: [118.25, 144.1], b: [x, 144.05], hw: 0.3 };
        let it = one_layer(vec![via.clone(), end(118.2)], vec![([117.775, 144.2], 0.075)]);
        assert_eq!(touch_exact(&via, &end(118.2)), Some(false));
        assert_eq!(islands(&g, &it, "N", &[0]).len(), 2, "0.7 um apart: two islands");
        assert_eq!(islands_routing(&g, &it, "N", &[0]).len(), 2);
        // 5 um nearer the copper overlaps: one island
        let it = one_layer(vec![via.clone(), end(118.195)], vec![([117.775, 144.2], 0.075)]);
        assert_eq!(touch_exact(&via, &end(118.195)), Some(true));
        assert_eq!(islands(&g, &it, "N", &[0]).len(), 1);
        assert_eq!(islands_routing(&g, &it, "N", &[0]).len(), 1);
    }

    #[test]
    fn a_track_joins_a_pad_where_its_end_lies_on_the_pad_or_overlaps_it() {
        let g = Grid { w: 120, h: 80, res: 0.025, x0: 0.0, y0: 0.0 };
        let pad = sq(1.0, 1.0, 0.3);
        // the end point 2 um inside the pad's edge (the other end of b2's track, on C440.1): joined
        let on = Shape::Seg { a: [2.0, 1.0], b: [1.298, 1.0], hw: 0.125 };
        assert_eq!(islands(&g, &one_layer(vec![pad.clone(), on], vec![]), "N", &[0]).len(), 1);
        // the round end overlaps the pad by 20 um though the end point is outside: joined
        let over = Shape::Seg { a: [2.0, 1.0], b: [1.405, 1.0], hw: 0.125 };
        assert_eq!(islands(&g, &one_layer(vec![pad.clone(), over], vec![]), "N", &[0]).len(), 1);
        // 5 um of air between the round end and the pad: two islands (a shared cell on the raster)
        let short = Shape::Seg { a: [2.0, 1.0], b: [1.43, 1.0], hw: 0.125 };
        assert_eq!(islands(&g, &one_layer(vec![pad.clone(), short.clone()], vec![]), "N", &[0]).len(), 2);
        assert_eq!(islands_routing(&g, &one_layer(vec![pad, short], vec![]), "N", &[0]).len(), 2);
    }

    #[test]
    fn two_items_that_touch_only_on_a_cell_a_third_one_reached_first_are_joined() {
        // a pad whose edge is at x = 1.3 and two dots just outside it (6 um of air to the pad) that overlap each other:
        // the only cell either dot reaches is one of the pad's rim. The dots are one island, the pad another
        let g = Grid { w: 120, h: 80, res: 0.025, x0: 0.0, y0: 0.0 };
        let pad = sq(1.0, 1.0, 0.3);
        let (b, c) = (Shape::Disk { c: [1.311, 1.0], r: 0.005 }, Shape::Disk { c: [1.311, 1.008], r: 0.005 });
        assert_eq!(touch_exact(&pad, &b), Some(false));
        assert_eq!(touch_exact(&b, &c), Some(true));
        let isl = islands(&g, &one_layer(vec![pad, b, c], vec![]), "N", &[0]);
        assert_eq!(isl.len(), 2, "the pad, and the two dots together");
    }

    #[test]
    fn poly_cells_grown_edge_by_edge_are_the_cells_within_grow_of_the_set() {
        let g = Grid { w: 83, h: 61, res: 0.025, x0: 10.0, y0: 20.0 };
        let mut x: u64 = 0x2545f4914f6cdd1d;
        let mut rnd = |m: u64| -> f64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % m) as f64
        };
        for case in 0..80 {
            // one to three rings of 3..9 corners (concave, crossing, one inside another: even-odd), some beyond the grid
            let mut polys: Vec<Poly> = Vec::new();
            for _ in 0..(1 + rnd(3) as usize) {
                let m = 3 + rnd(7) as usize;
                polys.push((0..m).map(|_| [9.9 + rnd(2300) / 1000.0, 19.9 + rnd(1750) / 1000.0]).collect());
            }
            for grow in [0.0, 0.0125, 0.03, 0.11] {
                let (mut a, mut b) = (Vec::new(), Vec::new());
                poly_cells(&g, &polys, grow, &mut a);
                poly_cells_ref(&g, &polys, grow, &mut b);
                assert_eq!(a, b, "case {case} grow {grow}");
            }
        }
    }

    #[test]
    fn incremental_field_patch_matches_full_build_bit_for_bit() {
        let m_json = serde_json::json!({
            "layers": ["F.Cu", "B.Cu"],
            "rules": {"clearance": 0.09, "edge_clearance": 0.2, "hole_to_hole": 0.25, "hole_clearance": 0.2},
            "outline": [[[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]]],
            "pads": [
                {"ref": "U1", "num": "1", "net": "SIG", "pos": [2.0, 4.0], "layers": [0],
                 "polys": [[[0], [[[1.7, 3.7], [2.3, 3.7], [2.3, 4.3], [1.7, 4.3]]]]], "drill": null},
                {"ref": "U2", "num": "1", "net": "DP", "pos": [5.0, 2.0], "layers": [0, 1],
                 "polys": [[[0, 1], [[[4.6, 1.6], [5.4, 1.6], [5.4, 2.4], [4.6, 2.4]]]]], "drill": [0.3, 0.3]}
            ],
            "tracks": [["DP", 0, 1.0, 5.0, 9.0, 5.0, 0.10]],
            "vias": [["SIG", 7.0, 4.0, 0.45, 0.25, 0, 1]],
            "zones": [],
            "fps": []
        });
        let s_json = serde_json::json!({
            "res": 0.025, "route_layers": [0, 1], "layer_cost": [1.0, 1.0],
            "clearance": 0.09, "quant": 0.008, "neck_len": 0.5, "via_d": 0.45, "via_drill": 0.25,
            "pad_clearance": 0.10,
            "nets": [{"name": "SIG", "width": 0.10}, {"name": "DP", "width": 0.10}],
            "params": {"max_iters": 10, "time_limit_s": 10, "via_cost": 1.0, "bend45": 0.1, "bend90": 0.4,
                       "pres0": 0.5, "pres_mult": 1.2, "hist": 1.0, "astar_w": 1.2, "threads": 1, "margin": 2.0, "seed": 1, "gr_iters": 0}
        });
        let m: Model = serde_json::from_value(m_json).unwrap();
        let sp: Spec = serde_json::from_value(s_json).unwrap();
        let g = Grid { x0: -sp.res, y0: -sp.res, w: 403, h: 323, res: sp.res };
        let label = |net: &str| -> u16 { match net { "SIG" => 1, "DP" => 2, "DN" => 3, _ => 4 } };
        let dmax = 0.6;
        let it_base = items(&m);
        let mut f_inc = build(&g, &m, &sp, &it_base, &label, dmax);
        let f_orig_fd = f_inc.fd.clone();

        // Add bump segments to layer 0 (ri = 0)
        let bump = [([3.0, 5.0], [3.5, 5.8], 0.05, 2u16), ([3.5, 5.8], [5.5, 5.8], 0.05, 2u16), ([5.5, 5.8], [6.0, 5.0], 0.05, 2u16)];
        let patch = f_inc.patch_add_segs(&g, 0, &bump, dmax);

        let mut it_added = it_base.clone();
        for &(a, b, hw, _) in &bump {
            it_added.by_layer[0].push((Shape::Seg { a, b, hw }, "DP".to_string()));
        }
        let f_full = build(&g, &m, &sp, &it_added, &label, dmax);

        // Verify foreign(me) is bit-for-bit identical for every cell, layer, and net label!
        for y in 0..g.h {
            for x in 0..g.w {
                let t = g.t(x, y);
                for l in 0..2 {
                    let a = f_inc.at_t(t, l);
                    let b = f_full.at_t(t, l);
                    assert_eq!(a.d1, b.d1, "d1 mismatch at ({x},{y},l={l})");
                    for me in 0..=4u16 {
                        assert_eq!(a.foreign(me), b.foreign(me), "foreign({me}) mismatch at ({x},{y},l={l})");
                    }
                }
            }
        }

        // Verify undo restores original fd bit-for-bit!
        f_inc.undo_patch(patch);
        assert!(f_inc.fd.iter().zip(&f_orig_fd).all(|(a, b)| a.lab == b.lab && a.d1 == b.d1 && a.d2 == b.d2),
                "undo_patch did not restore fd bit-for-bit");

        // Now test patch_layer_bbox when replacing a straight segment (removing [3.0..6.0, 5.0] and inserting the bump)
        let mut it_rep = items(&m);
        it_rep.by_layer[0].retain(|(s, _)| !matches!(s, Shape::Seg { .. }));
        it_rep.by_layer[0].push((Shape::Seg { a: [1.0, 5.0], b: [3.0, 5.0], hw: 0.05 }, "DP".to_string()));
        it_rep.by_layer[0].push((Shape::Seg { a: [6.0, 5.0], b: [9.0, 5.0], hw: 0.05 }, "DP".to_string()));
        for &(a, b, hw, _) in &bump {
            it_rep.by_layer[0].push((Shape::Seg { a, b, hw }, "DP".to_string()));
        }
        let (x0, x1) = g.span_x(3.0, 6.0, 0.05 + dmax);
        let (y0, y1) = g.span_y(5.0, 5.8, 0.05 + dmax);
        f_inc.patch_layer_bbox(&g, &m, &sp, &it_rep, &label, dmax, 0, (x0, y0, x1, y1));
        let f_rep_full = build(&g, &m, &sp, &it_rep, &label, dmax);
        for y in 0..g.h {
            for x in 0..g.w {
                let t = g.t(x, y);
                for l in 0..2 {
                    let a = f_inc.at_t(t, l);
                    let b = f_rep_full.at_t(t, l);
                    assert_eq!((a.lab, a.d1, a.d2), (b.lab, b.d1, b.d2),
                               "patch_layer_bbox mismatch at ({x},{y},l={l})");
                }
            }
        }
    }
}
