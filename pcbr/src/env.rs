//! Router environment (`Env`), net setup (`make_net`), context builders, and shared result accumulators.

use crate::field::{self, Grid, Items, DQ};
use crate::groute;
use crate::model::{self, Model, Spec};
use crate::route::{self, Class, Ctx, NetR, State};
use std::collections::HashMap;
use std::time::Instant;

pub type Seg = (usize, f64, f64, f64, f64, f64); // copper layer, x1, y1, x2, y2, width

/// a solution's new copper per net name
#[derive(Clone)]
pub struct Acc {
    pub segs: Vec<Seg>,
    pub vias: Vec<(f64, f64)>,
    pub tvias: Vec<(f64, f64, u8)>, // vias of the other types (via type index)
    pub routed: bool,
    pub islands: usize,
    pub conf: Vec<(u8, i32, i32)>,
}


pub struct Env {
    pub vts: Vec<route::ViaT>, // the via types (filled once the classes are known)
    pub g: Grid,
    pub nl: usize,
    pub ncu: usize, // copper layers
    pub res: f64,
    pub clr: f64,
    pub radii: Vec<f64>,
    pub k_via: usize,
    /// the radius other nets' copper keeps a via at (via_keep): its ring's, or more where the hole clearance asks it
    pub via_hw: f64,
    pub hole_clr: f64, // the board's hole clearance (rules.hole_clearance)
    pub route_layers: Vec<usize>,
    pub neck_len: f64,
    /// per-net neck lengths from the spec (NetSpec.neck_len > 0), else neck_len
    pub neck_lens: std::collections::HashMap<String, f64>,
    pub margin: i32,
    pub via_d: f64,
    pub vh_units: u16,
    pub hole_to_hole: f64,
    /// plane stitches' neck width: 0.1 mm, or the board's minimum track width when that is more (board-c: 0.149 -
    /// 0.1 mm stitch necks were 15 track_width errors)
    pub stitch_neck: f64,
    /// the board's inside on a coarse grid of about 0.8 mm, for the search's distance estimate
    pub geo: route::Geo,
    /// scale of a neck step's extra cost (NetR.neck_cost); 1, PCBR_NECK_COST=0 turns it off for a comparison
    pub neck_cost: f64,
    /// nets with several vias per layer change (NetSpec.via_n): the vias' centres round the path's point (mm) and how
    /// far the farthest is from it
    pub vgroups: HashMap<String, (Vec<(f64, f64)>, f64)>,
    /// of those, the nets whose groups are for the current's way only (NetSpec.via_between): the pads' centre cells
    pub vbetween: HashMap<String, Vec<u32>>,
    /// the nets with a via price factor (NetSpec.via_cost_mult other than 1; infinite = no new via)
    pub via_mult: HashMap<String, f32>,
}

impl Env {
    pub fn u(&self, mm: f64) -> u16 {
        (mm / self.res * DQ).ceil().min(65000.0) as u16
    }
    pub fn class(&mut self, r: f64) -> usize {
        if let Some(i) = self.radii.iter().position(|&x| (x - r).abs() < 1e-6) {
            i
        } else {
            self.radii.push(r);
            self.radii.len() - 1
        }
    }
}

