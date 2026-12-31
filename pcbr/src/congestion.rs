//! Fast pre-route congestion, crossing/pair-polarity, and local reachability (walled-in) feasibility gate.
//!
//! Combines four board-agnostic signals before Phase 0/1 detailed routing:
//! 1. Coarse global routing (`groute`) demand vs. capacity overflow and hot tile coordinates.
//! 2. Geometric RUDY (Rectangular Uniform wire DensitY) demand map against tile routing capacity.
//! 3. Differential-pair port-ordering / polarity-swap detection and intra-bus / total airwire crossings.
//! 4. Fast bounded local BFS reachability ("walled-in proxy") per multi-island net terminal.

use crate::field::{Fields, Grid};
use crate::groute::{self, Gr};
use crate::model::{Model, Spec};
use crate::route::NetR;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct PolaritySwap {
    pub p: String,
    pub n: String,
    pub p_ends: [[f64; 2]; 2],
    pub n_ends: [[f64; 2]; 2],
}

#[derive(Clone, Debug)]
pub struct BusCrossing {
    pub group: String,
    pub nets: usize,
    pub crossings: usize,
}

#[derive(Clone, Debug)]
pub struct WalledInIsland {
    pub net: String,
    pub island: usize,
    pub pos: [f64; 2],
    pub reachable_cells: usize,
}

#[derive(Clone, Debug)]
pub struct HotTile {
    pub kind: String,
    pub layer: usize,
    pub bbox_mm: [f64; 4],
    pub demand: f64,
    pub capacity: f64,
    pub overflow: f64,
}

#[derive(Clone, Debug)]
pub struct CongestionReport {
    pub gate_pass: bool,
    pub score: f64,
    pub groute_overflow: f64,
    pub groute_hot_resources: usize,
    pub rudy_peak_ratio: f64,
    pub rudy_overflow: f64,
    pub pair_polarity_swaps: Vec<PolaritySwap>,
    pub bus_crossings: usize,
    pub bus_details: Vec<BusCrossing>,
    pub total_airwire_crossings: usize,
    pub walled_in_proxy: Vec<WalledInIsland>,
    pub hot_tiles: Vec<HotTile>,
    pub elapsed_ms: f64,
}

impl CongestionReport {
    pub fn to_json(&self) -> Value {
        json!({
            "gate_pass": self.gate_pass,
            "score": (self.score * 1000.0).round() / 1000.0,
            "groute_overflow": (self.groute_overflow * 1000.0).round() / 1000.0,
            "groute_hot_resources": self.groute_hot_resources,
            "rudy_peak_ratio": (self.rudy_peak_ratio * 1000.0).round() / 1000.0,
            "rudy_overflow": (self.rudy_overflow * 1000.0).round() / 1000.0,
            "pair_polarity_swaps": self.pair_polarity_swaps.iter().map(|s| json!({
                "p": s.p,
                "n": s.n,
                "p_ends": s.p_ends,
                "n_ends": s.n_ends,
            })).collect::<Vec<_>>(),
            "bus_crossings": self.bus_crossings,
            "bus_details": self.bus_details.iter().map(|b| json!({
                "group": b.group,
                "nets": b.nets,
                "crossings": b.crossings,
            })).collect::<Vec<_>>(),
            "total_airwire_crossings": self.total_airwire_crossings,
            "walled_in_proxy": self.walled_in_proxy.iter().map(|w| json!({
                "net": w.net,
                "island": w.island,
                "pos": [((w.pos[0] * 1000.0).round() / 1000.0), ((w.pos[1] * 1000.0).round() / 1000.0)],
                "reachable_cells": w.reachable_cells,
            })).collect::<Vec<_>>(),
            "hot_tiles": self.hot_tiles.iter().map(|h| json!({
                "kind": h.kind,
                "layer": h.layer,
                "bbox_mm": h.bbox_mm.map(|v| (v * 1000.0).round() / 1000.0),
                "demand": (h.demand * 1000.0).round() / 1000.0,
                "capacity": (h.capacity * 1000.0).round() / 1000.0,
                "overflow": (h.overflow * 1000.0).round() / 1000.0,
            })).collect::<Vec<_>>(),
            "elapsed_ms": (self.elapsed_ms * 10.0).round() / 10.0,
        })
    }

