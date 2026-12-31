//! Routing failure diagnostics (`WHY` reports, blocker attribution, and neck-ladder analysis).

use super::{Ctx, NetR, State, DIRS};
use crate::geom::chamfer_u32;
use std::sync::atomic::AtomicU64;

/// nets the why report has been written for (once per run)
pub(super) static WHY_DONE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);
/// the why report of a search with walls: the steps another net's route refused (layer, x, y, 1 = at neck width) and
/// the open groups (index, centre in cells) - `why_blockers` finds out whose routes they are
#[allow(clippy::type_complexity)]
pub(super) static WHY_BLOCK: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (Vec<(u8, i32, i32, u8)>, Vec<(usize, f64, f64)>)>>> =
    std::sync::LazyLock::new(Default::default);
/// above 0 while a trial repair runs (its state is put back, its log is quiet): no why report from there
pub(super) static WHY_OFF: AtomicU64 = AtomicU64::new(0);
/// one report's neck ladder at a time (each of its passes holds two board-sized arrays)
pub(super) static WHY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// whose routes close the way of a net the clean-up could not route (the why report): each routed net near the steps
/// the search was refused is taken off the occupancy in turn; the steps that come free are its share
pub(super) fn why_blockers(ctx: &Ctx, st: &State, nets: &[NetR], i: usize, log: &dyn Fn(&str)) {
    let Some((taken, groups)) = WHY_BLOCK.lock().unwrap().remove(&nets[i].name) else { return };
    let ni = &nets[i];
    let idx: Vec<(usize, usize)> = taken.iter().map(|&(l, x, y, slot)| (if slot == 1 { ni.k_neck } else { ni.k_full }, ctx.sl(l as usize, x, y))).collect();
    let before: Vec<u8> = idx.iter().map(|&(k, c)| st.o(k, c)).collect();
    let m = (3.0 / ctx.g.res) as i32;
    let (x0, y0) = (taken.iter().map(|t| t.1).min().unwrap() - m, taken.iter().map(|t| t.2).min().unwrap() - m);
    let (x1, y1) = (taken.iter().map(|t| t.1).max().unwrap() + m, taken.iter().map(|t| t.2).max().unwrap() + m);
    // a plane stitch has no open group (its goal is a via inside its plane): its distances count from the island it
    // starts at (they were printed as the square root of f64::MAX, and every blocker "nearest" at the same first step)
    let own: Vec<(usize, f64, f64)> = if !groups.is_empty() { Vec::new() } else {
        ni.islands.first().filter(|c| !c.is_empty()).map(|c| {
            let (sx, sy) = c.iter().fold((0.0, 0.0), |a, &(_, q)| (a.0 + (q as usize % ctx.g.w) as f64, a.1 + (q as usize / ctx.g.w) as f64));
            vec![(0usize, sx / c.len() as f64, sy / c.len() as f64)]
        }).unwrap_or_default()
    };
    let from: &[(usize, f64, f64)] = if groups.is_empty() { &own } else { &groups };
    let mut out: Vec<(usize, &str, (u8, i32, i32), f64, usize)> = Vec::new();
    for (j, nj) in nets.iter().enumerate() {
        let Some(rj) = nj.route.as_ref() else { continue };
        if j == i || !rj.paths.iter().flatten().any(|a| a.x >= x0 && a.x <= x1 && a.y >= y0 && a.y <= y1) {
            continue;
        }
        ctx.stamp(st, nj, rj, false);
        let (mut cnt, mut best) = (0usize, (f64::MAX, 0usize, 0usize));
        for (q, &(k, c)) in idx.iter().enumerate() {
            if st.o(k, c) < before[q] {
                cnt += 1;
                for &(gi, cx, cy) in from {
                    let d2 = (taken[q].1 as f64 - cx).powi(2) + (taken[q].2 as f64 - cy).powi(2);
                    if d2 < best.0 { best = (d2, q, gi); }
                }
            }
        }
        ctx.stamp(st, nj, rj, true);
        if cnt > 0 {
            out.push((cnt, nj.name.as_str(), (taken[best.1].0, taken[best.1].1, taken[best.1].2), best.0.sqrt() * ctx.g.res, best.2));
        }
    }
    // nearest to an open group first: what walls a group in stands next to it (the search's refused steps span its
    // whole flood, so a route at the far end of the board may count more steps than the one at the group)
    out.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap().then(b.0.cmp(&a.0)).then(a.1.cmp(b.1)));
    if out.is_empty() {
        log(&format!("WHY {} BLOCKED: {} steps were refused by other nets' routes, none by a route that still stands", ni.name, taken.len()));
    }
    for &(cnt, name, (l, x, y), d, gi) in out.iter().take(8) {
        let (px, py) = ctx.g.mm(x, y);
        let whence = if from.is_empty() { String::new() } else if groups.is_empty() { format!(", {:.2} mm from the island it starts at", d) }
                     else { format!(", {:.2} mm from open group {}", d, gi) };
        log(&format!("WHY {} BLOCKED by {}: {} of the {} steps a route refused the search, nearest ({:.2}, {:.2}) routing layer {}{}",
                     ni.name, name, cnt, taken.len(), px, py, l, whence));
    }
}

