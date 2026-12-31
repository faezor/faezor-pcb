//! Global routing on GCells (gs x gs fine cells) and per-net guides for the detailed router.
//!
//! Edge capacity per layer = tracks of the default class that fit through the free cells of the shared GCell border
//! (free = no fixed copper within the default keep-out) x `capf`; via capacity per GCell = via-legal area / via pitch^2
//! x `capf`. Nets are split into connections between their islands (Prim over the island GCells) and routed by
//! negotiated congestion (PathFinder: present overflow x pres + history), 4-neighbour moves + vias, A*.
//! A net's guide = the GCells its global route and its islands use, grown by `grow` GCells (on every layer).

use crate::field::{Fields, Grid};
use crate::route::NetR;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// what an edge into a gcell wholly inside the board's edge band costs a pair plan more (a factor on the edge's cost;
/// a gcell partly in the band: its share). The detailed search takes no step into the band (params plan_edge)
const GUIDE_EDGE: f32 = 4.0;

pub struct Gr {
    pub gs: usize,
    pub gw: usize,
    pub gh: usize,
    pub nl: usize,
    cap_h: Vec<f32>, // l, gy, gx: edge (gx, gy)-(gx+1, gy)
    cap_v: Vec<f32>, // l, gy, gx: edge (gx, gy)-(gx, gy+1)
    cap_via: Vec<f32>,
    use_h: Vec<f32>,
    use_v: Vec<f32>,
    use_via: Vec<f32>,
    hist_h: Vec<f32>,
    hist_v: Vec<f32>,
    hist_via: Vec<f32>,
}

#[derive(Clone, Default)]
pub struct GPath {
    pub h: Vec<u32>, // edge ids
    pub v: Vec<u32>,
    pub via: Vec<u32>, // gcell ids (2D)
    pub cells: Vec<u32>, // 2D gcells touched
}

pub struct GrNet {
    pub terms: Vec<Vec<(u8, u32)>>, // per island: (layer, 2D gcell)
    pub demand: f32,
    pub path: GPath,
    /// per 2D gcell what a step into it costs more (a pair plan and the board's edge: NetR.edge); None: nothing
    pub edge: Option<std::sync::Arc<Vec<f32>>>,
}

impl Gr {
    pub fn new(g: &Grid, f: &Fields, nl: usize, gs: usize, r_track: u16, r_via: u16, r_hole: u16, pitch_cells: f64,
               via_pitch_cells: f64, capf: f64) -> Gr {
        let gw = g.w.div_ceil(gs);
        let gh = g.h.div_ceil(gs);
        let n2 = gw * gh;
        let tracks = |run: usize| -> f32 { if run == 0 { 0.0 } else { ((run as f64 / pitch_cells).floor() + 1.0) as f32 } };
        // free for some net: no copper within the keep-out, or only the nearest copper's own net (a cell on an escape
        // stub's line is free for that stub's net)
        let free = |l: usize, x: usize, y: usize| -> bool { f.at(g, l, x, y).d1 >= r_track };
        let caps: Vec<(Vec<f32>, Vec<f32>)> = (0..nl)
            .into_par_iter()
            .map(|l| {
                let mut ch = vec![0f32; n2];
                let mut cv = vec![0f32; n2];
                for gy in 0..gh {
                    for gx in 0..gw {
                        // east border: fine column x = (gx+1)*gs (first column of the east GCell), rows of this GCell
                        if gx + 1 < gw {
                            let x = (gx + 1) * gs;
                            if x < g.w {
                                let (mut run, mut t) = (0usize, 0f32);
                                for y in gy * gs..((gy + 1) * gs).min(g.h) {
                                    if free(l, x, y) && free(l, x - 1, y) {
                                        run += 1;
                                    } else {
                                        t += tracks(run);
                                        run = 0;
                                    }
                                }
                                t += tracks(run);
                                ch[gy * gw + gx] = t * capf as f32;
                            }
                        }
                        if gy + 1 < gh {
                            let y = (gy + 1) * gs;
                            if y < g.h {
                                let (mut run, mut t) = (0usize, 0f32);
                                for x in gx * gs..((gx + 1) * gs).min(g.w) {
                                    if free(l, x, y) && free(l, x, y - 1) {
                                        run += 1;
                                    } else {
                                        t += tracks(run);
                                        run = 0;
                                    }
                                }
                                t += tracks(run);
                                cv[gy * gw + gx] = t * capf as f32;
                            }
                        }
                    }
                }
                (ch, cv)
            })
            .collect();
        let mut cap_h = Vec::with_capacity(nl * n2);
        let mut cap_v = Vec::with_capacity(nl * n2);
        for (ch, cv) in caps {
            cap_h.extend(ch);
            cap_v.extend(cv);
        }
        let mut cap_via = vec![0f32; n2];
        for gy in 0..gh {
            for gx in 0..gw {
                let mut ok = 0usize;
                for y in gy * gs..((gy + 1) * gs).min(g.h) {
                    for x in gx * gs..((gx + 1) * gs).min(g.w) {
                        let t = g.t(x, y);
                        if f.hole[t] >= r_hole && (0..nl).all(|l| f.at_t(t, l).d1 >= r_via) && f.off_kept_any(t, r_via) && f.off_pth_any(t, r_hole) {
                            ok += 1;
                        }
                    }
                }
                cap_via[gy * gw + gx] = (ok as f64 / (via_pitch_cells * via_pitch_cells) * capf) as f32;
            }
        }
        Gr { gs, gw, gh, nl, use_h: vec![0.0; cap_h.len()], use_v: vec![0.0; cap_v.len()], use_via: vec![0.0; n2],
             hist_h: vec![0.0; cap_h.len()], hist_v: vec![0.0; cap_v.len()], hist_via: vec![0.0; n2], cap_h, cap_v, cap_via }
    }