    pub fn summary_line(&self) -> String {
        format!(
            "PCBR_CONGESTION_GATE pass={} score={:.2} groute_overflow={:.2} hot_res={} rudy_peak={:.2} polarity_swaps={} bus_crossings={} airwire_crossings={} walled_in={} elapsed_ms={:.1}",
            self.gate_pass,
            self.score,
            self.groute_overflow,
            self.groute_hot_resources,
            self.rudy_peak_ratio,
            self.pair_polarity_swaps.len(),
            self.bus_crossings,
            self.total_airwire_crossings,
            self.walled_in_proxy.len(),
            self.elapsed_ms
        )
    }
}

/// Strict proper segment intersection (ignoring shared endpoints).
pub fn seg_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let eps = 1e-7;
    if (a[0] - c[0]).hypot(a[1] - c[1]) < eps
        || (a[0] - d[0]).hypot(a[1] - d[1]) < eps
        || (b[0] - c[0]).hypot(b[1] - c[1]) < eps
        || (b[0] - d[0]).hypot(b[1] - d[1]) < eps
    {
        return false;
    }
    let cross = |o: [f64; 2], p: [f64; 2], q: [f64; 2]| (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0]);
    let d1 = cross(a, b, c);
    let d2 = cross(a, b, d);
    let d3 = cross(c, d, a);
    let d4 = cross(c, d, b);
    ((d1 > eps && d2 < -eps) || (d1 < -eps && d2 > eps)) && ((d3 > eps && d4 < -eps) || (d3 < -eps && d4 > eps))
}

fn two_farthest(pts: &[[f64; 2]]) -> Option<([f64; 2], [f64; 2])> {
    if pts.len() < 2 {
        return None;
    }
    let mut best = (0usize, 1usize, -1.0f64);
    for i in 0..pts.len() {
        for j in i + 1..pts.len() {
            let d2 = (pts[i][0] - pts[j][0]).powi(2) + (pts[i][1] - pts[j][1]).powi(2);
            if d2 > best.2 {
                best = (i, j, d2);
            }
        }
    }
    Some((pts[best.0], pts[best.1]))
}

/// Check differential pairs for inverted port ordering (crossed P and N endpoint airwires).
pub fn detect_pair_polarity_swaps(m: &Model, sp: &Spec) -> Vec<PolaritySwap> {
    let mut pads_by_net: HashMap<&str, Vec<[f64; 2]>> = HashMap::new();
    for p in &m.pads {
        if !p.net.is_empty() {
            pads_by_net.entry(p.net.as_str()).or_default().push(p.pos);
        }
    }
    let mut swaps = Vec::new();
    for pair in &sp.pairs {
        let Some(pp) = pads_by_net.get(pair.p.as_str()) else { continue };
        let Some(np) = pads_by_net.get(pair.n.as_str()) else { continue };
        let (Some((p0, p1)), Some((mut n0, mut n1))) = (two_farthest(pp), two_farthest(np)) else { continue };
        let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        if dist(p0, n1) + dist(p1, n0) < dist(p0, n0) + dist(p1, n1) {
            std::mem::swap(&mut n0, &mut n1);
        }
        if seg_cross(p0, p1, n0, n1) {
            swaps.push(PolaritySwap {
                p: pair.p.clone(),
                n: pair.n.clone(),
                p_ends: [p0, p1],
                n_ends: [n0, n1],
            });
        }
    }
    swaps
}

/// Build Prim MST edges for a set of 2D points (capped at 32 terminals for speed).
fn mst_edges(pts: &[[f64; 2]]) -> Vec<([f64; 2], [f64; 2])> {
    let n = pts.len();
    if n < 2 || n > 32 {
        return Vec::new();
    }
    let mut in_t = vec![false; n];
    let mut best = vec![f64::INFINITY; n];
    let mut from = vec![0usize; n];
    in_t[0] = true;
    for j in 1..n {
        best[j] = (pts[0][0] - pts[j][0]).hypot(pts[0][1] - pts[j][1]);
    }
    let mut out = Vec::with_capacity(n - 1);
    for _ in 1..n {
        let mut m = usize::MAX;
        let mut bv = f64::INFINITY;
        for j in 0..n {
            if !in_t[j] && best[j] < bv {
                bv = best[j];
                m = j;
            }
        }
        if m == usize::MAX {
            break;
        }
        in_t[m] = true;
        out.push((pts[from[m]], pts[m]));
        for j in 0..n {
            if !in_t[j] {
                let d = (pts[m][0] - pts[j][0]).hypot(pts[m][1] - pts[j][1]);
                if d < best[j] {
                    best[j] = d;
                    from[j] = m;
                }
            }
        }
    }
    out
}