pub fn bbox(g: &Grid, isl: &[Vec<(u8, u32)>]) -> (i32, i32, i32, i32) {
    let (mut bx0, mut by0, mut bx1, mut by1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for is in isl {
        for &(_, c) in is {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            bx0 = bx0.min(x);
            by0 = by0.min(y);
            bx1 = bx1.max(x);
            by1 = by1.max(y);
        }
    }
    if bx0 == i32::MAX { (0, 0, 0, 0) } else { (bx0, by0, bx1, by1) }
}

/// params plan_edge_reach in mm: round a plan's own ends the board's edge band is open to it (0: twice plan_edge)
pub fn plan_edge_reach(p: &model::Params) -> f64 {
    if p.plan_edge_reach > 0.0 { p.plan_edge_reach } else { 2.0 * p.plan_edge }
}

/// PCBR_STOP_NO_WAY=1, or the gate run (PCBR_STOP_AFTER=gate): a net known to stay open ends the run
pub fn stop_no_way() -> bool {
    std::env::var("PCBR_STOP_NO_WAY").is_ok_and(|v| v == "1") || std::env::var("PCBR_STOP_AFTER").as_deref() == Ok("gate")
}

/// a via price factor as the spec writes it
pub fn mult_s(f: f32) -> String {
    if f.is_finite() { format!("{f}") } else { "inf".to_string() }
}

/// an ordinary net, or a pair's fat middle (`via`: its via pair's copper radius and hole distance)
#[allow(clippy::too_many_arguments)]
pub fn make_net(env: &Env, name: &str, label: u16, w: f64, wn: f64, lmask: u32, isl: Vec<Vec<(u8, u32)>>, priority: f64,
            length_cost: f64, via: Option<(f64, u16)>, margin: i32) -> NetR {
    let g = env.g;
    let (bx0, by0, bx1, by1) = bbox(&g, &isl);
    let win = ((bx0 - margin).max(0), (by0 - margin).max(0), (bx1 + margin).min(g.w as i32 - 1), (by1 + margin).min(g.h as i32 - 1));
    // the neck zone reaches as far as the neck is long, whatever the search window's margin (NetR::nwin)
    let nlen = env.neck_lens.get(name).copied().unwrap_or(env.neck_len) / env.res;
    let nm = margin.max(nlen.ceil() as i32 + 1);
    let nwin = ((bx0 - nm).max(0), (by0 - nm).max(0), (bx1 + nm).min(g.w as i32 - 1), (by1 + nm).min(g.h as i32 - 1));
    let neck = neck_zone(&g, &isl, nwin, nlen);
    let deep = deep_cells(&g, &isl, win, w / 2.0 / env.res + 1.0);
    let clr = env.clr;
    let kf = env.radii.iter().position(|&x| (x - (w / 2.0 + clr)).abs() < 1e-6).expect("class");
    let kn = env.radii.iter().position(|&x| (x - (wn / 2.0 + clr)).abs() < 1e-6).expect("class");
    // a net with a via group (Env.vgroups): the search keeps a circle round the path's point that holds the whole group
    let (vhw, vh) = via.unwrap_or_else(|| match env.vgroups.get(name) {
        Some((_, reach)) => (reach + env.via_hw, env.vh_units + env.u(*reach)),
        None => (env.via_hw, env.vh_units),
    });
    let vk = env.radii.iter().position(|&x| (x - (vhw + clr)).abs() < 1e-6).expect("via class");
    // groups on the current's way only (NetSpec.via_between): the islands that hold one of those pads
    let trunk: Vec<bool> = match (via.is_none() && env.vgroups.contains_key(name), env.vbetween.get(name)) {
        (true, Some(cells)) => isl.iter().map(|is| is.iter().any(|&(_, c)| cells.contains(&c))).collect(),
        _ => Vec::new(),
    };
    NetR {
        name: name.to_string(),
        label,
        w,
        wn,
        k_full: kf,
        k_neck: kn,
        r_full: env.u(env.radii[kf]),
        r_neck: env.u(env.radii[kn]),
        lmask,
        neck_cost: if w - wn >= 0.1 - 1e-9 { (env.neck_cost * (w / wn - 1.0)) as f32 } else { 0.0 },
        vk,
        vr: env.u(env.radii[vk]),
        vhw,
        vh,
        trunk,
        islands: isl,
        win,
        nwin,
        neck,
        deep,
        guide: Vec::new(),
        gwin: win,
        conf_cells: Vec::new(),
        length_cost: length_cost as f32,
        priority,
        route: None,
        conflicts: 0,
        failed: false,
        grow: 0,
        conf_streak: 0,
        fails: 0,
        pres_scale: 1.0,
        // a plane stitch and a fan-out (`via` given) are the via the spec asks for: not priced by the net's factor
        via_mult: if via.is_none() { env.via_mult.get(name).copied().unwrap_or(1.0) } else { 1.0 },
        src_dir: Vec::new(),
        vpair: 0.0,
        vstraight: 0,
        nogo: Default::default(),
        attract: Default::default(),
        attract_core: Default::default(),
        attract_v: Default::default(),
        via_plan: None,
        via_goal: None,
        goal_h: None,
        skip_guide: false,
        start: None,
        noref: None,
        edge: None,
    }
}

/// the pairs' channels: a pair after an AC cap (`after`) continues its upstream pair; per channel its pairs from the
/// connector end back, each with whether its P is the channel's N (PCIe TX swaps P/N at the caps)
pub fn channels(m: &Model, sp: &Spec) -> Vec<Vec<(usize, bool)>> {
    // a 2-net part (the AC cap: its footprint may carry extra unconnected pads) joining nets a and b
    let two_pin = |a: &str, b: &str| -> bool {
        m.fps.iter().any(|f| {
            let mut ns: Vec<&str> = m.pads.iter().filter(|p| p.refdes == f.refdes && !p.net.is_empty()).map(|p| p.net.as_str()).collect();
            ns.sort();
            ns.dedup();
            ns.len() == 2 && ((ns[0] == a && ns[1] == b) || (ns[0] == b && ns[1] == a))
        })
    };
    let upstream: std::collections::HashSet<&str> = sp.pairs.iter().filter_map(|p| p.after.as_deref()).collect();
    let mut out = Vec::new();
    for (k, p) in sp.pairs.iter().enumerate() {
        if upstream.contains(p.p.as_str()) {
            continue; // judged as part of its downstream channel
        }
        let mut chain = vec![(k, false)];
        let (mut cur, mut sw) = (k, false);
        while let Some(up) = &sp.pairs[cur].after {
            let Some(u) = sp.pairs.iter().position(|q| &q.p == up) else { break };
            // the upstream P continues into this pair's N: swapped (relative to the channel)
            let s2 = sw != two_pin(&sp.pairs[u].p, &sp.pairs[cur].n);
            chain.push((u, s2));
            (cur, sw) = (u, s2);
        }
        out.push(chain);
    }
    out
}

/// the name of a pair plan's fat net: "P~N"; the second and later legs of a pair planned in legs (pairs::split_legs) "P~N#2" ...
pub fn fat_name(p: &str, n: &str, leg: usize) -> String {
    if leg == 0 { format!("{p}~{n}") } else { format!("{p}~{n}#{}", leg + 1) }
}

/// chamfer 3-4 distance (x3, saturating) of every cell to the nearest set cell of a 2D bitset
pub fn chamfer(g: &Grid, bits: &[u64]) -> Vec<u16> {
    crate::geom::chamfer_bits(g.w, g.h, bits)
}

/// the via types: [0] the through via, then the spec's others that span at least two routing layers
pub fn via_types(env: &Env, sp: &Spec, ncu: usize) -> Vec<route::ViaT> {
    let mut out = vec![route::ViaT { lo: 0, hi: (env.nl - 1) as u8, k: env.k_via, r: env.u(env.radii[env.k_via]), h: env.vh_units,
                                     hw: env.via_hw, cost: 1.0, d: sp.via_d, drill: sp.via_drill, top: 0, bottom: ncu - 1 }];
    for v in &sp.via_types {
        let lo = env.route_layers.iter().position(|&l| l >= v.top);
        let hi = env.route_layers.iter().rposition(|&l| l <= v.bottom);
        let (Some(lo), Some(hi)) = (lo, hi) else { continue };
        assert!(out.len() < 8, "at most 7 via types besides the through via (route.rs keeps a cache of 8)");
        if hi <= lo {
            continue; // not two routing layers apart: no use for a layer change
        }
        let hw = via_keep(v.d, v.drill, env.hole_clr, env.clr);
        let k = env.radii.iter().position(|&x| (x - (hw + env.clr)).abs() < 1e-6).expect("via type class");
        out.push(route::ViaT { lo: lo as u8, hi: hi as u8, k, r: env.u(env.radii[k]), h: env.u(env.hole_to_hole + v.drill / 2.0 + 0.008),
                               hw, cost: v.cost as f32, d: v.d, drill: v.drill, top: v.top, bottom: v.bottom });
    }
    out
}

pub fn build_fast_grid(env: &Env, fields: &field::Fields, sp: &Spec) -> route::FastGrid {
    let g = env.g;
    let r_via = env.u(env.radii[env.k_via]);
    let via_over = env.via_hw - env.via_d / 2.0;
    // Standard signal track widths for FastGrid's per-cell bitmasks:
    // - std_w = modal net width (so `r_full <= r_full_std` covers all standard signal & pair nets)
    // - std_wn = min positive neck width (so `r_neck >= r_neck_std` covers every net)
    let mut w_counts: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    for n in &sp.nets {
        *w_counts.entry(n.width.to_bits()).or_insert(0) += 1;
    }
    let std_w = w_counts.into_iter().max_by_key(|&(_, c)| c).map(|(b, _)| f64::from_bits(b)).unwrap_or(0.1);
    let std_wn = sp.nets.iter().map(|n| n.neck).filter(|&w| w > 0.0).fold(std_w, f64::min);
    let r_full_std = env.u(std_w / 2.0 + env.clr);
    let r_neck_std = env.u(std_wn / 2.0 + env.clr);
    route::FastGrid::build(&g, fields, env.nl, r_full_std, r_neck_std, r_via, env.vh_units, env.via_hw - via_over)
}

pub fn make_ctx_ref<'a>(env: &'a Env, fields: &'a field::Fields, fast: route::FastRef<'a>, sp: &Spec, pr: &model::Params) -> Ctx<'a> {
    let g = env.g;
    let gs = (0.5 / env.res).round() as i32;
    let r_via = env.u(env.radii[env.k_via]);
    let via_over = env.via_hw - env.via_d / 2.0;
    Ctx {
        g,
        geo: if std::env::var("PCBR_NO_GEO").is_ok() { None } else { Some(&env.geo) },
        f: fields,
        fast,
        nl: env.nl,
        layer_cost: sp.layer_cost.iter().map(|&c| c as f32).collect(),
        classes: env.radii.iter().map(|&r| Class { r }).collect(),
        k_via: env.k_via,
        r_via,
        r_hole: env.vh_units,
        via_hw: env.via_hw,
        via_over,
        via_cost: (pr.via_cost / env.res) as f32,
        bend45: (pr.bend45 / env.res) as f32,
        bend90: (pr.bend90 / env.res) as f32,
        astar_w: pr.astar_w as f32,
        // by default twice the board's states: a search that ends there has seen everything, so its "no path" is
        // proven (a fixed 20 or 30 million ended whole-board tries early on a 62 million state board and called it no path)
        max_expand: if pr.max_expand > 0 { pr.max_expand } else { 2 * g.n() * env.nl },
        why: match std::env::var("PCBR_WHY") {
            Ok(v) if v.is_empty() || v == "1" => Some(Vec::new()),
            Ok(v) => Some(v.split(',').map(str::to_string).collect()),
            Err(_) => pr.why.then(Vec::new),
        },
        via_gap_steps: ((0.2 + sp.via_drill + sp.quant) / env.res).ceil() as u8,
        own_via_c: (env.hole_to_hole + sp.via_drill + sp.quant) / env.res,
        gs,
        gw: g.w.div_ceil(gs as usize),
        ref_penalty: pr.ref_penalty as f32,
        no_patch: if pr.patch_skip_groups { sp.length_groups.iter().flat_map(|lg| lg.nets.iter().cloned()).collect() } else { Default::default() },
        vt: env.vts.clone(),
    }
}

