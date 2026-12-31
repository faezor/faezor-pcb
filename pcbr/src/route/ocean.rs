//! Exact route witness validation and 4x4 free-space Ocean connected-component shortcut.

use super::fast_grid::{VIA_ANY_OK, VIA_HARD_NO};
use super::search::{hk, widen_copy, DHeap};
use super::{path_vias, Ctx, NetR, Node, Route, DIRS};
use rayon::prelude::*;

/// Inclusive fine-cell 2D bounding box of all nodes in a route.
pub fn route_bbox(r: &Route) -> (i32, i32, i32, i32) {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for p in &r.paths {
        for nd in p {
            x0 = x0.min(nd.x);
            y0 = y0.min(nd.y);
            x1 = x1.max(nd.x);
            y1 = y1.max(nd.y);
        }
    }
    (x0, y0, x1, y1)
}

#[inline]
fn track_ok_exact(ctx: &Ctx, net: &NetR, l: usize, x: i32, y: i32) -> Option<bool> {
    let g = ctx.g;
    if x < 0 || y < 0 || (x as usize) >= g.w || (y as usize) >= g.h || l >= ctx.nl {
        return None;
    }
    let n = g.n();
    if !net.nogo.is_empty() && net.nogo.contains(&((l * n + y as usize * g.w + x as usize) as u64)) {
        return None;
    }
    let in_nwin = !net.neck.is_empty() && x >= net.nwin.0 && y >= net.nwin.1 && x <= net.nwin.2 && y <= net.nwin.3;
    if (net.lmask >> l) & 1 == 0 && !(in_nwin && net.in_neck(x, y)) {
        return None;
    }
    let t = g.t(x as usize, y as usize);
    let kt = &ctx.f.keep_tr[l];
    let d = if kt.is_empty() {
        ctx.f.at_t(t, l).foreign(net.label)
    } else {
        ctx.f.at_t(t, l).foreign(net.label).min(kt[t])
    };
    if d >= net.r_full {
        Some(false)
    } else if d >= net.r_neck && in_nwin && net.in_neck(x, y) {
        Some(true)
    } else {
        None
    }
}

#[inline]
fn via_ok_exact(ctx: &Ctx, net: &NetR, r: &Route, pi: usize, x: i32, y: i32, lo: u8, hi: u8) -> bool {
    let g = ctx.g;
    if !net.via_mult.is_finite() || x < 0 || y < 0 || (x as usize) >= g.w || (y as usize) >= g.h {
        return false;
    }
    let vt_idx = if ctx.vt.len() > 1 { ctx.via_t(net, lo, hi) } else { 0 };
    let (_, r_, hw, h, tlo, thi) = ctx.via_of_p(net, r, pi, vt_idx);
    let smd_r = if vt_idx == 0 { hw - ctx.via_over } else { ctx.vt[vt_idx].d / 2.0 };
    let (cu0, cu1) = if vt_idx == 0 { (0, usize::MAX) } else { (ctx.vt[vt_idx].top, ctx.vt[vt_idx].bottom) };
    let t = g.t(x as usize, y as usize);
    ctx.f.hole[t] >= h
        && ctx.f.off_smd(&g, t, smd_r)
        && (tlo..=thi).all(|l| ctx.f.at_t(t, l as usize).foreign(net.label) >= r_)
        && ctx.f.off_kept(t, net.label, r_, cu0, cu1)
        && ctx.f.off_pth(t, net.label, h)
}

/// Fast O(path_len) exact witness validator for a `Route` previously produced on the same `NetR`
/// against an empty `State` (`hard = true`). Validates every node's track clearance/neck/lmask/edge/nogo
/// and every via's hole/SMD/clearance/kept-fill/PTH legality against `ctx.f`.
/// Conservatively rejects `rim_starts > 0` or `vpair > 0` (caller falls back to exact `route_net`).
pub fn witness_valid(ctx: &Ctx, net: &NetR, r: &Route) -> bool {
    if r.paths.is_empty() || net.vpair > 0.0 || r.rim_starts > 0 {
        return false;
    }
    let g = ctx.g;
    let nl = ctx.nl;
    for (pi, p) in r.paths.iter().enumerate() {
        if p.is_empty() {
            return false;
        }
        for (k, nd) in p.iter().enumerate() {
            if track_ok_exact(ctx, net, nd.l as usize, nd.x, nd.y).is_none() {
                return false;
            }
            if k > 0 {
                if let Some(eb) = &net.edge {
                    let c2 = nd.y as usize * g.w + nd.x as usize;
                    if (eb[c2 >> 6] >> (c2 & 63)) & 1 == 1 {
                        return false;
                    }
                }
            }
        }
        for (x, y, lo, hi) in path_vias(p) {
            if !via_ok_exact(ctx, net, r, pi, x, y, lo, hi) {
                return false;
            }
        }
    }
    if let Some(vg) = &net.via_goal {
        if r.paths.len() != 1 || !net.via_mult.is_finite() {
            return false;
        }
        let last = r.paths[0].last().unwrap();
        let c2 = last.y as usize * g.w + last.x as usize;
        if (vg[c2 >> 6] >> (c2 & 63)) & 1 == 0 {
            return false;
        }
        let t = g.t(last.x as usize, last.y as usize);
        let smd_r = net.vhw - ctx.via_over;
        if !(ctx.f.hole[t] >= net.vh
            && ctx.f.off_smd(&g, t, smd_r)
            && (0..nl).all(|l| ctx.f.at_t(t, l).foreign(net.label) >= net.vr)
            && ctx.f.off_kept(t, net.label, net.vr, 0, usize::MAX)
            && ctx.f.off_pth(t, net.label, net.vh))
        {
            return false;
        }
    }
    true
}

#[inline]
fn dir_of(dx: i32, dy: i32) -> Option<u8> {
    for (i, &(ox, oy)) in DIRS.iter().enumerate() {
        if dx == ox && dy == oy {
            return Some(i as u8);
        }
    }
    None
}