/// Compute total airwire crossings across non-plane routed nets and intra-group crossings per length_group.
pub fn count_crossings(m: &Model, sp: &Spec) -> (usize, usize, Vec<BusCrossing>) {
    let planes: HashSet<&str> = sp.planes.iter().map(String::as_str).collect();
    let active: HashSet<&str> = sp
        .nets
        .iter()
        .map(|n| n.name.as_str())
        .chain(sp.pairs.iter().flat_map(|p| [p.p.as_str(), p.n.as_str()]))
        .filter(|nm| !planes.contains(*nm))
        .collect();
    let mut pads_by_net: HashMap<&str, Vec<[f64; 2]>> = HashMap::new();
    for p in &m.pads {
        if active.contains(p.net.as_str()) {
            pads_by_net.entry(p.net.as_str()).or_default().push(p.pos);
        }
    }
    let mut edges_by_net: HashMap<&str, Vec<([f64; 2], [f64; 2])>> = HashMap::new();
    let mut all_edges: Vec<(&str, [f64; 2], [f64; 2])> = Vec::new();
    for (&nm, pts) in &pads_by_net {
        let es = mst_edges(pts);
        for &(a, b) in &es {
            all_edges.push((nm, a, b));
        }
        edges_by_net.insert(nm, es);
    }
    let mut total_cross = 0usize;
    for i in 0..all_edges.len() {
        for j in i + 1..all_edges.len() {
            if all_edges[i].0 != all_edges[j].0 && seg_cross(all_edges[i].1, all_edges[i].2, all_edges[j].1, all_edges[j].2) {
                total_cross += 1;
            }
        }
    }

    let mut bus_total = 0usize;
    let mut bus_details = Vec::new();
    for lg in &sp.length_groups {
        let mut ge: Vec<(&str, [f64; 2], [f64; 2])> = Vec::new();
        for nm in &lg.nets {
            if let Some(es) = edges_by_net.get(nm.as_str()) {
                for &(a, b) in es {
                    ge.push((nm.as_str(), a, b));
                }
            }
        }
        let mut c = 0usize;
        for i in 0..ge.len() {
            for j in i + 1..ge.len() {
                if ge[i].0 != ge[j].0 && seg_cross(ge[i].1, ge[i].2, ge[j].1, ge[j].2) {
                    c += 1;
                }
            }
        }
        bus_total += c;
        bus_details.push(BusCrossing {
            group: lg.name.clone(),
            nets: lg.nets.len(),
            crossings: c,
        });
    }
    (total_cross, bus_total, bus_details)
}

/// RUDY demand density map over the coarse GCell grid of `gr`.
fn rudy_map(g: &Grid, gr: &Gr, nets: &[NetR], std_pitch_mm: f64) -> (f64, f64, Vec<HotTile>) {
    let n2 = gr.gw * gr.gh;
    let mut dem = vec![0.0f64; n2];
    let tile_mm = gr.gs as f64 * g.res;
    for n in nets {
        let live: Vec<&Vec<(u8, u32)>> = n.islands.iter().filter(|i| !i.is_empty()).collect();
        if live.len() < 2 {
            continue;
        }
        let (mut gx0, mut gy0, mut gx1, mut gy1) = (gr.gw, gr.gh, 0usize, 0usize);
        for isl in live {
            for &(_, c) in isl {
                let x = (c as usize) % g.w;
                let y = (c as usize) / g.w;
                let gx = (x / gr.gs).min(gr.gw - 1);
                let gy = (y / gr.gs).min(gr.gh - 1);
                gx0 = gx0.min(gx);
                gy0 = gy0.min(gy);
                gx1 = gx1.max(gx);
                gy1 = gy1.max(gy);
            }
        }
        if gx0 > gx1 || gy0 > gy1 {
            continue;
        }
        let w = (gx1 - gx0 + 1) as f64;
        let h = (gy1 - gy0 + 1) as f64;
        let hpwl = ((gx1 - gx0) + (gy1 - gy0)).max(1) as f64;
        let track_mult = ((n.w + std_pitch_mm * 0.4) / std_pitch_mm.max(0.05)).max(1.0);
        let per_tile = track_mult * hpwl / (w * h);
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                dem[gy * gr.gw + gx] += per_tile;
            }
        }
    }
    let mut peak_ratio = 0.0f64;
    let mut overflow_sum = 0.0f64;
    let mut hot = Vec::new();
    for gy in 0..gr.gh {
        for gx in 0..gr.gw {
            let d = dem[gy * gr.gw + gx];
            if d <= 0.0 {
                continue;
            }
            let cap = (gr.tile_cap(gx, gy) as f64).max(0.5);
            let ratio = d / cap;
            if ratio > peak_ratio {
                peak_ratio = ratio;
            }
            if d > cap + 1e-3 {
                let ov = d - cap;
                overflow_sum += ov;
                let x0 = g.x0 + (gx * gr.gs) as f64 * g.res;
                let y0 = g.y0 + (gy * gr.gs) as f64 * g.res;
                hot.push(HotTile {
                    kind: "rudy".into(),
                    layer: 0,
                    bbox_mm: [x0, y0, x0 + tile_mm, y0 + tile_mm],
                    demand: d,
                    capacity: cap,
                    overflow: ov,
                });
            }
        }
    }
    hot.sort_by(|a, b| b.overflow.partial_cmp(&a.overflow).unwrap_or(std::cmp::Ordering::Equal));
    hot.truncate(16);
    (peak_ratio, overflow_sum, hot)
}