pub fn make_ctx<'a>(env: &'a Env, fields: &'a field::Fields, sp: &Spec, pr: &model::Params) -> Ctx<'a> {
    let fast = build_fast_grid(env, fields, sp);
    make_ctx_ref(env, fields, route::FastRef::Owned(fast), sp, pr)
}

pub fn make_ctx_with_fast<'a>(env: &'a Env, fields: &'a field::Fields, fast: &'a route::FastGrid, sp: &Spec, pr: &model::Params) -> Ctx<'a> {
    make_ctx_ref(env, fields, route::FastRef::Borrowed(fast), sp, pr)
}

#[allow(clippy::too_many_arguments)]
pub fn run_phase(env: &Env, fields: &field::Fields, nets: &mut [NetR], sp: &Spec, pr: &model::Params, gr_iters: usize,
             t0: Instant, log: &dyn Fn(&str)) -> route::Outcome {
    let g = env.g;
    let nl = env.nl;
    let gs = (0.5 / env.res).round() as i32;
    let ctx = make_ctx(env, fields, sp, pr);
    if gr_iters > 0 {
        let std_w = sp.nets.iter().map(|n| n.width).fold(f64::INFINITY, f64::min).max(0.09);
        let r_std = env.u(std_w / 2.0 + env.clr);
        let (_gr, guides) = groute::run(&g, fields, nets, nl, r_std, ctx.r_via, ctx.r_hole, std_w + sp.clearance,
                                         2.0 * env.via_hw + sp.clearance, pr.gr_cap, gr_iters, pr.gr_grow, log);
        for (n, gd) in nets.iter_mut().zip(guides) {
            let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for (wi, &wd) in gd.iter().enumerate() {
                if wd == 0 {
                    continue;
                }
                for b in 0..64 {
                    if (wd >> b) & 1 == 1 {
                        let gi = wi * 64 + b;
                        let (gx, gy) = ((gi % ctx.gw) as i32, (gi / ctx.gw) as i32);
                        x0 = x0.min(gx * gs);
                        y0 = y0.min(gy * gs);
                        x1 = x1.max(gx * gs + gs - 1);
                        y1 = y1.max(gy * gs + gs - 1);
                    }
                }
            }
            if x0 != i32::MAX && n.via_goal.is_none() {
                n.gwin = (x0.max(n.win.0), y0.max(n.win.1), x1.min(n.win.2), y1.min(n.win.3));
                n.guide = gd;
            }
        }
    }
    let mut st = State::new(env.radii.len(), &g, nl);
    route::negotiate(&ctx, &mut st, nets, pr, t0, log)
}