/// Full formal witness certification: checks `witness_valid` PLUS 8-neighbor/via step structure,
/// `<= 90°` planar turn angles, `via_gap_steps`, global pairwise `own_via_c` spacing across all paths,
/// and exact island connectivity into a single connected component.
pub fn witness_valid_strict(ctx: &Ctx, net: &NetR, r: &Route) -> bool {
    if !witness_valid(ctx, net, r) {
        return false;
    }
    let g = ctx.g;
    let grp = 2.0 * (net.vhw - ctx.via_hw).max(0.0) / g.res;
    let own_c = ctx.own_via_c + grp;
    let own_c2 = own_c * own_c;
    let gap_steps = ctx.via_gap_steps as u32 + grp.ceil() as u32;
    let mut all_vias: Vec<(i32, i32)> = Vec::new();
    for p in &r.paths {
        let mut prev_dir: u8 = 255;
        let mut since: u32 = 255;
        let mut i = 0;
        while i + 1 < p.len() {
            let (a, b) = (p[i], p[i + 1]);
            if a.l == b.l {
                let Some(d) = dir_of(b.x - a.x, b.y - a.y) else { return false };
                if prev_dir < 8 {
                    let t = (d as i32 - prev_dir as i32).rem_euclid(8);
                    let t = t.min(8 - t);
                    if t >= 3 {
                        return false;
                    }
                }
                prev_dir = d;
                since = since.saturating_add(1);
                i += 1;
            } else if a.x == b.x && a.y == b.y {
                if since < gap_steps || (net.lmask >> b.l) & 1 == 0 {
                    return false;
                }
                // Collapse multi-hop at same (x, y) if any
                let mut j = i + 1;
                while j + 1 < p.len() && p[j + 1].x == a.x && p[j + 1].y == a.y {
                    if (net.lmask >> p[j + 1].l) & 1 == 0 {
                        return false;
                    }
                    j += 1;
                }
                all_vias.push((a.x, a.y));
                since = 0;
                i = j;
            } else {
                return false;
            }
        }
    }
    all_vias.sort_unstable();
    all_vias.dedup();
    for i in 0..all_vias.len() {
        for j in (i + 1)..all_vias.len() {
            let dx = (all_vias[i].0 - all_vias[j].0) as f64;
            let dy = (all_vias[i].1 - all_vias[j].1) as f64;
            if dx * dx + dy * dy < own_c2 {
                return false;
            }
        }
    }
    if net.via_goal.is_none() && net.islands.len() >= 2 {
        let ni = net.islands.len();
        let mut par: Vec<usize> = (0..ni).collect();
        fn find(par: &mut [usize], mut x: usize) -> usize {
            while par[x] != x {
                par[x] = par[par[x]];
                x = par[x];
            }
            x
        }
        for p in &r.paths {
            let a = p[0];
            let b = *p.last().unwrap();
            let ca = (a.l, (a.y as usize * g.w + a.x as usize) as u32);
            let cb = (b.l, (b.y as usize * g.w + b.x as usize) as u32);
            let Some(ia) = net.islands.iter().position(|isl| isl.contains(&ca)) else { return false };
            let Some(ib) = net.islands.iter().position(|isl| isl.contains(&cb)) else { return false };
            let (ra, rb) = (find(&mut par, ia), find(&mut par, ib));
            if ra != rb {
                par[ra] = rb;
            }
        }
        let r0 = find(&mut par, 0);
        if (1..ni).any(|i| find(&mut par, i) != r0) {
            return false;
        }
    }
    true
}

/// Shared free-space ("Ocean") class key for standard single-via nets.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct OceanKey {
    pub r_full: u16,
    pub vr: u16,
    pub vh: u16,
    pub smd_r_bits: u64,
    pub lmask: u32,
}

/// Returns `Some(OceanKey)` iff `net` is eligible for the shared free-space connected-component shortcut.
pub fn ocean_key(ctx: &Ctx, net: &NetR) -> Option<OceanKey> {
    if net.vpair > 0.0
        || net.via_goal.is_some()
        || !net.trunk.is_empty()
        || !net.via_mult.is_finite()
        || !net.nogo.is_empty()
        || net.edge.is_some()
        || !net.src_dir.is_empty()
        || net.islands.len() < 2
        || ctx.nl > 8
        || ctx.fast.cw == 0
        || ctx.fast.ch == 0
        || ctx.g.w >= 8192
        || ctx.g.h >= 8192
    {
        return None;
    }
    let smd_r = net.vhw - ctx.via_over;
    let lmask = net.lmask & ((1u32 << ctx.nl) - 1);
    if lmask == 0 {
        return None;
    }
    Some(OceanKey { r_full: net.r_full, vr: net.vr, vh: net.vh, smd_r_bits: smd_r.to_bits(), lmask })
}

/// Connected-component map of strictly-open 4x4 supercells shared by all nets of an `OceanKey` class.
/// Every cell in a `comp2d` block has `d1.min(keep_tr) >= r_full` for ALL nets, and every vertical
/// bridge in `comp3d` passes `via_all_ok` for ALL nets (through-via only when `ctx.vt.len() <= 1`).
pub struct OceanMap {
    pub cw: usize,
    pub ch: usize,
    pub nl: usize,
    pub comp2d: Vec<u32>,
    pub comp3d: Vec<u32>,
    pub via_ok_blk: Vec<u8>,
    pub big_c3d: u32,
    pub dist_to_big: Vec<u16>,
}