/// Diagnostic breakdown when a whole-board search fails to join an island (`WHY <net> ...`),
/// including per-layer refusal counts, via-refusal attribution, blocker capture for `why_blockers`,
/// and the minimax neck-length ladder.
#[allow(clippy::too_many_arguments)]
pub(super) fn report_no_path(
    ctx: &Ctx,
    net: &NetR,
    hard: bool,
    cut: bool,
    geo_cut: bool,
    pocket_dead: bool,
    pocket_empty: bool,
    expanded: usize,
    own_c: f64,
    isl: &[Vec<(u8, u32)>],
    live: &[usize],
    joined: &[bool],
    tree: &[(u8, i32, i32)],
    own_vias: &[(i32, i32, f64)],
    off_list: &[bool],
    reached: &dyn Fn(usize, i32, i32) -> bool,
    track_ok: &(dyn Fn(usize, usize, usize, i32, i32) -> Option<bool> + Sync),
    via_ok: &(dyn Fn(i32, i32, &[(i32, i32, f64)]) -> bool + Sync),
    occ_b: &dyn Fn(usize, usize, usize, i32, i32) -> u8,
    in_nwin: &dyn Fn(i32, i32) -> bool,
) {
    let g = ctx.g;
    let nl = ctx.nl;
    let n = g.n();
    let (ww, wn) = (g.w, g.w * g.h);
    let fd = &ctx.f.fd;
    let upm = crate::field::DQ / g.res; // units per mm
        eprintln!("WHY {} w {} wn {} r_full {:.3} r_neck {:.3} via_r {:.3} via_hole {:.3} gap_steps {} lmask {:b} nl {} tree_cells {} expanded {} groups {} joined {}",
        net.name, net.w, net.wn, net.r_full as f64 / upm, net.r_neck as f64 / upm, net.vr as f64 / upm, net.vh as f64 / upm,
        ctx.via_gap_steps, net.lmask, nl, tree.len(), expanded, isl.len(), joined.iter().filter(|&&j| j).count());
    if net.via_mult != 1.0 {
        eprintln!("WHY {} via_cost_mult {}: {}", net.name, if net.via_mult.is_finite() { net.via_mult.to_string() } else { "inf".to_string() },
            if net.via_mult.is_finite() { "a new via costs this net that many times via_cost" }
            else { "this search had no new via - the net changes layer only at vias it already has; 'via possible' below counts where one would fit, not where it may stand" });
    }
    eprintln!("WHY {} search: {}{}", net.name, if hard { "with walls - other nets' routes of this run block like fixed copper (the clean-up after a negotiation)" }
        else { "against the fixed copper alone (other nets' routes do not block)" },
        if cut { "; ENDED ON THE STEP BUDGET, not on an empty queue: 'reached' below is what it got to by then, the open groups are not proven unreachable" }
        else if geo_cut { "; NOT RUN: the board outline has no way from the tree to an open group" }
        else if pocket_dead { "; target pocket closed (reverse-pocket check)" }
        else { "" });
    let open: Vec<usize> = live.iter().copied().filter(|&i| !joined[i]).take(24).collect();
    let cen: Vec<(f64, f64)> = open.iter().map(|&i| {
        let (mut sx, mut sy) = (0.0, 0.0);
        for &(_, c) in &isl[i] { sx += (c as usize % g.w) as f64; sy += (c as usize / g.w) as f64; }
        (sx / isl[i].len() as f64, sy / isl[i].len() as f64)
    }).collect();
    // per open group and layer: nearest reached cell, nearest edge step refused as "too close to other copper",
    // nearest refused as "fits at neck width but outside the neck zone"
    let big = (f64::MAX, 0i32, 0i32, 0u16);
    let mut near_r = vec![[big; 8]; open.len()];
    let mut near_c = vec![[big; 8]; open.len()];
    let mut near_z = vec![[big; 8]; open.len()];
    let mut near_o = vec![[big; 8]; open.len()];
    let mut taken: Vec<(u8, i32, i32, u8)> = Vec::new();
    let mut cnt = vec![[0usize; 6]; nl]; // reached, edge free, edge too close, edge neck-fit outside zone, via ok, taken by a route
    for l in 0..nl {
        for y in 0..g.h as i32 {
            for x in 0..g.w as i32 {
                if !reached(l, x, y) { continue; }
                cnt[l][0] += 1;
                if via_ok(x, y, &own_vias) { cnt[l][4] += 1; }
                for (j, &(cx, cy)) in cen.iter().enumerate() {
                    let d2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
                    if d2 < near_r[j][l].0 { near_r[j][l] = (d2, x, y, 0); }
                }
                for &(dx, dy) in DIRS.iter() {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= g.w as i32 || ny >= g.h as i32 || reached(l, nx, ny) { continue; }
                    let t2 = g.t(nx as usize, ny as usize);
                    let sb = crate::field::tile_layer_base(t2, nl);
                    let d = fd[sb + (l << 6)].foreign(net.label).min(ctx.f.keep(l, t2));
                    let zone = in_nwin(nx, ny) && net.in_neck(nx, ny);
                    let mut kind = if d >= net.r_full || (d >= net.r_neck && zone) { 1 } else if d >= net.r_neck { 3 } else { 2 };
                    if kind == 1 && hard {
                        // as the search: the others' keep-outs at the width the cell takes
                        if let Some(nar) = track_ok(t2, sb, l, nx, ny) {
                            let on_ = occ_b(1, t2, l, nx, ny);
                            let (mut o, mut slot) = if nar { (on_, 1u8) } else { (occ_b(0, t2, l, nx, ny), 0u8) };
                            if !nar && o > 0 && zone && on_ < o && d >= net.r_neck {
                                o = on_;
                                slot = 1;
                            }
                            if o > 0 && !net.is_deep(l * n + ny as usize * g.w + nx as usize) {
                                kind = 5;
                                if taken.len() < 400_000 { taken.push((l as u8, nx, ny, slot)); }
                            }
                        }
                    }
                    cnt[l][kind] += 1;
                    if kind >= 2 {
                        for (j, &(cx, cy)) in cen.iter().enumerate() {
                            let d2 = (nx as f64 - cx).powi(2) + (ny as f64 - cy).powi(2);
                            let tb = match kind { 2 => &mut near_c[j][l], 3 => &mut near_z[j][l], _ => &mut near_o[j][l] };
                            if d2 < tb.0 { *tb = (d2, nx, ny, d); }
                        }
                    }
                }
            }
        }
        eprintln!("WHY {} layer {}: reached {} cells, via possible on {}; edge steps refused: {} too close to other copper, {} fit at neck width but lie outside the neck zone, {} taken by another net's route; {} free yet not taken",
            net.name, l, cnt[l][0], cnt[l][4], cnt[l][2], cnt[l][3], cnt[l][5], cnt[l][1]);
    }
    // the via places: where the search got to (on any layer), may a via stand there - and what refuses it where
    // not: the first of another hole, an SMD pad, the net's own earlier vias, other nets' copper on a routing
    // layer, a kept fill (spec keep_fills / keep_fill_edge), a plated pad's hole rule (pad_hole_clearance)
    {
        let f = ctx.f;
        let name_of = |lab: u16| f.names.get(lab as usize).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| "another net".to_string());
        let (mut places, mut ok) = (0usize, 0usize);
        let mut by = [0usize; 6];
        let mut cu_who: std::collections::HashMap<(u16, usize), usize> = std::collections::HashMap::new();
        // per kept fill (its net's label, kept layer): places it refuses, of them inside the fill, the deepest
        // of them beyond the fill's edge width (units)
        let mut kept_who: std::collections::HashMap<(u16, usize), (usize, usize, u16)> = std::collections::HashMap::new();
        // per open group the nearest place a kept fill refuses: d2, x, y, the fill's label, kept layer,
        // distance to the fill (0: inside), depth beyond its edge width
        let mut near_k = vec![(f64::MAX, 0i32, 0i32, 0u16, 0usize, 0u16, 0u16); open.len()];
        for y in 0..g.h as i32 {
            for x in 0..g.w as i32 {
                if !(0..nl).any(|l| reached(l, x, y)) { continue; }
                places += 1;
                if via_ok(x, y, &own_vias) { ok += 1; continue; }
                let t = g.t(x as usize, y as usize);
                if f.hole[t] < net.vh { by[0] += 1; continue; }
                if !f.off_smd(&g, t, net.vhw - ctx.via_over) { by[1] += 1; continue; }
                if !own_vias.iter().all(|&(vx, vy, e)| (((vx - x).pow(2) + (vy - y).pow(2)) as f64) >= (own_c + e) * (own_c + e)) { by[2] += 1; continue; }
                let sb = crate::field::tile_layer_base(t, nl);
                if let Some(l) = (0..nl).find(|&l| fd[sb + (l << 6)].foreign(net.label) < net.vr) {
                    by[3] += 1;
                    let c = fd[sb + (l << 6)];
                    *cu_who.entry((if c.lab != net.label { c.lab } else { u16::MAX }, l)).or_insert(0) += 1;
                    continue;
                }
                if let Some(k) = (0..f.ng).find(|&k| f.kept[t * f.ng + k].foreign(net.label) < net.vr && f.kept_in[t * f.ng + k] < net.vr) {
                    by[4] += 1;
                    let c = f.kept[t * f.ng + k];
                    let who = if c.lab != net.label { c.lab } else { u16::MAX };
                    let (d, inn) = (c.foreign(net.label), f.kept_in[t * f.ng + k]);
                    let e = kept_who.entry((who, k)).or_insert((0, 0, 0));
                    e.0 += 1;
                    if d == 0 { e.1 += 1; }
                    e.2 = e.2.max(inn);
                    for (j, &(cx, cy)) in cen.iter().enumerate() {
                        let d2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
                        if d2 < near_k[j].0 { near_k[j] = (d2, x, y, who, k, d, inn); }
                    }
                    continue;
                }
                by[5] += 1;
            }
        }
        let who_s = |w: u16| if w == u16::MAX { "another net".to_string() } else { name_of(w) };
        let mut cu: Vec<((u16, usize), usize)> = cu_who.into_iter().collect();
        cu.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let cu_s: Vec<String> = cu.iter().take(5).map(|&((w, l), c)| format!("{} on routing layer {}: {}", who_s(w), l, c)).collect();
        let mut kp: Vec<((u16, usize), (usize, usize, u16))> = kept_who.into_iter().collect();
        kp.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
        eprintln!("WHY {} vias: the search reached {} places, a via (keep-out radius {:.3} mm) may stand on {}; refused on the others, first reason: another hole {}, an SMD pad {}, the net's own vias {}, other nets' copper on a routing layer {}{}, a kept fill (keep_fills) {}, a plated pad's hole (pad_hole_clearance) {}",
            net.name, places, net.vr as f64 / upm, ok, by[0], by[1], by[2], by[3],
            if cu_s.is_empty() { String::new() } else { format!(" [{}]", cu_s.join(", ")) }, by[4], by[5]);
        for &((w, k), (c, ins, deep)) in kp.iter().take(8) {
            eprintln!("WHY {}   kept fill of {} on copper layer {}: refuses a via on {} places, {} of them inside the fill; {}",
                net.name, who_s(w), f.kept_cu[k], c, ins,
                if deep == 0 { "none of them lies inside it beyond an edge width (keep_fill_edge: no value for this net, or the fill is no wider there than twice its edge width)".to_string() }
                else { format!("the deepest lies {:.3} mm inside it beyond its edge width, a via needs {:.3} mm (keep_fill_edge)", deep as f64 / upm, net.vr as f64 / upm) });
        }
        for (j, &i) in open.iter().enumerate() {
            let nk = near_k[j];
            if nk.0 == f64::MAX { continue; }
            let (px, py) = g.mm(nk.1, nk.2);
            eprintln!("WHY {}   group {}: nearest place a kept fill refuses a via: {:.2} mm away at ({:.2}, {:.2}), fill of {} on copper layer {}, {}",
                net.name, i, nk.0.sqrt() * g.res, px, py, who_s(nk.3), f.kept_cu[nk.4],
                if nk.5 == 0 { format!("inside it ({:.3} mm beyond its edge width)", nk.6 as f64 / upm) } else { format!("{:.3} mm from it", nk.5 as f64 / upm) });
        }
    }
    for (j, &i) in open.iter().enumerate() {
        let (mx, my) = g.mm(cen[j].0.round() as i32, cen[j].1.round() as i32);
        let layers: std::collections::BTreeSet<u8> = isl[i].iter().map(|&(l, _)| l).collect();
        let (mut tf, mut tn, mut tz, mut tx, mut vok, mut tg) = (0, 0, 0, 0, 0, 0);
        let (mut dmin, mut dmax) = (u16::MAX, 0u16);
        for &(l, c) in &isl[i] {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            let t2 = g.t(x as usize, y as usize);
            let d = fd[crate::field::tile_layer_idx(t2, nl, l as usize)].foreign(net.label).min(ctx.f.keep(l as usize, t2));
            dmin = dmin.min(d); dmax = dmax.max(d);
            let zone = in_nwin(x, y) && net.in_neck(x, y);
            if d >= net.r_full { tf += 1 } else if d >= net.r_neck && zone { tn += 1 } else if d >= net.r_neck { tz += 1 } else { tx += 1 }
            if via_ok(x, y, &own_vias) { vok += 1 }
            if (net.lmask >> l) & 1 == 1 { tg += 1 }
        }
        eprintln!("WHY {} open group {} at ({:.2}, {:.2}) mm, layers {:?}, {} cells ({} on allowed layers): centre line fits at full width on {}, at neck width on {}, neck width but outside zone {}, nowhere {}; distance to other copper {:.3}..{:.3} mm; via possible on {} cells",
            net.name, i, mx, my, layers, isl[i].len(), tg, tf, tn, tz, tx, dmin as f64 / upm, dmax as f64 / upm, vok);
        for l in 0..nl {
            let p = |t: (f64, i32, i32, u16)| if t.0 == f64::MAX { "none".to_string() } else {
                let (px, py) = g.mm(t.1, t.2);
                format!("{:.2} mm away at ({:.2}, {:.2}) d {:.3}", t.0.sqrt() * g.res, px, py, t.3 as f64 / upm)
            };
            eprintln!("WHY {}   group {} layer {}: nearest reached {}; nearest refusal too close: {}; nearest refusal outside neck zone: {}; nearest refusal by another net's route: {}",
                net.name, i, l, p(near_r[j][l]), p(near_c[j][l]), p(near_z[j][l]), p(near_o[j][l]));
        }
    }
    // the start side
    let (mut sv, mut sf, mut sn) = (0, 0, 0);
    for &(l, x, y) in tree {
        if via_ok(x, y, &own_vias) { sv += 1 }
        match track_ok(g.t(x as usize, y as usize), g.t(x as usize, y as usize) * nl, l as usize, x, y) { Some(false) => sf += 1, Some(true) => sn += 1, None => {} }
    }
    eprintln!("WHY {} start side: {} cells, centre line fits at full width on {}, at neck width on {}, via possible on {}", net.name, tree.len(), sf, sn, sv);
    if hard && pocket_dead && pocket_empty && taken.is_empty() {
        for &i in &open {
            for &(l, c) in &isl[i] {
                let l = l as usize;
                let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                let t2 = g.t(x as usize, y as usize);
                let sb = crate::field::tile_layer_base(t2, nl);
                if let Some(nar) = track_ok(t2, sb, l, x, y) {
                    let on_ = occ_b(1, t2, l, x, y);
                    let (mut o, mut slot) = if nar { (on_, 1u8) } else { (occ_b(0, t2, l, x, y), 0u8) };
                    let d = fd[sb + (l << 6)].foreign(net.label).min(ctx.f.keep(l, t2));
                    if !nar && o > 0 && in_nwin(x, y) && net.in_neck(x, y) && on_ < o && d >= net.r_neck {
                        o = on_;
                        slot = 1;
                    }
                    if o > 0 && !net.is_deep(l * n + c as usize) && taken.len() < 400_000 {
                        taken.push((l as u8, x, y, slot));
                    }
                }
            }
        }
    }
    if hard && !taken.is_empty() {
        WHY_BLOCK.lock().unwrap().insert(net.name.clone(), (std::mem::take(&mut taken), open.iter().zip(&cen).map(|(&i, c)| (i, c.0, c.1)).collect()));
    }
    // what each open group would need: per neck width, the shortest neck length (distance from the net's own
    // fixed copper) that lets a centre line through. Minimax over the board's own fields, other nets ignored.
    // In a search with walls first: does the group join on the fixed copper alone, as the net is? Then no
    // neck is the answer - other nets' routes close its way - and it gets no ladder.
    {
        let _one = WHY_LOCK.lock().unwrap();
        let (gw, gh) = (g.w, g.h);
        let clr_u = net.r_neck as f64 - net.wn / 2.0 * upm;
        // a pass: the least "farthest narrow cell" (in chamfer units, 3 per cell) on a way from the joined
        // tree to each open group, and that cell. `rn`: the neck's radius - None: the net as it is
        // (track_ok: full width, or neck width inside its own zone), every passable cell at no cost
        let wloc = |l: usize, x: i32, y: i32| -> usize { l * wn + y as usize * ww + x as usize };
        let pass = |rn: Option<u16>, dist: &[u32]| -> Vec<(u32, u32)> {
            let mut best = vec![u32::MAX; wn * nl];
            let mut arg = vec![u32::MAX; wn * nl];
            let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(u32, u32)>> = std::collections::BinaryHeap::new();
            for &(l, x, y) in tree {
                let k = wloc(l as usize, x, y);
                if best[k] != 0 { best[k] = 0; heap.push(std::cmp::Reverse((0u32, k as u32))); }
            }
            let cost = |l: usize, x: i32, y: i32| -> Option<u32> {
                let t2 = g.t(x as usize, y as usize);
                let sb = crate::field::tile_layer_base(t2, nl);
                let Some(rn) = rn else { return track_ok(t2, sb, l, x, y).map(|_| 0) };
                let d = fd[sb + (l << 6)].foreign(net.label).min(ctx.f.keep(l, t2));
                if off_list[l] {
                    // on a layer off the net's list every cell is the neck's (the way to a via)
                    return if d >= rn { Some(dist[y as usize * gw + x as usize]) } else { None };
                }
                if d >= net.r_full { Some(0) } else if d >= rn { Some(dist[y as usize * gw + x as usize]) } else { None }
            };
            while let Some(std::cmp::Reverse((b, k))) = heap.pop() {
                let k = k as usize;
                if b > best[k] { continue; }
                let l = k / wn;
                let r = k % wn;
                let (x, y) = ((r % ww) as i32, (r / ww) as i32);
                let ak = arg[k];
                for &(dx, dy) in DIRS.iter() {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= gw as i32 || ny >= gh as i32 { continue; }
                    let Some(c) = cost(l, nx, ny) else { continue };
                    let nk = wloc(l, nx, ny);
                    let nb = b.max(c);
                    if nb < best[nk] { best[nk] = nb; arg[nk] = if c > b { nk as u32 } else { ak }; heap.push(std::cmp::Reverse((nb, nk as u32))); }
                }
                if via_ok(x, y, &[]) {
                    for ol in 0..nl {
                        if ol == l || (net.lmask >> ol) & 1 == 0 { continue; }
                        let Some(c) = cost(ol, x, y) else { continue };
                        let nk = wloc(ol, x, y);
                        let nb = b.max(c);
                        if nb < best[nk] { best[nk] = nb; arg[nk] = if c > b { nk as u32 } else { ak }; heap.push(std::cmp::Reverse((nb, nk as u32))); }
                    }
                }
            }
            open.iter().map(|&i| {
                let mut bb = (u32::MAX, u32::MAX);
                for &(l, c) in &isl[i] {
                    let k = l as usize * wn + c as usize;
                    if best[k] < bb.0 { bb = (best[k], arg[k]); }
                }
                bb
            }).collect()
        };
        let alone: Vec<bool> = if hard { pass(None, &[]).iter().map(|b| b.0 != u32::MAX).collect() } else { vec![false; open.len()] };
        for (j, &i) in open.iter().enumerate() {
            if alone[j] {
                eprintln!("WHY {} ALONE group {}: joins on the fixed copper alone at the net's own width and neck - other nets' routes close its way (see BLOCKED by)", net.name, i);
            }
        }
        if alone.iter().any(|&a| !a) {
            let dist = chamfer_u32(gw, gh, isl.iter().flat_map(|is| is.iter().map(|&(_, c)| c as usize)));
            let mut widths: Vec<f64> = vec![net.w, net.wn, 2.0, 1.6, 1.2, 1.0, 0.8, 0.6, 0.5, 0.4, 0.3, 0.2];
            if let Ok(v) = std::env::var("PCBR_WHY_WIDTHS") {
                widths = v.split(':').filter_map(|q| q.parse::<f64>().ok()).collect();
                widths.push(net.w);
                widths.push(net.wn);
            }
            widths.retain(|&w_| w_ >= net.wn.min(0.2) - 1e-9);
            widths.retain(|&w_| w_ <= net.w + 1e-9);
            widths.sort_by(|a, b| b.partial_cmp(a).unwrap());
            widths.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            // four widths at a time (each pass: 8 bytes per state); use scoped OS threads instead of
            // Rayon par_iter while holding WHY_LOCK so Rayon work-stealing cannot re-enter WHY_LOCK
            // or search-pool locks on this worker thread
            let par_why = rayon::current_num_threads().clamp(1, 4);
            for ch in widths.chunks(par_why) {
                let res: Vec<Vec<(u32, u32)>> = if ch.len() <= 1 {
                    ch.iter().map(|&wn_| pass(Some((wn_ / 2.0 * upm + clr_u).ceil() as u16), &dist)).collect()
                } else {
                    std::thread::scope(|sc| {
                        let hs: Vec<_> = ch.iter().map(|&wn_| {
                            let r = (wn_ / 2.0 * upm + clr_u).ceil() as u16;
                            let p = &pass;
                            let d = &dist;
                            sc.spawn(move || p(Some(r), d))
                        }).collect();
                        hs.into_iter().map(|h| h.join().unwrap()).collect()
                    })
                };
                for (&wn_, r) in ch.iter().zip(&res) {
                    for (j, &i) in open.iter().enumerate() {
                        if alone[j] { continue; }
                        let bb = r[j];
                        if bb.0 == u32::MAX {
                            eprintln!("WHY {} NEED group {} neck {:.2} mm: no way at this neck width, however long the neck", net.name, i, wn_);
                        } else if bb.1 == u32::MAX {
                            eprintln!("WHY {} NEED group {} neck {:.2} mm: joins with no neck beyond the pads (neck_len 0)", net.name, i, wn_);
                        } else {
                            let a = bb.1 as usize;
                            let (al, ar) = (a / wn, a % wn);
                            let (ax, ay) = ((ar % ww) as i32, (ar / ww) as i32);
                            let (px, py) = g.mm(ax, ay);
                            let ta = g.t(ax as usize, ay as usize);
                            let d = fd[crate::field::tile_layer_idx(ta, nl, al)].foreign(net.label).min(ctx.f.keep(al, ta)) as f64;
                            eprintln!("WHY {} NEED group {} neck {:.2} mm: neck_len >= {:.2} mm (farthest narrow spot at ({:.2}, {:.2}) routing layer {}, room there for a {:.2} mm track)",
                                net.name, i, wn_, bb.0 as f64 / 3.0 * g.res, px, py, al, 2.0 * (d - clr_u) / upm);
                        }
                    }
                }
            }
        }
    }
}