/// a finished solution's copper put on the board as fixed copper (PCBR_REFILL_CHECK): its tracks and vias added, the
/// fixed copper it drops (drop_tracks, drop_vias) taken off
pub fn solution_into(m: &mut Model, sol: &serde_json::Value) {
    let f = |v: &serde_json::Value| v.as_f64().expect("a number in the solution");
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    for d in sol["drop_tracks"].as_array().into_iter().flatten() {
        let (net, l) = (d[0].as_str().unwrap_or(""), d[1].as_u64().unwrap_or(0) as usize);
        if let Some(i) = m.tracks.iter().position(|t| t.0 == net && t.1 == l && near(t.2, f(&d[2])) && near(t.3, f(&d[3])) && near(t.4, f(&d[4])) && near(t.5, f(&d[5]))) {
            m.tracks.swap_remove(i);
        }
    }
    for d in sol["drop_vias"].as_array().into_iter().flatten() {
        let net = d[0].as_str().unwrap_or("");
        if let Some(i) = m.vias.iter().position(|v| v.0 == net && near(v.1, f(&d[1])) && near(v.2, f(&d[2]))) {
            m.vias.swap_remove(i);
        }
    }
    // (diameter, drill, top, bottom); 0 is the through via
    let vt: Vec<(f64, f64, usize, usize)> = sol["via_types"].as_array().expect("via_types in the solution").iter()
        .map(|t| (f(&t["d"]), f(&t["drill"]), t["top"].as_u64().unwrap() as usize, t["bottom"].as_u64().unwrap() as usize)).collect();
    for n in sol["nets"].as_array().expect("nets in the solution") {
        let name = n["name"].as_str().expect("a net's name").to_string();
        for s in n["segments"].as_array().into_iter().flatten() {
            m.tracks.push((name.clone(), s[0].as_u64().unwrap() as usize, f(&s[1]), f(&s[2]), f(&s[3]), f(&s[4]), f(&s[5])));
        }
        for v in n["vias"].as_array().into_iter().flatten() {
            m.vias.push((name.clone(), f(&v[0]), f(&v[1]), vt[0].0, vt[0].1, vt[0].2, vt[0].3));
        }
        for v in n["tvias"].as_array().into_iter().flatten() {
            let t = vt[v[2].as_u64().unwrap() as usize];
            m.vias.push((name.clone(), f(&v[0]), f(&v[1]), t.0, t.1, t.2, t.3));
        }
    }
}

