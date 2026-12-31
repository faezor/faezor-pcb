//! Plane-stitch masks, refill connectivity analysis (`apart`, `refill_why`), and plane-cut healing (`plane_heal`).

use crate::emit::{route_items, route_segs};
use crate::env::{bbox, chamfer, make_net, neck_zone, run_phase, via_keep, Env, Seg};
use crate::field::{self, Grid, Items, Shape};
use crate::fill;
use crate::geom;
use crate::model::{self, Model, NetSpec, Spec};
use crate::route::{self, NetR, Route};
use crate::widen::{widen, widen_segs};
use std::collections::HashMap;
use std::time::Instant;

/// how far (mm, box to box) a plane piece without a via site looks for copper of its own net that has its via
pub const JOIN_REACH: f64 = 3.0;


pub type Mask = (std::sync::Arc<Vec<u64>>, std::sync::Arc<Vec<u16>>, std::sync::Arc<Vec<u64>>);

/// a plane net's via goal: per plane layer (off the routing layers) its fill, only the largest connected part (a
/// fragment the other areas cut off joins nothing: a stitch into it left its pad unconnected, run 25), 0.15 mm in
/// from the edges; with its chamfer distance map (the A* heuristic) and the raw mask
pub fn plane_mask(g: &Grid, sp: &Spec, it: &Items, net: &str) -> Mask {
    use rayon::prelude::*;
    let words = g.n().div_ceil(64);
    let plane_layers: Vec<usize> = (0..it.fills.len())
        .filter(|&l| !sp.route_layers.contains(&l) && it.fills[l].iter().any(|(_, nn, _)| nn == net))
        .collect();
    let layer_bits: Vec<Vec<u64>> = plane_layers.par_iter().map(|&l| {
        let mut lb = vec![0u64; words];
        let mut cells = Vec::new();
        for (s, nn, _) in &it.fills[l] {
            if nn != net {
                continue;
            }
            cells.clear();
            field::shape_cells(g, s, 0.0, &mut cells);
            for &c in &cells {
                lb[c >> 6] |= 1 << (c & 63);
            }
        }
        let get = |c: usize| (lb[c >> 6] >> (c & 63)) & 1 == 1;
        let mut comp = vec![u32::MAX; g.n()];
        let (mut best, mut best_n, mut id) = (u32::MAX, 0usize, 0u32);
        let mut stack = Vec::new();
        for c0 in 0..g.n() {
            if !get(c0) || comp[c0] != u32::MAX {
                continue;
            }
            stack.push(c0);
            comp[c0] = id;
            let mut cnt = 0usize;
            while let Some(c) = stack.pop() {
                cnt += 1;
                let (x, y) = (c % g.w, c / g.w);
                if x > 0 {
                    let q = c - 1;
                    if get(q) && comp[q] == u32::MAX { comp[q] = id; stack.push(q); }
                }
                if x + 1 < g.w {
                    let q = c + 1;
                    if get(q) && comp[q] == u32::MAX { comp[q] = id; stack.push(q); }
                }
                if y > 0 {
                    let q = c - g.w;
                    if get(q) && comp[q] == u32::MAX { comp[q] = id; stack.push(q); }
                }
                if y + 1 < g.h {
                    let q = c + g.w;
                    if get(q) && comp[q] == u32::MAX { comp[q] = id; stack.push(q); }
                }
            }
            if cnt > best_n {
                best_n = cnt;
                best = id;
            }
            id += 1;
        }
        let mut out = vec![0u64; words];
        if best != u32::MAX {
            for c in 0..g.n() {
                if comp[c] == best {
                    out[c >> 6] |= 1 << (c & 63);
                }
            }
        }
        out
    }).collect();
    let mut bits = vec![0u64; words];
    for lb in &layer_bits {
        for (dst, &src) in bits.iter_mut().zip(lb) {
            *dst |= src;
        }
    }
    let raw = bits.clone();
    // 0.15 mm in from the fill's edges (a via at the very edge may not join the refilled plane)
    let outside: Vec<u64> = bits.iter().map(|w| !w).collect();
    let din = chamfer(g, &outside);
    let k = (3.0 * 0.15 / g.res).ceil() as u16;
    for c in 0..g.n() {
        if din[c] < k {
            bits[c >> 6] &= !(1u64 << (c & 63));
        }
    }
    let h = chamfer(g, &bits);
    (std::sync::Arc::new(bits), std::sync::Arc::new(h), std::sync::Arc::new(raw))
}

