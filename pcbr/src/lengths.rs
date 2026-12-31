//! Differential-pair lengthening, bus length/delay matching, room carving (`length_room`), and same-net slot filling.

use crate::emit::{items_with, prune_net, route_segs};
use crate::env::{make_net, run_phase, seg_len, Acc, Env, Seg};
use crate::field::{self, Items};
use crate::geom;
use crate::model::{self, Model, Spec};
use crate::route::NetR;
use crate::skew;
use crate::slot;
use serde_json::json;
use std::time::Instant;

/// A pair member runs beside its mate where the mate has copper on the same layer within the layer's width + gap +
/// this, centre to centre: the tolerance of tools/lencheck.py's `coupling`, which judges the routed board by the same
/// rule (a neck is closer; a skew bump is off by its height)
pub const BESIDE_TOL: f64 = 0.15;

/// height cap of a skew bump on one pair member: inside BESIDE_TOL with room for the grid, so that a bumped member
/// still runs beside its mate by lencheck's rule, and its mate beside it. Bumps of up to 0.3 mm counted as apart for
/// both members (board G n27b11p: R1_LVDS_D0_P 12.1 of 8.0 mm for 3.1 mm of skew, DDR_CK 5.0 / 6.3 of 5.0 for
/// 1.2 mm). A row of lower bumps adds nearly the same length per mm of run: 0.828 h a bump, one every 2 h + 0.24 mm
pub const SKEW_BUMP_H: f64 = BESIDE_TOL - 0.05;

/// (length of a's copper, the part of it that is not beside b's): a is sampled every 0.2 mm at most; a sample is
/// beside when copper of b on the same layer lies within lim(layer) of it, centre line to centre line
pub fn apart_len(a: &[Seg], b: &[Seg], lim: &dyn Fn(usize) -> f64) -> (f64, f64) {
    const STEP: f64 = 0.2;
    let (mut tot, mut apart) = (0.0, 0.0);
    for s in a {
        let l = seg_len(s);
        if l <= 0.0 {
            continue;
        }
        tot += l;
        let t = lim(s.0);
        let mates: Vec<&Seg> = b.iter().filter(|q| q.0 == s.0).collect();
        let n = (l / STEP).ceil().max(1.0) as usize;
        for k in 0..n {
            let f = (k as f64 + 0.5) / n as f64;
            let (x, y) = (s.1 + (s.3 - s.1) * f, s.2 + (s.4 - s.2) * f);
            if !mates.iter().any(|q| geom::seg_dist(x, y, q.1, q.2, q.3, q.4) <= t) {
                apart += l / n as f64;
            }
        }
    }
    (tot, apart)
}

/// a net's track length as tools/lencheck.py will sum it: its fixed copper + `segs` / `vias`, dangling ends trimmed
pub fn net_len_of(m: &Model, sp: &Spec, net: &str, segs: &[Seg], vias: &[(f64, f64)]) -> f64 {
        let mut all: Vec<Seg> = m.tracks.iter().filter(|t| t.0 == net).map(|t| (t.1, t.2, t.3, t.4, t.5, t.6)).collect();
        all.extend(segs.iter().copied());
        let mut vs: Vec<(f64, f64, f64)> = m.vias.iter().filter(|v| v.0 == net).map(|v| (v.1, v.2, v.3 / 2.0)).collect();
        vs.extend(vias.iter().map(|v| (v.0, v.1, sp.via_d / 2.0)));
        let pads: Vec<&model::Pad> = m.pads.iter().filter(|p| p.net == net).collect();
        skew::trimmed_len(all, &vs, &pads)
}

/// A net's delay, ps, for a length group measured in time (LengthGroup.ps): its trimmed tracks at their layers' speed
/// (Spec.delay) + each via's barrel between the outermost layers the net's copper meets it on. The whole net, as
/// net_len_of measures the whole length
pub fn net_delay_of(m: &Model, sp: &Spec, net: &str, segs: &[Seg], vias: &[(f64, f64)]) -> f64 {
    let d = sp.delay.as_ref().expect("a length group in ps needs the spec's delay");
    let mut all: Vec<Seg> = m.tracks.iter().filter(|t| t.0 == net).map(|t| (t.1, t.2, t.3, t.4, t.5, t.6)).collect();
    all.extend(segs.iter().copied());
    let mut vs: Vec<(f64, f64, f64)> = m.vias.iter().filter(|v| v.0 == net).map(|v| (v.1, v.2, v.3 / 2.0)).collect();
    for v in vias {
        if !vs.iter().any(|q| (q.0 - v.0).hypot(q.1 - v.1) < 1e-6) {
            vs.push((v.0, v.1, sp.via_d / 2.0));
        }
    }
    let pads: Vec<&model::Pad> = m.pads.iter().filter(|p| p.net == net).collect();
    let tr = skew::trimmed(all, &vs, &pads);
    let mut ps: f64 = tr.iter().map(|s| seg_len(s) * d.layer_ps_mm[s.0]).sum();
    for v in &vs {
        let mut z: Vec<f64> = tr.iter().filter(|s| geom::seg_dist(v.0, v.1, s.1, s.2, s.3, s.4) <= v.2 + 1e-6).map(|s| d.layer_z[s.0]).collect();
        for p in &pads {
            for (ls, _) in &p.polys {
                z.extend(ls.iter().filter(|&&l| skew::pad_dist(p, l, v.0, v.1) <= v.2 + 1e-6).map(|&l| d.layer_z[l]));
            }
        }
        let (lo, hi) = z.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, &x| (a.0.min(x), a.1.max(x)));
        if hi > lo {
            ps += (hi - lo) * d.via_ps_mm;
        }
    }
    ps
}

/// A net's way pad to pad for a length rule (LengthGroup.between / PairLength.between): from its pad on a part of the
/// first list to its pad on a part of the second, the cheapest way through its copper - the model's fixed tracks and
/// vias and `segs` / `vias` / `tvias` - in mm, or in time with `ps` (the spec's delay). (its length or delay, the
/// tracks on it as indices into fixed + segs, how many are fixed); None: the two are not joined, or the net has no pad
/// on one side
#[allow(clippy::too_many_arguments)]
pub fn pad_way(env: &Env, m: &Model, sp: &Spec, n: &str, segs: &[Seg], vias: &[(f64, f64)], tvias: &[(f64, f64, u8)], between: &[Vec<String>], ps: bool)
           -> Option<(f64, Vec<usize>, usize)> {
    let mut all: Vec<Seg> = m.tracks.iter().filter(|t| t.0 == n).map(|t| (t.1, t.2, t.3, t.4, t.5, t.6)).collect();
    let nf = all.len();
    let mut vs: Vec<(f64, f64, f64, usize, usize)> = m.vias.iter().filter(|v| v.0 == n).map(|v| (v.1, v.2, v.3 / 2.0, v.5, v.6)).collect();
    all.extend(segs.iter().copied());
    vs.extend(vias.iter().map(|v| (v.0, v.1, sp.via_d / 2.0, 0, env.ncu - 1)));
    vs.extend(tvias.iter().map(|v| { let t = &env.vts[v.2 as usize]; (v.0, v.1, t.d / 2.0, t.top, t.bottom) }));
    let side = |k: usize| -> Vec<&model::Pad> { m.pads.iter().filter(|p| p.net == n && between[k].contains(&p.refdes)).collect() };
    let (a, b) = (side(0), side(1));
    // the net's other pads (a pull, a test point): copper on the way like any other
    let thr: Vec<&model::Pad> = m.pads.iter().filter(|p| p.net == n && !between.iter().any(|s| s.contains(&p.refdes))).collect();
    let d = sp.delay.as_ref();
    let wt = |l: usize| -> f64 { if ps { d.unwrap().layer_ps_mm[l] } else { 1.0 } };
    let vc = |lo: usize, hi: usize| -> f64 { if ps { (d.unwrap().layer_z[hi] - d.unwrap().layer_z[lo]).abs() * d.unwrap().via_ps_mm } else { 0.0 } };
    skew::pad_path(&all, &vs, &a, &b, &thr, &wt, &vc).map(|(c, used)| (c, used, nf))
}