    fn add(&mut self, p: &GPath, d: f32) {
        for &e in &p.h {
            self.use_h[e as usize] += d;
        }
        for &e in &p.v {
            self.use_v[e as usize] += d;
        }
        for &c in &p.via {
            self.use_via[c as usize] += d;
        }
    }

    /// overflowed resources: (kind 0 h / 1 v / 2 via, layer, gx, gy, use, cap)
    pub fn hot(&self) -> Vec<(u8, usize, usize, usize, f32, f32)> {
        let n2 = self.gw * self.gh;
        let mut out = Vec::new();
        for i in 0..self.use_h.len() {
            if self.use_h[i] > self.cap_h[i] + 1e-3 {
                out.push((0, i / n2, (i % n2) % self.gw, (i % n2) / self.gw, self.use_h[i], self.cap_h[i]));
            }
            if self.use_v[i] > self.cap_v[i] + 1e-3 {
                out.push((1, i / n2, (i % n2) % self.gw, (i % n2) / self.gw, self.use_v[i], self.cap_v[i]));
            }
        }
        for i in 0..self.use_via.len() {
            if self.use_via[i] > self.cap_via[i] + 1e-3 {
                out.push((2, 0, i % self.gw, i / self.gw, self.use_via[i], self.cap_via[i]));
            }
        }
        out
    }

    /// overflow: (sum over resources of max(0, use - cap), resources over)
    pub fn overflow(&self) -> (f64, usize) {
        let mut s = 0.0;
        let mut k = 0;
        for (u, c) in self.use_h.iter().zip(&self.cap_h).chain(self.use_v.iter().zip(&self.cap_v)).chain(self.use_via.iter().zip(&self.cap_via)) {
            if *u > *c + 1e-3 {
                s += (*u - *c) as f64;
                k += 1;
            }
        }
        (s, k)
    }

    /// aggregate routing capacity (in standard tracks) available across all layers entering/leaving tile (gx, gy)
    pub fn tile_cap(&self, gx: usize, gy: usize) -> f32 {
        let n2 = self.gw * self.gh;
        let mut tot = 0.0f32;
        for l in 0..self.nl {
            let base = l * n2;
            let mut h = 0.0f32;
            let mut hn = 0.0f32;
            if gx + 1 < self.gw { h += self.cap_h[base + gy * self.gw + gx]; hn += 1.0; }
            if gx > 0 { h += self.cap_h[base + gy * self.gw + (gx - 1)]; hn += 1.0; }
            let mut v = 0.0f32;
            let mut vn = 0.0f32;
            if gy + 1 < self.gh { v += self.cap_v[base + gy * self.gw + gx]; vn += 1.0; }
            if gy > 0 { v += self.cap_v[base + (gy - 1) * self.gw + gx]; vn += 1.0; }
            tot += (if hn > 0.0 { h / hn } else { 0.0 }) + (if vn > 0.0 { v / vn } else { 0.0 });
        }
        tot
    }