/// per routing layer the cells with no reference plane under them: outside every fill (any net) of its reference
/// layers after a 0.35 mm closing (a via's clearance hole in a plane is no gap); None when no layer has a reference
pub fn noref_masks(g: &Grid, sp: &Spec, it: &Items) -> Option<std::sync::Arc<Vec<Vec<u64>>>> {
    use rayon::prelude::*;
    if sp.ref_layers.iter().all(|r| r.is_empty()) {
        return None;
    }
    let words = g.n().div_ceil(64);
    let close = (3.0 * 0.35 / g.res).round() as u16;
    let out: Vec<Vec<u64>> = sp.ref_layers.par_iter().map(|refs| {
        if refs.is_empty() {
            return vec![0u64; words]; // no reference layer: no constraint
        }
        let mut bits = vec![0u64; words];
        let mut cells = Vec::new();
        for &l in refs {
            for (s_, _, _) in &it.fills[l] {
                cells.clear();
                field::shape_cells(g, s_, 0.0, &mut cells);
                for &c in &cells {
                    bits[c >> 6] |= 1 << (c & 63);
                }
            }
        }
        let d_to = chamfer(g, &bits);
        let dil: Vec<u64> = (0..words).map(|w| {
            let mut v = 0u64;
            for b in 0..64 {
                let c = w * 64 + b;
                if c < g.n() && d_to[c] <= close {
                    v |= 1 << b;
                }
            }
            v
        }).collect();
        let not_dil: Vec<u64> = dil.iter().map(|w| !w).collect();
        let d_in = chamfer(g, &not_dil);
        (0..words).map(|w| {
            let mut v = 0u64;
            for b in 0..64 {
                let c = w * 64 + b;
                if c < g.n() && d_in[c] <= close {
                    v |= 1 << b; // not inside the closed fill: no reference
                }
            }
            v
        }).collect()
    }).collect();
    Some(std::sync::Arc::new(out))
}