/// A pair length's measure of one of its nets (PairLength.ps / between / offsets - a length group's keys): the net's
/// copper in mm or in time, pad to pad with `between` (0.0: not joined), plus what the net carries besides its copper
/// (`offsets`: a package trace). Without the three keys: the net's whole track length in mm, as before
#[allow(clippy::too_many_arguments)]
pub fn pair_len_measure(env: &Env, m: &Model, sp: &Spec, pl: &model::PairLength, net_len: &dyn Fn(&str, &[Seg], &[(f64, f64)]) -> f64, n: &str,
                    segs: &[Seg], vias: &[(f64, f64)], tvias: &[(f64, f64, u8)]) -> f64 {
    let v = if !pl.between.is_empty() {
        pad_way(env, m, sp, n, segs, vias, tvias, &pl.between, pl.ps).map_or(0.0, |w| w.0)
    } else {
        let vs: Vec<(f64, f64)> = vias.iter().copied().chain(tvias.iter().map(|v| (v.0, v.1))).collect();
        if pl.ps { net_delay_of(m, sp, n, segs, &vs) } else { net_len(n, segs, &vs) }
    };
    if v > 0.0 { v + pl.offsets.get(n).copied().unwrap_or(0.0) } else { v }
}

/// ps per mm of the layer that carries most of `segs`' length (the spec's delay): what a bump there gains per mm.
/// A pair length in ps asks its bumps in mm of that layer (infinite without tracks: nothing is asked)
pub fn main_layer_ps_mm(sp: &Spec, segs: &[Seg]) -> f64 {
    let d = sp.delay.as_ref().expect("a pair length in ps needs the spec's delay");
    let mut by_layer: std::collections::BTreeMap<usize, f64> = std::collections::BTreeMap::new();
    for s in segs {
        *by_layer.entry(s.0).or_insert(0.0) += seg_len(s);
    }
    by_layer.iter().max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).map_or(f64::INFINITY, |(l, _)| d.layer_ps_mm[*l])
}

/// Both members of the pair p / n bent together for `want` mm more each (skew::pair_meander), against the copper in
/// `it` and the bumps `placed` before. The pair's own copper is no wall for its bumps (the inner member's bump crosses
/// the outer one's old line): the field is built with one label for both members, and what a bump keeps from the
/// other member's pads, fixed tracks and vias (`vias_p` / `vias_n`: the new ones, x, y, radius) is asked of those
/// themselves. Areas closed to tracks are kept. `accept`: the caller's say on every bump that fits, before it is
/// placed (skew::pair_meander). Returns the members' new tracks and the length each gained
#[allow(clippy::too_many_arguments)]
pub fn lengthen_pair(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, it: &Items, p: &str, n: &str,
                 segs_p: &[Seg], segs_n: &[Seg], vias_p: &[(f64, f64, f64)], vias_n: &[(f64, f64, f64)], want: f64, hcap: f64,
                 placed: &[(Seg, u16)], accept: &mut dyn FnMut(usize, &[(f64, f64)], &[(f64, f64)]) -> bool) -> (Vec<Seg>, Vec<Seg>, f64) {
    let (g, clr) = (env.g, env.clr);
    let (lab_p, lab_n) = (label(p), label(n));
    let both = |s: &str| -> u16 { if s == n { lab_p } else { label(s) } };
    let fields_p = field::build(&g, m, sp, it, &both, dmax);
    let fixed = |net: &str, new: &[(f64, f64, f64)]| -> (Vec<&model::Pad>, Vec<Seg>, Vec<(f64, f64, f64)>) {
        let mut vs: Vec<(f64, f64, f64)> = m.vias.iter().filter(|v| v.0 == net).map(|v| (v.1, v.2, v.3 / 2.0)).collect();
        vs.extend(new.iter().copied());
        (m.pads.iter().filter(|q| q.net == net).collect(), m.tracks.iter().filter(|t| t.0 == net).map(|t| (t.1, t.2, t.3, t.4, t.5, t.6)).collect(), vs)
    };
    let (fix_p, fix_n) = (fixed(p, vias_p), fixed(n, vias_n));
    let (wp, wn) = (segs_p.iter().map(|q| q.5).fold(0.0, f64::max), segs_n.iter().map(|q| q.5).fold(0.0, f64::max));
    let ok = |is_p: bool, l: usize, pts: &[(f64, f64)]| -> bool {
        let Some(ri) = sp.route_layers.iter().position(|&x| x == l) else { return false };
        let w = if is_p { wp } else { wn };
        let r_units = env.u(w / 2.0 + clr);
        let (opads, otracks, ovias) = if is_p { &fix_n } else { &fix_p };
        pts.windows(2).all(|wv| {
            let n_ = (((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1)) / 0.01).ceil() as usize + 1;
            (0..=n_).all(|t| {
                let f_ = t as f64 / n_ as f64;
                let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f_, wv[0].1 + (wv[1].1 - wv[0].1) * f_);
                let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                    && fields_p.at(&g, ri, ix as usize, iy as usize).foreign(lab_p).min(fields_p.keep(ri, g.t(ix as usize, iy as usize))) >= r_units
                    && placed.iter().all(|(q, ql)| *ql == lab_p || *ql == lab_n || q.0 != l
                        || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w / 2.0 + q.5 / 2.0 + clr)
                    && opads.iter().all(|q| skew::pad_dist(q, l, x, y) >= w / 2.0 + clr)
                    && otracks.iter().all(|q| q.0 != l || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w / 2.0 + q.5 / 2.0 + clr)
                    && ovias.iter().all(|v| (x - v.0).hypot(y - v.1) >= v.2 + w / 2.0 + clr)
            })
        })
    };
    skew::pair_meander(segs_p, segs_n, want, hcap, clr, sp.same_net_spacing, &ok, accept)
}

/// The slots between two tracks of one net that do not join, nearer than the fab's same-net spacing (spec
/// same_net_spacing; slot.rs), filled with a track of that net - after the lengths are made, on the finished copper.
/// Left alone: pairs and the nets of length groups and pair lengths (their bumps keep the spacing by construction; a
/// filler would short a bump), the nets of spec same_net_no_fill (a sense line beside its own supply track is to stay
/// apart from it), and two tracks of the board itself. A filler keeps the other nets' clearance like any track; a
/// slot where none may stand is named. Returns the report for the solution
pub fn same_net_fill(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64,
                 per: &mut std::collections::BTreeMap<String, Acc>, log: &dyn Fn(&str)) -> serde_json::Value {
    same_net_fill_with_fields(env, m, sp, label, dmax, per, None, log)
}