    fn over_path(&self, p: &GPath) -> f32 {
        let mut s = 0.0;
        for &e in &p.h {
            s += (self.use_h[e as usize] - self.cap_h[e as usize]).max(0.0);
        }
        for &e in &p.v {
            s += (self.use_v[e as usize] - self.cap_v[e as usize]).max(0.0);
        }
        for &c in &p.via {
            s += (self.use_via[c as usize] - self.cap_via[c as usize]).max(0.0);
        }
        s
    }

    fn bump_hist(&mut self, hinc: f32) {
        for i in 0..self.use_h.len() {
            if self.use_h[i] > self.cap_h[i] + 1e-3 {
                self.hist_h[i] += hinc;
            }
            if self.use_v[i] > self.cap_v[i] + 1e-3 {
                self.hist_v[i] += hinc;
            }
        }
        for i in 0..self.use_via.len() {
            if self.use_via[i] > self.cap_via[i] + 1e-3 {
                self.hist_via[i] += hinc;
            }
        }
    }

    /// route one net: Prim over its islands, A* on (layer, gcell)
    fn route(&self, net: &GrNet, pres: f32, via_cost: f32, layer_ok: u32) -> Option<GPath> {
        let (gw, gh, nl) = (self.gw, self.gh, self.nl);
        let n2 = gw * gh;
        let nn = n2 * nl;
        let live: Vec<usize> = (0..net.terms.len()).filter(|&i| !net.terms[i].is_empty()).collect();
        if live.len() < 2 {
            return Some(GPath::default());
        }
        let mut g = vec![f32::INFINITY; nn];
        let mut from = vec![u32::MAX; nn];
        let mut tgt = vec![u16::MAX; nn];
        let mut joined = vec![false; net.terms.len()];
        let first = *live.iter().max_by_key(|&&i| net.terms[i].len()).unwrap();
        joined[first] = true;
        let mut tree: Vec<u32> = net.terms[first].iter().map(|&(l, c)| l as u32 * n2 as u32 + c).collect();
        let mut out = GPath::default();
        let d = net.demand;
        let cost_e = |u: f32, c: f32, h: f32| -> f32 {
            let over = (u + d - c).max(0.0);
            1.0 + h + pres * over / c.max(0.5)
        };
        // pin access is local (the detailed router's job): edges touching one of the net's own terminal gcells cost
        // their length only and are not charged (inside a BGA every border is full of other balls' copper)
        let mut pin = vec![false; n2];
        for t in &net.terms {
            for &(_, c) in t {
                pin[c as usize] = true;
            }
        }
        loop {
            let todo: Vec<usize> = live.iter().copied().filter(|&i| !joined[i]).collect();
            if todo.is_empty() {
                break;
            }
            g.iter_mut().for_each(|x| *x = f32::INFINITY);
            tgt.iter_mut().for_each(|x| *x = u16::MAX);
            let (mut tx0, mut ty0, mut tx1, mut ty1) = (usize::MAX, usize::MAX, 0usize, 0usize);
            for &i in &todo {
                for &(l, c) in &net.terms[i] {
                    tgt[l as usize * n2 + c as usize] = i as u16;
                    let (x, y) = (c as usize % gw, c as usize / gw);
                    tx0 = tx0.min(x);
                    ty0 = ty0.min(y);
                    tx1 = tx1.max(x);
                    ty1 = ty1.max(y);
                }
            }
            let h = |c: usize| -> f32 {
                let (x, y) = (c % gw, c / gw);
                let dx = if x < tx0 { tx0 - x } else if x > tx1 { x - tx1 } else { 0 };
                let dy = if y < ty0 { ty0 - y } else if y > ty1 { y - ty1 } else { 0 };
                (dx + dy) as f32
            };
            let mut heap: BinaryHeap<(Reverse<u32>, u32)> = BinaryHeap::new();
            for &s in &tree {
                g[s as usize] = 0.0;
                from[s as usize] = u32::MAX;
                heap.push((Reverse((h(s as usize % n2) * 64.0) as u32), s));
            }
            let mut end = None;
            while let Some((Reverse(fq), s)) = heap.pop() {
                let s = s as usize;
                let (l, c) = (s / n2, s % n2);
                if ((g[s] + h(c)) * 64.0) as u32 > fq + 1 {
                    continue;
                }
                if tgt[s] != u16::MAX {
                    end = Some(s);
                    break;
                }
                let (x, y) = (c % gw, c / gw);
                let gs_ = g[s];
                let relax = |ns: usize, w: f32, heap: &mut BinaryHeap<(Reverse<u32>, u32)>, g: &mut Vec<f32>, from: &mut Vec<u32>| {
                    let ng = gs_ + w;
                    if ng < g[ns] {
                        g[ns] = ng;
                        from[ns] = s as u32;
                        heap.push((Reverse(((ng + h(ns % n2)) * 64.0) as u32), ns as u32));
                    }
                };
                let base = l * n2;
                let ce = |u: f32, cp: f32, hh: f32, a: usize, b: usize| if pin[a] || pin[b] { 1.0 } else {
                    // a factor, as in the detailed search: a fat net is over the capacity of every edge it takes, and
                    // an added price drowned in the overflow's as the pressure rose (the guide ran along the edge)
                    cost_e(u, cp, hh) * (1.0 + net.edge.as_ref().map_or(0.0, |e| e[b]))
                };
                if x + 1 < gw {
                    let e = base + c;
                    relax(base + c + 1, ce(self.use_h[e], self.cap_h[e], self.hist_h[e], c, c + 1), &mut heap, &mut g, &mut from);
                }
                if x > 0 {
                    let e = base + c - 1;
                    relax(base + c - 1, ce(self.use_h[e], self.cap_h[e], self.hist_h[e], c, c - 1), &mut heap, &mut g, &mut from);
                }
                if y + 1 < gh {
                    let e = base + c;
                    relax(base + c + gw, ce(self.use_v[e], self.cap_v[e], self.hist_v[e], c, c + gw), &mut heap, &mut g, &mut from);
                }
                if y > 0 {
                    let e = base + c - gw;
                    relax(base + c - gw, ce(self.use_v[e], self.cap_v[e], self.hist_v[e], c, c - gw), &mut heap, &mut g, &mut from);
                }
                let vc = if pin[c] { via_cost } else {
                    via_cost + self.hist_via[c] + pres * (self.use_via[c] + 1.0 - self.cap_via[c]).max(0.0) / self.cap_via[c].max(0.5) };
                for ol in 0..nl {
                    // an infinite price (a net with via_cost_mult inf): no layer change in its guide either
                    if ol != l && (layer_ok >> ol) & 1 == 1 && vc.is_finite() {
                        relax(ol * n2 + c, vc, &mut heap, &mut g, &mut from);
                    }
                }
            }
            let end = end?;
            let ti = tgt[end] as usize;
            joined[ti] = true;
            // trace
            let mut s = end;
            while from[s] != u32::MAX {
                let p = from[s] as usize;
                let (l0, c0) = (p / n2, p % n2);
                let (l1, c1) = (s / n2, s % n2);
                if pin[c0] || pin[c1] {
                    // pin access: not a charged resource
                    if l0 == l1 {
                        out.cells.push(c0 as u32);
                        tree.push(s as u32);
                        s = p;
                        continue;
                    }
                }
                if l0 != l1 && pin[c0] {
                } else if l0 != l1 {
                    out.via.push(c0 as u32);
                } else if c1 == c0 + 1 {
                    out.h.push((l0 * n2 + c0) as u32);
                } else if c0 == c1 + 1 {
                    out.h.push((l0 * n2 + c1) as u32);
                } else if c1 == c0 + gw {
                    out.v.push((l0 * n2 + c0) as u32);
                } else {
                    out.v.push((l0 * n2 + c1) as u32);
                }
                out.cells.push(c0 as u32);
                tree.push(s as u32);
                s = p;
            }
            out.cells.push(end as u32 % n2 as u32);
            for &(l, c) in &net.terms[ti] {
                tree.push(l as u32 * n2 as u32 + c);
            }
        }
        out.h.sort();
        out.h.dedup();
        out.v.sort();
        out.v.dedup();
        out.via.sort();
        out.via.dedup();
        Some(out)
    }
}

