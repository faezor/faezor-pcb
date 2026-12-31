//! Shared occupancy `State`, route copper rasterization, differential patch stamping, and conflict extraction.

use super::{path_vias, via_type_of, Ctx, NetR, Node, Route, DIRS};
use crate::field::Grid;
use crate::geom::{seg_dist, seg_dist2, seg_seg_dist};
use rayon::prelude::*;
use std::sync::atomic::{AtomicU8, Ordering};

/// Tile-per-layer slot index for `State::occ` and `State::hist` from tiled cell `t = g.t(x, y)`:
/// `(((t >> 6) * nl + l) << 6) | (t & 63)` (shared with `Fields::fd`).
/// Every 8x8 tile (64 cells) on layer `l` occupies ONE exact 64-byte cache line in `occ` (64 x 1 B)
/// and TWO cache lines in `hist` (64 x 2 B), cutting planar cache traffic 5x while keeping all `nl`
/// layers of a tile contiguous within `nl * 64` bytes on the same page.
pub use crate::field::{tile_layer_base as state_base, tile_layer_idx as state_idx};

/// shared routing state. The occupancy is atomic so that one thread (the scheduler in negotiate_sub) can stamp routes
/// while searches elsewhere on the board read it (they never read where a stamp happens: see the regions there).
/// the negotiation's state: per keep-out class the occupancy (how many nets' keep-outs cover a cell) and the history
/// price, one value per cell and routing layer in the tiled layout of Fields (Grid::t(x, y) * nl + l: a cell's
/// layers side by side - a via looks at all of them)
pub struct State {
    pub occ: Vec<Vec<AtomicU8>>, // per class
    /// 4x4 coarse block count (0..=16) of fine cells with occ > 0, per class & routing layer: (cy * cw + cx) * nl + l
    pub occ_c: Vec<Vec<AtomicU8>>,
    /// history price as a count of conflict rounds (16 bits: half the memory traffic of f32), times `hstep` (the
    /// negotiation's `hist`: one step per state, no rounding)
    pub hist: Vec<u16>,
    /// 4x4 coarse block bitmask: bit `l` (for `l < 16`) is 1 if any of its 16 fine cells on layer `l` has hist > 0
    pub hist_c: Vec<u16>,
    pub cw: usize,
    pub ch: usize,
    pub hstep: f32,
}

/// a zeroed atomic byte array (alloc_zeroed: the pages come lazily)
fn atomic_zeros(n: usize) -> Vec<AtomicU8> {
    let mut v = std::mem::ManuallyDrop::new(vec![0u8; n]);
    // SAFETY: AtomicU8 has the size, alignment and bit validity of u8
    unsafe { Vec::from_raw_parts(v.as_mut_ptr() as *mut AtomicU8, v.len(), v.capacity()) }
}

impl State {
    pub fn new(nclasses: usize, g: &Grid, nl: usize) -> State {
        let cells = g.tn() * nl;
        let cw = g.w >> 2;
        let ch = g.h >> 2;
        let ccells = cw * ch * nl;
        State { occ: (0..nclasses).map(|_| atomic_zeros(cells)).collect(),
                occ_c: (0..nclasses).map(|_| atomic_zeros(ccells)).collect(),
                hist: vec![0; cells], hist_c: vec![0; cw * ch], cw, ch, hstep: 0.0 }
    }
    /// write every page once (a fresh state reads the shared zero page until written: timings would flatter)
    pub fn touch(&self) {
        self.occ.par_iter().for_each(|v| v.iter().for_each(|a| a.store(0, Ordering::Relaxed)));
        self.occ_c.par_iter().for_each(|v| v.iter().for_each(|a| a.store(0, Ordering::Relaxed)));
    }
    /// history price at conflict cells (a via's on every layer)
    pub fn add_hist(&mut self, ctx: &Ctx, cells: &[(u8, i32, i32, bool)], h: f64) {
        if cells.is_empty() {
            return;
        }
        if self.hstep == 0.0 {
            self.hstep = h as f32;
        }
        assert!(self.hstep == h as f32, "one history step per negotiation state ({} then {h})", self.hstep);
        let (cw, ch, nl) = (self.cw, self.ch, ctx.nl);
        let all_mask = if nl >= 16 { u16::MAX } else { ((1u32 << nl) - 1) as u16 };
        for &(l, x, y, via) in cells {
            let in_c = x >= 0 && y >= 0 && (x as usize) < (cw << 2) && (y as usize) < (ch << 2);
            let cb = if in_c { (y as usize >> 2) * cw + (x as usize >> 2) } else { 0 };
            if via {
                for q in 0..nl {
                    let i = ctx.sl(q, x, y);
                    self.hist[i] = self.hist[i].saturating_add(1);
                }
                if in_c {
                    self.hist_c[cb] |= all_mask;
                }
            } else {
                let i = ctx.sl(l as usize, x, y);
                self.hist[i] = self.hist[i].saturating_add(1);
                if in_c && (l as usize) < 16 {
                    self.hist_c[cb] |= 1u16 << l;
                }
            }
        }
    }
    /// the history price at slot `i` for `(x, y)` on layer `l`, skipping the 176 MB `hist` array
    /// whenever the 2.2 MB 4x4 block bitmask `hist_c` reports zero history in that block/layer
    #[inline]
    pub fn h_at(&self, x: i32, y: i32, l: usize, i: usize) -> f32 {
        if self.hstep == 0.0 {
            return 0.0;
        }
        if l < 16 {
            let cx = (x as usize) >> 2;
            let cy = (y as usize) >> 2;
            if cx < self.cw && cy < self.ch && (self.hist_c[cy * self.cw + cx] & (1u16 << l)) == 0 {
                return 0.0;
            }
        }
        self.hist[i] as f32 * self.hstep
    }
    /// the history prices of layers `lo..hi` at `(x, y)` (tile-layer base `sbase = state_base(t, nl)`), skipping `hist` when `hist_c` is zero
    #[inline]
    pub fn h_sum_at(&self, x: i32, y: i32, lo: usize, hi: usize, sbase: usize) -> f32 {
        if self.hstep == 0.0 {
            return 0.0;
        }
        if hi <= 16 {
            let cx = (x as usize) >> 2;
            let cy = (y as usize) >> 2;
            if cx < self.cw && cy < self.ch {
                let span_mask = (((1u32 << (hi - lo)) - 1) << lo) as u16;
                if (self.hist_c[cy * self.cw + cx] & span_mask) == 0 {
                    return 0.0;
                }
            }
        }
        let mut s = 0u32;
        for l in lo..hi {
            s += self.hist[sbase + (l << 6)] as u32;
        }
        s as f32 * self.hstep
    }
    /// the history price at slot i
    #[inline]
    pub fn h(&self, i: usize) -> f32 {
        if self.hstep == 0.0 { 0.0 } else { self.hist[i] as f32 * self.hstep }
    }
    #[inline]
    pub fn o(&self, k: usize, c: usize) -> u8 {
        self.occ[k][c].load(Ordering::Relaxed)
    }
}