/// Same as `same_net_fill`, reusing precomputed `pre_fields` (matching `per`) when provided to avoid a redundant
/// full-board `field::build`.
pub fn same_net_fill_with_fields(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64,
                 per: &mut std::collections::BTreeMap<String, Acc>, pre_fields: Option<&field::Fields>, log: &dyn Fn(&str)) -> serde_json::Value {
    let same = sp.same_net_spacing;
    if same <= 0.0 {
        return serde_json::Value::Null;
    }
    let (g, clr) = (env.g, env.clr);
    let made: std::collections::HashSet<&str> = sp.pairs.iter().flat_map(|p| [p.p.as_str(), p.n.as_str()])
        .chain(sp.pair_lengths.iter().flat_map(|p| [p.p.as_str(), p.n.as_str()]))
        .chain(sp.length_groups.iter().flat_map(|lg| lg.nets.iter().map(|s| s.as_str())))
        .chain(sp.same_net_no_fill.iter().map(|s| s.as_str())).collect();
    let wmin = m.rules.min_width.max(0.05);
    // a net's tracks (the board's first), and a 1 mm spatial bucket index over its pads and vias (O(1) point test on GND)
    type Via = (f64, f64, f64, usize, usize);
    struct SolidIndex<'a> {
        pads: Vec<&'a model::Pad>,
        vs: Vec<Via>,
        pad_bk: std::collections::HashMap<(i32, i32), Vec<usize>>,
        via_bk: std::collections::HashMap<(i32, i32), Vec<usize>>,
    }
    impl<'a> SolidIndex<'a> {
        fn build(pads: Vec<&'a model::Pad>, vs: Vec<Via>) -> Self {
            let mut pad_bk: std::collections::HashMap<(i32, i32), Vec<usize>> = std::collections::HashMap::new();
            for (pi, p) in pads.iter().enumerate() {
                let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for (_, polys) in &p.polys {
                    for poly in polys {
                        for &[x, y] in poly {
                            x0 = x0.min(x);
                            y0 = y0.min(y);
                            x1 = x1.max(x);
                            y1 = y1.max(y);
                        }
                    }
                }
                if x0 <= x1 {
                    let (bx0, bx1) = ((x0 - 1e-4).floor() as i32, (x1 + 1e-4).floor() as i32);
                    let (by0, by1) = ((y0 - 1e-4).floor() as i32, (y1 + 1e-4).floor() as i32);
                    for bx in bx0..=bx1 {
                        for by in by0..=by1 {
                            pad_bk.entry((bx, by)).or_default().push(pi);
                        }
                    }
                }
            }
            let mut via_bk: std::collections::HashMap<(i32, i32), Vec<usize>> = std::collections::HashMap::new();
            for (vi, v) in vs.iter().enumerate() {
                let (bx0, bx1) = ((v.0 - v.2 - 1e-4).floor() as i32, (v.0 + v.2 + 1e-4).floor() as i32);
                let (by0, by1) = ((v.1 - v.2 - 1e-4).floor() as i32, (v.1 + v.2 + 1e-4).floor() as i32);
                for bx in bx0..=bx1 {
                    for by in by0..=by1 {
                        via_bk.entry((bx, by)).or_default().push(vi);
                    }
                }
            }
            Self { pads, vs, pad_bk, via_bk }
        }
        #[inline]
        fn contains(&self, l: usize, x: f64, y: f64) -> bool {
            let key = (x.floor() as i32, y.floor() as i32);
            if let Some(vis) = self.via_bk.get(&key) {
                for &vi in vis {
                    let v = &self.vs[vi];
                    if v.3 <= l && l <= v.4 {
                        let (dx, dy) = (x - v.0, y - v.1);
                        if dx * dx + dy * dy <= v.2 * v.2 {
                            return true;
                        }
                    }
                }
            }
            if let Some(pis) = self.pad_bk.get(&key) {
                for &pi in pis {
                    if skew::pad_dist(self.pads[pi], l, x, y) <= 0.0 {
                        return true;
                    }
                }
            }
            false
        }
    }
    // Pre-group fixed tracks, pads, and vias by net once in O(M) instead of scanning all board items per net.
    let mut fixed_tr: std::collections::HashMap<&str, Vec<Seg>> = std::collections::HashMap::new();
    for t in &m.tracks {
        fixed_tr.entry(t.0.as_str()).or_default().push((t.1, t.2, t.3, t.4, t.5, t.6));
    }
    let mut fixed_pads: std::collections::HashMap<&str, Vec<&model::Pad>> = std::collections::HashMap::new();
    for p in &m.pads {
        fixed_pads.entry(p.net.as_str()).or_default().push(p);
    }
    let mut fixed_vias: std::collections::HashMap<&str, Vec<Via>> = std::collections::HashMap::new();
    for v in &m.vias {
        fixed_vias.entry(v.0.as_str()).or_default().push((v.1, v.2, v.3 / 2.0, v.5, v.6));
    }
    let copper = |net: &str, e: &Acc| -> (Vec<Seg>, usize, SolidIndex<'_>) {
        let mut tr: Vec<Seg> = fixed_tr.get(net).cloned().unwrap_or_default();
        let nf = tr.len();
        tr.extend(e.segs.iter().copied());
        let mut vs: Vec<Via> = fixed_vias.get(net).cloned().unwrap_or_default();
        vs.extend(e.vias.iter().map(|v| (v.0, v.1, sp.via_d / 2.0, 0, env.ncu - 1)));
        vs.extend(e.tvias.iter().map(|v| { let t = &env.vts[v.2 as usize]; (v.0, v.1, t.d / 2.0, t.top, t.bottom) }));
        let pads = fixed_pads.get(net).cloned().unwrap_or_default();
        (tr, nf, SolidIndex::build(pads, vs))
    };
    // Single pass: compute round-0 gaps in parallel across nets and reuse them directly in fill_from_initial
    // (the fields are built only if at least one net has a gap).
    let names: Vec<String> = per.iter().filter(|(n, e)| !e.segs.is_empty() && !made.contains(n.as_str())).map(|(n, _)| n.clone()).collect();
    use rayon::prelude::*;
    let per_ro: &std::collections::BTreeMap<String, Acc> = per;
    let cand: Vec<(String, SolidIndex<'_>, Vec<slot::LayerInit>)> = names.par_iter().filter_map(|n| {
        let (tr, nf, sol) = copper(n.as_str(), &per_ro[n.as_str()]);
        let init = slot::initial_gaps(&tr, nf, &|l, x, y| sol.contains(l, x, y), same);
        if init.is_empty() { None } else { Some((n.clone(), sol, init)) }
    }).collect();
    let (mut filled, mut tied, mut left) = (Vec::new(), Vec::new(), Vec::new());
    if !cand.is_empty() {
        let built_fields;
        let fields = match pre_fields {
            Some(f) => f,
            None => {
                let it = items_with(env, m, sp, per);
                built_fields = field::build(&g, m, sp, &it, label, dmax);
                &built_fields
            }
        };
        let mut placed: Vec<(Seg, u16)> = Vec::new();
        for (n, sol, init) in cand {
            let lab = label(&n);
            let ok = |f: &Seg| -> bool {
                let Some(ri) = sp.route_layers.iter().position(|&x| x == f.0) else { return false };
                let r_units = env.u(f.5 / 2.0 + clr);
                let k = ((f.3 - f.1).hypot(f.4 - f.2) / 0.01).ceil() as usize + 1;
                (0..=k).all(|t| {
                    let q = t as f64 / k as f64;
                    let (x, y) = (f.1 + (f.3 - f.1) * q, f.2 + (f.4 - f.2) * q);
                    let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                    ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                        && fields.at(&g, ri, ix as usize, iy as usize).foreign(lab).min(fields.keep(ri, g.t(ix as usize, iy as usize))) >= r_units
                        && placed.iter().all(|(p, pl)| *pl == lab || p.0 != f.0 || geom::seg_dist(x, y, p.1, p.2, p.3, p.4) >= f.5 / 2.0 + p.5 / 2.0 + clr)
                })
            };
            // a: the fillers; t: their ties - a filler lies along the middle of its slot, a tie joins an end of it
            // that is on no copper to the track beside it (slot::ties_of), so no filler is an island to KiCad
            let (a, t, l) = slot::fill_from_initial(init, &|l, x, y| sol.contains(l, x, y), same, wmin, &ok);
            for f in &a {
                filled.push(json!({"net": n, "layer": m.layers[f.0], "x": (f.1 + f.3) / 2.0, "y": (f.2 + f.4) / 2.0, "track": [f.1, f.2, f.3, f.4, f.5]}));
            }
            for f in &t {
                tied.push(json!({"net": n, "layer": m.layers[f.0], "track": [f.1, f.2, f.3, f.4, f.5]}));
            }
            for s in &l {
                left.push(json!({"net": n, "layer": m.layers[s.layer], "x": (s.c.0 * 1e3).round() / 1e3, "y": (s.c.1 * 1e3).round() / 1e3,
                                 "long": (s.long() * 1e3).round() / 1e3, "wide": (s.wide() * 1e3).round() / 1e3}));
            }
            placed.extend(a.iter().chain(t.iter()).map(|f| (*f, lab)));
            let e = per.get_mut(&n).unwrap();
            e.segs.extend(a);
            e.segs.extend(t);
        }
    }
    let nets_of = |v: &[serde_json::Value]| -> Vec<String> {
        let mut s: Vec<String> = v.iter().map(|x| x["net"].as_str().unwrap().to_string()).collect();
        s.sort();
        s.dedup();
        s
    };
    log(&format!("same-net spacing {same} mm (same_net_spacing): {} slots between tracks of one net (tools/samenet.py's gaps) filled with its copper {:?}, {} ends of a filler tied to the track beside it; {} nets looked at, {} left alone (pairs, length groups, same_net_no_fill)",
                 filled.len(), nets_of(&filled), tied.len(), names.len(), made.len()));
    for s in &left {
        log(&format!("SAME_NET_LEFT {} {} at ({}, {}): a slot {} x {} mm between its tracks (tools/samenet.py's gap), no track of the net may stand in it with its ends on the net's copper (another net's clearance, or an area closed to tracks), or the fillers' last round left it",
                     s["net"].as_str().unwrap(), s["layer"].as_str().unwrap(), s["x"], s["y"], s["long"], s["wide"]));
    }
    json!({"spacing": same, "filled": filled, "ties": tied, "left": left})
}