/// Fast bounded local reachability check per net island: flags pads/islands completely enclosed
/// by foreign obstacles before escaping `escape_mm` (or reaching another island of the same net).
fn walled_in_proxy(g: &Grid, fields: &Fields, nets: &[NetR], nl: usize, cu_layers: &[usize], escape_mm: f64) -> Vec<WalledInIsland> {
    const MAX_EXP: usize = 512;
    let esc_cells2 = (escape_mm / g.res).powi(2);
    let cu_lo = *cu_layers.iter().min().unwrap_or(&0);
    let cu_hi = *cu_layers.iter().max().unwrap_or(&0);
    let mut out = Vec::new();

    for n in nets {
        let live_cnt = n.islands.iter().filter(|i| !i.is_empty()).count();
        if live_cnt < 2 {
            continue;
        }
        for (ii, isl) in n.islands.iter().enumerate() {
            if isl.is_empty() {
                continue;
            }
            // Centroid of this island (in fine-cell coordinates)
            let mut sx = 0.0f64;
            let mut sy = 0.0f64;
            for &(_, c) in isl {
                sx += (c as usize % g.w) as f64;
                sy += (c as usize / g.w) as f64;
            }
            let cx = sx / isl.len() as f64;
            let cy = sy / isl.len() as f64;

            let mut other: HashSet<(u8, u32)> = HashSet::new();
            for (jj, oj) in n.islands.iter().enumerate() {
                if jj != ii {
                    for &cell in oj {
                        other.insert(cell);
                    }
                }
            }

            let mut vis: HashSet<(u8, u32)> = HashSet::new();
            let mut q: VecDeque<(u8, u32)> = VecDeque::new();
            for &(l, c) in isl {
                if ((n.lmask >> l) & 1) != 0 && vis.insert((l, c)) {
                    q.push_back((l, c));
                }
            }
            let mut expanded = 0usize;
            let mut escaped = false;
            while let Some((l, c)) = q.pop_front() {
                expanded += 1;
                if expanded >= MAX_EXP {
                    escaped = true;
                    break;
                }
                let x = (c as usize % g.w) as i32;
                let y = (c as usize / g.w) as i32;
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                if dx * dx + dy * dy >= esc_cells2 {
                    escaped = true;
                    break;
                }
                for (ox, oy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let (nx, ny) = (x + ox, y + oy);
                    if nx < 0 || ny < 0 || nx as usize >= g.w || ny as usize >= g.h {
                        continue;
                    }
                    let nc = (ny as usize * g.w + nx as usize) as u32;
                    if other.contains(&(l, nc)) {
                        escaped = true;
                        break;
                    }
                    if vis.contains(&(l, nc)) {
                        continue;
                    }
                    let t = g.t(nx as usize, ny as usize);
                    let fd = fields.at_t(t, l as usize);
                    if fd.foreign(n.label) >= n.r_neck && fields.keep(l as usize, t) >= n.r_neck {
                        vis.insert((l, nc));
                        q.push_back((l, nc));
                    }
                }
                if escaped {
                    break;
                }
                // Try a through-via layer transition when the net permits multiple layers
                if n.lmask.count_ones() > 1 && n.vr < u16::MAX {
                    let t = g.t(x as usize, y as usize);
                    if fields.hole[t] >= n.vh
                        && fields.off_kept(t, n.label, n.vr, cu_lo, cu_hi)
                        && fields.off_pth(t, n.label, n.vh)
                        && fields.off_smd(g, t, n.vhw)
                        && (0..nl).all(|ll| fields.at_t(t, ll).foreign(n.label) >= n.vr)
                    {
                        for ll in 0..nl {
                            if ll as u8 != l && ((n.lmask >> ll) & 1) != 0 {
                                if other.contains(&(ll as u8, c)) {
                                    escaped = true;
                                    break;
                                }
                                if vis.insert((ll as u8, c)) {
                                    q.push_back((ll as u8, c));
                                }
                            }
                        }
                    }
                }
                if escaped {
                    break;
                }
            }
            if !escaped {
                out.push(WalledInIsland {
                    net: n.name.clone(),
                    island: ii,
                    pos: [g.x0 + cx * g.res, g.y0 + cy * g.res],
                    reachable_cells: vis.len(),
                });
            }
        }
    }
    out
}