/// every island of a plane net's copper on the routing layers (pads, fixed stubs and vias, fills, routed copper) and
/// whether it has a hole inside the net's own plane fill - (net, island, joined)
#[allow(clippy::type_complexity)]
pub fn plane_islands(g: &Grid, sp: &Spec, it: &Items, masks: &mut HashMap<String, Mask>, log: &dyn Fn(&str)) -> Vec<(String, Vec<(u8, u32)>, bool)> {
    use rayon::prelude::*;
    let res = g.res;
    // Compute missing plane masks and routing islands across independent plane nets in parallel, preserving sp.planes order.
    let per_plane: Vec<(String, Option<Mask>, Vec<(Vec<(u8, u32)>, bool)>, bool)> = sp.planes.par_iter().map(|pn| {
        let (mask, new_mask) = match masks.get(pn) {
            Some(m) => (m.clone(), None),
            None => {
                let m = plane_mask(g, sp, it, pn);
                (m.clone(), Some(m))
            }
        };
        if mask.0.iter().all(|&w| w == 0) {
            return (pn.clone(), new_mask, Vec::new(), true);
        }
        // a hole is in the plane when the fill surrounds it: at least 5 of 8 points 0.3 mm past its drill edge (past a
        // thermal relief's gap) lie in the fill (a via at the fill's very edge did not join it after the refill) - or
        // when its centre lies in the fill's largest part itself: a via whose neighbours' clearance holes took the
        // copper on four or more sides is still joined (board G b7i: the pads R196.1, U28.F22, U28.M14, C22.1
        // and U3.1 had 1 to 4 of the 8 points, were listed as not joined and had no way for a second stitch; KiCad's
        // refill joined all five)
        let raw = &mask.2;
        let inr = |x: f64, y: f64| -> bool {
            let (ix, iy) = (((x - g.x0) / res).round() as i64, ((y - g.y0) / res).round() as i64);
            ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h && {
                let c = iy as usize * g.w + ix as usize;
                (raw[c >> 6] >> (c & 63)) & 1 == 1
            }
        };
        let holes: Vec<u32> = it.holes.iter().filter(|h| &h.2 == pn).filter(|h| {
            let r = h.1 + 0.3;
            inr(h.0[0], h.0[1])
                || (0..8).filter(|k| { let a = *k as f64 * std::f64::consts::FRAC_PI_4; inr(h.0[0] + r * a.cos(), h.0[1] + r * a.sin()) }).count() >= 5
        }).map(|h| (((h.0[1] - g.y0) / res).round() as usize * g.w + ((h.0[0] - g.x0) / res).round() as usize) as u32).collect();
        let mut items_out = Vec::new();
        for is in field::islands_routing(g, it, pn, &sp.route_layers) {
            if is.is_empty() {
                continue;
            }
            let cells: route::FxSet<u32> = is.iter().map(|&(_, c)| c).collect();
            let joined = holes.iter().any(|hc| cells.contains(hc));
            items_out.push((is, joined));
        }
        (pn.clone(), new_mask, items_out, false)
    }).collect();
    let mut all = Vec::new();
    for (pn, new_mask, items_out, empty) in per_plane {
        if let Some(m) = new_mask {
            masks.insert(pn.clone(), m);
        }
        if empty {
            log(&format!("plane stitches: {pn} has no plane fill off the routing layers"));
            continue;
        }
        let dbg = std::env::var("PCBR_DEBUG_ISLANDS").as_deref() == Ok(pn.as_str());
        for (is, joined) in items_out {
            if dbg {
                let (bx0, by0, bx1, by1) = bbox(g, std::slice::from_ref(&is));
                let (ax, ay) = g.mm(bx0, by0);
                let (cx, cy) = g.mm(bx1, by1);
                log(&format!("island {pn}: {} cells, bbox ({ax:.2},{ay:.2})-({cx:.2},{cy:.2}), joined {joined}", is.len()));
            }
            all.push((pn.clone(), is, joined));
        }
    }
    all
}

/// plane stitches to make: every island of plane_islands without a hole inside the net's own plane fill -
/// (net, island, what it is, stitch width)
#[allow(clippy::type_complexity)]
pub fn plane_todo(g: &Grid, m: &Model, sp: &Spec, it: &Items, masks: &mut HashMap<String, Mask>, log: &dyn Fn(&str))
              -> Vec<(String, Vec<(u8, u32)>, String, f64)> {
    let res = g.res;
    plane_islands(g, sp, it, masks, log).into_iter().filter(|(_, _, joined)| !joined).map(|(pn, is, _)| {
        let w = sp.plane_widths.get(&pn).copied().unwrap_or(0.0).max(sp.stitch_width);
        let cells: std::collections::HashSet<u32> = is.iter().map(|&(_, c)| c).collect();
        // name it by a pad on it (or its first cell)
        let what = m.pads.iter().filter(|p| p.net == pn).find(|p| {
            let c = (((p.pos[1] - g.y0) / res).round() as usize * g.w + ((p.pos[0] - g.x0) / res).round() as usize) as u32;
            cells.contains(&c)
        }).map(|p| format!("{}.{}", p.refdes, p.num)).unwrap_or_else(|| {
            let (x, y) = g.mm((is[0].1 as usize % g.w) as i32, (is[0].1 as usize / g.w) as i32);
            format!("{pn}@{x:.2},{y:.2}")
        });
        (pn, is, what, w)
    }).collect()
}

/// the plane stitches phase 1 has to make: plane_todo's, and the pads the spec lists (`stitches`); and the listed pads
/// the board does not have
#[allow(clippy::type_complexity)]
pub fn stitch_todo(g: &Grid, m: &Model, sp: &Spec, it: &Items, masks: &mut HashMap<String, Mask>, log: &dyn Fn(&str))
               -> (Vec<(String, Vec<(u8, u32)>, String, f64)>, Vec<String>) {
    let mut fail: Vec<String> = Vec::new();
    let mut todo = plane_todo(g, m, sp, it, masks, log);
    // explicit stitches start from the pad's own copper group (without the zone fills: a BGA ball's dog-bone via
    // gives the way out on the inner layers)
    let items_nz = if sp.stitches.is_empty() { None } else { Some(field::items_opt(m, false)) };
    let mut groups_nz: HashMap<String, Vec<Vec<(u8, u32)>>> = HashMap::new();
    for stp in &sp.stitches {
        let Some((rf, pn)) = stp.pad.split_once('.') else { continue };
        let Some(pad) = m.pads.iter().find(|p| p.refdes == rf && p.num == pn) else {
            fail.push(format!("{} (no pad)", stp.pad));
            continue;
        };
        let mut isl: Vec<(u8, u32)> = Vec::new();
        for (ls, polys) in &pad.polys {
            for &l in ls {
                if let Some(ri) = sp.route_layers.iter().position(|&x| x == l) {
                    let mut cells = Vec::new();
                    field::poly_cells(g, polys, 0.0, &mut cells);
                    isl.extend(cells.iter().map(|&c| (ri as u8, c as u32)));
                }
            }
        }
        let grp = groups_nz.entry(stp.net.clone())
            .or_insert_with(|| field::islands_routing(g, items_nz.as_ref().unwrap(), &stp.net, &sp.route_layers));
        if let Some(&(_, c0)) = isl.first() {
            if let Some(gi) = grp.iter().find(|gi| gi.iter().any(|&(_, c)| c == c0)) {
                isl = gi.clone();
            }
        }
        todo.push((stp.net.clone(), isl, stp.pad.clone(), if stp.width > 0.0 { stp.width } else { sp.stitch_width }));
    }
    (todo, fail)
}