/// the process's peak resident memory so far (GB)
#[cfg(unix)]
pub fn peak_gb() -> f64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    // ru_maxrss: bytes on macOS, KiB on Linux
    let b = if cfg!(target_os = "macos") { ru.ru_maxrss as f64 } else { ru.ru_maxrss as f64 * 1024.0 };
    b / 1e9
}

#[cfg(not(unix))]
pub fn peak_gb() -> f64 {
    0.0
}

/// The radius other nets' copper keeps a via at, as if it were the via's copper: the ring's, or - where the board's
/// hole clearance reaches farther than the clearance round the ring - hole radius + hole clearance - clearance. JLC
/// lists "Via hole to Track 0.2mm"; a 0.3 / 0.15 via with clearance 0.09 stood 0.165 mm from other copper with its
/// hole (board G n27b10k: 1783 of 2961 vias between 0.15 and 0.2). Fixed holes get the same in field::build
pub fn via_keep(d: f64, drill: f64, hole_clearance: f64, clr: f64) -> f64 {
    (d / 2.0).max(drill / 2.0 + hole_clearance - clr)
}

pub fn seg_len(s: &Seg) -> f64 {
    (s.3 - s.1).hypot(s.4 - s.2)
}

/// the net's own cells whose whole disk of radius `r` cells (same layer) is own copper. Per layer and row the distance
/// to the nearest cell that is not own, then one look-up per row of the disk: linear in the own cells (a hash look-up
/// per disk cell took half an hour for a net with poured copper on a routing layer)
pub fn deep_cells(g: &Grid, isl: &[Vec<(u8, u32)>], _win: (i32, i32, i32, i32), r: f64) -> route::FxSet<u64> {
    let n = g.n() as u64;
    let k = r.ceil() as i32;
    // per row offset dy of the disk: the largest |dx| inside it
    let half: Vec<Option<u32>> = (-k..=k).map(|dy| (0..=k).rev().find(|&dx| ((dx * dx + dy * dy) as f64) <= r * r).map(|dx| dx as u32)).collect();
    let mut by_layer: std::collections::BTreeMap<u8, Vec<u32>> = Default::default();
    for &(l, c) in isl.iter().flatten() {
        by_layer.entry(l).or_default().push(c);
    }
    let mut out = route::FxSet::default();
    for (l, cells) in by_layer {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &c in &cells {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let (bw, bh) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
        // run: 0 = not own, else the distance in cells to the nearest cell of the row that is not own (the box edge is one)
        let mut run = vec![0u32; bw * bh];
        for &c in &cells {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            run[(y - y0) as usize * bw + (x - x0) as usize] = u32::MAX;
        }
        for row in run.chunks_mut(bw) {
            let mut d = 0u32;
            for v in row.iter_mut() {
                d = if *v == 0 { 0 } else { d + 1 };
                *v = (*v).min(d);
            }
            let mut d = 0u32;
            for v in row.iter_mut().rev() {
                d = if *v == 0 { 0 } else { d + 1 };
                *v = (*v).min(d);
            }
        }
        for &c in &cells {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            let deep = half.iter().enumerate().all(|(j, m)| {
                let Some(m) = *m else { return true };
                let yy = y + j as i32 - k;
                yy >= y0 && yy <= y1 && run[(yy - y0) as usize * bw + (x - x0) as usize] > m
            });
            if deep {
                out.insert(l as u64 * n + c as u64);
            }
        }
    }
    out
}

/// window-local bitset of cells within `len` cells of the net's own fixed copper (chamfer 3-4 distance transform)
pub fn neck_zone(g: &Grid, isl: &[Vec<(u8, u32)>], win: (i32, i32, i32, i32), len: f64) -> Vec<u64> {
    let (x0, y0, x1, y1) = win;
    let ww = (x1 - x0 + 1) as usize;
    let wh = (y1 - y0 + 1) as usize;
    let inf = u32::MAX / 2;
    let mut d = vec![inf; ww * wh];
    for is in isl {
        for &(_, c) in is {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            if x >= x0 && y >= y0 && x <= x1 && y <= y1 {
                d[(y - y0) as usize * ww + (x - x0) as usize] = 0;
            }
        }
    }
    for y in 0..wh {
        for x in 0..ww {
            let i = y * ww + x;
            let mut v = d[i];
            if x > 0 { v = v.min(d[i - 1] + 3); }
            if y > 0 {
                v = v.min(d[i - ww] + 3);
                if x > 0 { v = v.min(d[i - ww - 1] + 4); }
                if x + 1 < ww { v = v.min(d[i - ww + 1] + 4); }
            }
            d[i] = v;
        }
    }
    for y in (0..wh).rev() {
        for x in (0..ww).rev() {
            let i = y * ww + x;
            let mut v = d[i];
            if x + 1 < ww { v = v.min(d[i + 1] + 3); }
            if y + 1 < wh {
                v = v.min(d[i + ww] + 3);
                if x + 1 < ww { v = v.min(d[i + ww + 1] + 4); }
                if x > 0 { v = v.min(d[i + ww - 1] + 4); }
            }
            d[i] = v;
        }
    }
    let lim = (len * 3.0) as u32;
    let mut bits = vec![0u64; (ww * wh).div_ceil(64)];
    for (i, &v) in d.iter().enumerate() {
        if v <= lim {
            bits[i >> 6] |= 1 << (i & 63);
        }
    }
    bits
}