/// Evaluate the full pre-route congestion, polarity/crossing, and walled-in feasibility gate.
#[allow(clippy::too_many_arguments)]
pub fn evaluate(
    g: &Grid,
    m: &Model,
    sp: &Spec,
    fields: &Fields,
    nets: &[NetR],
    nl: usize,
    r_std: u16,
    r_via: u16,
    r_hole: u16,
    std_pitch_mm: f64,
    via_pitch_mm: f64,
    capf: f64,
    gr_iters: usize,
    log: &dyn Fn(&str),
) -> CongestionReport {
    let t0 = Instant::now();
    let iters = gr_iters.clamp(5, 25);
    let (gr, _guides) = groute::run(
        g, fields, nets, nl, r_std, r_via, r_hole, std_pitch_mm, via_pitch_mm, capf, iters, 1, log,
    );
    let (groute_overflow, groute_hot_resources) = gr.overflow();
    let tile_mm = gr.gs as f64 * g.res;
    let mut hot_tiles: Vec<HotTile> = gr
        .hot()
        .into_iter()
        .map(|(kind, layer, gx, gy, u, c)| {
            let x0 = g.x0 + (gx * gr.gs) as f64 * g.res;
            let y0 = g.y0 + (gy * gr.gs) as f64 * g.res;
            HotTile {
                kind: match kind {
                    0 => "h".into(),
                    1 => "v".into(),
                    _ => "via".into(),
                },
                layer,
                bbox_mm: [x0, y0, x0 + tile_mm, y0 + tile_mm],
                demand: u as f64,
                capacity: c as f64,
                overflow: (u - c).max(0.0) as f64,
            }
        })
        .collect();
    hot_tiles.sort_by(|a, b| b.overflow.partial_cmp(&a.overflow).unwrap_or(std::cmp::Ordering::Equal));
    hot_tiles.truncate(24);

    let (rudy_peak_ratio, rudy_overflow, rudy_hot) = rudy_map(g, &gr, nets, std_pitch_mm);
    hot_tiles.extend(rudy_hot);

    let pair_polarity_swaps = detect_pair_polarity_swaps(m, sp);
    let (total_airwire_crossings, bus_crossings, bus_details) = count_crossings(m, sp);
    let walled_in_proxy = walled_in_proxy(g, fields, nets, nl, &sp.route_layers, 1.5);

    let gate_pass = walled_in_proxy.is_empty() && pair_polarity_swaps.is_empty() && groute_overflow <= 1e-3;
    let score = 100.0 * walled_in_proxy.len() as f64
        + 20.0 * pair_polarity_swaps.len() as f64
        + 5.0 * groute_overflow
        + 2.0 * rudy_overflow
        + 0.5 * bus_crossings as f64;

    CongestionReport {
        gate_pass,
        score,
        groute_overflow,
        groute_hot_resources,
        rudy_peak_ratio,
        rudy_overflow,
        pair_polarity_swaps,
        bus_crossings,
        bus_details,
        total_airwire_crossings,
        walled_in_proxy,
        hot_tiles,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seg_cross_detects_proper_cross_and_ignores_shared_vertex() {
        assert!(seg_cross([0.0, 0.0], [4.0, 4.0], [0.0, 4.0], [4.0, 0.0]));
        assert!(!seg_cross([0.0, 0.0], [4.0, 0.0], [0.0, 2.0], [4.0, 2.0]));
        assert!(!seg_cross([0.0, 0.0], [4.0, 4.0], [0.0, 0.0], [4.0, 0.0]));
    }

    #[test]
    fn mst_edges_spans_four_points() {
        let es = mst_edges(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0]]);
        assert_eq!(es.len(), 3);
    }
}