impl OceanMap {
    pub fn build(ctx: &Ctx, key: OceanKey) -> OceanMap {
        let g = ctx.g;
        let nl = ctx.nl;
        let cw = ctx.fast.cw;
        let ch = ctx.fast.ch;
        let n2 = cw * ch;
        let smd_r = f64::from_bits(key.smd_r_bits);
        let use_fast_via = key.vr <= ctx.fast.r_via_std && key.vh <= ctx.fast.r_hole_std && smd_r <= ctx.fast.smd_r_std + 1e-9;
        let allow_3d_via = ctx.vt.len() <= 1;

        // 1. Per-block via_all_ok at block corner (4*cx, 4*cy)
        let mut via_ok_blk = vec![0u8; n2];
        if allow_3d_via {
            via_ok_blk.par_chunks_mut(cw).enumerate().for_each(|(cy, row)| {
                let y0 = cy << 2;
                for cx in 0..cw {
                    let t = g.t(cx << 2, y0);
                    let ok = if use_fast_via {
                        (ctx.fast.via_flag(t) & VIA_ANY_OK) != 0
                    } else {
                        ctx.f.hole[t] >= key.vh
                            && ctx.f.off_smd(&g, t, smd_r)
                            && (0..nl).all(|l| ctx.f.at_t(t, l).d1 >= key.vr)
                            && ctx.f.off_kept_any(t, key.vr)
                            && ctx.f.off_pth_any(t, key.vh)
                    };
                    if ok {
                        row[cx] = 1;
                    }
                }
            });
        }

        // 2. Per-layer 2D 4-connected components over strictly-open 4x4 blocks (in parallel across layers)
        let layer_comps: Vec<(Vec<u32>, u32)> = (0..nl).into_par_iter().map(|l| {
            let mut c2 = vec![0u32; n2];
            if (key.lmask >> l) & 1 == 0 {
                return (c2, 0);
            }
            let cm = &ctx.fast.coarse_min_d1;
            let mut q: Vec<usize> = Vec::new();
            let mut next_id = 0u32;
            for i in 0..n2 {
                if c2[i] != 0 || cm[i * nl + l] < key.r_full {
                    continue;
                }
                next_id += 1;
                c2[i] = next_id;
                q.clear();
                q.push(i);
                let mut head = 0;
                while head < q.len() {
                    let u = q[head];
                    head += 1;
                    let ux = u % cw;
                    let uy = u / cw;
                    if ux > 0 {
                        let v = u - 1;
                        if c2[v] == 0 && cm[v * nl + l] >= key.r_full {
                            c2[v] = next_id;
                            q.push(v);
                        }
                    }
                    if ux + 1 < cw {
                        let v = u + 1;
                        if c2[v] == 0 && cm[v * nl + l] >= key.r_full {
                            c2[v] = next_id;
                            q.push(v);
                        }
                    }
                    if uy > 0 {
                        let v = u - cw;
                        if c2[v] == 0 && cm[v * nl + l] >= key.r_full {
                            c2[v] = next_id;
                            q.push(v);
                        }
                    }
                    if uy + 1 < ch {
                        let v = u + cw;
                        if c2[v] == 0 && cm[v * nl + l] >= key.r_full {
                            c2[v] = next_id;
                            q.push(v);
                        }
                    }
                }
            }
            (c2, next_id)
        }).collect();

        // Assign contiguous global 2D component IDs starting from 1
        let mut offsets = vec![0u32; nl];
        let mut total_c2 = 0u32;
        for l in 0..nl {
            offsets[l] = total_c2;
            total_c2 += layer_comps[l].1;
        }
        let mut comp2d = vec![0u32; n2 * nl];
        let mut c2_size = vec![0u32; total_c2 as usize + 1];
        for i in 0..n2 {
            let base = i * nl;
            for l in 0..nl {
                let id = layer_comps[l].0[i];
                if id != 0 {
                    let gid = offsets[l] + id;
                    comp2d[base + l] = gid;
                    c2_size[gid as usize] += 1;
                }
            }
        }

        // 3. Merge 2D components across layers via via_ok_blk into 3D components
        let mut uf: Vec<u32> = (0..=total_c2).collect();
        fn ufind(uf: &mut [u32], mut x: u32) -> u32 {
            while uf[x as usize] != x {
                let p = uf[x as usize];
                uf[x as usize] = uf[p as usize];
                x = p;
            }
            x
        }
        if allow_3d_via && total_c2 > 0 {
            for i in 0..n2 {
                if via_ok_blk[i] == 0 {
                    continue;
                }
                let base = i * nl;
                let mut first = 0u32;
                for l in 0..nl {
                    let c = comp2d[base + l];
                    if c != 0 {
                        if first == 0 {
                            first = ufind(&mut uf, c);
                        } else {
                            let r = ufind(&mut uf, c);
                            if r != first {
                                uf[r as usize] = first;
                            }
                        }
                    }
                }
            }
        }
        let mut comp3d = vec![0u32; total_c2 as usize + 1];
        let mut c3_size = vec![0u64; total_c2 as usize + 1];
        for id in 1..=total_c2 {
            let r = ufind(&mut uf, id);
            comp3d[id as usize] = r;
            c3_size[r as usize] += c2_size[id as usize] as u64;
        }
        let (mut big_c3d, mut big_sz) = (0u32, 0u64);
        for (id, &sz) in c3_size.iter().enumerate().skip(1) {
            if sz > big_sz {
                big_sz = sz;
                big_c3d = id as u32;
            }
        }
        if big_sz < 64 {
            big_c3d = 0;
        }

        // 4. Per-layer 2-pass 3-4 chamfer distance (in coarse blocks * 3) to nearest block in big_c3d on layer l
        //    (or via-accessible block with another layer in big_c3d, seeded slightly higher so same-layer escape is preferred)
        const INF: u16 = 60_000;
        let dist_to_big: Vec<u16> = if big_c3d == 0 {
            vec![INF; nl * n2]
        } else {
            let any_big_via: Vec<u8> = if allow_3d_via {
                (0..n2).map(|i| {
                    if via_ok_blk[i] == 0 {
                        return 0;
                    }
                    let base = i * nl;
                    for ol in 0..nl {
                        let c = comp2d[base + ol];
                        if c != 0 && comp3d[c as usize] == big_c3d {
                            return 1;
                        }
                    }
                    0
                }).collect()
            } else {
                vec![0u8; n2]
            };
            let per_l: Vec<Vec<u16>> = (0..nl).into_par_iter().map(|l| {
                let mut dl = vec![INF; n2];
                for i in 0..n2 {
                    let c = comp2d[i * nl + l];
                    if c != 0 && comp3d[c as usize] == big_c3d {
                        dl[i] = 0;
                    } else if any_big_via[i] != 0 {
                        dl[i] = 6;
                    }
                }
                for y in 0..ch {
                    let r = y * cw;
                    for x in 0..cw {
                        let i = r + x;
                        let mut d = dl[i];
                        if x > 0 {
                            d = d.min(dl[i - 1].saturating_add(3));
                        }
                        if y > 0 {
                            let u = i - cw;
                            d = d.min(dl[u].saturating_add(3));
                            if x > 0 {
                                d = d.min(dl[u - 1].saturating_add(4));
                            }
                            if x + 1 < cw {
                                d = d.min(dl[u + 1].saturating_add(4));
                            }
                        }
                        dl[i] = d;
                    }
                }
                for y in (0..ch).rev() {
                    let r = y * cw;
                    for x in (0..cw).rev() {
                        let i = r + x;
                        let mut d = dl[i];
                        if x + 1 < cw {
                            d = d.min(dl[i + 1].saturating_add(3));
                        }
                        if y + 1 < ch {
                            let dn = i + cw;
                            d = d.min(dl[dn].saturating_add(3));
                            if x > 0 {
                                d = d.min(dl[dn - 1].saturating_add(4));
                            }
                            if x + 1 < cw {
                                d = d.min(dl[dn + 1].saturating_add(4));
                            }
                        }
                        dl[i] = d;
                    }
                }
                dl
            }).collect();
            let mut flat = Vec::with_capacity(nl * n2);
            for dl in per_l {
                flat.extend(dl);
            }
            flat
        };
        OceanMap { cw, ch, nl, comp2d, comp3d, via_ok_blk, big_c3d, dist_to_big }
    }

