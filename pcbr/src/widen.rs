//! Post-route neck widening: widen narrow neck segments up to the widest legal step.

use crate::env::{Env, Seg};
use crate::field;
use crate::geom;
use crate::model::Spec;
use crate::route::NetR;
use std::collections::HashMap;

/// Tracks drawn at a net's neck, widened at the end of the routing: every stretch gets the widest width of a ladder
/// (the neck, then even steps up to the net's width) that fits where it lies, against all copper as routed (`f`: the
/// fields of the fixed and the routed copper at the widths drawn). The search knows two widths, and inside a net's
/// neck zone - within neck_len of ANY of its copper - it draws the neck wherever the full width does not fit or
/// another net presses. board G b7i, R3_1V0 (width 1.5, neck 0.4, neck_len 4.4, five pads along its way): 0.4 mm
/// over 20.2 mm, 45 mV where the board's estimate had 12. Nets whose neck is at least 0.1 mm under their width take
/// part, widest first; a net widened earlier keeps its room (the later one stays clear of the widths it got).
/// Returns per net (name, mm drawn at the neck, mm of it widened, mm still at the neck).
pub fn widen(env: &Env, f: &field::Fields, nets: &mut [NetR]) -> Vec<(String, f64, f64, f64)> {
    let g = env.g;
    let res = env.res;
    let mut order: Vec<usize> = (0..nets.len()).filter(|&i| nets[i].route.is_some() && nets[i].conflicts == 0 && nets[i].w - nets[i].wn >= 0.1 - 1e-9).collect();
    order.sort_by(|&a, &b| nets[b].w.total_cmp(&nets[a].w).then(nets[a].name.cmp(&nets[b].name)));
    // nodes that got wider, in buckets of B cells: (layer, x, y, new half-width mm, label)
    const B: i32 = 64;
    let mut got: HashMap<(u8, i32, i32), Vec<(i32, i32, f32, u16)>> = HashMap::new();
    let wmax = order.iter().map(|&i| nets[i].w).fold(0.0, f64::max);
    let mut out = Vec::new();
    for ni in order {
        let (w, wn, lab) = (nets[ni].w, nets[ni].wn, nets[ni].label);
        // the ladder: at most 8 even steps of at least 0.05 mm, the net's width on top
        let step = (((w - wn) / 8.0) / 0.05).ceil().max(1.0) * 0.05;
        let mut ladder: Vec<f64> = (1..).map(|k| wn + k as f64 * step).take_while(|&x| x < w - 1e-9).collect();
        ladder.push(w);
        let need: Vec<u16> = ladder.iter().map(|&x| env.u(x / 2.0 + env.clr)).collect();
        let reach = ((w / 2.0 + wmax / 2.0 + env.clr) / res).ceil() as i32;
        let Some(r) = nets[ni].route.as_mut() else { continue };
        let mut wide: Vec<Vec<u16>> = Vec::with_capacity(r.paths.len());
        let (mut drawn, mut widened, mut left) = (0.0f64, 0.0f64, 0.0f64);
        for p in &r.paths {
            let mut wd = vec![0u16; p.len()];
            let mut fit = vec![wn; p.len()];
            for (i, nd) in p.iter().enumerate() {
                if !nd.narrow {
                    fit[i] = w;
                    continue;
                }
                let t = g.t(nd.x as usize, nd.y as usize);
                let d = f.at_t(t, nd.l as usize).foreign(lab).min(f.keep(nd.l as usize, t));
                let mut best = wn;
                for (k, &x) in ladder.iter().enumerate() {
                    if d < need[k] {
                        break;
                    }
                    best = x;
                }
                // the nets widened before this one: clear of the widths they got
                if best > wn {
                    for by in (nd.y - reach).div_euclid(B)..=(nd.y + reach).div_euclid(B) {
                        for bx in (nd.x - reach).div_euclid(B)..=(nd.x + reach).div_euclid(B) {
                            let Some(v) = got.get(&(nd.l, bx, by)) else { continue };
                            for &(qx, qy, qh, ql) in v {
                                if ql == lab {
                                    continue;
                                }
                                let room = (((qx - nd.x) as f64).hypot((qy - nd.y) as f64)) * res - qh as f64 - env.clr;
                                while best > wn && best / 2.0 > room {
                                    best = ladder.iter().rev().copied().find(|&x| x < best - 1e-9).unwrap_or(wn).max(wn);
                                    if best / 2.0 > room && best <= ladder[0] + 1e-9 {
                                        best = wn;
                                    }
                                }
                            }
                        }
                    }
                }
                fit[i] = best;
            }
            // no wide blip shorter than 0.2 mm: every node takes the least width within 4 cells along the path (on its
            // layer); the nodes drawn at full width do not count
            for (i, nd) in p.iter().enumerate() {
                if !nd.narrow {
                    continue;
                }
                let (lo, hi) = (i.saturating_sub(4), (i + 4).min(p.len() - 1));
                let m_ = (lo..=hi).filter(|&j| p[j].l == nd.l && p[j].narrow).map(|j| fit[j]).fold(f64::INFINITY, f64::min);
                if m_ > wn + 1e-9 {
                    wd[i] = (m_ * 1000.0).round() as u16;
                }
            }
            for i in 0..p.len().saturating_sub(1) {
                if p[i].l != p[i + 1].l || !(p[i].narrow || p[i + 1].narrow) {
                    continue;
                }
                let len = (((p[i + 1].x - p[i].x) as f64).hypot((p[i + 1].y - p[i].y) as f64)) * res;
                drawn += len;
                let wof = |j: usize| if wd[j] > 0 { wd[j] as f64 / 1000.0 } else if p[j].narrow { wn } else { w };
                if wof(i).min(wof(i + 1)) > wn + 1e-9 { widened += len } else { left += len }
            }
            for (i, nd) in p.iter().enumerate() {
                if wd[i] > 0 {
                    got.entry((nd.l, nd.x.div_euclid(B), nd.y.div_euclid(B))).or_default().push((nd.x, nd.y, wd[i] as f32 / 2000.0, lab));
                }
            }
            wide.push(wd);
        }
        if widened > 0.0 {
            r.wide = wide;
        }
        if drawn > 0.0 {
            out.push((nets[ni].name.clone(), drawn, widened, left));
        }
    }
    out
}