/// global routing of all nets; returns per net the guide (bitset over 2D gcells) and logs the overflow
pub fn run(g: &Grid, f: &Fields, nets: &[NetR], nl: usize, r_track: u16, r_via: u16, r_hole: u16, pitch_mm: f64,
           via_pitch_mm: f64, capf: f64, iters: usize, grow: usize, log: &dyn Fn(&str)) -> (Gr, Vec<Vec<u64>>) {
    let t0 = std::time::Instant::now();
    let gs = (0.5 / g.res).round() as usize;
    let mut gr = Gr::new(g, f, nl, gs, r_track, r_via, r_hole, pitch_mm / g.res, via_pitch_mm / g.res, capf);
    let gw = gr.gw;
    // a pair plan's price for the board's edge band (NetR.edge; the first plan's - they differ round their own ends
    // only, and an edge at a net's own pin gcell has its flat price), per gcell: the share of its fine cells in the
    // band x GUIDE_EDGE. The detailed search takes no step there; without the price the guide runs along the edge and
    // the plan, searched inside its guide first, finds nothing there
    let edge_g: Option<std::sync::Arc<Vec<f32>>> = nets.iter().find_map(|n| n.edge.as_ref()).map(|eb| {
        let mut v = vec![0f32; gw * gr.gh];
        for c in 0..g.n() {
            if (eb[c >> 6] >> (c & 63)) & 1 == 1 {
                let q = ((c / g.w) / gs) * gw + (c % g.w) / gs;
                if q < v.len() {
                    v[q] += 1.0;
                }
            }
        }
        let per = GUIDE_EDGE / (gs * gs) as f32;
        v.iter_mut().for_each(|x| *x *= per);
        std::sync::Arc::new(v)
    });
    let mut gnets: Vec<GrNet> = nets
        .iter()
        .map(|n| {
            let terms = n
                .islands
                .iter()
                .map(|is| {
                    let mut t: Vec<(u8, u32)> = is
                        .iter()
                        .map(|&(l, c)| (l, (((c as usize / g.w) / gs) * gw + (c as usize % g.w) / gs) as u32))
                        .collect();
                    t.sort();
                    t.dedup();
                    t
                })
                .collect();
            // a wider net takes (its width + the pitch's gap) / pitch tracks
            GrNet { terms, demand: ((n.w + pitch_mm - 0.1) / pitch_mm).max(1.0) as f32, path: GPath::default(),
                    edge: n.edge.as_ref().and(edge_g.clone()) }
        })
        .collect();
    let mut pres = 1.0f32;
    let via_cost = 2.0f32;
    for it in 0..iters {
        let todo: Vec<usize> = if it == 0 {
            (0..gnets.len()).collect()
        } else {
            (0..gnets.len()).filter(|&i| gr.over_path(&gnets[i].path) > 0.0).collect()
        };
        if todo.is_empty() {
            break;
        }
        // rip up all of them, route in parallel against the rest (Jacobi within the batch), commit
        for chunk in todo.chunks(1) {
            for &i in chunk {
                let p = std::mem::take(&mut gnets[i].path);
                gr.add(&p, -gnets[i].demand);
            }
            let grr = &gr;
            let res: Vec<(usize, Option<GPath>)> = chunk
                .par_iter()
                .map(|&i| (i, grr.route(&gnets[i], pres, via_cost * nets[i].via_mult, nets[i].lmask)))
                .collect();
            for (i, p) in res {
                if let Some(p) = p {
                    gr.add(&p, gnets[i].demand);
                    gnets[i].path = p;
                }
            }
        }
        let (ov, k) = gr.overflow();
        log(&format!("groute iter {:2}: {} nets rerouted, overflow {:.1} on {} resources ({:.2}s)", it + 1, todo.len(), ov, k, t0.elapsed().as_secs_f64()));
        if k == 0 {
            break;
        }
        gr.bump_hist(0.5);
        pres *= 1.5;
    }
    // guides
    let (gw, gh) = (gr.gw, gr.gh);
    let guides = gnets
        .iter()
        .map(|gn| {
            let mut base = vec![false; gw * gh];
            for &c in &gn.path.cells {
                base[c as usize] = true;
            }
            for t in &gn.terms {
                for &(_, c) in t {
                    base[c as usize] = true;
                }
            }
            let mut bits = vec![0u64; (gw * gh).div_ceil(64)];
            for y in 0..gh {
                for x in 0..gw {
                    if !base[y * gw + x] {
                        continue;
                    }
                    for yy in y.saturating_sub(grow)..=(y + grow).min(gh - 1) {
                        for xx in x.saturating_sub(grow)..=(x + grow).min(gw - 1) {
                            let i = yy * gw + xx;
                            bits[i >> 6] |= 1 << (i & 63);
                        }
                    }
                }
            }
            bits
        })
        .collect();
    (gr, guides)
}