    #[inline]
    pub fn in_big(&self, cx: usize, cy: usize, l: usize) -> bool {
        if self.big_c3d == 0 || cx >= self.cw || cy >= self.ch {
            return false;
        }
        let c = self.comp2d[(cy * self.cw + cx) * self.nl + l];
        c != 0 && self.comp3d[c as usize] == self.big_c3d
    }
}

const ESC_TBL_BITS: usize = 20; // 1_048_576 slots (~8 MB per worker, freed after walled_in_fast)
const ESC_TBL_LEN: usize = 1 << ESC_TBL_BITS;
const ESC_TBL_MASK: usize = ESC_TBL_LEN - 1;
const ESC_CAP: usize = 65_536;
const BRIDGE_CAP: usize = 524_288;

#[derive(Clone, Copy)]
struct EscNode {
    key: u32,
    parent: u32,
    g: f32,
    dir: u8,
    since: u8,
    narrow: bool,
    closed: bool,
}

/// Reusable per-thread scratch for Ocean escape & coarse bridge searches (zero 1 GB allocs!).
pub struct OceanScratch {
    tbl_key: Vec<u32>,
    tbl_idx: Vec<u32>,
    used_slots: Vec<u32>,
    nodes: Vec<EscNode>,
    heap: DHeap,
}

impl Default for OceanScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl OceanScratch {
    pub fn new() -> Self {
        OceanScratch {
            tbl_key: vec![u32::MAX; ESC_TBL_LEN],
            tbl_idx: vec![0; ESC_TBL_LEN],
            used_slots: Vec::with_capacity(4096),
            nodes: Vec::with_capacity(4096),
            heap: DHeap::default(),
        }
    }
    fn clear(&mut self) {
        for &s in &self.used_slots {
            self.tbl_key[s as usize] = u32::MAX;
        }
        self.used_slots.clear();
        self.nodes.clear();
        self.heap.clear();
    }
    #[inline]
    fn get_or_insert(&mut self, key: u32, cap: usize) -> Option<(usize, bool)> {
        let mut idx = (key.wrapping_mul(0x9E37_79B1) >> (32 - ESC_TBL_BITS)) as usize;
        loop {
            let k = self.tbl_key[idx];
            if k == key {
                return Some((self.tbl_idx[idx] as usize, false));
            }
            if k == u32::MAX {
                if self.nodes.len() >= cap {
                    return None;
                }
                let ni = self.nodes.len();
                self.tbl_key[idx] = key;
                self.tbl_idx[idx] = ni as u32;
                self.used_slots.push(idx as u32);
                self.nodes.push(EscNode { key, parent: u32::MAX, g: f32::INFINITY, dir: 255, since: 255, narrow: false, closed: false });
                return Some((ni, true));
            }
            idx = (idx + 1) & ESC_TBL_MASK;
        }
    }
}

#[inline]
fn esc_key(l: usize, x: i32, y: i32) -> u32 {
    ((l as u32) << 26) | ((y as u32) << 13) | (x as u32)
}

#[inline]
fn esc_unpack(k: u32) -> (usize, i32, i32) {
    ((k >> 26) as usize, (k & 0x1FFF) as i32, ((k >> 13) & 0x1FFF) as i32)
}