/// the two via cells of a pair's via pair at (x, y) when the path runs along DIRS[d]: +-h cells across it
pub fn vpair_cells(x: i32, y: i32, d: u8, h: f64) -> [(i32, i32); 2] {
    let (dx, dy) = DIRS[d as usize % 8];
    let l = ((dx * dx + dy * dy) as f64).sqrt();
    let (nx, ny) = (-dy as f64 / l, dx as f64 / l);
    [((x as f64 + nx * h).round() as i32, (y as f64 + ny * h).round() as i32),
     ((x as f64 - nx * h).round() as i32, (y as f64 - ny * h).round() as i32)]
}

/// direction (DIRS index) of the planar step into node i (or out of it, at a path start)
pub(super) fn step_dir(p: &[Node], i: usize) -> u8 {
    let pick = |a: &Node, b: &Node| -> Option<u8> {
        let (dx, dy) = ((b.x - a.x).signum(), (b.y - a.y).signum());
        DIRS.iter().position(|&q| q == (dx, dy)).map(|k| k as u8)
    };
    let mut j = i;
    while j > 0 {
        if p[j - 1].l == p[j].l && (p[j - 1].x, p[j - 1].y) != (p[j].x, p[j].y) {
            if let Some(d) = pick(&p[j - 1], &p[j]) {
                return d;
            }
        }
        j -= 1;
    }
    for k in i..p.len().saturating_sub(1) {
        if p[k].l == p[k + 1].l && (p[k].x, p[k].y) != (p[k + 1].x, p[k + 1].y) {
            if let Some(d) = pick(&p[k], &p[k + 1]) {
                return d;
            }
        }
    }
    0
}

/// straight runs of a path: (layer, from, to, narrow) plus via cells
pub fn runs(p: &[Node]) -> (Vec<(u8, (i32, i32), (i32, i32), bool)>, Vec<(i32, i32)>) {
    let mut out = Vec::new();
    let mut vias = Vec::new();
    if p.is_empty() {
        return (out, vias);
    }
    let mut i = 0;
    while i + 1 < p.len() {
        let a = p[i];
        let b = p[i + 1];
        if a.l != b.l {
            if a.x == b.x && a.y == b.y {
                vias.push((a.x, a.y));
            }
            i += 1;
            continue;
        }
        let dir = (b.x - a.x, b.y - a.y);
        let nar = a.narrow || b.narrow;
        let mut j = i + 1;
        while j + 1 < p.len() {
            let c = p[j + 1];
            if c.l != a.l || (c.x - p[j].x, c.y - p[j].y) != dir || (p[j].narrow || c.narrow) != nar {
                break;
            }
            j += 1;
        }
        out.push((a.l, (a.x, a.y), (p[j].x, p[j].y), nar));
        i = j;
    }
    // collapse repeated via cells (a via may span several layer hops)
    vias.dedup();
    (out, vias)
}

/// Recorded per-class occupancy delta from `Ctx::stamp_patch_diff` for instant O(delta) rollback on `patch_noway`.
pub struct PatchStampDelta {
    pub(super) per_class: Vec<Vec<(u8, i32, i32, usize, bool)>>,
}

/// Pre-extracted route copper primitives (runs + vias/dots), shared across all keep-out classes during parallel stamping.
pub(super) struct RoutePrims {
    segs: Vec<(u8, i32, i32, i32, i32, f64)>, // (layer, ax, ay, bx, by, hw_mm)
    vias: Vec<(u8, u8, i32, i32, f64)>,       // (lo_layer, hi_layer, x, y, hw_mm)
    bbox: (i32, i32, i32, i32),
    cu_max: f64,
    pub(super) lmask: u32,
}