/// As `widen`, for nets whose routes are kept as segments only: the early nets (routed with the pair members in phase
/// 0b). On the board G those are 17 supply links - the nets the widening is for - and `widen` never saw them:
/// n27b9l drew R2_1V0 at 0.30 mm over 9.8 of its 10.2 mm with room for 0.5 to 3.0 mm beside it, 35 mV where 10.8 fit.
/// Every segment the search drew under the net's width (on the grid, one of its eight directions) is walked cell by
/// cell: each cell gets the widest ladder width that fits against `f` (everything as routed) and against the pieces
/// other nets were widened to before; a cell takes the least width within 4 cells along its segment; steps of equal
/// width are drawn as one segment. Returns per net (name, mm drawn under its width, mm widened, mm left).
pub fn widen_segs(env: &Env, sp: &Spec, f: &field::Fields, label: &dyn Fn(&str) -> u16, which: &[(String, f64, f64)],
              copper: &mut HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>) -> Vec<(String, f64, f64, f64)> {
    let g = env.g;
    let res = env.res;
    let mut order: Vec<&(String, f64, f64)> = which.iter().collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut got: Vec<(Seg, u16)> = Vec::new();
    let mut out = Vec::new();
    for (name, w, wn) in order {
        let (w, wn) = (*w, *wn);
        let Some((segs, _)) = copper.get(name) else { continue };
        let lab = label(name);
        let step = (((w - wn) / 8.0) / 0.05).ceil().max(1.0) * 0.05;
        let mut ladder: Vec<f64> = (1..).map(|k| wn + k as f64 * step).take_while(|&x| x < w - 1e-9).collect();
        ladder.push(w);
        let need: Vec<u16> = ladder.iter().map(|&x| env.u(x / 2.0 + env.clr)).collect();
        let (mut drawn, mut widened, mut left) = (0.0f64, 0.0f64, 0.0f64);
        let mut new: Vec<Seg> = Vec::with_capacity(segs.len());
        for &s_ in segs {
            let cell = |x: f64, y: f64| (((x - g.x0) / res).round() as i64, ((y - g.y0) / res).round() as i64);
            let ((ax, ay), (bx, by)) = (cell(s_.1, s_.2), cell(s_.3, s_.4));
            let (dx, dy) = (bx - ax, by - ay);
            let n = dx.abs().max(dy.abs());
            let inb = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < g.w && (y as usize) < g.h;
            let on_grid = inb(ax, ay) && inb(bx, by) && (dx == 0 || dy == 0 || dx.abs() == dy.abs()) && {
                let (p, q) = (g.mm(ax as i32, ay as i32), g.mm(bx as i32, by as i32));
                (p.0 - s_.1).abs() < 1e-6 && (p.1 - s_.2).abs() < 1e-6 && (q.0 - s_.3).abs() < 1e-6 && (q.1 - s_.4).abs() < 1e-6
            };
            let ri = sp.route_layers.iter().position(|&x| x == s_.0);
            let (Some(ri), true) = (ri, on_grid && n > 0 && s_.5 < w - 1e-9) else {
                new.push(s_);
                continue;
            };
            let (sx, sy) = (dx.signum(), dy.signum());
            let n = n as usize;
            let mut fit: Vec<f64> = Vec::with_capacity(n + 1);
            for i in 0..=n {
                let (x, y) = (ax + i as i64 * sx, ay + i as i64 * sy);
                let t = g.t(x as usize, y as usize);
                let d = f.at_t(t, ri).foreign(lab).min(f.keep(ri, t));
                let mut best = s_.5;
                for (k, &xw) in ladder.iter().enumerate() {
                    if d < need[k] {
                        break;
                    }
                    if xw > best {
                        best = xw;
                    }
                }
                let (px, py) = g.mm(x as i32, y as i32);
                while best > s_.5 + 1e-9
                    && got.iter().any(|(o, ol)| *ol != lab && o.0 == s_.0 && geom::seg_dist(px, py, o.1, o.2, o.3, o.4) < best / 2.0 + o.5 / 2.0 + env.clr)
                {
                    best = ladder.iter().rev().copied().find(|&xw| xw < best - 1e-9 && xw > s_.5 + 1e-9).unwrap_or(s_.5);
                }
                fit.push(best);
            }
            let wf: Vec<f64> = (0..=n).map(|i| (i.saturating_sub(4)..=(i + 4).min(n)).map(|j| fit[j]).fold(f64::INFINITY, f64::min)).collect();
            let at = |i: usize| -> (f64, f64) {
                if i == 0 { (s_.1, s_.2) } else if i == n { (s_.3, s_.4) } else { g.mm((ax + i as i64 * sx) as i32, (ay + i as i64 * sy) as i32) }
            };
            let mut i = 0usize;
            while i < n {
                let wi = wf[i].min(wf[i + 1]);
                let mut j = i + 1;
                while j < n && (wf[j].min(wf[j + 1]) - wi).abs() < 1e-9 {
                    j += 1;
                }
                let ((x1, y1), (x2, y2)) = (at(i), at(j));
                let q: Seg = (s_.0, x1, y1, x2, y2, wi);
                let len = (x2 - x1).hypot(y2 - y1);
                drawn += len;
                if wi > s_.5 + 1e-9 {
                    widened += len;
                    got.push((q, lab));
                } else {
                    left += len;
                }
                new.push(q);
                i = j;
            }
        }
        if widened > 0.0 {
            copper.get_mut(name).unwrap().0 = new;
        }
        if drawn > 0.0 {
            out.push((name.clone(), drawn, widened, left));
        }
    }
    out
}