/// Guided fine-grid A* from island `isl` to the nearest block of `ocean.big_c3d` (whole board, no `n.win` cutoff).
fn ocean_escape(ctx: &Ctx, net: &NetR, isl: &[(u8, u32)], forbidden_vias: &[(i32, i32)],
                ocean: &OceanMap, sc: &mut OceanScratch) -> Option<(Vec<Node>, Vec<(i32, i32)>)> {
    if ocean.big_c3d == 0 {
        return None;
    }
    sc.clear();
    let g = ctx.g;
    let nl = ctx.nl;
    let cw = ocean.cw;
    let ch = ocean.ch;
    let n2 = cw * ch;
    let gap_steps = ctx.via_gap_steps as u32;
    let own_c2 = ctx.own_via_c * ctx.own_via_c;
    let typed = ctx.vt.len() > 1;
    let smd_r = net.vhw - ctx.via_over;
    let can_fast_via_ok = net.vr <= ctx.fast.r_via_std && net.vh <= ctx.fast.r_hole_std && smd_r <= ctx.fast.smd_r_std + 1e-9;
    let can_fast_via_no = net.vr >= ctx.fast.r_via_std && net.vh >= ctx.fast.r_hole_std && smd_r >= ctx.fast.smd_r_std - 1e-9;

    let h_to_big = |l: usize, x: i32, y: i32| -> f32 {
        let cx = ((x >> 2) as usize).min(cw - 1);
        let cy = ((y >> 2) as usize).min(ch - 1);
        ocean.dist_to_big[l * n2 + cy * cw + cx] as f32 * (4.0 / 3.0) * 1.2
    };

    // Seed island cells that pass track_ok AND are on an allowed lmask layer (guarantees full reversibility!)
    for &(l, c) in isl {
        let lu = l as usize;
        if (net.lmask >> lu) & 1 == 0 {
            continue;
        }
        let x = (c as usize % g.w) as i32;
        let y = (c as usize / g.w) as i32;
        let Some(nar) = track_ok_exact(ctx, net, lu, x, y) else { continue };
        let key = esc_key(lu, x, y);
        let Some((ni, is_new)) = sc.get_or_insert(key, ESC_CAP) else { break };
        if is_new {
            sc.nodes[ni].g = 0.0;
            sc.nodes[ni].narrow = nar;
            sc.heap.push(hk((h_to_big(lu, x, y) * 16.0) as u32, ni as u32));
        }
    }

    let via_cell_ok = |x: i32, y: i32, cl: usize, ol: usize| -> bool {
        let t = g.t(x as usize, y as usize);
        let vt_idx = if typed { ctx.via_t(net, cl as u8, ol as u8) } else { 0 };
        if vt_idx == 0 {
            let vf = ctx.fast.via_flag(t);
            if can_fast_via_no && (vf & VIA_HARD_NO) != 0 {
                return false;
            }
            if can_fast_via_ok && (vf & VIA_ANY_OK) != 0 {
                return true;
            }
            ctx.f.hole[t] >= net.vh
                && ctx.f.off_smd(&g, t, smd_r)
                && (0..nl).all(|l| ctx.f.at_t(t, l).foreign(net.label) >= net.vr)
                && ctx.f.off_kept(t, net.label, net.vr, 0, usize::MAX)
                && ctx.f.off_pth(t, net.label, net.vh)
        } else {
            let (_, r_, _hw, h, lo, hi) = ctx.via_of(net, vt_idx);
            ctx.f.hole[t] >= h
                && ctx.f.off_smd(&g, t, ctx.vt[vt_idx].d / 2.0)
                && (lo..=hi).all(|l| ctx.f.at_t(t, l as usize).foreign(net.label) >= r_)
                && ctx.f.off_kept(t, net.label, r_, ctx.vt[vt_idx].top, ctx.vt[vt_idx].bottom)
                && ctx.f.off_pth(t, net.label, h)
        }
    };

    let mut goal_ni: Option<usize> = None;
    let mut pops = 0usize;
    while let Some(top) = sc.heap.pop() {
        let ni = top as u32 as usize;
        let nd = sc.nodes[ni];
        if nd.closed {
            continue;
        }
        sc.nodes[ni].closed = true;
        pops += 1;
        if pops > ESC_CAP {
            break;
        }
        let (cl, x, y) = esc_unpack(nd.key);
        if ocean.in_big((x >> 2) as usize, (y >> 2) as usize, cl) {
            goal_ni = Some(ni);
            break;
        }
        // Planar 8-neighbor steps
        for (d, &(dx, dy)) in DIRS.iter().enumerate() {
            if nd.dir < 8 {
                let t = (d as i32 - nd.dir as i32).rem_euclid(8);
                let t = t.min(8 - t);
                if t >= 3 {
                    continue;
                }
            }
            let (nx, ny) = (x + dx, y + dy);
            let Some(nar) = track_ok_exact(ctx, net, cl, nx, ny) else { continue };
            let step = if dx != 0 && dy != 0 { 1.41421356f32 } else { 1.0f32 };
            let ng = nd.g + step;
            let nk = esc_key(cl, nx, ny);
            let Some((cni, _)) = sc.get_or_insert(nk, ESC_CAP) else { continue };
            if !sc.nodes[cni].closed && ng < sc.nodes[cni].g {
                sc.nodes[cni].g = ng;
                sc.nodes[cni].parent = ni as u32;
                sc.nodes[cni].dir = d as u8;
                sc.nodes[cni].since = nd.since.saturating_add(1);
                sc.nodes[cni].narrow = nar;
                sc.heap.push(hk(((ng + h_to_big(cl, nx, ny)) * 16.0) as u32, cni as u32));
            }
        }
        // Via transitions
        if nd.since as u32 >= gap_steps && nl > 1 {
            // Check forbidden_vias and ancestor vias along parent chain for own_via_c spacing
            let mut ancestor_ok = forbidden_vias.iter().all(|&(ox, oy)| {
                let dx = (ox - x) as f64;
                let dy = (oy - y) as f64;
                dx * dx + dy * dy >= own_c2
            });
            let mut cur_p = nd.parent;
            let mut cur_l = cl;
            let mut cur_x = x;
            let mut cur_y = y;
            while ancestor_ok && cur_p != u32::MAX {
                let pn = sc.nodes[cur_p as usize];
                let (pl, px, py) = esc_unpack(pn.key);
                if pl != cur_l && px == cur_x && py == cur_y {
                    let dx = (px - x) as f64;
                    let dy = (py - y) as f64;
                    if dx * dx + dy * dy < own_c2 {
                        ancestor_ok = false;
                        break;
                    }
                }
                cur_l = pl;
                cur_x = px;
                cur_y = py;
                cur_p = pn.parent;
            }
            if ancestor_ok {
                for ol in 0..nl {
                    if ol == cl || (net.lmask >> ol) & 1 == 0 {
                        continue;
                    }
                    let Some(nar) = track_ok_exact(ctx, net, ol, x, y) else { continue };
                    if !via_cell_ok(x, y, cl, ol) {
                        continue;
                    }
                    let ng = nd.g + 12.0;
                    let nk = esc_key(ol, x, y);
                    let Some((cni, _)) = sc.get_or_insert(nk, ESC_CAP) else { continue };
                    if !sc.nodes[cni].closed && ng < sc.nodes[cni].g {
                        sc.nodes[cni].g = ng;
                        sc.nodes[cni].parent = ni as u32;
                        sc.nodes[cni].dir = nd.dir;
                        sc.nodes[cni].since = 0;
                        sc.nodes[cni].narrow = nar;
                        sc.heap.push(hk(((ng + h_to_big(ol, x, y)) * 16.0) as u32, cni as u32));
                    }
                }
            }
        }
    }
    let end = goal_ni?;
    let mut path: Vec<Node> = Vec::new();
    let mut cur = end as u32;
    while cur != u32::MAX {
        let nd = sc.nodes[cur as usize];
        let (l, x, y) = esc_unpack(nd.key);
        path.push(Node { l: l as u8, x, y, narrow: nd.narrow });
        cur = nd.parent;
    }
    path.reverse();
    let vias: Vec<(i32, i32)> = path_vias(&path).into_iter().map(|(x, y, _, _)| (x, y)).collect();
    Some((path, vias))
}