/// what the predicted refill leaves apart: the board's copper with the predicted fills, the plane nets' masks, the
/// routed nets whose pours fell into pieces (net, its islands) and the plane islands with no via in their plane
/// (plane_todo). `open`: nets the routing left open - their pieces are apart because the net is
pub struct Apart {
    pub it: Items,
    pub masks: HashMap<String, Mask>,
    pub pours: Vec<(String, Vec<Vec<(u8, u32)>>)>,
    pub todo: Vec<(String, Vec<(u8, u32)>, String, f64)>,
}

impl Apart {
    /// one name per piece: the pours first, then the plane islands (the order of the reconnection nets)
    pub fn what(&self) -> Vec<String> {
        self.pours.iter().map(|(zn, _)| format!("{zn} (pour pieces)")).chain(self.todo.iter().map(|t| t.2.clone())).collect()
    }
}

pub fn apart(g: &Grid, m: &Model, sp: &Spec, items: &Items, sim: &fill::Fills, open: &std::collections::HashSet<String>) -> Apart {
    use rayon::prelude::*;
    let it = items.with_fills(g, sim, m);
    let zone_nets: Vec<String> = m.zones.iter()
        .filter(|z| z.keepout.is_none() && !z.net.is_empty() && !sp.planes.contains(&z.net) && sp.nets.iter().any(|n| n.name == z.net))
        .map(|z| z.net.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|zn| !open.contains(zn))
        .collect();
    let ((todo, masks), pours) = rayon::join(
        || {
            let mut masks: HashMap<String, Mask> = HashMap::new();
            let quiet = |_: &str| {};
            let todo = plane_todo(g, m, sp, &it, &mut masks, &quiet);
            (todo, masks)
        },
        || {
            zone_nets.par_iter().filter_map(|zn| {
                let isl = field::islands(g, &it, zn, &sp.route_layers);
                if isl.iter().filter(|i| !i.is_empty()).count() >= 2 {
                    Some((zn.clone(), isl))
                } else {
                    None
                }
            }).collect::<Vec<_>>()
        },
    );
    Apart { it, masks, pours, todo }
}