/// nets first (pair_lengths), then the groups (length_groups). The end of a run - and, with PCBR_LENGTHS, a pass of its
/// own over a finished solution. Returns the groups' and the pair lengths' reports
pub fn lengths(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, net_len: &dyn Fn(&str, &[Seg], &[(f64, f64)]) -> f64,
           per: &mut std::collections::BTreeMap<String, Acc>, log: &dyn Fn(&str)) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let (g, p, _) = lengths_with_fields(env, m, sp, label, dmax, net_len, per, log);
    (g, p)
}

/// Same as `lengths`, also returning the incrementally-patched `field::Fields` matching `per` after bumps so a
/// subsequent `same_net_fill_with_fields` can reuse it without rebuilding the full-board SDF.
pub fn lengths_with_fields(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, net_len: &dyn Fn(&str, &[Seg], &[(f64, f64)]) -> f64,
           per: &mut std::collections::BTreeMap<String, Acc>, log: &dyn Fn(&str)) -> (Vec<serde_json::Value>, Vec<serde_json::Value>, Option<field::Fields>) {
    let (g, clr) = (env.g, env.clr);
    let mut group_report = Vec::new();
    let mut pairlen_report = Vec::new();
    let mut out_fields: Option<field::Fields> = None;
    if !sp.length_groups.is_empty() || !sp.pair_lengths.is_empty() {
        let it_g = items_with(env, m, sp, per);
        let mut fields_g = field::build(&g, &m, &sp, &it_g, &label, dmax);
        let mut placed: Vec<(Seg, u16)> = Vec::new();
        let mut changed_segs: Vec<Seg> = Vec::new();
        // pair lengths (spec pair_lengths): a pair that has to be longer than other nets by a margin - DDR3's clock has
        // to reach the memory after its strobes - gets bumps for both members together where they run side by side
        // (skew::pair_meander), before the groups take the room
        for pl in &sp.pair_lengths {
            // the rule's measure (PairLength.ps / between / offsets, a length group's keys): in time, pad to pad, each
            // net with what it carries besides its copper (a package trace) - `by` / `aim` in that unit
            let u = if pl.ps { "ps" } else { "mm" };
            let len_of = |per: &std::collections::BTreeMap<String, Acc>, n: &str| -> f64 {
                per.get(n).map_or_else(|| pair_len_measure(env, m, sp, pl, net_len, n, &[], &[], &[]),
                                       |e| pair_len_measure(env, m, sp, pl, net_len, n, &e.segs, &e.vias, &e.tvias))
            };
            let reff = pl.over.iter().map(|n| len_of(&per, n)).fold(0.0, f64::max);
            let (lp0, ln0) = (len_of(&per, &pl.p), len_of(&per, &pl.n));
            let aim = pl.aim.max(pl.by);
            // pad to pad and not joined (0): nothing to compare - no bumps, said in the line below
            let joined = pl.between.is_empty() || (lp0 > 0.0 && ln0 > 0.0 && reff > 0.0);
            // the bumps are copper: what is missing in ps is asked in mm of the layer the pair mostly runs on
            let per_mm = if pl.ps { per.get(&pl.p).map_or(f64::INFINITY, |e| main_layer_ps_mm(sp, &e.segs)) } else { 1.0 };
            let want = if joined { (reff + aim - lp0.min(ln0)) / per_mm } else { 0.0 };
            let mut added = 0.0;
            if want > 1e-4 && per.contains_key(&pl.p) && per.contains_key(&pl.n) {
                let (lab_p, lab_n) = (label(&pl.p), label(&pl.n));
                let nv = |net: &str| -> Vec<(f64, f64, f64)> {
                    per.get(net).map_or(Vec::new(), |e| e.vias.iter().map(|v| (v.0, v.1, env.via_hw))
                        .chain(e.tvias.iter().map(|v| (v.0, v.1, env.vts[v.2 as usize].hw))).collect())
                };
                let (segs_p, segs_n) = (per[&pl.p].segs.clone(), per[&pl.n].segs.clone());
                let (new_p, new_n, got) = lengthen_pair(env, m, sp, label, dmax, &it_g, &pl.p, &pl.n, &segs_p, &segs_n, &nv(&pl.p), &nv(&pl.n), want, 3.0, &placed, &mut |_, _, _| true);
                if got > 0.0 {
                    for q in new_p.iter().filter(|q| !segs_p.contains(q)) {
                        placed.push((*q, lab_p));
                    }
                    for q in new_n.iter().filter(|q| !segs_n.contains(q)) {
                        placed.push((*q, lab_n));
                    }
                    changed_segs.extend_from_slice(&segs_p);
                    changed_segs.extend_from_slice(&segs_n);
                    changed_segs.extend_from_slice(&new_p);
                    changed_segs.extend_from_slice(&new_n);
                    per.get_mut(&pl.p).unwrap().segs = new_p;
                    per.get_mut(&pl.n).unwrap().segs = new_n;
                    added = got;
                }
            }
            let (lp1, ln1) = (len_of(&per, &pl.p), len_of(&per, &pl.n));
            let longer = lp1.min(ln1) - reff;
            log(&format!("pair length {}: P {:.3} {u}, N {:.3} {u}, the longest of {:?} {:.3} {u}: {:.3} {u} longer (at least {}, aim {}), {:.3} mm of pair bumps added{}{}{}",
                         pl.name, lp1, ln1, pl.over, reff, longer, pl.by, aim, added,
                         if !joined { "  NOT JOINED pad to pad" } else if longer < pl.by - 1e-6 { "  SHORT" } else { "" },
                         if pl.between.is_empty() { String::new() } else { format!("; pad to pad {:?} -> {:?}", pl.between[0], pl.between[1]) },
                         if pl.offsets.is_empty() { String::new() } else { format!("; each net with its offset ({} nets: pair_lengths offsets)", pl.offsets.len()) }));
            // len_p / len_n / ref / longer in the rule's unit, the offsets in them; added: mm of copper each member gained
            pairlen_report.push(json!({"name": pl.name, "len_p": lp1, "len_n": ln1, "ref": reff, "longer": longer, "by": pl.by, "aim": aim, "added": added,
                                       "unit": u, "between": pl.between, "offsets": pl.offsets}));
        }
        for lg in &sp.length_groups {
            // a group in time (LengthGroup.ps): the nets' delays, max_delta and reserve in ps
            let u = if lg.ps { "ps" } else { "mm" };
            let measure = |n: &str, segs: &[Seg], vias: &[(f64, f64)]| -> f64 { if lg.ps { net_delay_of(m, sp, n, segs, vias) } else { net_len(n, segs, vias) } };
            assert!(lg.between.is_empty() || lg.between.len() == 2, "length group {}: between takes two lists of part references", lg.name);
            // pad to pad (LengthGroup.between): the net's way from its pad on a part of the first list to its pad on a part
            // of the second - (its length or delay, the tracks on it as indices into fixed + new, how many are fixed);
            // None: the two are not joined, or the net has no pad on one side
            let way = |per: &std::collections::BTreeMap<String, Acc>, n: &str| -> Option<(f64, Vec<usize>, usize)> {
                match per.get(n) {
                    Some(e) => pad_way(env, m, sp, n, &e.segs, &e.vias, &e.tvias, &lg.between, lg.ps),
                    None => pad_way(env, m, sp, n, &[], &[], &[], &lg.between, lg.ps),
                }
            };
            let len_now = |per: &std::collections::BTreeMap<String, Acc>, n: &str| -> f64 {
                if !lg.between.is_empty() {
                    return way(per, n).map_or(0.0, |w| w.0);
                }
                per.get(n).map_or_else(|| measure(n, &[], &[]), |e| {
                    let vs: Vec<(f64, f64)> = e.vias.iter().copied().chain(e.tvias.iter().map(|v| (v.0, v.1))).collect();
                    measure(n, &e.segs, &vs)
                })
            };
            // what a net carries besides its copper (LengthGroup.offsets: a package trace) counts wherever the group
            // compares its members; a member that is not joined (0) stays 0
            let with_off = |n: &str, v: f64| -> f64 { if v > 0.0 { v + lg.offsets.get(n).copied().unwrap_or(0.0) } else { v } };
            let lens: Vec<(String, f64)> = lg.nets.iter().map(|n| (n.clone(), with_off(n, len_now(&per, n)))).collect();
            let longest = lens.iter().map(|x| x.1).fold(0.0, f64::max);
            let mut added = 0.0;
            assert!(lg.reserve >= 0.0 && lg.reserve < lg.max_delta, "length group {}: reserve {} has to be under max_delta {}", lg.name, lg.reserve, lg.max_delta);
            // how far under the longest a net may stay without bumps, and where the bumps take a shorter one
            let keep = if lg.reserve > 0.0 { lg.max_delta - lg.reserve } else { lg.max_delta / 2.0 };
            for (n, l0) in &lens {
                if longest - l0 <= if lg.reserve > 0.0 { keep } else { lg.max_delta } {
                    continue;
                }
                // a pair's member is the group's reference at most: it is never bent alone (pair_lengths bends pairs)
                if sp.pairs.iter().any(|p| &p.p == n || &p.n == n) {
                    continue;
                }
                let Some(e) = per.get(n) else { continue };
                let segs = e.segs.clone();
                if segs.is_empty() {
                    continue;
                }
                let lab = label(n);
                let w = segs.iter().map(|q| q.5).fold(0.0, f64::max);
                let r_units = env.u(w / 2.0 + clr);
                let ok = |l: usize, pts: &[(f64, f64)]| -> bool {
                    let Some(ri) = sp.route_layers.iter().position(|&x| x == l) else { return false };
                    pts.windows(2).all(|wv| {
                        let n_ = (((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1)) / 0.01).ceil() as usize + 1;
                        (0..=n_).all(|t| {
                            let f_ = t as f64 / n_ as f64;
                            let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f_, wv[0].1 + (wv[1].1 - wv[0].1) * f_);
                            let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                            // (keep: an area closed to tracks - a meander was let into it, the search never was)
                            ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                                && fields_g.at(&g, ri, ix as usize, iy as usize).foreign(lab).min(fields_g.keep(ri, g.t(ix as usize, iy as usize))) >= r_units
                                && placed.iter().all(|(q, ql)| *ql == lab || q.0 != l
                                    || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w / 2.0 + q.5 / 2.0 + clr)
                        })
                    })
                };
                let want = longest - keep - l0;
                // in time a bump counts by its layer's speed
                let wt = |l: usize| -> f64 { if lg.ps { sp.delay.as_ref().unwrap().layer_ps_mm[l] } else { 1.0 } };
                // pad to pad: only the new tracks on the way are bent - a bump on a branch adds nothing to it
                let (bend, rest): (Vec<Seg>, Vec<Seg>) = if lg.between.is_empty() { (segs.clone(), Vec::new()) } else {
                    let Some((_, used, nf)) = way(&per, n) else { continue };
                    let on: Vec<bool> = (0..segs.len()).map(|i| used.contains(&(i + nf))).collect();
                    (segs.iter().zip(&on).filter(|x| *x.1).map(|x| *x.0).collect(), segs.iter().zip(&on).filter(|x| !*x.1).map(|x| *x.0).collect())
                };
                // the net's copper that is not bent: its branches off the way and its fixed tracks (same-net spacing)
                let own: Vec<Seg> = rest.iter().copied().chain(m.tracks.iter().filter(|t| &t.0 == n).map(|t| (t.1, t.2, t.3, t.4, t.5, t.6))).collect();
                let (newc, got) = skew::meander_w(&bend, want, 1.5, w, sp.same_net_spacing, &own, &wt, &ok);
                if got > 0.0 {
                    for q in newc.iter().filter(|q| !segs.contains(q)) {
                        placed.push((*q, lab));
                    }
                    changed_segs.extend_from_slice(&bend);
                    changed_segs.extend_from_slice(&newc);
                    per.get_mut(n).unwrap().segs = rest.into_iter().chain(newc).collect();
                    added += got;
                }
            }
            let after: Vec<f64> = lg.nets.iter().map(|n| len_now(&per, n)).collect();
            // each net's measure after the bumps, for the solution's report (what a check compares its own figures with)
            let each: serde_json::Map<String, serde_json::Value> = lg.nets.iter().zip(&after).map(|(n, v)| (n.clone(), json!((v * 1000.0).round() / 1000.0))).collect();
            // min / max / spread are of the measures with their offsets (what the tolerance is about); `each` is the copper's
            let total: Vec<f64> = lg.nets.iter().zip(&after).map(|(n, v)| with_off(n, *v)).collect();
            let (mn, mx) = (total.iter().cloned().fold(f64::INFINITY, f64::min), total.iter().cloned().fold(0.0, f64::max));
            // what is measured is a net's whole track length. For a net with more than two pads that is not the way from
            // one pad to another: a branch counts (board G: four sync lines "0.56 mm apart" whose driver -> receiver
            // paths differed by 15 mm, each with a branch to a resistor). Such nets are named
            let branched: Vec<&String> = lg.nets.iter().filter(|_| lg.between.is_empty()).filter(|n| {
                let mut pads: Vec<(&str, &str)> = m.pads.iter().filter(|p| &p.net == *n).map(|p| (p.refdes.as_str(), p.num.as_str())).collect();
                pads.sort();
                pads.dedup();
                pads.len() > 2
            }).collect();
            let offs: Vec<f64> = lg.nets.iter().filter_map(|n| lg.offsets.get(n).copied()).collect();
            let off_note = if offs.is_empty() { String::new() } else {
                format!("; each net with its offset ({} nets, {:.3}..{:.3} {u}: length_groups offsets)", offs.len(),
                        offs.iter().cloned().fold(f64::INFINITY, f64::min), offs.iter().cloned().fold(f64::NEG_INFINITY, f64::max))
            };
            log(&format!("length group {}: {} nets {:.3}..{:.3} {u}, spread {:.3} {u} (max {}), {:.3} {u} of bumps added{}{}{off_note}", lg.name, after.len(),
                         mn, mx, mx - mn, lg.max_delta, added, if mx - mn > lg.max_delta { "  OVER" } else { "" },
                         if !lg.between.is_empty() {
                             let open: Vec<&String> = lg.nets.iter().zip(&after).filter(|x| *x.1 <= 0.0).map(|x| x.0).collect();
                             format!("; pad to pad {:?} -> {:?}{}", lg.between[0], lg.between[1],
                                     if open.is_empty() { String::new() } else { format!(", NOT JOINED between them: {open:?}") })
                         } else if branched.is_empty() { String::new() } else {
                             format!("; WHOLE NETS, not pad to pad: {} of them have more than two pads {:?} - their branches count", branched.len(), branched)
                         }));
            group_report.push(json!({"group": lg.name, "nets": after.len(), "min": mn, "max": mx, "spread": mx - mn, "max_delta": lg.max_delta,
                                     "unit": u, "branched": branched, "each": each, "between": lg.between, "offsets": lg.offsets}));
        }
        if !changed_segs.is_empty() {
            let it_after = items_with(env, m, sp, per);
            let mut per_ri: std::collections::HashMap<usize, (usize, usize, usize, usize)> = std::collections::HashMap::new();
            for s_ in &changed_segs {
                if let Some(ri) = sp.route_layers.iter().position(|&x| x == s_.0) {
                    let pad = s_.5 / 2.0 + dmax;
                    let (ix0, ix1) = g.span_x(s_.1, s_.3, pad);
                    let (iy0, iy1) = g.span_y(s_.2, s_.4, pad);
                    per_ri.entry(ri)
                        .and_modify(|b| {
                            b.0 = b.0.min(ix0);
                            b.1 = b.1.min(iy0);
                            b.2 = b.2.max(ix1);
                            b.3 = b.3.max(iy1);
                        })
                        .or_insert((ix0, iy0, ix1, iy1));
                }
            }
            let patch_cells: usize = per_ri.values().map(|b| (b.2 - b.0 + 1) * (b.3 - b.1 + 1)).sum();
            let full_cells = g.w * g.h * sp.route_layers.len().max(1);
            if patch_cells * 6 <= full_cells {
                for (ri, bb) in per_ri {
                    fields_g.patch_layer_bbox(&g, m, sp, &it_after, label, dmax, ri, bb);
                }
            } else {
                fields_g = field::build(&g, m, sp, &it_after, label, dmax);
            }
        }
        out_fields = Some(fields_g);
    }
    (group_report, pairlen_report, out_fields)
}