/// Tiny local fine BFS inside strictly-open cells connecting `(sx, sy)` (arriving with `start_dir`)
/// to `(gx, gy)` (such that an optional `next_dir` step after `(gx, gy)` has turn <= 90°).
fn local_open_align(ctx: &Ctx, net: &NetR, l: usize, sx: i32, sy: i32, start_dir: u8,
                    gx: i32, gy: i32, next_dir: Option<u8>) -> Option<Vec<Node>> {
    if sx == gx && sy == gy {
        if let Some(nd) = next_dir {
            if start_dir < 8 {
                let t = (nd as i32 - start_dir as i32).rem_euclid(8);
                if t.min(8 - t) < 3 {
                    return Some(Vec::new());
                }
            } else {
                return Some(Vec::new());
            }
        } else {
            return Some(Vec::new());
        }
    }
    let bx0 = sx.min(gx) - 4;
    let by0 = sy.min(gy) - 4;
    let bx1 = sx.max(gx) + 4;
    let by1 = sy.max(gy) + 4;
    let bw = (bx1 - bx0 + 1) as usize;
    let bh = (by1 - by0 + 1) as usize;
    if bw > 20 || bh > 20 {
        return None;
    }
    // State = (iy * bw + ix) * 9 + dir_slot (dir_slot 0..8 = arrived with dir, 8 = no dir yet)
    let nst = bw * bh * 9;
    let mut par = vec![u32::MAX; nst];
    let mut seen = vec![false; nst];
    let mut q = std::collections::VecDeque::new();
    let s0 = (((sy - by0) as usize * bw + (sx - bx0) as usize) * 9) + if start_dir < 8 { start_dir as usize } else { 8 };
    seen[s0] = true;
    q.push_back(s0 as u32);
    let mut found: Option<usize> = None;
    while let Some(u) = q.pop_front() {
        let ui = u as usize;
        let dslot = ui % 9;
        let cell = ui / 9;
        let ux = bx0 + (cell % bw) as i32;
        let uy = by0 + (cell / bw) as i32;
        if ui != s0 && ux == gx && uy == gy {
            let ok = match next_dir {
                None => true,
                Some(nd) => dslot == 8 || {
                    let t = (nd as i32 - dslot as i32).rem_euclid(8);
                    t.min(8 - t) < 3
                }
            };
            if ok {
                found = Some(ui);
                break;
            }
        }
        for (d, &(dx, dy)) in DIRS.iter().enumerate() {
            if dslot < 8 {
                let t = (d as i32 - dslot as i32).rem_euclid(8);
                if t.min(8 - t) >= 3 {
                    continue;
                }
            }
            let (nx, ny) = (ux + dx, uy + dy);
            if nx < bx0 || nx > bx1 || ny < by0 || ny > by1 {
                continue;
            }
            if track_ok_exact(ctx, net, l, nx, ny).is_none() {
                continue;
            }
            let vi = ((ny - by0) as usize * bw + (nx - bx0) as usize) * 9 + d;
            if !seen[vi] {
                seen[vi] = true;
                par[vi] = u;
                q.push_back(vi as u32);
            }
        }
    }
    let mut cur = found?;
    let mut out = Vec::new();
    while cur != s0 {
        let cell = cur / 9;
        let x = bx0 + (cell % bw) as i32;
        let y = by0 + (cell / bw) as i32;
        out.push(Node { l: l as u8, x, y, narrow: false });
        cur = par[cur] as usize;
    }
    out.reverse();
    Some(out)
}

#[inline]
fn trailing_dir(p: &[Node]) -> u8 {
    for i in (0..p.len().saturating_sub(1)).rev() {
        if p[i].l == p[i + 1].l {
            return dir_of(p[i + 1].x - p[i].x, p[i + 1].y - p[i].y).unwrap_or(255);
        }
    }
    255
}

#[inline]
fn trailing_since(p: &[Node]) -> u32 {
    let mut s = 0u32;
    for i in (0..p.len().saturating_sub(1)).rev() {
        if p[i].l != p[i + 1].l {
            return s;
        }
        s += 1;
    }
    255
}

