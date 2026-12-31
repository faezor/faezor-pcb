//! Route-to-copper geometry emission, via-group expansion, `items_with`, and per-net pruning.

use crate::env::{Acc, Env, Seg};
use crate::field::{self, Items, Shape};
use crate::model::{Model, Spec};
use crate::prune;
use crate::route::{self, NetR, Route};
use serde_json::json;

/// routed copper of a net as fixed items (phase 2): (copper layer, shape) per segment, via disks on every layer
/// a path's straight runs with their widths: (layer, from, to, width mm). A run is drawn at the net's width or at its
/// neck (route::runs); where the end of the run widened it (Route.wide) a run ends where the width changes too
pub fn runs_w(n: &NetR, r: &Route, pi: usize) -> Vec<(u8, (i32, i32), (i32, i32), f64)> {
    let p = &r.paths[pi];
    let Some(wd) = r.wide.get(pi).filter(|w| w.len() == p.len()) else {
        return route::runs(p).0.into_iter().map(|(l, a, b, nar)| (l, a, b, if nar { n.wn } else { n.w })).collect();
    };
    let wof = |i: usize| -> f64 { if wd[i] > 0 { wd[i] as f64 / 1000.0 } else if p[i].narrow { n.wn } else { n.w } };
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < p.len() {
        let (a, b) = (p[i], p[i + 1]);
        if a.l != b.l {
            i += 1;
            continue;
        }
        let dir = (b.x - a.x, b.y - a.y);
        let w = wof(i).min(wof(i + 1));
        let mut j = i + 1;
        while j + 1 < p.len() {
            let c = p[j + 1];
            if c.l != a.l || (c.x - p[j].x, c.y - p[j].y) != dir || wof(j).min(wof(j + 1)) != w {
                break;
            }
            j += 1;
        }
        out.push((a.l, (a.x, a.y), (p[j].x, p[j].y), w));
        i = j;
    }
    out
}

pub fn route_items(env: &Env, it: &mut Items, n: &NetR, r: &Route) {
    let g = env.g;
    let grp = has_vgroup(env, n);
    let ncu = it.by_layer.len();
    let vts = env.vts.as_slice();
    for (pi, p) in r.paths.iter().enumerate() {
        let (_, vs) = route::runs(p);
        for (l, a, b, w) in runs_w(n, r, pi) {
            let (ax, ay) = g.mm(a.0, a.1);
            let (bx, by) = g.mm(b.0, b.1);
            it.by_layer[env.route_layers[l as usize]].push((Shape::Seg { a: [ax, ay], b: [bx, by], hw: w / 2.0 }, n.name.clone()));
        }
        if p.len() == 1 {
            let (ax, ay) = g.mm(p[0].x, p[0].y);
            let hw = if p[0].narrow { n.wn } else { n.w } / 2.0;
            it.by_layer[env.route_layers[p[0].l as usize]].push((Shape::Seg { a: [ax, ay], b: [ax, ay], hw }, n.name.clone()));
        }
        let _ = vs;
        if grp && !r.single.get(pi).copied().unwrap_or(false) {
            continue; // a via group's vias and joining tracks: below, once per point
        }
        for (x, y, lo, hi) in route::path_vias(p) {
            let (vx, vy) = g.mm(x, y);
            let t = route::via_type_of(vts, n.vpair > 0.0, lo, hi);
            // the via's own drill (a through via was counted with a 0.2 mm drill whatever the spec's via_drill said)
            let (top, bottom, hw, drill) = if t == 0 { (0, ncu - 1, env.via_d / 2.0, vts[0].drill) } else { (vts[t].top, vts[t].bottom, vts[t].d / 2.0, vts[t].drill) };
            for l in top..=bottom {
                it.by_layer[l].push((Shape::Disk { c: [vx, vy], r: hw }, n.name.clone()));
            }
            it.holes.push(([vx, vy], drill / 2.0, n.name.clone()));
        }
    }
    if grp {
        for (vs, arms) in via_points(env, n, r) {
            for (vx, vy) in vs {
                for l in 0..ncu {
                    it.by_layer[l].push((Shape::Disk { c: [vx, vy], r: env.via_d / 2.0 }, n.name.clone()));
                }
                it.holes.push(([vx, vy], vts[0].drill / 2.0, n.name.clone()));
            }
            for (l, ax, ay, bx, by, w) in arms {
                it.by_layer[l].push((Shape::Seg { a: [ax, ay], b: [bx, by], hw: w / 2.0 }, n.name.clone()));
            }
        }
    }
}