impl RoutePrims {
    pub(super) fn extract(ctx: &Ctx, net: &NetR, route: &Route) -> Self {
        let mut segs = Vec::new();
        let mut vias = Vec::new();
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        let mut cu_max = 0.0f64;
        let mut lmask = 0u32;
        let mut note_xy = |x: i32, y: i32| {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        };
        for (pi, p) in route.paths.iter().enumerate() {
            let (rs, _) = runs(p);
            for (l, a, b, nar) in rs {
                let hw = if nar { net.wn } else { net.w } / 2.0;
                cu_max = cu_max.max(hw);
                lmask |= 1u32 << (l as u32);
                note_xy(a.0, a.1);
                note_xy(b.0, b.1);
                segs.push((l, a.0, a.1, b.0, b.1, hw));
            }
            if p.len() == 1 {
                let a = p[0];
                let hw = if a.narrow { net.wn } else { net.w } / 2.0;
                cu_max = cu_max.max(hw);
                lmask |= 1u32 << (a.l as u32);
                note_xy(a.x, a.y);
                vias.push((a.l, a.l, a.x, a.y, hw));
            }
            if net.vpair > 0.0 {
                let hi = (ctx.nl.saturating_sub(1)) as u8;
                for i in 0..p.len().saturating_sub(1) {
                    if p[i].l != p[i + 1].l && (p[i].x, p[i].y) == (p[i + 1].x, p[i + 1].y) {
                        let d = step_dir(p, i);
                        cu_max = cu_max.max(net.vhw);
                        for l in 0..ctx.nl {
                            lmask |= 1u32 << (l as u32);
                        }
                        for (x, y) in vpair_cells(p[i].x, p[i].y, d, net.vpair) {
                            note_xy(x, y);
                            vias.push((0, hi, x, y, net.vhw));
                        }
                    }
                }
            } else {
                for (x, y, lo, hi) in path_vias(p) {
                    let (_, _, hw, _, tlo, thi) = ctx.via_of_p(net, route, pi, ctx.via_t(net, lo, hi));
                    cu_max = cu_max.max(hw);
                    for l in tlo..=thi {
                        lmask |= 1u32 << (l as u32);
                    }
                    note_xy(x, y);
                    vias.push((tlo, thi, x, y, hw));
                }
            }
        }
        RoutePrims { segs, vias, bbox: (x0, y0, x1, y1), cu_max, lmask }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.segs.is_empty() && self.vias.is_empty()
    }
}

#[derive(Default)]
pub(super) struct StampScratch {
    pub(super) bm_a: Vec<u64>,
    pub(super) bm_b: Vec<u64>,
    pub(super) row_lo: Vec<u16>,
    pub(super) row_hi: Vec<u16>,
    pub(super) spans: Vec<(u64, Vec<i32>)>,
}

impl StampScratch {
    pub(super) fn prepare_a(&mut self, total_words: usize, total_rows: usize) {
        if self.bm_a.len() < total_words {
            self.bm_a.resize(total_words, 0);
        }
        self.bm_a[..total_words].fill(0);
        if self.row_lo.len() < total_rows {
            self.row_lo.resize(total_rows, u16::MAX);
            self.row_hi.resize(total_rows, 0);
        }
        self.row_lo[..total_rows].fill(u16::MAX);
        self.row_hi[..total_rows].fill(0);
        self.spans.clear();
    }
    fn prepare_ab(&mut self, total_words: usize) {
        if self.bm_a.len() < total_words {
            self.bm_a.resize(total_words, 0);
        }
        if self.bm_b.len() < total_words {
            self.bm_b.resize(total_words, 0);
        }
        self.bm_a[..total_words].fill(0);
        self.bm_b[..total_words].fill(0);
        self.spans.clear();
    }
}

#[inline]
pub(super) fn active_layers(lmask: u32, nl: usize) -> Vec<usize> {
    (0..nl).filter(|&l| (lmask >> l) & 1 != 0).collect()
}

/// Exact integer disk row half-widths for `dx^2 + dy^2 < r^2` (zero `sqrt()` calls).
/// Entry `out[dy]` is the largest `dx >= 0` satisfying `(dx*dx + dy*dy) as f64 < r*r`, or `-1` if none.
fn disk_spans(r: f64, out: &mut Vec<i32>) {
    out.clear();
    if r <= 0.0 {
        out.push(-1);
        return;
    }
    let k = r.ceil() as i32;
    let r2 = r * r;
    out.reserve(k as usize + 1);
    let mut dx = k;
    for dy in 0..=k {
        let dy2 = (dy * dy) as f64;
        while dx >= 0 && (dx * dx) as f64 + dy2 >= r2 {
            dx -= 1;
        }
        out.push(dx);
    }
}

#[inline]
fn get_disk_spans<'b>(spans: &'b mut Vec<(u64, Vec<i32>)>, r: f64) -> &'b [i32] {
    let key = r.to_bits();
    if let Some(pos) = spans.iter().position(|&(k, _)| k == key) {
        return &spans[pos].1;
    }
    let mut v = Vec::new();
    disk_spans(r, &mut v);
    spans.push((key, v));
    &spans.last().unwrap().1
}

#[inline]
fn set_span(bm: &mut [u64], row_off: usize, x0: usize, x1: usize) {
    let w0 = x0 >> 6;
    let w1 = x1 >> 6;
    let lo_mask = !0u64 << (x0 & 63);
    let hi_mask = !0u64 >> (63 - (x1 & 63));
    if w0 == w1 {
        bm[row_off + w0] |= lo_mask & hi_mask;
    } else {
        bm[row_off + w0] |= lo_mask;
        for w in (w0 + 1)..w1 {
            bm[row_off + w] = !0u64;
        }
        bm[row_off + w1] |= hi_mask;
    }
}