/// why each piece the predicted refill leaves apart is apart (WHY lines, one per piece). A plane island: its vias,
/// where each one's centre lies (plane_todo's test: in the largest part of the plane's fill, or 5 of 8 points 0.3 mm
/// past the drill in it) - in a part cut off from the largest, or in no fill - and the other nets' holes beside it
/// (their clearance holes are what took the fill). A pour: its pieces with their pads, and per layer
/// the parts its fill fell into
pub fn refill_why(g: &Grid, m: &Model, sp: &Spec, ap: &Apart, log: &dyn Fn(&str)) {
    let res = g.res;
    let bit = |b: &[u64], x: f64, y: f64| -> bool {
        let (ix, iy) = (((x - g.x0) / res).round() as i64, ((y - g.y0) / res).round() as i64);
        ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h && {
            let c = iy as usize * g.w + ix as usize;
            (b[c >> 6] >> (c & 63)) & 1 == 1
        }
    };
    let cell = |p: [f64; 2]| -> u32 { (((p[1] - g.y0) / res).round() as usize * g.w + ((p[0] - g.x0) / res).round() as usize) as u32 };
    let box_mm = |x0: usize, y0: usize, x1: usize, y1: usize| -> String {
        let (ax, ay) = g.mm(x0 as i32, y0 as i32);
        let (bx, by) = g.mm(x1 as i32, y1 as i32);
        format!("({ax:.2}, {ay:.2})-({bx:.2}, {by:.2})")
    };
    // every part of a plane net's fill off the routing layers (the mask keeps the largest part of each layer only)
    let mut any: HashMap<&str, Vec<u64>> = HashMap::new();
    let mut cells_s: Vec<usize> = Vec::new();
    for (pn, is, what, _) in &ap.todo {
        let raw = &ap.masks[pn].2;
        let anyb = any.entry(pn.as_str()).or_insert_with(|| {
            let mut b = vec![0u64; g.n().div_ceil(64)];
            let mut cs = Vec::new();
            for (l, fl) in ap.it.fills.iter().enumerate() {
                if sp.route_layers.contains(&l) {
                    continue;
                }
                for (s, nn, _) in fl {
                    if nn == pn {
                        cs.clear();
                        field::shape_cells(g, s, 0.0, &mut cs);
                        for &c in &cs {
                            b[c >> 6] |= 1 << (c & 63);
                        }
                    }
                }
            }
            b
        });
        let cells: std::collections::HashSet<u32> = is.iter().map(|&(_, c)| c).collect();
        // (points in the largest part, text): the via nearest to being joined first
        let mut vias: Vec<(usize, String)> = Vec::new();
        for h in ap.it.holes.iter().filter(|h| &h.2 == pn && cells.contains(&cell(h.0))) {
            let r = h.1 + 0.3;
            let ring = |b: &[u64]| (0..8).filter(|k| { let a = *k as f64 * std::f64::consts::FRAC_PI_4; bit(b, h.0[0] + r * a.cos(), h.0[1] + r * a.sin()) }).count();
            let mut near: Vec<(f64, &str)> = ap.it.holes.iter().filter(|o| &o.2 != pn)
                .map(|o| ((o.0[0] - h.0[0]).hypot(o.0[1] - h.0[1]), o.2.as_str())).filter(|o| o.0 < 0.9).collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            let k = ring(raw);
            vias.push((k, format!("via ({:.3}, {:.3}): its centre {}; {k} of 8 points round it in the plane's largest part, {} in any part; other nets' holes within 0.9 mm: {}",
                h.0[0], h.0[1],
                if bit(raw, h.0[0], h.0[1]) { "in the plane's largest part" } else if bit(anyb, h.0[0], h.0[1]) { "in a part of the fill cut off from the largest" } else { "in no fill" },
                ring(anyb),
                if near.is_empty() { "none".to_string() } else { near.iter().take(6).map(|(d, n)| format!("{n} {d:.2} mm")).collect::<Vec<_>>().join(", ") })));
        }
        vias.sort_by(|a, b| b.0.cmp(&a.0));
        let nv = vias.len();
        let (bx0, by0, bx1, by1) = bbox(g, std::slice::from_ref(is));
        log(&format!("WHY not joined {what} ({pn}): its copper {} {}{}", box_mm(bx0 as usize, by0 as usize, bx1 as usize, by1 as usize),
                     if nv == 0 { "has no via".to_string() } else { vias.into_iter().take(3).map(|v| v.1).collect::<Vec<_>>().join("; ") },
                     if nv > 3 { format!("; and {} more vias, none with more points", nv - 3) } else { String::new() }));
    }
    for (zn, isl) in &ap.pours {
        let mut ps: Vec<&Vec<(u8, u32)>> = isl.iter().filter(|i| !i.is_empty()).collect();
        ps.sort_by_key(|i| std::cmp::Reverse(i.len()));
        let pieces: Vec<String> = ps.iter().map(|is| {
            let cells: std::collections::HashSet<u32> = is.iter().map(|&(_, c)| c).collect();
            let pads: Vec<String> = m.pads.iter().filter(|p| &p.net == zn && cells.contains(&cell(p.pos))).map(|p| format!("{}.{}", p.refdes, p.num)).collect();
            let (bx0, by0, bx1, by1) = bbox(g, std::slice::from_ref(*is));
            format!("{} with {} pads{}", box_mm(bx0 as usize, by0 as usize, bx1 as usize, by1 as usize), pads.len(),
                    if pads.is_empty() { String::new() } else { format!(" ({}{})", pads[..pads.len().min(5)].join(" "), if pads.len() > 5 { " .." } else { "" }) })
        }).collect();
        // per layer the parts of the net's fill: area and place of each (largest first)
        let mut layers: Vec<String> = Vec::new();
        for (l, fl) in ap.it.fills.iter().enumerate() {
            let mut parts: Vec<(usize, String)> = Vec::new();
            for (s, nn, _) in fl {
                if nn != zn {
                    continue;
                }
                cells_s.clear();
                field::shape_cells(g, s, 0.0, &mut cells_s);
                if cells_s.is_empty() {
                    continue;
                }
                let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
                for &c in &cells_s {
                    let (x, y) = (c % g.w, c / g.w);
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
                parts.push((cells_s.len(), format!("{:.2} mm2 {}", cells_s.len() as f64 * res * res, box_mm(x0, y0, x1, y1))));
            }
            if parts.len() >= 2 {
                parts.sort_by(|a, b| b.0.cmp(&a.0));
                layers.push(format!("{} in {} parts: {}{}", m.layers[l], parts.len(), parts.iter().take(6).map(|p| p.1.clone()).collect::<Vec<_>>().join(", "),
                                    if parts.len() > 6 { " .." } else { "" }));
            }
        }
        log(&format!("WHY not joined {zn} (pour pieces): {} pieces of its copper do not touch: {}; its fill {}", ps.len(), pieces.join("; "),
                     if layers.is_empty() { "is one part on every layer".to_string() } else { layers.join("; ") }));
    }
}

/// a plane stitch: the island to a via inside the plane (the mask's goal cells), its window round the island and the
/// nearest spot of the plane
pub fn stitch_net(env: &Env, net: &str, label: u16, sw: f64, isl: Vec<(u8, u32)>, mask: &Mask, all_mask: u32) -> NetR {
    let g = env.g;
    // one via into the plane, whatever the net's via_n says of its routed layer changes
    let mut n_ = make_net(env, net, label, sw, env.stitch_neck.min(sw), all_mask, vec![isl], 0.0, 1.0, Some((env.via_hw, env.vh_units)),
                          (1.0 / env.res) as i32);
    // window: the island and the nearest spot of its plane (down the distance map), 1 mm round them
    if let Some(&(_, c0)) = n_.islands[0].first() {
        let (mut x, mut y) = ((c0 as usize % g.w) as i32, (c0 as usize / g.w) as i32);
        let h = &mask.1;
        while h[y as usize * g.w + x as usize] > 0 {
            let cur = h[y as usize * g.w + x as usize];
            let nb = route::DIRS.iter().map(|&(dx, dy)| (x + dx, y + dy))
                .filter(|&(a, b)| a >= 0 && b >= 0 && (a as usize) < g.w && (b as usize) < g.h)
                .min_by_key(|&(a, b)| h[b as usize * g.w + a as usize]).unwrap();
            if h[nb.1 as usize * g.w + nb.0 as usize] >= cur {
                break;
            }
            (x, y) = nb;
        }
        let mg = (1.0 / env.res) as i32;
        let (w0, w1) = (n_.win, (x - mg, y - mg, x + mg, y + mg));
        let win = (w0.0.min(w1.0).max(0), w0.1.min(w1.1).max(0), w0.2.max(w1.2).min(g.w as i32 - 1), w0.3.max(w1.3).min(g.h as i32 - 1));
        n_.win = win;
        n_.gwin = win;
        n_.nwin = win;
        n_.neck = neck_zone(&g, &n_.islands, win, env.neck_lens.get(&n_.name).copied().unwrap_or(env.neck_len) / env.res);
    }
    n_.via_goal = Some(mask.0.clone());
    n_.goal_h = Some(mask.1.clone());
    n_
}

/// When other nets' routed vias cut a plane apart (leaving plane islands with holes cut off from the plane's largest
/// predicted fill piece), find the cheapest bridge across each cut inside the plane's base fill (without movable vias),
/// forbid other nets' vias on that bridge, and re-route the culprit net(s) (with nearby movable nets if needed) so that
/// the plane stays in one piece. Does nothing when no plane island with a hole is cut off. PCBR_PLANE_HEAL=0: off.
#[allow(clippy::too_many_arguments)]
pub fn plane_heal(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, pr: &model::Params, t0: Instant,
              fan_nets: &[NetR], nfat0: usize, open1: &std::collections::HashSet<String>,
              pair_copper: &mut HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>, nets: &mut [NetR], recon: &[NetR],
              items3: &mut Items, final_sim: &mut fill::Fills, cur_ap: &mut Apart,
              plane_bridges: &mut Vec<(usize, u16, Vec<u32>, f64)>, log: &dyn Fn(&str)) {
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    if cur_ap.todo.is_empty() {
        return;
    }
    let g = env.g;
    let res = env.res;
    let nl = env.nl;
    let all_mask = (1u32 << nl) - 1;
    let lmask_of = |ls: &[usize]| -> u32 {
        if ls.is_empty() { all_mask } else { sp.route_layers.iter().enumerate().filter(|(_, l)| ls.contains(l)).fold(0, |m_, (k, _)| m_ | 1 << k) }
    };
    let wn_of = |ns: &NetSpec| if ns.neck > 0.0 && ns.neck < ns.width { ns.neck } else { ns.width };
    let max_rounds: usize = std::env::var("PCBR_PLANE_HEAL_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let pair_names: HashSet<&str> = sp.pairs.iter().flat_map(|q| [q.p.as_str(), q.n.as_str()]).collect();
    let early_names: Vec<String> = if env.vts.len() == 1 {
        let mut v: Vec<String> = pair_copper.keys().filter(|k| !pair_names.contains(k.as_str())).cloned().collect();
        v.sort();
        v
    } else {
        Vec::new()
    };
    let mut grouped: HashSet<&str> = HashSet::new();
    for lg in &sp.length_groups {
        grouped.extend(lg.nets.iter().map(String::as_str));
    }
    for pl in &sp.pair_lengths {
        grouped.insert(pl.p.as_str());
        grouped.insert(pl.n.as_str());
        grouped.extend(pl.over.iter().map(String::as_str));
    }
    let zoned: HashSet<&str> = m.zones.iter().filter(|z| z.keepout.is_none() && !z.net.is_empty()).map(|z| z.net.as_str()).collect();
    let spec_of = |name: &str| sp.nets.iter().find(|ns| ns.name == name);
    let weight_of = |id: usize, nets: &[NetR]| -> u32 {
        if id >= nets.len() {
            return 1500; // non-pair early net
        }
        if id >= nfat0 {
            return 100; // phase-1 plane stitch
        }
        let nm = nets[id].name.as_str();
        let special = zoned.contains(nm) || spec_of(nm).is_some_and(|ns| ns.via_n > 1 || ns.via_cost_mult != 1.0);
        if special {
            600
        } else if grouped.contains(nm) {
            300
        } else {
            100
        }
    };
    let build_items_ex = |pc: &HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>, nets: &[NetR], skip_nets: &HashSet<usize>, skip_early: &HashSet<&str>| -> Items {
        let mut it = field::items(m);
        let ncu = it.by_layer.len();
        for (net, (segs, vias)) in pc {
            if skip_early.contains(net.as_str()) {
                continue;
            }
            for s_ in segs {
                it.by_layer[s_.0].push((Shape::Seg { a: [s_.1, s_.2], b: [s_.3, s_.4], hw: s_.5 / 2.0 }, net.clone()));
            }
            for v in vias {
                for l in 0..ncu {
                    it.by_layer[l].push((Shape::Disk { c: [v.0, v.1], r: sp.via_d / 2.0 }, net.clone()));
                }
                it.holes.push(([v.0, v.1], sp.via_drill / 2.0, net.clone()));
            }
        }
        for n_ in fan_nets {
            if let (Some(r), 0) = (&n_.route, n_.conflicts) {
                route_items(env, &mut it, n_, r);
            }
        }
        for (i, n) in nets.iter().enumerate() {
            if skip_nets.contains(&i) {
                continue;
            }
            if let Some(r) = &n.route {
                if n.via_goal.is_none() || n.conflicts == 0 {
                    route_items(env, &mut it, n, r);
                }
            }
        }
        for n in recon {
            if let (Some(r), 0) = (&n.route, n.conflicts) {
                route_items(env, &mut it, n, r);
            }
        }
        it
    };
    let cell_of = |p: [f64; 2]| -> u32 {
        (((p[1] - g.y0) / res).round() as usize * g.w + ((p[0] - g.x0) / res).round() as usize) as u32
    };
    // Best state seen so far (fewest unjoined plane pieces) so healing never leaves a board worse off
    type RouteSnap = Vec<(Option<Route>, usize, Vec<(u8, i32, i32)>)>;
    let snap_routes = |nets: &[NetR]| -> RouteSnap {
        nets.iter().map(|n| (n.route.clone(), n.conflicts, n.conf_cells.clone())).collect()
    };
    let all_names: Vec<String> = nets.iter().map(|n| n.name.clone()).chain(early_names.iter().cloned()).collect();
    let id_name = |id: usize| -> &str { all_names[id].as_str() };
    let mut best_todo = cur_ap.todo.len();
    let mut best_snap: Option<(RouteSnap, HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>, Items, fill::Fills, usize)> = None;
    let mut stay: HashSet<usize> = HashSet::new();
    let mut stay_retries = 0usize;
    let mut round = 0usize;
    while round < max_rounds {
        if cur_ap.todo.is_empty() {
            break;
        }
        let todo_before = cur_ap.todo.len();
        let land_layers = fill::via_land_layers(items3);
        let mut holes_by_plane: BTreeMap<String, Vec<([f64; 2], f64, u64)>> = BTreeMap::new();
        for (pn, is, _, _) in &cur_ap.todo {
            let cells: HashSet<u32> = is.iter().map(|&(_, c)| c).collect();
            for h in items3.holes.iter().filter(|h| &h.2 == pn && cells.contains(&cell_of(h.0))) {
                let mask = land_layers.get(&(h.0[0].to_bits(), h.0[1].to_bits())).copied().unwrap_or(u64::MAX);
                holes_by_plane.entry(pn.clone()).or_default().push((h.0, h.1, mask));
            }
        }
        if holes_by_plane.is_empty() {
            break;
        }
        // Extract each movable net's routed vias once for this round
        let mut net_vias: Vec<Vec<(f64, f64, f64, f64, usize, usize)>> = vec![Vec::new(); nets.len() + early_names.len()];
        for (ni, n) in nets.iter().enumerate() {
            if stay.contains(&ni) {
                continue;
            }
            if let (Some(r), 0) = (&n.route, n.conflicts) {
                let (mut sg, mut vs, mut tvs) = (Vec::new(), Vec::new(), Vec::new());
                route_segs(env, n, r, &mut sg, &mut vs, &mut tvs);
                let v0 = &env.vts[0];
                for (vx, vy) in vs {
                    net_vias[ni].push((vx, vy, v0.d / 2.0, v0.drill / 2.0, v0.top, v0.bottom));
                }
                for (vx, vy, ti) in tvs {
                    let vt = &env.vts[ti as usize];
                    net_vias[ni].push((vx, vy, vt.d / 2.0, vt.drill / 2.0, vt.top, vt.bottom));
                }
            }
        }
        for (ei, ename) in early_names.iter().enumerate() {
            let id = nets.len() + ei;
            if stay.contains(&id) {
                continue;
            }
            if let Some((_, vs)) = pair_copper.get(ename) {
                let v0 = &env.vts[0];
                for &(vx, vy) in vs {
                    net_vias[id].push((vx, vy, v0.d / 2.0, v0.drill / 2.0, v0.top, v0.bottom));
                }
            }
        }
        // Find the best bridge plan per cut plane net (all (plane, layer) candidates evaluated in parallel)
        use rayon::prelude::*;
        let edge_ok = fill::edge_ok_mask(&g, m);
        let cands_pl: Vec<(usize, &String, usize)> = holes_by_plane.iter().enumerate().flat_map(|(pi, (pn, _))| {
            (0..m.layers.len())
                .filter(move |&l| !sp.route_layers.contains(&l) && m.zones.iter().any(|z| z.keepout.is_none() && &z.net == pn && z.layers.contains(&l)))
                .map(move |l| (pi, pn, l))
        }).collect();
        let eval_pl: Vec<(usize, String, usize, Option<fill::BridgePlan>)> = cands_pl.par_iter().map(|&(pi, pn, l)| {
            let pholes = &holes_by_plane[pn];
            let lholes: Vec<([f64; 2], f64)> = pholes.iter().filter(|h| h.2 & (1u64 << l.min(63)) != 0).map(|h| (h.0, h.1)).collect();
            if lholes.is_empty() {
                return (pi, pn.clone(), l, None);
            }
            let fill_now: Vec<u32> = final_sim.iter().filter(|s| s.1 == l && &m.zones[s.0].net == pn).flat_map(|s| s.2.iter().copied()).collect();
            if fill_now.is_empty() {
                return (pi, pn.clone(), l, None);
            }
            let mut mov: Vec<fill::MovVia> = Vec::new();
            for (id, vs) in net_vias.iter().enumerate() {
                if vs.is_empty() || id_name(id) == pn.as_str() {
                    continue;
                }
                let w = weight_of(id, nets);
                for &(vx, vy, vr, vdr, top, bot) in vs {
                    if top <= l && l <= bot {
                        mov.push(fill::MovVia { id, x: vx, y: vy, r: vr, drill_r: vdr, weight: w });
                    }
                }
            }
            if mov.is_empty() {
                return (pi, pn.clone(), l, None);
            }
            // Build a base Items for layer `l` with movable vias removed
            let mut it_base = items3.clone();
            let mut rm_disk: HashMap<(u16, u64, u64), usize> = HashMap::new();
            let mut rm_hole: HashMap<(u16, u64, u64), usize> = HashMap::new();
            for mv in &mov {
                let key = (label(id_name(mv.id)), mv.x.to_bits(), mv.y.to_bits());
                *rm_disk.entry(key).or_insert(0) += 1;
                *rm_hole.entry(key).or_insert(0) += 1;
            }
            it_base.by_layer[l].retain(|(s, net)| {
                if let Shape::Disk { c, .. } = s {
                    if let Some(cnt) = rm_disk.get_mut(&(label(net), c[0].to_bits(), c[1].to_bits())) {
                        if *cnt > 0 {
                            *cnt -= 1;
                            return false;
                        }
                    }
                }
                true
            });
            it_base.holes.retain(|(c, _, net)| {
                if let Some(cnt) = rm_hole.get_mut(&(label(net), c[0].to_bits(), c[1].to_bits())) {
                    if *cnt > 0 {
                        *cnt -= 1;
                        return false;
                    }
                }
                true
            });
            let base_land = fill::via_land_layers(&it_base);
            let plan = fill::plane_base_with(&g, m, &it_base, l, pn, label, &edge_ok, &base_land)
                .and_then(|base| fill::find_bridges(&g, &base, &fill_now, &lholes, &mov));
            (pi, pn.clone(), l, plan)
        }).collect();
        let mut best_by_plane: Vec<Option<(String, usize, fill::BridgePlan)>> = (0..holes_by_plane.len()).map(|_| None).collect();
        for (pi, pn, l, plan) in eval_pl {
            let Some(plan) = plan else { continue };
            let take = match &best_by_plane[pi] {
                None => true,
                Some((_, _, cur)) => plan.targets_bridged > cur.targets_bridged
                    || (plan.targets_bridged == cur.targets_bridged && plan.cost < cur.cost),
            };
            if take {
                best_by_plane[pi] = Some((pn, l, plan));
            }
        }
        let chosen: Vec<(String, usize, fill::BridgePlan)> = best_by_plane.into_iter().flatten().collect();
        if chosen.is_empty() {
            break;
        }
        // Build new bridge keep-outs and collect culprit nets
        let mut new_bridges: Vec<(usize, u16, Vec<u32>, f64)> = Vec::new();
        let mut culprits: BTreeSet<usize> = BTreeSet::new();
        let mut focus_pts: Vec<(f64, f64)> = Vec::new();
        let mut summary: Vec<String> = Vec::new();
        for (pn, l, plan) in &chosen {
            let z_extra = env.vts.iter().map(|t| {
                let land = t.d / 2.0 + plan.clr;
                let zko = if m.rules.hole_clearance > 0.0 { land.max(t.drill / 2.0 + env.hole_clr + plan.bias) } else { land };
                let vr = via_keep(t.d, t.drill, env.hole_clr, env.clr) + env.clr;
                (zko - vr).max(0.0)
            }).fold(0.0, f64::max);
            let r3_mm = (plan.r3 as f64 / 3.0) * res;
            if !plan.core_cells.is_empty() {
                new_bridges.push((*l, label(pn), plan.core_cells.clone(), z_extra + r3_mm + 0.5 * res));
            }
            if !plan.pinch_cells.is_empty() {
                new_bridges.push((*l, label(pn), plan.pinch_cells.clone(), z_extra + 0.5 * res));
            }
            culprits.extend(plan.culprits.iter().copied());
            focus_pts.extend(plan.culprit_vias.iter().copied());
            summary.push(format!("{pn} on {} ({} bridge cells, {} cut piece(s))", m.layers[*l], plan.core_cells.len() + plan.pinch_cells.len(), plan.targets_bridged));
        }
        let culprit_names: Vec<&str> = culprits.iter().map(|&id| id_name(id)).collect();
        log(&format!("plane heal (round {}): {} -> moving {} culprit net(s) {:?}", round + 1, summary.join("; "), culprit_names.len(), culprit_names));
        let cut_planes: HashSet<&str> = chosen.iter().map(|(pn, _, _)| pn.as_str()).collect();
        // Precompute distance of every other movable phase-1 net's copper to `focus_pts` for neighbor attempts
        let net_dists: Vec<f64> = (0..nets.len()).into_par_iter().map(|ni| {
            let (Some(r), 0) = (&nets[ni].route, nets[ni].conflicts) else { return f64::INFINITY };
            let (mut sg, mut vs, mut tvs) = (Vec::new(), Vec::new(), Vec::new());
            route_segs(env, &nets[ni], r, &mut sg, &mut vs, &mut tvs);
            let mut d = f64::INFINITY;
            for &(fx, fy) in &focus_pts {
                for s_ in &sg {
                    d = d.min(geom::seg_dist(fx, fy, s_.1, s_.2, s_.3, s_.4));
                }
                for &(vx, vy) in &vs {
                    d = d.min((fx - vx).hypot(fy - vy));
                }
                for &(vx, vy, _) in &tvs {
                    d = d.min((fx - vx).hypot(fy - vy));
                }
            }
            d
        }).collect();
        let net_weights: Vec<u32> = (0..nets.len()).map(|ni| weight_of(ni, nets)).collect();
        let neighbors = |ring: f64, maxn: usize, ordinary_only: bool| -> Vec<usize> {
            let mut cand: Vec<(u32, f64, usize)> = Vec::new();
            for ni in 0..nets.len() {
                if culprits.contains(&ni) || stay.contains(&ni) || cut_planes.contains(id_name(ni)) {
                    continue;
                }
                let w = net_weights[ni];
                if ordinary_only && w > 100 {
                    continue;
                }
                let d = net_dists[ni];
                if d <= ring {
                    cand.push((w, d, ni));
                }
            }
            cand.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
            cand.truncate(maxn);
            cand.into_iter().map(|x| x.2).collect()
        };
        let mut all_bridges = plane_bridges.clone();
        all_bridges.extend(new_bridges.iter().cloned());
        let attempts: [(f64, usize, bool, usize, f64); 3] = [
            (0.0, 0, true, 20, 60.0),
            (1.5, 24, true, 30, 90.0),
            (3.0, 48, false, 40, 120.0),
        ];
        let mut prev_redo: Vec<usize> = Vec::new();
        let mut succeeded = false;
        let mut failed_culprits: Vec<usize> = Vec::new();
        for (ai, &(ring, maxn, ord_only, iters_cap, rrr_cap)) in attempts.iter().enumerate() {
            let mut redo: Vec<usize> = culprits.iter().copied().collect();
            if ring > 0.0 {
                let nb = neighbors(ring, maxn, ord_only);
                redo.extend(nb);
            }
            redo.sort_unstable();
            redo.dedup();
            if redo == prev_redo {
                continue;
            }
            if ai > 0 {
                let extra: Vec<&str> = redo.iter().filter(|id| !culprits.contains(id)).map(|&id| id_name(id)).collect();
                log(&format!("plane heal (round {}): retrying with {} nearby net(s) within {ring} mm {:?}", round + 1, extra.len(), &extra[..extra.len().min(16)]));
            }
            prev_redo = redo.clone();
            let skip_nets: HashSet<usize> = redo.iter().copied().filter(|&id| id < nets.len()).collect();
            let skip_early: HashSet<&str> = redo.iter().copied().filter(|&id| id >= nets.len()).map(|id| early_names[id - nets.len()].as_str()).collect();
            let it_without = build_items_ex(pair_copper, nets, &skip_nets, &skip_early);
            let fields_h = field::build_kept(&g, m, sp, &it_without, label, dmax, &all_bridges);
            let mut sub: Vec<NetR> = Vec::with_capacity(redo.len());
            let mut bad_setup = false;
            for &id in &redo {
                if id < nets.len() {
                    let mut c = route::fresh(&nets[id]);
                    c.guide.clear();
                    c.gwin = c.win;
                    sub.push(c);
                } else {
                    let ename = &early_names[id - nets.len()];
                    let Some(ns) = spec_of(ename) else { bad_setup = true; break };
                    let isl = field::islands(&g, &it_without, ename, &sp.route_layers);
                    let mut c = make_net(env, ename, label(ename), ns.width, wn_of(ns), lmask_of(&ns.layers), isl, 50.0, ns.length_cost, None, env.margin);
                    c.guide.clear();
                    c.gwin = c.win;
                    sub.push(c);
                }
            }
            if bad_setup {
                continue;
            }
            let mut pr_h = pr.clone();
            pr_h.max_iters = pr.max_iters.min(iters_cap);
            pr_h.trials = 0;
            pr_h.rrr_s = pr.rrr_s.min(rrr_cap);
            pr_h.rrr_short = true;
            pr_h.legalize = true;
            pr_h.why = false;
            if sub.len() <= 10 {
                pr_h.patch_from = 0;
            }
            let log_h = |s_: &str| log(&format!("plane heal: {s_}"));
            run_phase(env, &fields_h, &mut sub, sp, &pr_h, 0, t0, &log_h);
            let open_ids: Vec<usize> = redo.iter().zip(&sub).filter(|(_, n)| n.route.is_none() || n.conflicts > 0).map(|(&id, _)| id).collect();
            if open_ids.is_empty() {
                // Save initial best before first mutation
                if best_snap.is_none() {
                    best_snap = Some((snap_routes(nets), pair_copper.clone(), items3.clone(), final_sim.clone(), plane_bridges.len()));
                }
                // Commit re-routed nets
                let mut early_w: Vec<(String, f64, f64)> = Vec::new();
                let mut phase1_w: Vec<usize> = Vec::new();
                for (id, n) in redo.iter().copied().zip(sub) {
                    if id < nets.len() {
                        if id < nfat0 && n.w - n.wn >= 0.1 - 1e-9 {
                            phase1_w.push(id);
                        }
                        nets[id] = n;
                    } else {
                        let ename = early_names[id - nets.len()].clone();
                        let (mut sg, mut vs, mut tvs) = (Vec::new(), Vec::new(), Vec::new());
                        if let Some(r) = &n.route {
                            route_segs(env, &n, r, &mut sg, &mut vs, &mut tvs);
                        }
                        pair_copper.insert(ename.clone(), (sg, vs));
                        if let Some(ns) = spec_of(&ename) {
                            let wn = wn_of(ns);
                            if ns.width - wn >= 0.1 - 1e-9 {
                                early_w.push((ename, ns.width, wn));
                            }
                        }
                    }
                }
                let empty_u: HashSet<usize> = HashSet::new();
                let empty_s: HashSet<&str> = HashSet::new();
                if std::env::var("PCBR_NO_WIDEN").is_err() && (!early_w.is_empty() || !phase1_w.is_empty()) {
                    let it_w = build_items_ex(pair_copper, nets, &empty_u, &empty_s);
                    let fw = field::build_kept(&g, m, sp, &it_w, label, dmax, &all_bridges);
                    if !early_w.is_empty() {
                        widen_segs(env, sp, &fw, label, &early_w, pair_copper);
                    }
                    if !phase1_w.is_empty() {
                        let it_w2 = build_items_ex(pair_copper, nets, &empty_u, &empty_s);
                        let fw2 = field::build_kept(&g, m, sp, &it_w2, label, dmax, &all_bridges);
                        let mut wn_vec: Vec<NetR> = phase1_w.iter().map(|&id| {
                            let fresh_n = route::fresh(&nets[id]);
                            std::mem::replace(&mut nets[id], fresh_n)
                        }).collect();
                        widen(env, &fw2, &mut wn_vec);
                        for (id, nw) in phase1_w.into_iter().zip(wn_vec) {
                            nets[id] = nw;
                        }
                    }
                }
                *items3 = build_items_ex(pair_copper, nets, &empty_u, &empty_s);
                *plane_bridges = all_bridges;
                *final_sim = fill::simulate(&g, m, items3, label);
                *cur_ap = apart(&g, m, sp, items3, final_sim, open1);
                log(&format!("plane heal (round {}): re-routed {} net(s) clean off the plane bridge(s): unjoined plane pieces {} -> {}",
                             round + 1, redo.len(), todo_before, cur_ap.todo.len()));
                if cur_ap.todo.len() < best_todo {
                    best_todo = cur_ap.todo.len();
                    best_snap = Some((snap_routes(nets), pair_copper.clone(), items3.clone(), final_sim.clone(), plane_bridges.len()));
                }
                succeeded = true;
                break;
            }
            failed_culprits = open_ids.iter().copied().filter(|id| culprits.contains(id)).collect();
            if failed_culprits.is_empty() {
                failed_culprits = open_ids;
            }
        }
        if succeeded {
            round += 1;
            continue;
        }
        let added: Vec<usize> = failed_culprits.into_iter().filter(|id| stay.insert(*id)).collect();
        if added.is_empty() || stay_retries >= 3 {
            log(&format!("plane heal (round {}): could not move culprit net(s) {:?} off the plane bridge(s)", round + 1, culprit_names));
            break;
        }
        stay_retries += 1;
        let anames: Vec<&str> = added.iter().map(|&id| id_name(id)).collect();
        log(&format!("plane heal (round {}): {:?} found no way off the bridge - keeping their vias and looking for another bridge", round + 1, anames));
    }
    // Restore the best state if the final round ended with more unjoined plane pieces
    if let Some((snap, pc_b, it_b, sim_b, br_len)) = best_snap {
        let cur_todo = cur_ap.todo.len();
        if cur_todo > best_todo {
            for (n, (r, c, cc)) in nets.iter_mut().zip(snap) {
                n.route = r;
                n.conflicts = c;
                n.conf_cells = cc;
            }
            *pair_copper = pc_b;
            *items3 = it_b;
            *final_sim = sim_b;
            plane_bridges.truncate(br_len);
            *cur_ap = apart(&g, m, sp, items3, final_sim, open1);
            log(&format!("plane heal: kept best state ({best_todo} unjoined plane pieces instead of {cur_todo})"));
        }
    }
}