/// a via group's centres round the path's point: 2 side by side, 3 in a triangle, 4 in a square; 5 to 9 the points of
/// the most compact grid (3 x 2, 3 x 3) nearest its middle. No two nearer than the pitch p
pub fn group_offsets(n: usize, p: f64) -> Vec<(f64, f64)> {
    match n {
        2 => vec![(-p / 2.0, 0.0), (p / 2.0, 0.0)],
        3 => {
            let r = p / 3f64.sqrt();
            vec![(0.0, -r), (p / 2.0, r / 2.0), (-p / 2.0, r / 2.0)]
        }
        _ => {
            let cols = (n as f64).sqrt().ceil() as usize;
            let rows = n.div_ceil(cols);
            let mut pts: Vec<(f64, f64)> = (0..rows)
                .flat_map(|j| (0..cols).map(move |i| ((i as f64 - (cols - 1) as f64 / 2.0) * p, (j as f64 - (rows - 1) as f64 / 2.0) * p))).collect();
            pts.sort_by(|a, b| a.0.hypot(a.1).total_cmp(&b.0.hypot(b.1)).then(a.1.total_cmp(&b.1)).then(a.0.total_cmp(&b.0)));
            pts.truncate(n);
            pts
        }
    }
}

/// whether this net's layer changes are via groups (Env.vgroups) - a net made with one via's room (a plane stitch, an
/// escape) has single vias whatever its name's via_n says
pub fn has_vgroup(env: &Env, n: &NetR) -> bool {
    n.vpair == 0.0 && n.vhw > env.via_hw + 1e-9 && env.vgroups.contains_key(&n.name)
}

/// a via-group net's layer changes as they are made: per point its vias' centres (mm) and the tracks that join them to
/// the point - on the two layers the change joins and on every other layer a track of the route ends on at that point (a
/// later path of the net may leave the change on a layer between). A point two paths change layer at is made once
pub fn via_points(env: &Env, n: &NetR, r: &Route) -> Vec<(Vec<(f64, f64)>, Vec<Seg>)> {
    let g = env.g;
    let (offs, _) = &env.vgroups[&n.name];
    let mut pts: Vec<((i32, i32), u32)> = Vec::new(); // the point, the routing layers it has copper to join on (bits)
    for (pi, p) in r.paths.iter().enumerate() {
        if r.single.get(pi).copied().unwrap_or(false) {
            continue; // a path off the current's way: single vias (route_segs / route_items)
        }
        for (x, y, lo, hi) in route::path_vias(p) {
            let bits = 1u32 << lo | 1u32 << hi;
            match pts.iter_mut().find(|q| q.0 == (x, y)) {
                Some(q) => q.1 |= bits,
                None => pts.push(((x, y), bits)),
            }
        }
    }
    for (pi, p) in r.paths.iter().enumerate() {
        for (l, a, b, _) in runs_w(n, r, pi) {
            for e in [a, b] {
                if let Some(q) = pts.iter_mut().find(|q| q.0 == e) {
                    q.1 |= 1 << l;
                }
            }
        }
        if p.len() == 1 {
            if let Some(q) = pts.iter_mut().find(|q| q.0 == (p[0].x, p[0].y)) {
                q.1 |= 1 << p[0].l;
            }
        }
    }
    pts.into_iter().map(|((x, y), bits)| {
        let (cx, cy) = g.mm(x, y);
        let vs: Vec<(f64, f64)> = offs.iter().map(|o| (cx + o.0, cy + o.1)).collect();
        // (a via on the point itself - the middle of a 3 x 3 - needs no track)
        let arms: Vec<Seg> = (0..env.nl).filter(|&l| bits >> l & 1 == 1)
            .flat_map(|l| vs.iter().filter(move |v| (v.0 - cx).hypot(v.1 - cy) > 1e-9).map(move |v| (env.route_layers[l], cx, cy, v.0, v.1, env.via_d))).collect();
        (vs, arms)
    }).collect()
}

pub fn route_segs(env: &Env, n: &NetR, r: &Route, segs: &mut Vec<Seg>, vias: &mut Vec<(f64, f64)>, tvias: &mut Vec<(f64, f64, u8)>) {
    let g = env.g;
    let grp = has_vgroup(env, n);
    if grp {
        for (vs, arms) in via_points(env, n, r) {
            vias.extend(vs);
            segs.extend(arms);
        }
    }
    for (pi, p) in r.paths.iter().enumerate() {
        for (l, a, b, w) in runs_w(n, r, pi) {
            let (ax, ay) = g.mm(a.0, a.1);
            let (bx, by) = g.mm(b.0, b.1);
            segs.push((env.route_layers[l as usize], ax, ay, bx, by, w));
        }
        // (a via group's vias: above; a path off the current's way has single ones)
        for (x, y, lo, hi) in route::path_vias(p).into_iter().filter(|_| !grp || r.single.get(pi).copied().unwrap_or(false)) {
            let t = route::via_type_of(&env.vts, n.vpair > 0.0, lo, hi);
            if t == 0 {
                vias.push(g.mm(x, y));
            } else {
                let (vx, vy) = g.mm(x, y);
                tvias.push((vx, vy, t as u8));
            }
        }
        if p.len() == 1 {
            let (ax, ay) = g.mm(p[0].x, p[0].y);
            segs.push((env.route_layers[p[0].l as usize], ax, ay, ax, ay, if p[0].narrow { n.wn } else { n.w }));
        }
    }
}