/// how much more room than a short net lacks to its group's tolerance is cleared beside its runs (a bump that does not
/// fit somewhere on the way; the bumps then take what they find, up to where the first pass aimed)
const ROOM_SPARE: f64 = 1.5;
/// how often room is made anew without the nets that found no way round the bumps
const ROOM_TRIES: usize = 3;

/// Room for a length group's bumps, after `lengths`. A net of a group that is still too short had no room: bumps are
/// laid on the copper as routed, and a short net's only long run can stand in the middle of a bus (board G n27t40:
/// R4_CLK40 lacked 159 ps and got 6 - its one run of 11.3 mm on the bottom layer had a track 0.23 mm off on either side,
/// its other runs were under 2 mm; free board began behind the bus). Here the ordinary nets beside such a run give way:
/// the tracks of theirs inside the room of the bumps are taken up (the side of a run that is enough alone and holds the
/// least copper; the room is ROOM_SPARE times what the net lacks to its tolerance), the short net's lengths are made
/// again from its copper without the first pass's bumps, and the nets cut that way are routed again round the bumps -
/// from what is left of their copper, so an escape under a ball part stays, and so do their vias. Taken up are only
/// routed nets without a role of their own: no pair member, plane, early net, net of a length rule or reference rule,
/// none with via groups, typed vias, a priced via or a zone. A try is all or nothing: if one of them finds no way round,
/// or the groups come out no better, every net's copper is put back as it was and the log says why; the next try (of
/// ROOM_TRIES) makes the room without the nets that found no way. Returns the groups' and the pair lengths' reports
/// after it and what was done (the solution's `length_room`); None: nothing changed. PCBR_LENGTH_ROOM=0: off
#[allow(clippy::too_many_arguments)]
pub fn length_room(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, net_len: &dyn Fn(&str, &[Seg], &[(f64, f64)]) -> f64,
               pre: &std::collections::BTreeMap<String, Acc>, per: &mut std::collections::BTreeMap<String, Acc>, groups: &[serde_json::Value], pairlens: &[serde_json::Value],
               drop_tracks: &mut Vec<serde_json::Value>, drop_vias: &mut Vec<serde_json::Value>, pr: &model::Params, t0: Instant,
               extra_kept: &[(usize, u16, Vec<u32>, f64)], log: &dyn Fn(&str))
               -> Option<(Vec<serde_json::Value>, Vec<serde_json::Value>, serde_json::Value)> {
    if std::env::var("PCBR_LENGTH_ROOM").is_ok_and(|v| v == "0") {
        return None;
    }
    // a net that found no way round the bumps stays where it is in the next try: the room is then made without it
    let mut stay: std::collections::HashSet<String> = Default::default();
    for _ in 0..ROOM_TRIES {
        match length_room_try(env, m, sp, label, dmax, net_len, pre, per, groups, pairlens, drop_tracks, drop_vias, pr, t0, extra_kept, log, &stay) {
            Ok(r) => return r,
            Err(lost) => stay.extend(lost),
        }
    }
    log(&format!("length room: given up after {ROOM_TRIES} tries, every net's copper as it was"));
    None
}