/// Bridge two Ocean-escape paths `pa` and `pb` through `ocean.big_c3d` using coarse 4x4 A*,
/// returning a single fine-grid path connecting `pa[0]` to `pb[0]` without violating `forbidden_vias`.
#[allow(clippy::too_many_arguments)]
fn ocean_bridge(ctx: &Ctx, net: &NetR, pa: &[Node], va: &[(i32, i32)], pb: &[Node], vb: &[(i32, i32)],
                forbidden_vias: &[(i32, i32)], ocean: &OceanMap, sc: &mut OceanScratch) -> Option<Vec<Node>> {
    let own_c2 = ctx.own_via_c * ctx.own_via_c;
    let gap_steps = ctx.via_gap_steps as u32;
    // Check va vs vb and forbidden_vias (identical coordinates share the same physical via in a Steiner tree;
    // any two distinct via coordinates must satisfy own_via_c hole-to-hole spacing).
    let via_clear = |vx: i32, vy: i32, list: &[(i32, i32)], allow_same: bool| -> bool {
        list.iter().all(|&(ox, oy)| {
            if allow_same && ox == vx && oy == vy {
                return true;
            }
            let dx = (vx - ox) as f64;
            let dy = (vy - oy) as f64;
            dx * dx + dy * dy >= own_c2
        })
    };
    for &(vx, vy) in va {
        if !via_clear(vx, vy, vb, true) || !via_clear(vx, vy, forbidden_vias, true) {
            return None;
        }
    }
    for &(vx, vy) in vb {
        if !via_clear(vx, vy, forbidden_vias, true) {
            return None;
        }
    }
    let ea = *pa.last()?;
    let eb = *pb.last()?;
    let (la, xa, ya) = (ea.l as usize, ea.x, ea.y);
    let (lb, xb, yb) = (eb.l as usize, eb.x, eb.y);
    let (cxa, cya) = ((xa >> 2) as usize, (ya >> 2) as usize);
    let (cxb, cyb) = ((xb >> 2) as usize, (yb >> 2) as usize);
    let da_in = trailing_dir(pa);
    // Direction when leaving eb along rev(pb): opposite of trailing_dir(pb)
    let db_out = {
        let d = trailing_dir(pb);
        if d < 8 { Some((d + 4) & 7) } else { None }
    };

    // Same coarse block & same layer: connect directly via local_open_align
    if la == lb && cxa == cxb && cya == cyb {
        let mid = local_open_align(ctx, net, la, xa, ya, da_in, xb, yb, db_out)?;
        let mut full = pa.to_vec();
        full.extend(mid);
        if pb.len() > 1 {
            full.extend(pb[..pb.len() - 1].iter().rev().copied());
        }
        return Some(full);
    }

    // Coarse 4-connected greedy weighted A* on (cx, cy, l) inside ocean.big_c3d
    sc.clear();
    let cw = ocean.cw;
    let ch = ocean.ch;
    let nl = ocean.nl;
    let min_gap_c = gap_steps.div_ceil(4).max(1) as u8;
    let pb_trail_since = trailing_since(pb);
    let need_pb_gap = !vb.is_empty() && pb_trail_since < gap_steps;
    let pb_gap_rem = gap_steps.saturating_sub(pb_trail_since);

    let h_coarse = |cl: usize, cx: i32, cy: i32| -> f32 {
        (((cx - cxb as i32).abs() + (cy - cyb as i32).abs()) as f32) * 4.0 * 2.5
            + if cl != lb { 4.0 } else { 0.0 }
    };
    let k0 = esc_key(la, cxa as i32, cya as i32);
    let (n0, _) = sc.get_or_insert(k0, BRIDGE_CAP)?;
    sc.nodes[n0].g = 0.0;
    sc.nodes[n0].since = (trailing_since(pa) / 4).min(255) as u8;
    sc.heap.push(hk((h_coarse(la, cxa as i32, cya as i32) * 16.0) as u32, n0 as u32));

    const CDIRS: [(i32, i32, u8); 4] = [(1, 0, 0), (0, 1, 2), (-1, 0, 4), (0, -1, 6)];
    let mut goal_ni: Option<usize> = None;
    let mut pops = 0usize;
    while let Some(top) = sc.heap.pop() {
        let ni = top as u32 as usize;
        let nd = sc.nodes[ni];
        if nd.closed {
            continue;
        }
        sc.nodes[ni].closed = true;
        pops += 1;
        if pops > BRIDGE_CAP {
            break;
        }
        let (cl, cx, cy) = esc_unpack(nd.key);
        if cl == lb && cx == cxb as i32 && cy == cyb as i32 {
            goal_ni = Some(ni);
            break;
        }
        for &(dx, dy, d8) in &CDIRS {
            let (nx, ny) = (cx + dx, cy + dy);
            if nx < 0 || ny < 0 || nx as usize >= cw || ny as usize >= ch {
                continue;
            }
            if !ocean.in_big(nx as usize, ny as usize, cl) {
                continue;
            }
            let ng = nd.g + 4.0;
            let nk = esc_key(cl, nx, ny);
            let Some((cni, _)) = sc.get_or_insert(nk, BRIDGE_CAP) else { continue };
            if !sc.nodes[cni].closed && ng < sc.nodes[cni].g {
                sc.nodes[cni].g = ng;
                sc.nodes[cni].parent = ni as u32;
                sc.nodes[cni].dir = d8;
                sc.nodes[cni].since = nd.since.saturating_add(1);
                sc.heap.push(hk(((ng + h_coarse(cl, nx, ny)) * 16.0) as u32, cni as u32));
            }
        }
        // Vertical transition at corner (4*cx, 4*cy) if via_ok_blk && well-spaced from all vias
        if nl > 1 && nd.since >= min_gap_c && ocean.via_ok_blk[cy as usize * cw + cx as usize] != 0 {
            let (vx, vy) = (cx << 2, cy << 2);
            let clear_pb = !need_pb_gap || (vx - xb).abs().max((vy - yb).abs()) as u32 >= pb_gap_rem;
            if clear_pb && via_clear(vx, vy, va, false) && via_clear(vx, vy, vb, false) && via_clear(vx, vy, forbidden_vias, false) {
                let mut anc_ok = true;
                let mut cp = nd.parent;
                let mut prev_l = cl;
                let (mut prev_x, mut prev_y) = (cx, cy);
                while cp != u32::MAX {
                    let pn = sc.nodes[cp as usize];
                    let (pl, px, py) = esc_unpack(pn.key);
                    if pl != prev_l && px == prev_x && py == prev_y {
                        let dx = ((px << 2) - vx) as f64;
                        let dy = ((py << 2) - vy) as f64;
                        if dx * dx + dy * dy < own_c2 {
                            anc_ok = false;
                            break;
                        }
                    }
                    prev_l = pl;
                    prev_x = px;
                    prev_y = py;
                    cp = pn.parent;
                }
                if anc_ok {
                    for ol in 0..nl {
                        if ol == cl || !ocean.in_big(cx as usize, cy as usize, ol) {
                            continue;
                        }
                        let ng = nd.g + 4.0;
                        let nk = esc_key(ol, cx, cy);
                        let Some((cni, _)) = sc.get_or_insert(nk, BRIDGE_CAP) else { continue };
                        if !sc.nodes[cni].closed && ng < sc.nodes[cni].g {
                            sc.nodes[cni].g = ng;
                            sc.nodes[cni].parent = ni as u32;
                            sc.nodes[cni].dir = nd.dir;
                            sc.nodes[cni].since = 0;
                            sc.heap.push(hk(((ng + h_coarse(ol, cx, cy)) * 16.0) as u32, cni as u32));
                        }
                    }
                }
            }
        }
    }
    let end = goal_ni?;
    let mut cpath: Vec<(usize, i32, i32)> = Vec::new();
    let mut cur = end as u32;
    while cur != u32::MAX {
        let nd = sc.nodes[cur as usize];
        cpath.push(esc_unpack(nd.key));
        cur = nd.parent;
    }
    cpath.reverse();
    if cpath.len() < 2 {
        return None;
    }

    // First planar coarse step direction (even if cpath starts with a via) so align_a exits cleanly at <= 90°
    let first_cdir = cpath.windows(2).find_map(|w| {
        if w[0].0 == w[1].0 { dir_of(w[1].1 - w[0].1, w[1].2 - w[0].2) } else { None }
    });
    let align_a = local_open_align(ctx, net, la, xa, ya, da_in, (cxa << 2) as i32, (cya << 2) as i32, first_cdir)?;

    let mut full = pa.to_vec();
    full.extend(align_a);
    // Expand coarse steps into fine steps (using a 5-step perpendicular jog inside the two open 4x4 blocks
    // whenever a via causes a 180° cardinal reversal so every turn is <= 90° in both forward and reversed order).
    for w in cpath.windows(2) {
        let (l0, x0, y0) = w[0];
        let (l1, x1, y1) = w[1];
        if l0 != l1 {
            full.push(Node { l: l1 as u8, x: x1 << 2, y: y1 << 2, narrow: false });
        } else {
            let (dx, dy) = (x1 - x0, y1 - y0);
            let (fx0, fy0) = (x0 << 2, y0 << 2);
            let step_d = dir_of(dx, dy).unwrap();
            let prev_d = trailing_dir(&full);
            let need_jog = prev_d < 8 && {
                let t = (step_d as i32 - prev_d as i32).rem_euclid(8);
                t.min(8 - t) >= 3
            };
            if need_jog {
                // Both (x0, y0) and (x1, y1) are in big_c3d, so all 16 cells of each 4x4 block are strictly open.
                // Offset (+1 in the orthogonal axis) stays inside (x0, y0) and (x1, y1) for all 4 cardinal dirs.
                let (px, py) = if dy == 0 { (0, 1) } else { (1, 0) };
                full.push(Node { l: l0 as u8, x: fx0 + px, y: fy0 + py, narrow: false });
                full.push(Node { l: l0 as u8, x: fx0 + dx + px, y: fy0 + dy + py, narrow: false });
                full.push(Node { l: l0 as u8, x: fx0 + 2 * dx + px, y: fy0 + 2 * dy + py, narrow: false });
                full.push(Node { l: l0 as u8, x: fx0 + 3 * dx, y: fy0 + 3 * dy, narrow: false });
                full.push(Node { l: l0 as u8, x: fx0 + 4 * dx, y: fy0 + 4 * dy, narrow: false });
            } else {
                for s in 1..=4 {
                    full.push(Node { l: l0 as u8, x: fx0 + s * dx, y: fy0 + s * dy, narrow: false });
                }
            }
        }
    }
    let last_dir = trailing_dir(&full);
    let align_b = local_open_align(ctx, net, lb, (cxb << 2) as i32, (cyb << 2) as i32, last_dir, xb, yb, db_out)?;
    full.extend(align_b);
    if pb.len() > 1 {
        full.extend(pb[..pb.len() - 1].iter().rev().copied());
    }
    Some(full)
}