fn merge_inflated_boxes(wins: &[(i32, i32, i32, i32)], pad: i32, max_x: i32, max_y: i32) -> Vec<(i32, i32, i32, i32)> {
    let mut boxes: Vec<(i32, i32, i32, i32)> = wins.iter()
        .map(|w| ((w.0 - pad).max(0), (w.1 - pad).max(0), (w.2 + pad).min(max_x), (w.3 + pad).min(max_y)))
        .filter(|b| b.0 <= b.2 && b.1 <= b.3)
        .collect();
    loop {
        let mut merged = false;
        'outer: for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                let (p, q) = (boxes[i], boxes[j]);
                if p.0 <= q.2 + 1 && q.0 <= p.2 + 1 && p.1 <= q.3 + 1 && q.1 <= p.3 + 1 {
                    boxes[i] = (p.0.min(q.0), p.1.min(q.1), p.2.max(q.2), p.3.max(q.3));
                    boxes.swap_remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            break;
        }
    }
    boxes
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rasterize_prims_box(
    prims: &RoutePrims,
    res: f64,
    rk: f64,
    bx: (i32, i32, i32, i32),
    layers: &[usize],
    _bw: usize,
    bh: usize,
    row_words: usize,
    bm: &mut [u64],
    mut dirty_rows: Option<(&mut [u16], &mut [u16])>,
    spans: &mut Vec<(u64, Vec<i32>)>,
) {
    let (bx0, by0, bx1, by1) = bx;
    let plane_words = bh * row_words;
    let mut layer_to_li = [usize::MAX; 32];
    for (li, &l) in layers.iter().enumerate() {
        if l < 32 {
            layer_to_li[l] = li;
        }
    }
    let find_li = |l: usize| -> Option<usize> {
        if l < 32 {
            let v = layer_to_li[l];
            if v != usize::MAX { Some(v) } else { None }
        } else {
            layers.iter().position(|&q| q == l)
        }
    };

    for &(l, ax, ay, bx_s, by_s, hw) in &prims.segs {
        let Some(li) = find_li(l as usize) else { continue };
        let r = (rk + hw) / res;
        if r <= 0.0 {
            continue;
        }
        let k = r.ceil() as i32;
        let sx0 = ax.min(bx_s);
        let sx1 = ax.max(bx_s);
        let sy0 = ay.min(by_s);
        let sy1 = ay.max(by_s);
        if sx1 + k < bx0 || sx0 - k > bx1 || sy1 + k < by0 || sy0 - k > by1 {
            continue;
        }
        let l_off = li * plane_words;
        let r_off_base = li * bh;
        let dx_tbl = get_disk_spans(spans, r);
        if ay == by_s {
            // Horizontal segment: exact row spans (zero seg_d2 calls, 64 cells per u64 store)
            let y_lo = (ay - k).max(by0);
            let y_hi = (ay + k).min(by1);
            for y in y_lo..=y_hi {
                let dy = (y - ay).unsigned_abs() as usize;
                let dx_max = dx_tbl[dy];
                if dx_max < 0 {
                    continue;
                }
                let xa = (sx0 - dx_max).max(bx0);
                let xb = (sx1 + dx_max).min(bx1);
                if xa <= xb {
                    let ry = (y - by0) as usize;
                    let rx0 = (xa - bx0) as usize;
                    let rx1 = (xb - bx0) as usize;
                    set_span(bm, l_off + ry * row_words, rx0, rx1);
                    if let Some((rlo, rhi)) = dirty_rows.as_mut() {
                        let idx = r_off_base + ry;
                        rlo[idx] = rlo[idx].min((rx0 >> 6) as u16);
                        rhi[idx] = rhi[idx].max((rx1 >> 6) as u16);
                    }
                }
            }
        } else if ax == bx_s {
            // Vertical segment: exact row spans (zero seg_d2 calls, 64 cells per u64 store)
            let y_lo = (sy0 - k).max(by0);
            let y_hi = (sy1 + k).min(by1);
            for y in y_lo..=y_hi {
                let dy = if y < sy0 { (sy0 - y) as usize } else if y > sy1 { (y - sy1) as usize } else { 0 };
                let dx_max = dx_tbl[dy];
                if dx_max < 0 {
                    continue;
                }
                let xa = (ax - dx_max).max(bx0);
                let xb = (ax + dx_max).min(bx1);
                if xa <= xb {
                    let ry = (y - by0) as usize;
                    let rx0 = (xa - bx0) as usize;
                    let rx1 = (xb - bx0) as usize;
                    set_span(bm, l_off + ry * row_words, rx0, rx1);
                    if let Some((rlo, rhi)) = dirty_rows.as_mut() {
                        let idx = r_off_base + ry;
                        rlo[idx] = rlo[idx].min((rx0 >> 6) as u16);
                        rhi[idx] = rhi[idx].max((rx1 >> 6) as u16);
                    }
                }
            }
        } else {
            // Diagonal / general segment: exact capsule x-interval per row + exact seg_d2 < r2
            let r2 = r * r;
            let (af_x, af_y, bf_x, bf_y) = (ax as f64, ay as f64, bx_s as f64, by_s as f64);
            let ((px0, py0), (px1, py1)) = if ay < by_s { ((ax, ay), (bx_s, by_s)) } else { ((bx_s, by_s), (ax, ay)) };
            let (px0f, py0f) = (px0 as f64, py0 as f64);
            let dx_seg = (px1 - px0) as f64;
            let dy_seg = (py1 - py0) as f64;
            let clamp_x0 = (sx0 - k).max(bx0);
            let clamp_x1 = (sx1 + k).min(bx1);
            let y_lo = (py0 - k).max(by0);
            let y_hi = (py1 + k).min(by1);
            let r_pad = r + 1e-6;
            for y in y_lo..=y_hi {
                let yf = y as f64;
                let t_lo = ((yf - r_pad - py0f) / dy_seg).clamp(0.0, 1.0);
                let t_hi = ((yf + r_pad - py0f) / dy_seg).clamp(0.0, 1.0);
                let x_t0 = px0f + t_lo * dx_seg;
                let x_t1 = px0f + t_hi * dx_seg;
                let xa = ((x_t0.min(x_t1) - r_pad).floor() as i32).max(clamp_x0);
                let xb = ((x_t0.max(x_t1) + r_pad).ceil() as i32).min(clamp_x1);
                if xa > xb {
                    continue;
                }
                let ry = (y - by0) as usize;
                let row_off = l_off + ry * row_words;
                let (mut hit_lo, mut hit_hi) = (usize::MAX, 0usize);
                for x in xa..=xb {
                    if seg_dist2(x as f64, yf, af_x, af_y, bf_x, bf_y) < r2 {
                        let rx = (x - bx0) as usize;
                        bm[row_off + (rx >> 6)] |= 1u64 << (rx & 63);
                        hit_lo = hit_lo.min(rx);
                        hit_hi = hit_hi.max(rx);
                    }
                }
                if hit_lo <= hit_hi {
                    if let Some((rlo, rhi)) = dirty_rows.as_mut() {
                        let idx = r_off_base + ry;
                        rlo[idx] = rlo[idx].min((hit_lo >> 6) as u16);
                        rhi[idx] = rhi[idx].max((hit_hi >> 6) as u16);
                    }
                }
            }
        }
    }

    for &(tlo, thi, vx, vy, hw) in &prims.vias {
        let r = (rk + hw) / res;
        if r <= 0.0 {
            continue;
        }
        let k = r.ceil() as i32;
        if vx + k < bx0 || vx - k > bx1 || vy + k < by0 || vy - k > by1 {
            continue;
        }
        let dx_tbl = get_disk_spans(spans, r);
        let y_lo = (vy - k).max(by0);
        let y_hi = (vy + k).min(by1);
        for l in tlo as usize..=thi as usize {
            let Some(li) = find_li(l) else { continue };
            let l_off = li * plane_words;
            let r_off_base = li * bh;
            for y in y_lo..=y_hi {
                let dx_max = dx_tbl[(y - vy).unsigned_abs() as usize];
                if dx_max < 0 {
                    continue;
                }
                let xa = (vx - dx_max).max(bx0);
                let xb = (vx + dx_max).min(bx1);
                if xa <= xb {
                    let ry = (y - by0) as usize;
                    let rx0 = (xa - bx0) as usize;
                    let rx1 = (xb - bx0) as usize;
                    set_span(bm, l_off + ry * row_words, rx0, rx1);
                    if let Some((rlo, rhi)) = dirty_rows.as_mut() {
                        let idx = r_off_base + ry;
                        rlo[idx] = rlo[idx].min((rx0 >> 6) as u16);
                        rhi[idx] = rhi[idx].max((rx1 >> 6) as u16);
                    }
                }
            }
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_occ_cell(occ_k: &[AtomicU8], occ_c_k: &[AtomicU8], cw: usize, cw4: i32, ch4: i32, nl: usize,
                  l: usize, x: i32, y: i32, c: usize, add: bool) {
    let o = &occ_k[c];
    let old = o.load(Ordering::Relaxed);
    let new = if add { old.saturating_add(1) } else { old.saturating_sub(1) };
    o.store(new, Ordering::Relaxed);
    if x < cw4 && y < ch4 {
        if add && old == 0 {
            let co = &occ_c_k[((y as usize >> 2) * cw + (x as usize >> 2)) * nl + l];
            co.store(co.load(Ordering::Relaxed).saturating_add(1), Ordering::Relaxed);
        } else if !add && old == 1 && new == 0 {
            let co = &occ_c_k[((y as usize >> 2) * cw + (x as usize >> 2)) * nl + l];
            co.store(co.load(Ordering::Relaxed).saturating_sub(1), Ordering::Relaxed);
        }
    }
}

impl<'a> Ctx<'a> {
    /// the State slot of (routing layer, x, y) in tile-per-layer layout
    #[inline]
    pub fn sl(&self, l: usize, x: i32, y: i32) -> usize {
        state_idx(self.g.t(x as usize, y as usize), self.nl, l)
    }
    /// the via type for a hop between routing layers a and b: the cheapest that spans both (0, the through via, for
    /// pairs and when there are no others)
    pub fn via_t(&self, net: &NetR, a: u8, b: u8) -> usize {
        via_type_of(&self.vt, net.vpair > 0.0, a.min(b), a.max(b))
    }
    /// the via of path `pi` of a route: as via_of, but the plain through via for a path marked single (Route.single)
    pub fn via_of_p(&self, net: &NetR, route: &Route, pi: usize, t: usize) -> (usize, u16, f64, u16, u8, u8) {
        if t == 0 && route.single.get(pi).copied().unwrap_or(false) {
            (self.k_via, self.r_via, self.via_hw, self.r_hole, 0, (self.nl - 1) as u8)
        } else {
            self.via_of(net, t)
        }
    }
    /// a net's via of type t: (keep-out class, keep-out units, copper radius mm, hole units, routing layers lo..=hi)
    pub fn via_of(&self, net: &NetR, t: usize) -> (usize, u16, f64, u16, u8, u8) {
        if t == 0 {
            (net.vk, net.vr, net.vhw, net.vh, 0, (self.nl - 1) as u8)
        } else {
            let v = &self.vt[t];
            (v.k, v.r, v.hw, v.h, v.lo, v.hi)
        }
    }
    /// add / remove a route's keep-outs in parallel across all keep-out classes (each class k owns disjoint
    /// `st.occ[k]` and `st.occ_c[k]`, zero contention, local L1/L2 1-bit bitset dedupe with word-level span fill).
    pub fn stamp(&self, st: &State, net: &NetR, route: &Route, add: bool) {
        let prims = RoutePrims::extract(self, net, route);
        if prims.is_empty() {
            return;
        }
        let g = self.g;
        let nl = self.nl;
        let cw = st.cw;
        let cw4 = (st.cw << 2) as i32;
        let ch4 = (st.ch << 2) as i32;
        let ncls = self.classes.len();
        let stamp_class = |k: usize, scratch: &mut StampScratch| {
            let rk = self.classes[k].r;
            let pad = ((rk + prims.cu_max) / g.res).ceil() as i32 + 1;
            let bx0 = (prims.bbox.0 - pad).max(0);
            let by0 = (prims.bbox.1 - pad).max(0);
            let bx1 = (prims.bbox.2 + pad).min(g.w as i32 - 1);
            let by1 = (prims.bbox.3 + pad).min(g.h as i32 - 1);
            if bx0 > bx1 || by0 > by1 {
                return;
            }
            let layers = active_layers(prims.lmask, nl);
            if layers.is_empty() {
                return;
            }
            let bw = (bx1 - bx0 + 1) as usize;
            let bh = (by1 - by0 + 1) as usize;
            let row_words = bw.div_ceil(64);
            let plane_words = bh * row_words;
            let total_words = layers.len() * plane_words;
            scratch.prepare_a(total_words, layers.len() * bh);
            rasterize_prims_box(
                &prims, g.res, rk, (bx0, by0, bx1, by1), &layers, bw, bh, row_words,
                &mut scratch.bm_a, Some((&mut scratch.row_lo, &mut scratch.row_hi)), &mut scratch.spans,
            );
            let occ_k = &st.occ[k];
            let occ_c_k = &st.occ_c[k];
            for (li, &l) in layers.iter().enumerate() {
                let l_off = li * plane_words;
                let r_off_base = li * bh;
                for ry in 0..bh {
                    let wlo = scratch.row_lo[r_off_base + ry] as usize;
                    let whi = scratch.row_hi[r_off_base + ry] as usize;
                    if wlo > whi {
                        continue;
                    }
                    let y = by0 + ry as i32;
                    let row_off = l_off + ry * row_words;
                    for wi in wlo..=whi {
                        let mut word = scratch.bm_a[row_off + wi];
                        while word != 0 {
                            let tz = word.trailing_zeros() as usize;
                            word &= word - 1;
                            let x = bx0 + ((wi << 6) + tz) as i32;
                            let c = state_idx(g.t(x as usize, y as usize), nl, l);
                            apply_occ_cell(occ_k, occ_c_k, cw, cw4, ch4, nl, l, x, y, c, add);
                        }
                    }
                }
            }
        };
        if ncls <= 1 {
            let mut sc = StampScratch::default();
            for k in 0..ncls {
                stamp_class(k, &mut sc);
            }
        } else {
            (0..ncls).into_par_iter().for_each_init(StampScratch::default, |sc, k| {
                stamp_class(k, sc);
            });
        }
    }

    /// Exact local-bbox differential stamping from route `from` to route `to` when all differing copper lies
    /// inside `wins` (e.g. `old -> pp.keep` and `pp.keep -> new_route`). Only cells inside `wins` inflated by
    /// `r_k + cu_max` are rasterized and only cells where `footprint_k(from) != footprint_k(to)` update `st.occ`
    /// and `st.occ_c` — 100% bit-for-bit identical to `stamp(from, false) + stamp(to, true)`.
    /// When `record_delta` is true, returns the exact per-class cell deltas for O(delta) rollback via
    /// `apply_patch_delta_rev`.
    pub fn stamp_patch_diff(&self, st: &State, net: &NetR, from: &Route, to: &Route,
                            wins: &[(i32, i32, i32, i32)], record_delta: bool) -> PatchStampDelta {
        let p_from = RoutePrims::extract(self, net, from);
        let p_to = RoutePrims::extract(self, net, to);
        let ncls = self.classes.len();
        if wins.is_empty() || (p_from.is_empty() && p_to.is_empty()) {
            return PatchStampDelta { per_class: Vec::new() };
        }
        let g = self.g;
        let nl = self.nl;
        let cw = st.cw;
        let cw4 = (st.cw << 2) as i32;
        let ch4 = (st.ch << 2) as i32;
        let cu_max = p_from.cu_max.max(p_to.cu_max);
        let vpair_pad = net.vpair.ceil() as i32;
        let layers = active_layers(p_from.lmask | p_to.lmask, nl);
        if layers.is_empty() {
            return PatchStampDelta { per_class: Vec::new() };
        }

        let diff_class = |k: usize, sc: &mut StampScratch| -> Vec<(u8, i32, i32, usize, bool)> {
            let rk = self.classes[k].r;
            let pad = ((rk + cu_max) / g.res).ceil() as i32 + vpair_pad + 2;
            let dirty = merge_inflated_boxes(wins, pad, g.w as i32 - 1, g.h as i32 - 1);
            let occ_k = &st.occ[k];
            let occ_c_k = &st.occ_c[k];
            let mut delta: Vec<(u8, i32, i32, usize, bool)> = Vec::new();
            for db in dirty {
                let (bx0, by0, bx1, by1) = db;
                let bw = (bx1 - bx0 + 1) as usize;
                let bh = (by1 - by0 + 1) as usize;
                let row_words = bw.div_ceil(64);
                let plane_words = bh * row_words;
                let total_words = layers.len() * plane_words;
                sc.prepare_ab(total_words);
                rasterize_prims_box(&p_from, g.res, rk, db, &layers, bw, bh, row_words, &mut sc.bm_a, None, &mut sc.spans);
                rasterize_prims_box(&p_to, g.res, rk, db, &layers, bw, bh, row_words, &mut sc.bm_b, None, &mut sc.spans);
                for (li, &l) in layers.iter().enumerate() {
                    let l_off = li * plane_words;
                    for ry in 0..bh {
                        let y = by0 + ry as i32;
                        let row_off = l_off + ry * row_words;
                        for wi in 0..row_words {
                            let wa = sc.bm_a[row_off + wi];
                            let wb = sc.bm_b[row_off + wi];
                            if wa == wb {
                                continue;
                            }
                            let mut rem = wa & !wb;
                            while rem != 0 {
                                let tz = rem.trailing_zeros() as usize;
                                rem &= rem - 1;
                                let x = bx0 + ((wi << 6) + tz) as i32;
                                let c = state_idx(g.t(x as usize, y as usize), nl, l);
                                apply_occ_cell(occ_k, occ_c_k, cw, cw4, ch4, nl, l, x, y, c, false);
                                if record_delta {
                                    delta.push((l as u8, x, y, c, false));
                                }
                            }
                            let mut add_m = wb & !wa;
                            while add_m != 0 {
                                let tz = add_m.trailing_zeros() as usize;
                                add_m &= add_m - 1;
                                let x = bx0 + ((wi << 6) + tz) as i32;
                                let c = state_idx(g.t(x as usize, y as usize), nl, l);
                                apply_occ_cell(occ_k, occ_c_k, cw, cw4, ch4, nl, l, x, y, c, true);
                                if record_delta {
                                    delta.push((l as u8, x, y, c, true));
                                }
                            }
                        }
                    }
                }
            }
            delta
        };

        let per_class = if ncls <= 1 {
            let mut sc = StampScratch::default();
            (0..ncls).map(|k| diff_class(k, &mut sc)).collect()
        } else {
            (0..ncls).into_par_iter().map_init(StampScratch::default, |sc, k| diff_class(k, sc)).collect()
        };
        PatchStampDelta { per_class: if record_delta { per_class } else { Vec::new() } }
    }

    /// Roll back a recorded `PatchStampDelta` (reversing `old -> keep` back to `old` in O(delta) time).
    pub fn apply_patch_delta_rev(&self, st: &State, delta: &PatchStampDelta) {
        if delta.per_class.is_empty() {
            return;
        }
        let nl = self.nl;
        let cw = st.cw;
        let cw4 = (st.cw << 2) as i32;
        let ch4 = (st.ch << 2) as i32;
        let apply_k = |k: usize| {
            let entries = &delta.per_class[k];
            if entries.is_empty() {
                return;
            }
            let occ_k = &st.occ[k];
            let occ_c_k = &st.occ_c[k];
            for &(l, x, y, c, was_added) in entries {
                apply_occ_cell(occ_k, occ_c_k, cw, cw4, ch4, nl, l as usize, x, y, c, !was_added);
            }
        };
        if delta.per_class.len() <= 1 {
            for k in 0..delta.per_class.len() {
                apply_k(k);
            }
        } else {
            (0..delta.per_class.len()).into_par_iter().for_each(apply_k);
        }
    }

    /// nodes of the route that overlap other nets' keep-outs (the route stamped: self counts once)
    pub fn conflicts(&self, st: &State, net: &NetR, route: &Route) -> Vec<(u8, i32, i32, bool)> {
        self.hits(st, net, route, 2)
    }

    fn hits(&self, st: &State, net: &NetR, route: &Route, thr: u8) -> Vec<(u8, i32, i32, bool)> {
        let n = self.g.n();
        let mut out = Vec::new();
        for (pi, p) in route.paths.iter().enumerate() {
            for (i, a) in p.iter().enumerate() {
                let c = a.l as usize * n + a.y as usize * self.g.w + a.x as usize;
                let k = if a.narrow { net.k_neck } else { net.k_full };
                if st.o(k, self.sl(a.l as usize, a.x, a.y)) >= thr && !net.is_deep(c) {
                    out.push((a.l, a.x, a.y, false));
                }
                // via (a pair middle's via pair: through vias)
                if net.vpair > 0.0 && i + 1 < p.len() && p[i + 1].l != a.l {
                    for (x, y) in vpair_cells(a.x, a.y, step_dir(p, i), net.vpair) {
                        if (0..self.nl).any(|l| st.o(net.vk, self.sl(l, x, y)) >= thr) {
                            out.push((a.l, x, y, true));
                        }
                    }
                }
            }
            if net.vpair == 0.0 {
                for (x, y, lo, hi) in path_vias(p) {
                    let (k, _, _, _, tlo, thi) = self.via_of_p(net, route, pi, self.via_t(net, lo, hi));
                    if (tlo..=thi).any(|l| st.o(k, self.sl(l as usize, x, y)) >= thr) {
                        // one entry per hop at the cell (as before: the cell's nodes)
                        let hops = p.windows(2).filter(|w| w[0].l != w[1].l && (w[0].x, w[0].y) == (x, y) && (w[1].x, w[1].y) == (x, y)).count();
                        for _ in 0..hops {
                            out.push((lo, x, y, true));
                        }
                    }
                }
            }
        }
        out
    }
}

/// the cells (routing layer, x, y) within class k's keep-out of a route's copper - its centreline runs, lone nodes and
/// vias (a pair middle's via pairs) - as Ctx::footprint stamps them (cells may repeat; test oracle)
#[cfg(test)]
pub(super) fn foot_cells(ctx: &Ctx, net: &NetR, route: &Route, k: usize, visit: &mut dyn FnMut(usize, i32, i32)) {
    let g = ctx.g;
    let rk = ctx.classes[k].r;
    let disk = |l: usize, x: i32, y: i32, r: f64, visit: &mut dyn FnMut(usize, i32, i32)| {
        let kk = r.ceil() as i32;
        for dy in -kk..=kk {
            for dx in -kk..=kk {
                let (xx, yy) = (x + dx, y + dy);
                if xx >= 0 && yy >= 0 && xx < g.w as i32 && yy < g.h as i32 && ((dx * dx + dy * dy) as f64) < r * r {
                    visit(l, xx, yy);
                }
            }
        }
    };
    for (pi, p) in route.paths.iter().enumerate() {
        let (rs, vias) = runs(p);
        for (l, a, b, nar) in rs {
            let hw = if nar { net.wn } else { net.w } / 2.0;
            let r = (rk + hw) / g.res;
            let (ax, ay, bx, by) = (a.0 as f64, a.1 as f64, b.0 as f64, b.1 as f64);
            let r2 = r * r;
            let x0 = ((ax.min(bx) - r).floor() as i32).max(0);
            let x1 = ((ax.max(bx) + r).ceil() as i32).min(g.w as i32 - 1);
            let y0 = ((ay.min(by) - r).floor() as i32).max(0);
            let y1 = ((ay.max(by) + r).ceil() as i32).min(g.h as i32 - 1);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    if seg_dist2(x as f64, y as f64, ax, ay, bx, by) < r2 {
                        visit(l as usize, x, y);
                    }
                }
            }
        }
        if p.len() == 1 {
            let a = p[0];
            let hw = if a.narrow { net.wn } else { net.w } / 2.0;
            disk(a.l as usize, a.x, a.y, (rk + hw) / g.res, visit);
        }
        let r = (rk + net.vhw) / g.res;
        if net.vpair > 0.0 {
            for i in 0..p.len().saturating_sub(1) {
                if p[i].l != p[i + 1].l && (p[i].x, p[i].y) == (p[i + 1].x, p[i + 1].y) {
                    for (x, y) in vpair_cells(p[i].x, p[i].y, step_dir(p, i), net.vpair) {
                        for l in 0..ctx.nl {
                            disk(l, x, y, r, visit);
                        }
                    }
                }
            }
        } else {
            let _ = (&vias, r);
            for (x, y, lo, hi) in path_vias(p) {
                let (_, _, hw, _, tlo, thi) = ctx.via_of_p(net, route, pi, ctx.via_t(net, lo, hi));
                for l in tlo as usize..=thi as usize {
                    disk(l, x, y, (rk + hw) / g.res, visit);
                }
            }
        }
    }
}

/// a route's copper as primitives in cells: segments (layer, a, b, half width) and via disks (centre, radius, routing
/// layers lo..=hi)
#[allow(clippy::type_complexity)]
pub(super) fn copper_prims(ctx: &Ctx, net: &NetR, route: &Route) -> (Vec<(u8, (f64, f64), (f64, f64), f64)>, Vec<((f64, f64), f64, u8, u8)>) {
    let res = ctx.g.res;
    let (mut segs, mut vias) = (Vec::new(), Vec::new());
    for (pi, p) in route.paths.iter().enumerate() {
        let (rs, vs) = runs(p);
        for (l, a, b, nar) in rs {
            segs.push((l, (a.0 as f64, a.1 as f64), (b.0 as f64, b.1 as f64), if nar { net.wn } else { net.w } / 2.0 / res));
        }
        if p.len() == 1 {
            let a = p[0];
            segs.push((a.l, (a.x as f64, a.y as f64), (a.x as f64, a.y as f64), if a.narrow { net.wn } else { net.w } / 2.0 / res));
        }
        if net.vpair > 0.0 {
            for i in 0..p.len().saturating_sub(1) {
                if p[i].l != p[i + 1].l && (p[i].x, p[i].y) == (p[i + 1].x, p[i + 1].y) {
                    for (x, y) in vpair_cells(p[i].x, p[i].y, step_dir(p, i), net.vpair) {
                        vias.push(((x as f64, y as f64), net.vhw / res, 0, (ctx.nl - 1) as u8));
                    }
                }
            }
        } else {
            let _ = &vs;
            for (x, y, lo, hi) in path_vias(p) {
                let (_, _, hw, _, tlo, thi) = ctx.via_of_p(net, route, pi, ctx.via_t(net, lo, hi));
                vias.push(((x as f64, y as f64), hw / res, tlo, thi));
            }
        }
    }
    (segs, vias)
}

/// does route a (of net a) come within its keep-out of route b's copper? (a's centreline / vias against b's copper,
/// as the occupancy rasters count it, plus a cell of slack)
pub(super) fn touches(ctx: &Ctx, na: &NetR, ra: &Route, nb: &NetR, rb: &Route) -> bool {
    let res = ctx.g.res;
    let (bs, bv) = copper_prims(ctx, nb, rb);
    let rva = ctx.classes[na.vk].r / res + 1.0;
    for p in &ra.paths {
        let (rs, vs) = runs(p);
        let mut cs: Vec<(u8, (f64, f64), (f64, f64), f64)> = rs.iter().map(|&(l, a, b, nar)| {
            (l, (a.0 as f64, a.1 as f64), (b.0 as f64, b.1 as f64), ctx.classes[if nar { na.k_neck } else { na.k_full }].r / res + 1.0)
        }).collect();
        if p.len() == 1 {
            cs.push((p[0].l, (p[0].x as f64, p[0].y as f64), (p[0].x as f64, p[0].y as f64), ctx.classes[na.k_full].r / res + 1.0));
        }
        for &(l, a0, a1, r) in &cs {
            if bs.iter().any(|&(lb, b0, b1, hw)| lb == l && seg_seg_dist([a0.0, a0.1], [a1.0, a1.1], [b0.0, b0.1], [b1.0, b1.1]) < r + hw)
                || bv.iter().any(|&(c, vr, lo, hi)| l >= lo && l <= hi && seg_dist(c.0, c.1, a0.0, a0.1, a1.0, a1.1) < r + vr) {
                return true;
            }
        }
        let va: Vec<(f64, f64)> = if na.vpair > 0.0 {
            (0..p.len().saturating_sub(1)).filter(|&i| p[i].l != p[i + 1].l && (p[i].x, p[i].y) == (p[i + 1].x, p[i + 1].y))
                .flat_map(|i| vpair_cells(p[i].x, p[i].y, step_dir(p, i), na.vpair)).map(|(x, y)| (x as f64, y as f64)).collect()
        } else {
            vs.iter().map(|&(x, y)| (x as f64, y as f64)).collect()
        };
        for c in va {
            if bs.iter().any(|&(_, b0, b1, hw)| seg_dist(c.0, c.1, b0.0, b0.1, b1.0, b1.1) < rva + hw)
                || bv.iter().any(|&(d, vr, _, _)| (c.0 - d.0).hypot(c.1 - d.1) < rva + vr) {
                return true;
            }
        }
    }
    false
}