/// one try of length_room; Err: the nets that found no way round the bumps (all copper is as it was again)
#[allow(clippy::too_many_arguments)]
pub fn length_room_try(env: &Env, m: &Model, sp: &Spec, label: &(dyn Fn(&str) -> u16 + Sync), dmax: f64, net_len: &dyn Fn(&str, &[Seg], &[(f64, f64)]) -> f64,
               pre: &std::collections::BTreeMap<String, Acc>, per: &mut std::collections::BTreeMap<String, Acc>, groups: &[serde_json::Value], pairlens: &[serde_json::Value],
               drop_tracks: &mut Vec<serde_json::Value>, drop_vias: &mut Vec<serde_json::Value>, pr: &model::Params, t0: Instant,
               extra_kept: &[(usize, u16, Vec<u32>, f64)], log: &dyn Fn(&str),
               stay: &std::collections::HashSet<String>)
               -> Result<Option<(Vec<serde_json::Value>, Vec<serde_json::Value>, serde_json::Value)>, Vec<String>> {
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    let (g, ncu, clr) = (env.g, env.ncu, env.clr);
    let nl = sp.route_layers.len();
    // what the groups are over their tolerance by, summed: the pass has to make that smaller
    let over = |gs: &[serde_json::Value]| -> f64 {
        gs.iter().map(|gr| (gr["spread"].as_f64().unwrap_or(0.0) - gr["max_delta"].as_f64().unwrap_or(0.0)).max(0.0)).sum()
    };
    // the nets still under their group's tolerance: (net, what it lacks to it, in ps)
    let mut short: Vec<(String, f64, bool)> = Vec::new();
    for gr in groups {
        let (Some(mx), Some(md), Some(each)) = (gr["max"].as_f64(), gr["max_delta"].as_f64(), gr["each"].as_object()) else { continue };
        let Some(lg) = sp.length_groups.iter().find(|q| gr["group"].as_str() == Some(q.name.as_str())) else { continue };
        for (n, v) in each {
            // `each` is the copper's measure; the group's max is with the offsets (LengthGroup.offsets)
            let v = v.as_f64().unwrap_or(0.0);
            let v = if v > 0.0 { v + lg.offsets.get(n).copied().unwrap_or(0.0) } else { v };
            if v > 0.0 && mx - v > md + 1e-6 && !sp.pairs.iter().any(|p| &p.p == n || &p.n == n) && per.get(n).is_some_and(|e| !e.segs.is_empty())
                && !short.iter().any(|s_| &s_.0 == n) {
                short.push((n.clone(), mx - md - v, lg.ps));
            }
        }
    }
    if short.is_empty() || (short.iter().any(|s_| s_.2) && sp.delay.is_none()) {
        return Ok(None);
    }
    let mut role: HashSet<&str> = HashSet::new();
    for p in &sp.pairs {
        role.insert(p.p.as_str());
        role.insert(p.n.as_str());
    }
    role.extend(sp.planes.iter().chain(&sp.early).chain(&sp.ref_nets).map(String::as_str));
    for lg in &sp.length_groups {
        role.extend(lg.nets.iter().map(String::as_str));
    }
    for pl in &sp.pair_lengths {
        role.insert(pl.p.as_str());
        role.insert(pl.n.as_str());
        role.extend(pl.over.iter().map(String::as_str));
    }
    let spec_of = |n: &str| sp.nets.iter().find(|ns| ns.name == n);
    let rippable = |n: &str, e: &Acc| -> bool {
        e.routed && e.tvias.is_empty() && !role.contains(n) && !stay.contains(n) && !m.zones.iter().any(|z| z.keepout.is_none() && z.net == n)
            && spec_of(n).is_some_and(|ns| ns.via_n <= 1 && ns.via_cost_mult == 1.0)
    };
    // the board without the new tracks of the nets that may give way: what stands in a bump's way there stays (their
    // vias too - a track finds its way round a bump, a via needs a site)
    let fields_h = {
        let mut hard = per.clone();
        for (n, e) in hard.iter_mut() {
            if rippable(n, e) {
                e.segs.clear();
            }
        }
        field::build(&g, m, sp, &items_with(env, m, sp, &hard), label, dmax)
    };
    // per net the tracks and vias (indices into its new copper) to take up
    let mut cuts: BTreeMap<String, (BTreeSet<usize>, BTreeSet<usize>)> = BTreeMap::new();
    let mut made: Vec<serde_json::Value> = Vec::new();
    for (n, lack, ps) in &short {
        // its copper as it was before the first pass's bumps (`pre`): what bumps it got cut its runs into pieces, and
        // they are laid anew once there is room
        let Some(e) = pre.get(n) else { continue };
        let lab = label(n);
        let w = e.segs.iter().map(|q| q.5).fold(0.0, f64::max);
        let r_units = env.u(w / 2.0 + clr);
        // a bump's foot and the gap to the next (skew::meander_w)
        let spc = (4.0 * w).max(0.3).max(if sp.same_net_spacing > 0.0 { sp.same_net_spacing + w + 0.002 } else { 0.0 });
        let wt = |l: usize| -> f64 { if *ps { sp.delay.as_ref().map_or(1.0, |d| d.layer_ps_mm[l]) } else { 1.0 } };
        let free = |ri: usize, x: f64, y: f64| -> bool {
            let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
            ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                && fields_h.at(&g, ri, ix as usize, iy as usize).foreign(lab).min(fields_h.keep(ri, g.t(ix as usize, iy as usize))) >= r_units
        };
        // a run's side as room for bumps: (layer, start, direction, length, side, bump height, the length it can add)
        type Cand = (usize, (f64, f64), (f64, f64), f64, f64, f64, f64);
        let mut cands: Vec<Cand> = Vec::new();
        for q in skew::merge_collinear(&e.segs) {
            let len = (q.3 - q.1).hypot(q.4 - q.2);
            let Some(ri) = sp.route_layers.iter().position(|&x| x == q.0) else { continue };
            if len < 3.0 * spc {
                continue;
            }
            let d = ((q.3 - q.1) / len, (q.4 - q.2) / len);
            for side in [1.0, -1.0] {
                let nrm = (-d.1 * side, d.0 * side);
                for h in [1.5, 1.0, 0.6] {
                    let steps = ((len - 2.0 * spc) / 0.1).floor() as usize;
                    let good = (0..=steps).filter(|&i| {
                        let t = spc + i as f64 * 0.1;
                        (2..=(h / 0.05_f64).round() as usize).all(|k| {
                            let o = k as f64 * 0.05;
                            free(ri, q.1 + d.0 * t + nrm.0 * o, q.2 + d.1 * t + nrm.1 * o)
                        })
                    }).count();
                    let gain = (good as f64 * 0.1 / (2.0 * spc)).floor() * (2.0 * h - 0.2);
                    if gain > 0.0 {
                        cands.push((q.0, (q.1, q.2), d, len, side, h, gain));
                    }
                }
            }
        }
        // inside a candidate's room, widened by e_: along its run and from the run out to the bumps' tops on its side
        let inside = |c: &Cand, x: f64, y: f64, e_: f64| -> bool {
            let (dx, dy) = (x - c.1 .0, y - c.1 .1);
            let (t, o) = (dx * c.2 .0 + dy * c.2 .1, (dy * c.2 .0 - dx * c.2 .1) * c.4);
            t >= -e_ && t <= c.3 + e_ && o >= 0.0 && o <= c.5 + e_
        };
        // the new copper of nets that may give way inside it: (net, a via?, index, mm of copper)
        let hits = |c: &Cand| -> Vec<(String, bool, usize, f64)> {
            let mut out = Vec::new();
            for (bn, be) in per.iter() {
                if !rippable(bn, be) {
                    continue;
                }
                for (i, s_) in be.segs.iter().enumerate() {
                    if s_.0 != c.0 {
                        continue;
                    }
                    let sl = (s_.3 - s_.1).hypot(s_.4 - s_.2);
                    let k = ((sl / 0.05).ceil() as usize).max(1);
                    let e_ = w / 2.0 + clr + s_.5 / 2.0;
                    if (0..=k).any(|j| {
                        let f = j as f64 / k as f64;
                        inside(c, s_.1 + (s_.3 - s_.1) * f, s_.2 + (s_.4 - s_.2) * f, e_)
                    }) {
                        out.push((bn.clone(), false, i, sl));
                    }
                }
            }
            out
        };
        // only room that is taken counts: a side free as it stands had its bumps in the first pass
        let scored: Vec<(usize, f64, Vec<(String, bool, usize, f64)>)> = cands.iter().enumerate().map(|(i, c)| { let hs = hits(c); (i, hs.iter().map(|x| x.3).sum::<f64>(), hs) })
            .filter(|x| !x.2.is_empty()).collect();
        let mut left = lack * ROOM_SPARE;
        let mut used: HashSet<(usize, i64, i64, bool)> = HashSet::new();
        let mut beside: BTreeSet<String> = BTreeSet::new();
        let mut rooms: Vec<serde_json::Value> = Vec::new();
        for _ in 0..3 {
            if left <= 1e-6 {
                break;
            }
            let key = |c: &Cand| (c.0, (c.1 .0 * 1000.0).round() as i64, (c.1 .1 * 1000.0).round() as i64, c.4 > 0.0);
            let worth = |x: &(usize, f64, Vec<(String, bool, usize, f64)>)| cands[x.0].6 * wt(cands[x.0].0);
            let open: Vec<&(usize, f64, Vec<(String, bool, usize, f64)>)> = scored.iter().filter(|x| !used.contains(&key(&cands[x.0]))).collect();
            // the room that is enough alone and takes up the least copper; without one, the most length per copper taken up
            let best = open.iter().filter(|x| worth(x) >= left).min_by(|x, y| x.1.partial_cmp(&y.1).unwrap_or(std::cmp::Ordering::Equal))
                .or_else(|| open.iter().max_by(|x, y| (worth(x) / (1.0 + x.1)).partial_cmp(&(worth(y) / (1.0 + y.1))).unwrap_or(std::cmp::Ordering::Equal)));
            let Some(best) = best else { break };
            let c = &cands[best.0];
            used.insert(key(c));
            left -= c.6 * wt(c.0);
            for (bn, via, i, _) in &best.2 {
                let cut = cuts.entry(bn.clone()).or_default();
                if *via { cut.1.insert(*i); } else { cut.0.insert(*i); }
                beside.insert(bn.clone());
            }
            rooms.push(json!({"layer": c.0, "from": [c.1 .0, c.1 .1], "to": [c.1 .0 + c.2 .0 * c.3, c.1 .1 + c.2 .1 * c.3], "height": c.5}));
        }
        let u = if *ps { "ps" } else { "mm" };
        if beside.is_empty() {
            log(&format!("length room: {n} lacks {lack:.3} {u} - no ordinary net's track stands in the way of bumps beside its runs (what does has a role of its own, or is a via, a pad or fixed copper)"));
        } else {
            log(&format!("length room: {n} lacks {lack:.3} {u} - room for bumps beside {} of its runs, the tracks of {beside:?} there give way {rooms:?}", rooms.len()));
            made.push(json!({"net": n, "lacked": (lack * 1000.0).round() / 1000.0, "unit": u, "beside": beside, "rooms": rooms}));
        }
    }
    let names: Vec<&String> = short.iter().map(|s_| &s_.0).collect();
    if cuts.is_empty() {
        return Ok(None);
    }
    let (per0, dt0, dv0) = (per.clone(), drop_tracks.clone(), drop_vias.clone());
    let before: BTreeMap<String, usize> = {
        let it0 = items_with(env, m, sp, per);
        cuts.keys().map(|n| (n.clone(), field::islands(&g, &it0, n, &sp.route_layers).len())).collect()
    };
    for (n, (ss, vs)) in &cuts {
        let Some(e) = per.get_mut(n) else { continue };
        e.segs = e.segs.iter().enumerate().filter(|(i, _)| !ss.contains(i)).map(|(_, s_)| *s_).collect();
        e.vias = e.vias.iter().enumerate().filter(|(i, _)| !vs.contains(i)).map(|(_, v)| *v).collect();
    }
    // the short nets that get room start again from their copper without the first pass's bumps
    for r in &made {
        if let Some((e, e0)) = r["net"].as_str().and_then(|n| per.get_mut(n).zip(pre.get(n))) {
            e.segs = e0.segs.clone();
        }
    }
    let log2 = |s: &str| log(&format!("length room: {s}"));
    let (g2, mut p2) = lengths(env, m, sp, label, dmax, net_len, per, &log2);
    // a pair bent in the first pass keeps what it was given there
    for r in p2.iter_mut() {
        if let Some(a0) = pairlens.iter().find(|q| q["name"] == r["name"]).and_then(|q| q["added"].as_f64()) {
            r["added"] = json!(a0 + r["added"].as_f64().unwrap_or(0.0));
        }
    }
    let cell_of = |x: f64, y: f64| -> Option<u32> {
        let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
        (ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h).then(|| (iy as usize * g.w + ix as usize) as u32)
    };
    let ri_of = |l: usize| sp.route_layers.iter().position(|&x| x == l);
    // a piece of a cut net's new copper that hangs on no pad and no fixed copper of the net any more is taken up too
    {
        let it = items_with(env, m, sp, per);
        for n in cuts.keys() {
            let isl = field::islands(&g, &it, n, &sp.route_layers);
            let mut anchors: HashSet<(u8, u32)> = HashSet::new();
            for (x, y) in m.pads.iter().filter(|p| &p.net == n).map(|p| (p.pos[0], p.pos[1])).chain(m.vias.iter().filter(|v| &v.0 == n).map(|v| (v.1, v.2)))
                .chain(m.tracks.iter().filter(|t| &t.0 == n).flat_map(|t| [(t.2, t.3), (t.4, t.5)])) {
                if let Some(c) = cell_of(x, y) {
                    anchors.extend((0..nl).map(|r| (r as u8, c)));
                }
            }
            let floating: Vec<HashSet<(u8, u32)>> = isl.iter().filter(|i| !i.iter().any(|c| anchors.contains(c))).map(|i| i.iter().copied().collect()).collect();
            if floating.is_empty() {
                continue;
            }
            let in_f = |l: usize, x: f64, y: f64| -> bool { ri_of(l).zip(cell_of(x, y)).is_some_and(|(r, c)| floating.iter().any(|f| f.contains(&(r as u8, c)))) };
            if let Some(e) = per.get_mut(n) {
                e.segs.retain(|s_| !in_f(s_.0, (s_.1 + s_.3) / 2.0, (s_.2 + s_.4) / 2.0));
                e.vias.retain(|v| !(0..ncu).any(|l| in_f(l, v.0, v.1)));
            }
        }
    }
    // the cut nets are routed again, from what is left of their copper, on the board with the bumps
    let mut lost: Vec<String> = Vec::new();
    let again;
    {
        let it = items_with(env, m, sp, per);
        let all_mask = (1u32 << nl) - 1;
        let mut rn: Vec<NetR> = Vec::new();
        for n in cuts.keys() {
            let isl = field::islands(&g, &it, n, &sp.route_layers);
            if isl.len() < 2 {
                continue;
            }
            let Some(ns) = spec_of(n).filter(|_| isl.iter().all(|i| !i.is_empty())) else {
                lost.push(n.clone());
                continue;
            };
            let lmask = if ns.layers.is_empty() { all_mask } else { sp.route_layers.iter().enumerate().filter(|(_, l)| ns.layers.contains(l)).fold(0, |a, (k, _)| a | 1 << k) };
            rn.push(make_net(env, n, label(n), ns.width, if ns.neck > 0.0 && ns.neck < ns.width { ns.neck } else { ns.width }, lmask, isl, ns.priority,
                             ns.length_cost, None, env.margin));
        }
        again = rn.len();
        if !rn.is_empty() && lost.is_empty() {
            let fields_r = field::build_kept(&g, m, sp, &it, label, dmax, extra_kept);
            let mut pr_r = pr.clone();
            pr_r.max_iters = pr.max_iters.min(30);
            pr_r.trials = 0;
            pr_r.rrr_s = pr.rrr_s.min(120.0);
            pr_r.rrr_short = true;
            run_phase(env, &fields_r, &mut rn, sp, &pr_r, 0, t0, log);
            for n in &rn {
                match (&n.route, n.conflicts, per.get_mut(&n.name)) {
                    (Some(r), 0, Some(e)) => route_segs(env, n, r, &mut e.segs, &mut e.vias, &mut e.tvias),
                    _ => lost.push(n.name.clone()),
                }
            }
        }
    }
    if lost.is_empty() {
        // their ends that now touch nothing go, as after the run (and what the first pruning said of their fixed copper is said again)
        for n in cuts.keys() {
            drop_tracks.retain(|d| d[0].as_str() != Some(n.as_str()));
            drop_vias.retain(|d| d[0].as_str() != Some(n.as_str()));
            prune_net(env, m, sp, n, vec![Vec::new(); ncu], per, drop_tracks, drop_vias);
        }
        let it = items_with(env, m, sp, per);
        for n in cuts.keys() {
            if field::islands(&g, &it, n, &sp.route_layers).len() > before.get(n).copied().unwrap_or(1) {
                lost.push(n.clone());
            }
        }
    }
    let (o0, o1) = (over(groups), over(&g2));
    if !lost.is_empty() || o1 >= o0 - 1e-6 {
        *per = per0;
        *drop_tracks = dt0;
        *drop_vias = dv0;
        log(&format!("length room: taken back, every net's copper as it was - {}", if !lost.is_empty() {
            format!("{lost:?} found no way round the bumps beside {names:?}")
        } else {
            format!("the groups came out no better (over their tolerance by {o0:.3} before, {o1:.3} after)")
        }));
        return if lost.is_empty() { Ok(None) } else { Err(lost) };
    }
    let cut_names: Vec<&String> = cuts.keys().collect();
    log(&format!("length room: {} nets gave way beside the runs of {names:?} ({again} of them routed again round the bumps) {cut_names:?}; the groups over their tolerance by {o0:.3} before, {o1:.3} after",
                 cuts.len()));
    Ok(Some((g2, p2, json!({"nets": made, "gave_way": cut_names, "over_before": o0, "over_after": o1}))))
}