/// Constructively prove reachability of a net's islands (and whole Steiner tree for >2 islands) via `OceanMap`.
/// Every returned `Route` is formally certified with `witness_valid_strict` (zero false positives possible).
/// Returns `(per_island_witness, whole_witness)` where `Some(r)` is certified reachable and `None` falls back to `route_net`.
pub fn ocean_prove_net(ctx: &Ctx, net: &NetR, ocean: &OceanMap, sc: &mut OceanScratch) -> (Vec<Option<Route>>, Option<Route>) {
    let k = net.islands.len();
    let mut isl_wit: Vec<Option<Route>> = vec![None; k];
    if ocean.big_c3d == 0 || k < 2 {
        return (isl_wit, None);
    }
    let mut escapes: Vec<Option<(Vec<Node>, Vec<(i32, i32)>)>> = Vec::with_capacity(k);
    let mut ok_isls: Vec<usize> = Vec::new();
    for i in 0..k {
        let e = ocean_escape(ctx, net, &net.islands[i], &[], ocean, sc);
        if e.is_some() {
            ok_isls.push(i);
        }
        escapes.push(e);
    }
    if ok_isls.len() < 2 {
        return (isl_wit, None);
    }

    // Order bridges using a 2D Euclidean Prim MST over the escaped endpoints so bridges are short and local
    // (vital for 37-island power nets like 1V35 and 15-island nets like BUCK33_PGOOD).
    let m = ok_isls.len();
    let pts: Vec<(i64, i64)> = ok_isls.iter().map(|&i| {
        let nd = *escapes[i].as_ref().unwrap().0.last().unwrap();
        (nd.x as i64, nd.y as i64)
    }).collect();
    let mut in_tree = vec![false; m];
    let mut best_d = vec![i64::MAX; m];
    let mut best_p = vec![0usize; m];
    in_tree[0] = true;
    for j in 1..m {
        let (dx, dy) = (pts[j].0 - pts[0].0, pts[j].1 - pts[0].1);
        best_d[j] = dx * dx + dy * dy;
        best_p[j] = 0;
    }
    let mut edges: Vec<(usize, usize)> = Vec::with_capacity(m - 1);
    for _ in 1..m {
        let mut pick = usize::MAX;
        let mut pd = i64::MAX;
        for j in 0..m {
            if !in_tree[j] && best_d[j] < pd {
                pd = best_d[j];
                pick = j;
            }
        }
        if pick == usize::MAX {
            break;
        }
        in_tree[pick] = true;
        edges.push((ok_isls[best_p[pick]], ok_isls[pick]));
        for j in 0..m {
            if !in_tree[j] {
                let (dx, dy) = (pts[j].0 - pts[pick].0, pts[j].1 - pts[pick].1);
                let d2 = dx * dx + dy * dy;
                if d2 < best_d[j] {
                    best_d[j] = d2;
                    best_p[j] = pick;
                }
            }
        }
    }

    // Build spanning tree paths along MST edges, re-escaping any island whose escape via collides with used_vias
    let own_c2 = ctx.own_via_c * ctx.own_via_c;
    let conflicts = |vlist: &[(i32, i32)], against: &[(i32, i32)], allow_same: bool| -> bool {
        vlist.iter().any(|&(vx, vy)| {
            against.iter().any(|&(ox, oy)| {
                if allow_same && ox == vx && oy == vy {
                    return false;
                }
                let dx = (vx - ox) as f64;
                let dy = (vy - oy) as f64;
                dx * dx + dy * dy < own_c2
            })
        })
    };
    let mut tree_paths: Vec<Vec<Node>> = Vec::new();
    let mut used_vias: Vec<(i32, i32)> = Vec::new();
    let mut chain_ok = true;
    for &(a, b) in &edges {
        // If `b`'s escape via collides with `used_vias` or `a`'s escape vias, re-escape `b` avoiding them
        let need_re_b = {
            let va = &escapes[a].as_ref().unwrap().1;
            let vb = &escapes[b].as_ref().unwrap().1;
            conflicts(vb, &used_vias, true) || conflicts(vb, va, true)
        };
        if need_re_b {
            let mut forb = used_vias.clone();
            forb.extend_from_slice(&escapes[a].as_ref().unwrap().1);
            if let Some(new_b) = ocean_escape(ctx, net, &net.islands[b], &forb, ocean, sc) {
                escapes[b] = Some(new_b);
            }
        }
        let (pa, va) = escapes[a].as_ref().unwrap();
        let (pb, vb) = escapes[b].as_ref().unwrap();
        if let Some(full_p) = ocean_bridge(ctx, net, pa, va, pb, vb, &used_vias, ocean, sc) {
            let p_vias: Vec<(i32, i32)> = path_vias(&full_p).into_iter().map(|(x, y, _, _)| (x, y)).collect();
            used_vias.extend(p_vias);
            let r_ab = Route { paths: vec![full_p.clone()], wide: Vec::new(), rim_starts: 0, single: Vec::new() };
            if isl_wit[a].is_none() {
                let mut ta = widen_copy(net);
                ta.islands = vec![net.islands[a].clone(), net.islands[b].clone()];
                ta.start = Some(0);
                if witness_valid_strict(ctx, &ta, &r_ab) {
                    isl_wit[a] = Some(r_ab.clone());
                }
            }
            if isl_wit[b].is_none() {
                let mut rev_p = full_p.clone();
                rev_p.reverse();
                let r_ba = Route { paths: vec![rev_p], wide: Vec::new(), rim_starts: 0, single: Vec::new() };
                let mut tb = widen_copy(net);
                tb.islands = vec![net.islands[b].clone(), net.islands[a].clone()];
                tb.start = Some(0);
                if witness_valid_strict(ctx, &tb, &r_ba) {
                    isl_wit[b] = Some(r_ba);
                }
            }
            tree_paths.push(full_p);
        } else {
            chain_ok = false;
        }
    }
    let whole_wit = if k > 2 && ok_isls.len() == k && chain_ok && tree_paths.len() == k - 1 {
        let r_whole = Route { paths: tree_paths, wide: Vec::new(), rim_starts: 0, single: Vec::new() };
        if witness_valid_strict(ctx, net, &r_whole) {
            Some(r_whole)
        } else {
            None
        }
    } else {
        None
    };
    (isl_wit, whole_wit)
}