/// the board's copper with a solution's new copper on it (per net: tracks, vias and their holes), as items
pub fn items_with(env: &Env, m: &Model, sp: &Spec, per: &std::collections::BTreeMap<String, Acc>) -> field::Items {
    let mut it = field::items(m);
    for (net, e) in per.iter() {
        for s_ in &e.segs {
            it.by_layer[s_.0].push((Shape::Seg { a: [s_.1, s_.2], b: [s_.3, s_.4], hw: s_.5 / 2.0 }, net.clone()));
        }
        for v in &e.vias {
            for l in 0..env.ncu {
                it.by_layer[l].push((Shape::Disk { c: [v.0, v.1], r: sp.via_d / 2.0 }, net.clone()));
            }
            // the hole too: a bump of another net keeps the hole clearance from it (field::build)
            it.holes.push(([v.0, v.1], sp.via_drill / 2.0, net.clone()));
        }
        for v in &e.tvias {
            let t = &env.vts[v.2 as usize];
            for l in t.top..=t.bottom {
                it.by_layer[l].push((Shape::Disk { c: [v.0, v.1], r: t.d / 2.0 }, net.clone()));
            }
            it.holes.push(([v.0, v.1], t.drill / 2.0, net.clone()));
        }
    }
    it
}

/// One net's copper pruned (prune.rs) with its predicted fills: vias joining fewer than two layers and track ends
/// touching nothing go; `per` takes what is left of its new copper, the fixed copper to drop is added to the lists.
/// Returns the new vias and the new track ends taken off
#[allow(clippy::too_many_arguments)]
pub fn prune_net(env: &Env, m: &Model, sp: &Spec, net: &str, fills: Vec<Vec<&[u32]>>, per: &mut std::collections::BTreeMap<String, Acc>,
             drop_tracks: &mut Vec<serde_json::Value>, drop_vias: &mut Vec<serde_json::Value>) -> (usize, usize) {
    let (g, ncu) = (env.g, env.ncu);
    let plane = sp.planes.iter().any(|p| p == net);
    let empty = Acc { segs: vec![], vias: vec![], tvias: vec![], routed: true, islands: 1, conf: vec![] };
    let e = per.get(net).unwrap_or(&empty);
    let mut cu = prune::NetCu {
        segs: e.segs.iter().map(|s| (*s, false)).chain(m.tracks.iter().filter(|t| t.0 == net).map(|t| ((t.1, t.2, t.3, t.4, t.5, t.6), true))).collect(),
        vias: e.vias.iter().map(|v| (*v, sp.via_d / 2.0, 0, ncu - 1, false))
            .chain(e.tvias.iter().map(|v| { let t = &env.vts[v.2 as usize]; ((v.0, v.1), t.d / 2.0, t.top, t.bottom, false) }))
            .chain(m.vias.iter().filter(|v| v.0 == net).map(|v| ((v.1, v.2), v.3 / 2.0, v.5, v.6, true))).collect(),
        pads: m.pads.iter().filter(|p| p.net == net).collect(),
        fills,
        grid: (g.w, g.res, g.x0, g.y0),
        h: g.h,
    };
    let zoned = m.zones.iter().any(|z| z.keepout.is_none() && z.net == net);
    let (nv, ns, dseg, dvia) = prune::prune(&mut cu, plane, !zoned);
    for s_ in dseg {
        drop_tracks.push(json!([net, s_.0, s_.1, s_.2, s_.3, s_.4, s_.5]));
    }
    for v in dvia {
        drop_vias.push(json!([net, v.0, v.1]));
    }
    if let Some(e) = per.get_mut(net) {
        e.segs = cu.segs.iter().filter(|(_, f)| !f).map(|(s_, _)| *s_).collect();
        // new vias kept: through ones (spanning every layer) and the typed ones (their own span)
        let kept: Vec<((f64, f64), usize, usize)> = cu.vias.iter().filter(|v| !v.4).map(|v| (v.0, v.2, v.3)).collect();
        let tv = std::mem::take(&mut e.tvias);
        e.vias = kept.iter().filter(|v| v.1 == 0 && v.2 == ncu - 1).map(|v| v.0).collect();
        e.tvias = tv.into_iter().filter(|t| kept.iter().any(|k| (k.0 .0 - t.0).abs() < 1e-9 && (k.0 .1 - t.1).abs() < 1e-9)).collect();
    }
    (nv, ns)
}
