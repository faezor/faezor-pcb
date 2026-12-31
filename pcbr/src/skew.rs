//! Pair lengths as the checked board will have them, and length bumps.
//!
//! tools/pcbr_apply.py --trim pulls every dangling track end of a routed net back to its farthest contact (or drops the
//! segment), and tools/lencheck.py then sums the net's tracks: `trimmed_len` does the same on the net's fixed copper
//! plus its new copper, so the skew the router corrects is the skew the gate measures.

use crate::geom::seg_dist;
use crate::model::{Pad, Poly};

pub type Seg = (usize, f64, f64, f64, f64, f64); // copper layer, x1, y1, x2, y2, width

fn in_poly(px: f64, py: f64, p: &Poly) -> bool {
    let mut inside = false;
    let n = p.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi, xj, yj) = (p[i][0], p[i][1], p[j][0], p[j][1]);
        if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// distance from a point to a pad's copper on `layer` (0 inside; INFINITY when the pad is not on the layer)
pub fn pad_dist(p: &Pad, layer: usize, x: f64, y: f64) -> f64 {
    let mut best = f64::INFINITY;
    for (ls, polys) in &p.polys {
        if !ls.contains(&layer) {
            continue;
        }
        for poly in polys {
            if poly.len() < 3 {
                continue;
            }
            if in_poly(x, y, poly) {
                return 0.0;
            }
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                best = best.min(seg_dist(x, y, a[0], a[1], b[0], b[1]));
            }
        }
    }
    best
}

/// the net's track length after the trim: `segs` all its tracks, `vias` (x, y, radius), `pads` its pads
pub fn trimmed_len(segs: Vec<Seg>, vias: &[(f64, f64, f64)], pads: &[&Pad]) -> f64 {
    trimmed(segs, vias, pads).iter().map(|s| (s.3 - s.1).hypot(s.4 - s.2)).sum()
}

/// the net's tracks after the trim (trimmed_len is their sum): a dangling end cut back to its last contact or dropped
pub fn trimmed(mut segs: Vec<Seg>, vias: &[(f64, f64, f64)], pads: &[&Pad]) -> Vec<Seg> {
    segs.retain(|s| (s.3 - s.1).hypot(s.4 - s.2) > 1e-9);
    'again: loop {
        for i in 0..segs.len() {
            let s = segs[i];
            for e in 0..2 {
                let (ex, ey) = if e == 0 { (s.1, s.2) } else { (s.3, s.4) };
                let pr = s.5 / 4.0;
                let hit = segs.iter().enumerate().any(|(j, o)| j != i && o.0 == s.0 && seg_dist(ex, ey, o.1, o.2, o.3, o.4) <= o.5 / 2.0 + pr)
                    || vias.iter().any(|v| (ex - v.0).hypot(ey - v.1) <= v.2 + pr)
                    || pads.iter().any(|p| pad_dist(p, s.0, ex, ey) <= pr);
                if hit {
                    continue;
                }
                // the farthest contact along the segment from its kept end
                let (a, b) = if e == 0 { ((s.3, s.4), (s.1, s.2)) } else { ((s.1, s.2), (s.3, s.4)) };
                let l2 = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).max(1e-12);
                let mut best: Option<f64> = None;
                let pts = segs.iter().enumerate().filter(|(j, o)| *j != i && o.0 == s.0)
                    .flat_map(|(_, o)| [(o.1, o.2), (o.3, o.4)]).chain(vias.iter().map(|v| (v.0, v.1)));
                for q in pts {
                    let t = ((q.0 - a.0) * (b.0 - a.0) + (q.1 - a.1) * (b.1 - a.1)) / l2;
                    if t <= 0.0 || t >= 1.0 {
                        continue;
                    }
                    let (px, py) = (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
                    if (q.0 - px).hypot(q.1 - py) <= s.5 / 2.0 {
                        best = Some(best.map_or(t, |x: f64| x.max(t)));
                    }
                }
                if let Some(t) = best {
                    let nq = (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
                    if e == 0 {
                        segs[i].1 = nq.0;
                        segs[i].2 = nq.1;
                    } else {
                        segs[i].3 = nq.0;
                        segs[i].4 = nq.1;
                    }
                    continue 'again;
                }
                // nothing touches its free end, nothing along it: dropped (a stub off a pad as well - pcbr_apply --trim
                // drops those, so the gate measures without them)
                segs.remove(i);
                continue 'again;
            }
        }
        break;
    }
    segs
}

/// The way between two groups of pads along a net's copper, as the signal runs it: the cheapest path through the net's
/// tracks (a mm on layer l costs `wt(l)`), its vias (`via(lo, hi)`: the barrel between two neighbouring copper
/// layers) and its pads (free). `segs`: the net's tracks; `vias`: (x, y, radius, top, bottom copper layer); `from` /
/// `to`: the pads at each end (any of them). Returns the cost and the indices of the tracks the path runs on; None
/// when the two ends are not joined. A track end on another track (a T), a via on a track and a track through a pad
/// join where they meet. A branch off the path does not count - a net's whole length counts it (board G: the
/// DDR3 clock with its termination branch read 17 ps longer than the way from the FPGA to the memory).
/// `through`: the net's other pads. Two tracks that end on one of them at different points are joined through it, for
/// free like the ends (board G 2026-12-09: R1_SYNC_IN ran FPGA ball -> the pull's pad -> radar chip in two pieces
/// that met only inside R53.1; without this the ends were "NOT JOINED", the group took the way for 0 and bent nothing)
pub fn pad_path(segs: &[Seg], vias: &[(f64, f64, f64, usize, usize)], from: &[&Pad], to: &[&Pad], through: &[&Pad], wt: &dyn Fn(usize) -> f64,
                via: &dyn Fn(usize, usize) -> f64) -> Option<(f64, Vec<usize>)> {
    // cut points along each track: its ends, and where another track's end, a via or a pad's middle meets it
    let on = |s: &Seg, x: f64, y: f64| -> f64 {
        let (dx, dy) = (s.3 - s.1, s.4 - s.2);
        let l2 = dx * dx + dy * dy;
        if l2 > 0.0 { (((x - s.1) * dx + (y - s.2) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 }
    };
    let at = |s: &Seg, t: f64| (s.1 + t * (s.3 - s.1), s.2 + t * (s.4 - s.2));
    let mut cuts: Vec<Vec<f64>> = segs.iter().map(|_| vec![0.0, 1.0]).collect();
    // joins between two points that are one node electrically: (track, t) pairs, or a track point and a via / an end
    #[derive(Clone, Copy)]
    enum P { Tr(usize, f64), Via(usize, usize), From, To, Thru(usize) }
    let mut joins: Vec<(P, P)> = Vec::new();
    for (i, a) in segs.iter().enumerate() {
        for (ex, ey) in [(a.1, a.2), (a.3, a.4)] {
            for (j, s) in segs.iter().enumerate() {
                if j != i && s.0 == a.0 && seg_dist(ex, ey, s.1, s.2, s.3, s.4) <= s.5 / 2.0 + 1e-6 {
                    let t = on(s, ex, ey);
                    cuts[j].push(t);
                    joins.push((P::Tr(i, on(a, ex, ey)), P::Tr(j, t)));
                }
            }
        }
    }
    for (vi, v) in vias.iter().enumerate() {
        for (j, s) in segs.iter().enumerate() {
            if s.0 >= v.3 && s.0 <= v.4 && seg_dist(v.0, v.1, s.1, s.2, s.3, s.4) <= v.2 + 1e-6 {
                let t = on(s, v.0, v.1);
                cuts[j].push(t);
                joins.push((P::Tr(j, t), P::Via(vi, s.0)));
            }
        }
    }
    // the pads: the two ends, and the net's other pads - each a node of its own, copper that joins what touches it
    let ends: Vec<(&Pad, P)> = from.iter().map(|p| (*p, P::From)).chain(to.iter().map(|p| (*p, P::To)))
        .chain(through.iter().enumerate().map(|(k, p)| (*p, P::Thru(k)))).collect();
    for &(p, e) in &ends {
        for (j, s) in segs.iter().enumerate() {
            // a track end on the pad, or the track's nearest point to the pad's middle on it. "On" is copper that
            // overlaps, as KiCad's connectivity and prune.rs read it: the point within half the track's width of the
            // pad (a via: within its radius). With "the point inside the pad" a track that ends 1.6 um outside a
            // ball's outline and a via on a pad's corner were not joined, and their group took the way for 0
            for t in [0.0, 1.0, on(s, p.pos[0], p.pos[1])] {
                let (x, y) = at(s, t);
                if pad_dist(p, s.0, x, y) <= s.5 / 2.0 + 1e-6 {
                    cuts[j].push(t);
                    joins.push((P::Tr(j, t), e));
                }
            }
        }
        for (vi, v) in vias.iter().enumerate() {
            for l in v.3..=v.4 {
                if pad_dist(p, l, v.0, v.1) <= v.2 + 1e-6 {
                    joins.push((P::Via(vi, l), e));
                }
            }
        }
    }
    // nodes: every cut point of every track, every via on each of its layers, the two ends, each other pad
    let mut node_of: Vec<Vec<(f64, usize)>> = Vec::with_capacity(segs.len()); // per track: (t, node), sorted by t
    let mut n = 0usize;
    for c in cuts.iter_mut() {
        c.sort_by(|a, b| a.partial_cmp(b).unwrap());
        c.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        node_of.push(c.iter().map(|&t| { n += 1; (t, n - 1) }).collect());
    }
    let via0: Vec<usize> = vias.iter().map(|v| { let b = n; n += v.4 - v.3 + 1; b }).collect();
    let (src, dst, thr0) = (n, n + 1, n + 2);
    n += 2 + through.len();
    let mut adj: Vec<Vec<(usize, f64, usize)>> = vec![Vec::new(); n]; // (to, cost, track index or usize::MAX)
    let mut link = |a: usize, b: usize, c: f64, tr: usize| {
        adj[a].push((b, c, tr));
        adj[b].push((a, c, tr));
    };
    for (i, s) in segs.iter().enumerate() {
        let len = (s.3 - s.1).hypot(s.4 - s.2);
        for w in node_of[i].windows(2) {
            link(w[0].1, w[1].1, (w[1].0 - w[0].0) * len * wt(s.0), i);
        }
    }
    for (vi, v) in vias.iter().enumerate() {
        for l in v.3..v.4 {
            link(via0[vi] + l - v.3, via0[vi] + l + 1 - v.3, via(l, l + 1), usize::MAX);
        }
    }
    let id = |p: &P| -> usize {
        match *p {
            P::Tr(i, t) => node_of[i].iter().min_by(|a, b| (a.0 - t).abs().partial_cmp(&(b.0 - t).abs()).unwrap()).unwrap().1,
            P::Via(vi, l) => via0[vi] + l - vias[vi].3,
            P::From => src,
            P::To => dst,
            P::Thru(k) => thr0 + k,
        }
    };
    for (a, b) in &joins {
        link(id(a), id(b), 0.0, usize::MAX);
    }
    // Dijkstra over a few hundred nodes at most: the nearest open node by a plain scan
    let mut dist = vec![f64::INFINITY; n];
    let mut prev: Vec<(usize, usize)> = vec![(usize::MAX, usize::MAX); n];
    let mut done = vec![false; n];
    dist[src] = 0.0;
    loop {
        let Some(u) = (0..n).filter(|&i| !done[i] && dist[i].is_finite()).min_by(|&a, &b| dist[a].partial_cmp(&dist[b]).unwrap()) else { break };
        if u == dst {
            break;
        }
        done[u] = true;
        for &(v, c, tr) in &adj[u] {
            if dist[u] + c < dist[v] - 1e-12 {
                dist[v] = dist[u] + c;
                prev[v] = (u, tr);
            }
        }
    }
    if !dist[dst].is_finite() {
        return None;
    }
    let mut used: Vec<usize> = Vec::new();
    let mut u = dst;
    while u != src {
        let (p, tr) = prev[u];
        if tr != usize::MAX && !used.contains(&tr) {
            used.push(tr);
        }
        u = p;
    }
    used.sort_unstable();
    Some((dist[dst], used))
}

/// length one trapezoid bump of height 1 adds: two 45-degree legs (2 x sqrt 2) replace their 2 along the run
const BUMP_GAIN: f64 = 2.0 * (std::f64::consts::SQRT_2 - 1.0);

/// lengthen a member by `delta` mm with trapezoid bumps (45-degree legs: height h adds 2 (sqrt 2 - 1) h = 0.828 h each, pitch ~4 h) on its longest
/// straight runs, bulging away from the partner, as many per run as fit, over as many runs as needed; `ok(layer,
/// polyline)` checks clearance. Returns the new copper and the length added (< delta: not enough room).
pub fn bump(member: &[Seg], partner: &[Seg], delta: f64, hcap: f64, ok: &dyn Fn(usize, &[(f64, f64)]) -> bool) -> (Vec<Seg>, f64) {
    let member = &merge_collinear(member);
    let mut out: Vec<Seg> = member.to_vec();
    let mut left = delta;
    if delta <= 1e-4 {
        return (out, 0.0);
    }
    let mut order: Vec<usize> = (0..member.len()).collect();
    let len_of = |s: &Seg| (s.3 - s.1).hypot(s.4 - s.2);
    order.sort_by(|&a, &b| len_of(&member[b]).partial_cmp(&len_of(&member[a])).unwrap());
    let mut replaced: Vec<(usize, Vec<Seg>)> = Vec::new();
    // the member's path ends (points only one of its segments ends at). A row of bumps is packed at its run's end
    // nearer to one of them, not in the run's middle: the mismatch it makes up arises at the pair's ends (their
    // breakouts), and the rest of the run stays straight for the pair's length bumps - pair_meander needs both members
    // straight side by side for a slot of 1.1 mm and more. With the row in the middle the DDR clock of board G
    // n27b11p (1.5 mm of skew on a 10 mm run) had no room for any of the 10.7 mm it was asked for
    let ends: Vec<(f64, f64)> = {
        let pts: Vec<(f64, f64)> = member.iter().flat_map(|s| [(s.1, s.2), (s.3, s.4)]).collect();
        pts.iter().filter(|p| pts.iter().filter(|q| (p.0 - q.0).hypot(p.1 - q.1) < 1e-6).count() == 1).copied().collect()
    };
    let near_end = |q: (f64, f64)| ends.iter().map(|e| (e.0 - q.0).hypot(e.1 - q.1)).fold(f64::INFINITY, f64::min);
    for &si in &order {
        if left <= 1e-4 {
            break;
        }
        let s = member[si];
        let (a, b) = ((s.1, s.2), (s.3, s.4));
        let len = len_of(&s);
        if len < 0.3 {
            break;
        }
        let at_b = near_end(b) < near_end(a);
        let u = ((b.0 - a.0) / len, (b.1 - a.1) / len);
        let nrm = (-u.1, u.0);
        let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        let dist_p = |q: (f64, f64)| partner.iter().filter(|p| p.0 == s.0).map(|p| seg_dist(q.0, q.1, p.1, p.2, p.3, p.4)).fold(f64::INFINITY, f64::min);
        let away = if dist_p((mid.0 + 0.1 * nrm.0, mid.1 + 0.1 * nrm.1)) >= dist_p((mid.0 - 0.1 * nrm.0, mid.1 - 0.1 * nrm.1)) {
            nrm
        } else {
            (-nrm.0, -nrm.1)
        };
        // a partner-less run (the member alone) may bulge either way
        let sides: Vec<(f64, f64)> = if dist_p(mid) > 1.0 { vec![away, (-away.0, -away.1)] } else { vec![away] };
        'run: for o in sides {
            for hmax in [0.3f64, 0.22, 0.15, 0.1, 0.06].into_iter().filter(|&h| h <= hcap + 1e-9) {
                let top = hmax.max(0.12);
                let gap = hmax.max(0.12);
                let pitch = 2.0 * hmax + top + gap;
                let fit = ((len - 0.06) / pitch).floor().max(0.0) as usize;
                if fit == 0 {
                    continue;
                }
                let need = (left / (BUMP_GAIN * hmax)).ceil() as usize;
                let nb = need.min(fit);
                let h = if nb == need { left / (BUMP_GAIN * nb as f64) } else { hmax };
                let pitch = 2.0 * h + top + gap;
                // the row's start along the run: at the end nearer to a path end, else at the other end, else in the middle
                let (x_a, x_b) = (0.03 + gap / 2.0, len - nb as f64 * pitch + gap / 2.0 - 0.03);
                let starts = if at_b { [x_b, x_a, (x_a + x_b) / 2.0] } else { [x_a, x_b, (x_a + x_b) / 2.0] };
                let mut pts = Vec::new();
                let mut room = false;
                for x0 in starts {
                    pts = vec![a];
                    let mut x = x0;
                    room = true;
                    for _ in 0..nb {
                        let p1 = (a.0 + u.0 * x, a.1 + u.1 * x);
                        let p2 = (p1.0 + h * (u.0 + o.0), p1.1 + h * (u.1 + o.1));
                        let p3 = (p2.0 + top * u.0, p2.1 + top * u.1);
                        let p4 = (p3.0 + h * (u.0 - o.0), p3.1 + h * (u.1 - o.1));
                        pts.extend([p1, p2, p3, p4]);
                        // only the bump itself is new copper (the run under it is there already)
                        room = room && ok(s.0, &[p1, p2, p3, p4]);
                        x += pitch;
                    }
                    pts.push(b);
                    if room {
                        break;
                    }
                }
                if room {
                    let segs: Vec<Seg> = pts.windows(2).map(|w| (s.0, w[0].0, w[0].1, w[1].0, w[1].1, s.5)).collect();
                    left -= nb as f64 * BUMP_GAIN * h;
                    replaced.push((si, segs));
                    break 'run;
                }
            }
        }
    }
    let gone: std::collections::HashSet<usize> = replaced.iter().map(|r| r.0).collect();
    out = out.into_iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, x)| x).collect();
    for (_, segs) in replaced {
        out.extend(segs);
    }
    (out, delta - left.max(0.0))
}

/// Take trapezoid bumps off a member, about `delta` mm of them: the bumps `bump` makes, and those a member draws when
/// it is routed along an ideal line that carries the plan's bumps (a leg out at 45 degrees, a top along the run, an
/// equal leg back onto the run's line, at most `hmax` mm high). The largest that fit into `delta` go first; when more
/// than UNBUMP_REST mm is still to go and a bump is left, the smallest left is made lower by the rest (a trapezoid
/// adds length in step with its height): one member with bumps instead of two (board G n27t33: SS_RX with the
/// plan's 0.38 mm on N and 0.93 mm more on P, both rows side by side over 2 mm, the pair's centre distance a median
/// 0.297 for 0.257 mm). That last bump taken whole left the member the shorter one, and the caller's bumps - which
/// first pull the member's staircases straight - then made up for both (n27t33, R1_LVDS_D0: 0.034 mm too long, a
/// 0.083 mm bump taken, 1.254 mm of new bumps on the same member); it goes whole only where that overshoots by no
/// more than UNBUMP_REST. `ok(layer, [foot, foot])`: the straight piece under a bump may stand, `ok(layer, [foot,
/// top, top, foot])`: the lower bump may (clearance; the caller adds the pair's distance to the mate). A bump bulges
/// away from the mate: in a row of them the pieces between two bumps look like bumps towards the mate, and taking
/// those would leave the member on the far line - so a bump counts only with `partner` copper beside it (within 1 mm
/// on its layer) and its top farther from that than its feet. Returns the new copper, runs merged, and the length
/// taken off (0: no bump found, or none may go)
pub fn unbump(member: &[Seg], partner: &[Seg], delta: f64, hmax: f64, ok: &dyn Fn(usize, &[(f64, f64)]) -> bool) -> (Vec<Seg>, f64) {
    let mut segs: Vec<Seg> = member.iter().copied().filter(|s| (s.3 - s.1).hypot(s.4 - s.2) > 1e-9).collect();
    if delta <= UNBUMP_REST {
        return (segs, 0.0);
    }
    let same = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1) < 1e-6;
    // the one other segment of the layer that ends at `p` (None: none, or a branch), and its far end. Its width may
    // differ: where a member's neck ends, a leg is drawn at the class width and the top at the neck's
    let other = |segs: &[Seg], i: usize, p: (f64, f64)| -> Option<(usize, (f64, f64))> {
        let mut found = None;
        for (j, q) in segs.iter().enumerate() {
            if j == i || q.0 != segs[i].0 {
                continue;
            }
            let far = if same((q.1, q.2), p) { (q.3, q.4) } else if same((q.3, q.4), p) { (q.1, q.2) } else { continue };
            if found.is_some() {
                return None;
            }
            found = Some((j, far));
        }
        found
    };
    // (the three segments, the feet, the length the bump adds)
    let mut bumps: Vec<([usize; 3], (f64, f64), (f64, f64), f64)> = Vec::new();
    for (i, t) in segs.iter().enumerate() {
        let (a, b) = ((t.1, t.2), (t.3, t.4));
        let lt = (b.0 - a.0).hypot(b.1 - a.1);
        let u = ((b.0 - a.0) / lt, (b.1 - a.1) / lt);
        let (Some((j1, p1)), Some((j2, p4))) = (other(&segs, i, a), other(&segs, i, b)) else { continue };
        if j1 == j2 {
            continue;
        }
        // the legs as the path runs them: foot -> top, top -> foot
        let (v1, v2) = ((a.0 - p1.0, a.1 - p1.1), (p4.0 - b.0, p4.1 - b.1));
        let (along1, up1) = (v1.0 * u.0 + v1.1 * u.1, v1.0 * u.1 - v1.1 * u.0);
        let (along2, up2) = (v2.0 * u.0 + v2.1 * u.1, v2.0 * u.1 - v2.1 * u.0);
        let h = up1.abs();
        if along1 <= 0.0 || along2 <= 0.0 || h < 0.03 || h > hmax + 0.03 || (up1 + up2).abs() > 0.02
            || (along1 - h).abs() > 0.3 * h + 0.01 || (along2 - h).abs() > 0.3 * h + 0.01 {
            continue;
        }
        let dist_p = |q: (f64, f64)| partner.iter().filter(|p| p.0 == t.0).map(|p| seg_dist(q.0, q.1, p.1, p.2, p.3, p.4)).fold(f64::INFINITY, f64::min);
        let (top_d, feet_d) = (dist_p(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)), dist_p(((p1.0 + p4.0) / 2.0, (p1.1 + p4.1) / 2.0)));
        if !(feet_d < 1.0 && top_d > feet_d + 0.5 * h) {
            continue;
        }
        let gain = v1.0.hypot(v1.1) + lt + v2.0.hypot(v2.1) - (p4.0 - p1.0).hypot(p4.1 - p1.1);
        if gain > 1e-4 {
            bumps.push(([j1, i, j2], p1, p4, gain));
        }
    }
    bumps.sort_by(|x, y| y.3.partial_cmp(&x.3).unwrap());
    let mut left = delta;
    let mut take: Vec<usize> = Vec::new();
    for (k, bp) in bumps.iter().enumerate() {
        if bp.3 <= left + 1e-6 && ok(segs[bp.0[1]].0, &[bp.1, bp.2]) {
            take.push(k);
            left -= bp.3;
        }
    }
    // the rest: the smallest bump left that may be made lower by it (or go whole, where that is within the tolerance)
    let mut lower: Option<(usize, (f64, f64), (f64, f64))> = None; // (the bump, its new top)
    if left > UNBUMP_REST {
        for k in (0..bumps.len()).rev().filter(|k| !take.contains(k)) {
            let (ix, p1, p4, gain) = bumps[k];
            let t = segs[ix[1]];
            if gain <= left + UNBUMP_REST {
                if ok(t.0, &[p1, p4]) {
                    take.push(k);
                    left -= gain;
                    break;
                }
                continue;
            }
            let f = 1.0 - left / gain;
            let (a2, b2) = ((p1.0 + f * (t.1 - p1.0), p1.1 + f * (t.2 - p1.1)), (p4.0 + f * (t.3 - p4.0), p4.1 + f * (t.4 - p4.1)));
            if ok(t.0, &[p1, a2, b2, p4]) {
                let d = |a: (f64, f64), b: (f64, f64)| (b.0 - a.0).hypot(b.1 - a.1);
                left -= gain - (d(p1, a2) + d(a2, b2) + d(b2, p4) - d(p1, p4));
                lower = Some((k, a2, b2));
                break;
            }
        }
    }
    if take.is_empty() && lower.is_none() {
        return (segs, 0.0);
    }
    let mut gone: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut add: Vec<Seg> = Vec::new();
    if let Some((k, a2, b2)) = lower {
        let (ix, p1, p4, _) = bumps[k];
        gone.extend(ix);
        let l = segs[ix[1]].0;
        add.push((l, p1.0, p1.1, a2.0, a2.1, segs[ix[0]].5));
        add.push((l, a2.0, a2.1, b2.0, b2.1, segs[ix[1]].5));
        add.push((l, b2.0, b2.1, p4.0, p4.1, segs[ix[2]].5));
    }
    for &k in &take {
        let (ix, p1, p4, _) = bumps[k];
        gone.extend(ix);
        add.push((segs[ix[1]].0, p1.0, p1.1, p4.0, p4.1, ix.iter().map(|&q| segs[q].5).fold(f64::INFINITY, f64::min)));
    }
    segs = segs.into_iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, s)| s).collect();
    segs.extend(add);
    // the runs the bumps stood on are whole again: straight pieces that meet end to end with nothing else at the joint
    'merge: loop {
        for i in 0..segs.len() {
            for e in 0..2 {
                let p = if e == 0 { (segs[i].1, segs[i].2) } else { (segs[i].3, segs[i].4) };
                let at: Vec<usize> = (0..segs.len()).filter(|&j| segs[j].0 == segs[i].0 && (same((segs[j].1, segs[j].2), p) || same((segs[j].3, segs[j].4), p))).collect();
                if at.len() != 2 {
                    continue;
                }
                let j = if at[0] == i { at[1] } else { at[0] };
                let (s, q) = (segs[i], segs[j]);
                let fs = if e == 0 { (s.3, s.4) } else { (s.1, s.2) };
                let fq = if same((q.1, q.2), p) { (q.3, q.4) } else { (q.1, q.2) };
                let (d1, d2) = ((p.0 - fs.0, p.1 - fs.1), (fq.0 - p.0, fq.1 - p.1));
                let (l1, l2) = (d1.0.hypot(d1.1), d2.0.hypot(d2.1));
                if (s.5 - q.5).abs() < 1e-9 && ((d1.0 * d2.1 - d1.1 * d2.0) / (l1 * l2)).abs() < 1e-4 && d1.0 * d2.0 + d1.1 * d2.1 > 0.0 {
                    segs[i] = (s.0, fs.0, fs.1, fq.0, fq.1, s.5);
                    segs.remove(j);
                    continue 'merge;
                }
            }
        }
        break;
    }
    (segs, delta - left)
}

/// `unbump` leaves a remainder this small alone (the skew pass's own tolerance)
pub const UNBUMP_REST: f64 = 0.02;

/// Length for a member of a length group (a bus): meanders whose legs stand at right angles to the run (45° corners),
/// up to `hcap` mm tall - about 2 mm of length per bump instead of the skew bumps' 0.25 mm (their 45° flanks add at
/// most a fifth of the run). Legs `4 w` apart (at least 0.3 mm), on the longest runs first. Every bump is fitted on
/// its own: the tallest that `ok` allows at its spot, on either side of the run - a run was bent only where a whole
/// row of equal bumps fitted, so one via beside a 20 mm run cost all of it (board G n27b9l: CLK40 got 9.3 of the
/// 73 mm it asked for, with room along every branch). Returns the new segments and the length added.
pub fn meander(member: &[Seg], delta: f64, hcap: f64, w: f64, ok: &dyn Fn(usize, &[(f64, f64)]) -> bool) -> (Vec<Seg>, f64) {
    meander_w(member, delta, hcap, w, 0.0, &[], &|_| 1.0, ok)
}

/// a polyline of width w keeps `gap` mm, copper edge to copper edge, from tracks on its layer (every 0.02 mm of it)
fn apart<'a>(pts: &[(f64, f64)], l: usize, w: f64, gap: f64, others: impl Iterator<Item = &'a Seg>) -> bool {
    let os: Vec<&Seg> = others.filter(|q| q.0 == l).collect();
    os.is_empty() || pts.windows(2).all(|wv| {
        let k = ((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1) / 0.02).ceil() as usize + 1;
        (0..=k).all(|t| {
            let f = t as f64 / k as f64;
            let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f, wv[0].1 + (wv[1].1 - wv[0].1) * f);
            os.iter().all(|q| seg_dist(x, y, q.1, q.2, q.3, q.4) >= (w + q.5) / 2.0 + gap - 1e-9)
        })
    })
}

/// meander with `delta` and the returned gain in weighted length: a mm of track on layer l counts `wt(l)` - ps per mm
/// for a group measured in time, where a bump on a slow inner layer is worth more than the same bump on an outer one.
/// `same` (mm, 0: no rule): a fab's same-net track spacing - the least gap between two tracks of one net that do not
/// join (JLC: 0.25 mm). The legs then stand at least that far apart, edge to edge, and a bump keeps it from the
/// member's other runs, from the bumps on them and from `own`, the net's copper that is not in `member`
#[allow(clippy::too_many_arguments)]
pub fn meander_w(member: &[Seg], delta: f64, hcap: f64, w: f64, same: f64, own: &[Seg], wt: &dyn Fn(usize) -> f64,
                 ok: &dyn Fn(usize, &[(f64, f64)]) -> bool) -> (Vec<Seg>, f64) {
    let member = &merge_collinear(member);
    let mut out: Vec<Seg> = member.to_vec();
    if delta <= 1e-4 {
        return (out, 0.0);
    }
    let mut left = delta;
    let sp = (4.0 * w).max(0.3).max(if same > 0.0 { same + w + 0.002 } else { 0.0 });
    let c = w.min(sp / 3.0);
    let k = 2.0 * c * (2.0 - std::f64::consts::SQRT_2); // the chamfers' shortfall per bump
    let gain = |h: f64| 2.0 * h - k;
    let hmin = 2.0 * c + 0.02;
    let heights: Vec<f64> = [3.0f64, 2.5, 2.0, 1.5, 1.2, 1.0, 0.85, 0.7, 0.6, 0.5, 0.42, 0.35, 0.3, 0.25]
        .into_iter().filter(|&h| h <= hcap + 1e-9 && h >= hmin).collect();
    let mut order: Vec<usize> = (0..member.len()).collect();
    let len_of = |s: &Seg| (s.3 - s.1).hypot(s.4 - s.2);
    order.sort_by(|&a, &b| len_of(&member[b]).partial_cmp(&len_of(&member[a])).unwrap());
    let mut replaced: Vec<(usize, Vec<Seg>)> = Vec::new();
    for &si in &order {
        if left <= 1e-4 {
            break;
        }
        let s = member[si];
        let (a, b) = ((s.1, s.2), (s.3, s.4));
        let len = len_of(&s);
        let wl = wt(s.0);
        let fit = ((len - sp) / (2.0 * sp)).floor().max(0.0) as usize;
        if fit == 0 {
            continue;
        }
        let u = ((b.0 - a.0) / len, (b.1 - a.1) / len);
        let nrm = (-u.1, u.0);
        let at = |o: (f64, f64), x: f64, y: f64| (a.0 + u.0 * x + o.0 * y, a.1 + u.1 * x + o.1 * y);
        let shape = |o: (f64, f64), x: f64, h: f64| [at(o, x, 0.0), at(o, x, h - c), at(o, x + c, h), at(o, x + sp - c, h), at(o, x + sp, h - c), at(o, x + sp, 0.0)];
        // the net's own copper beside a bump: the member's other runs, the bumps placed on them, the rest of the net
        let own_ok = |pts: &[(f64, f64)]| -> bool {
            same <= 0.0 || (apart(pts, s.0, s.5, same, member.iter().enumerate().filter(|&(q, _)| q != si).map(|(_, r)| r))
                            && apart(pts, s.0, s.5, same, replaced.iter().flat_map(|r| r.1.iter()))
                            && apart(pts, s.0, s.5, same, own.iter()))
        };
        // the tallest bump that fits at x, and its side
        let tallest = |x: f64| -> Option<(f64, (f64, f64))> {
            let mut best: Option<(f64, (f64, f64))> = None;
            for o in [nrm, (-nrm.0, -nrm.1)] {
                for &h in &heights {
                    if best.is_some_and(|q| q.0 >= h) {
                        break;
                    }
                    if ok(s.0, &shape(o, x, h)) && own_ok(&shape(o, x, h)) {
                        best = Some((h, o));
                        break;
                    }
                }
            }
            best
        };
        let mut bumps: Vec<(f64, f64, (f64, f64))> = Vec::new(); // where along the run, height, side
        let mut x = (len - fit as f64 * 2.0 * sp) / 2.0 + sp / 2.0;
        for _ in 0..fit {
            if left <= 1e-4 {
                break;
            }
            if let Some((hf, o)) = tallest(x) {
                if gain(hf) * wl <= left + 1e-9 {
                    bumps.push((x, hf, o));
                    left -= gain(hf) * wl;
                } else {
                    // the last one: as tall as the rest asks for (a lower bump can fail where the taller one fitted -
                    // copper between its legs - then the next spot is tried)
                    let he = (left / wl + k) / 2.0;
                    if he >= hmin - 1e-9 {
                        if ok(s.0, &shape(o, x, he)) && own_ok(&shape(o, x, he)) {
                            bumps.push((x, he, o));
                            left = 0.0;
                        }
                    } else if let Some(&(px, ph, po)) = bumps.last() {
                        // less is left than the smallest bump adds: the bump before gives up the difference
                        let hp = ph + (left / wl - gain(hmin)) / 2.0;
                        if hp >= hmin - 1e-9 && ok(s.0, &shape(po, px, hp)) && ok(s.0, &shape(o, x, hmin)) && own_ok(&shape(o, x, hmin)) {
                            *bumps.last_mut().unwrap() = (px, hp, po);
                            bumps.push((x, hmin, o));
                            left = 0.0;
                        }
                    }
                }
            }
            x += 2.0 * sp;
        }
        if bumps.is_empty() {
            continue;
        }
        let mut pts = vec![a];
        for &(x, h, o) in &bumps {
            pts.extend(shape(o, x, h));
        }
        pts.push(b);
        replaced.push((si, pts.windows(2).map(|w| (s.0, w[0].0, w[0].1, w[1].0, w[1].1, s.5)).collect()));
    }
    let gone: std::collections::HashSet<usize> = replaced.iter().map(|r| r.0).collect();
    out = out.into_iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, x)| x).collect();
    for (_, segs) in replaced {
        out.extend(segs);
    }
    (out, delta - left)
}

/// Length for a pair as a whole: where P and N run side by side in a straight line both are bent together, into bumps
/// of the same rise - the member on the bump's side outside, the other inside it, their distance kept all the way (an
/// outer corner's chamfer is 0.586 x that distance larger than the inner one's). Per bump each member has two inner
/// and two outer corners, so both gain the same length and the pair's skew stays what it was. Every bump is fitted on
/// its own: the tallest that passes, on either side. `ok(is_p, layer, polyline)`: one member's bump against everything
/// but the pair's own copper; `clr`: what a bump keeps from the pair's other tracks. Returns the members' new segments
/// and the length each gained (less than `delta`: not enough room).
/// `accept(layer, P's polyline, N's polyline)`: asked for a bump that fits before it is placed - the caller's own
/// (costly) test of what the bump does to others. At a spot the bumps are asked tallest first, both sides, then lower
/// ones (each half the one before); the first let stand is taken. It may still be placed lower (the last bump is as
/// tall as the length left needs): a lower bump stands inside the taller one's outline.
/// `same` (mm, 0: no rule): a fab's same-net track spacing (JLC: 0.25 mm between two tracks of one net that do not
/// join) - the inner member's two legs, the outer legs of two bumps in a row and a bump beside its member's other runs
/// keep it, edge to edge (board G n27b11q: the DDR clock pair's inner legs stood 0.205 mm apart, three bumps)
#[allow(clippy::too_many_arguments)]
pub fn pair_meander(p: &[Seg], n: &[Seg], delta: f64, hcap: f64, clr: f64, same: f64, ok: &dyn Fn(bool, usize, &[(f64, f64)]) -> bool,
                    accept: &mut dyn FnMut(usize, &[(f64, f64)], &[(f64, f64)]) -> bool) -> (Vec<Seg>, Vec<Seg>, f64) {
    let (pr, nr) = (merge_collinear(p), merge_collinear(n));
    if delta <= 1e-4 {
        return (pr, nr, 0.0);
    }
    let k2 = 2.0 - std::f64::consts::SQRT_2;
    let len_of = |s: &Seg| (s.3 - s.1).hypot(s.4 - s.2);
    // the stretches side by side: P run, N run, from / to along P, N's distance from P's line (+: left of P's direction)
    let mut cand: Vec<(usize, usize, f64, f64, f64)> = Vec::new();
    for (i, a) in pr.iter().enumerate() {
        let la = len_of(a);
        if la < 1e-6 {
            continue;
        }
        let u = ((a.3 - a.1) / la, (a.4 - a.2) / la);
        for (j, b) in nr.iter().enumerate() {
            let lb = len_of(b);
            if b.0 != a.0 || lb < 1e-6 {
                continue;
            }
            let v = ((b.3 - b.1) / lb, (b.4 - b.2) / lb);
            if (u.0 * v.1 - u.1 * v.0).abs() > 1e-3 {
                continue;
            }
            let d = -(b.1 - a.1) * u.1 + (b.2 - a.2) * u.0;
            let wm = (a.5 + b.5) / 2.0;
            if d.abs() < wm + 0.03 || d.abs() > wm + 0.45 {
                continue;
            }
            let (t0, t1) = ((b.1 - a.1) * u.0 + (b.2 - a.2) * u.1, (b.3 - a.1) * u.0 + (b.4 - a.2) * u.1);
            // 3 widths in from where either run ends: its neighbour there is the net's own copper, not a wall (and with
            // a same-net spacing that far in: a leg stands a chamfer further in, so its edge keeps it from a neighbour
            // that leaves the run's end at a right angle)
            let ein = (3.0 * wm).max(same);
            let (lo, hi) = (t0.min(t1).max(0.0) + ein, t0.max(t1).min(la) - ein);
            if hi - lo > 0.3 {
                cand.push((i, j, lo, hi, d));
            }
        }
    }
    cand.sort_by(|x, y| (y.3 - y.2).partial_cmp(&(x.3 - x.2)).unwrap());
    let heights: Vec<f64> = [3.0f64, 2.5, 2.0, 1.5, 1.2, 1.0, 0.85, 0.7, 0.6, 0.5, 0.42, 0.35].into_iter().filter(|&h| h <= hcap + 1e-9).collect();
    // a polyline of width w against tracks on its layer, every 0.02 mm
    let far = |pts: &[(f64, f64)], l: usize, w: f64, clr: f64, others: &mut dyn Iterator<Item = &Seg>| -> bool {
        let os: Vec<&Seg> = others.filter(|q| q.0 == l).collect();
        pts.windows(2).all(|wv| {
            let k = ((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1) / 0.02).ceil() as usize + 1;
            (0..=k).all(|t| {
                let f = t as f64 / k as f64;
                let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f, wv[0].1 + (wv[1].1 - wv[0].1) * f);
                os.iter().all(|q| seg_dist(x, y, q.1, q.2, q.3, q.4) >= (w + q.5) / 2.0 + clr - 1e-9)
            })
        })
    };
    // a member's bump against its own member's other copper: the same-net spacing where it asks more than the clearance
    let own = clr.max(same);
    let leg = if same > 0.0 { same + 0.002 } else { 0.0 }; // edge to edge between two legs of one member
    let touch = |a: &Seg, b: &Seg| -> bool {
        [(a.1, a.2), (a.3, a.4)].iter().any(|e| (e.0 - b.1).hypot(e.1 - b.2) < 1e-6 || (e.0 - b.3).hypot(e.1 - b.4) < 1e-6)
    };
    let mut left = delta;
    let mut bp: Vec<Vec<(f64, Vec<(f64, f64)>)>> = vec![Vec::new(); pr.len()];
    let mut bn: Vec<Vec<(f64, Vec<(f64, f64)>)>> = vec![Vec::new(); nr.len()];
    let mut done: Vec<(usize, Seg)> = Vec::new(); // the bumps of earlier stretches (stretch, copper)
    for (ci, &(i, j, lo, hi, d)) in cand.iter().enumerate() {
        if left <= 1e-4 {
            break;
        }
        let (a, b) = (pr[i], nr[j]);
        let la = len_of(&a);
        let u = ((a.3 - a.1) / la, (a.4 - a.2) / la);
        let nrm = (-u.1, u.0);
        let (pd, sgn) = (d.abs(), d.signum());
        let w = a.5.max(b.5);
        let c0 = w;
        let co = c0 + k2 * pd;
        // the inner member's legs 3 widths apart, no nearer than the pair is, and the same-net spacing between their edges
        let s_ = pd + (3.0 * w).max(pd).max(leg + w);
        let slot = s_ + pd + 2.0 * c0;
        // between two bumps: the outer member's legs 2 chamfers + this apart
        let between = (2.0 * w).max(leg + w - 2.0 * c0);
        let pitch = slot + between;
        let hmin = c0 + co + 0.02;
        let gain = |h: f64| 2.0 * h - k2 * (2.0 * c0 + 2.0 * co);
        let fit = ((hi - lo + between) / pitch + 1e-9).floor().max(0.0) as usize;
        if fit == 0 {
            continue;
        }
        // P's and N's polyline of a bump at xs (along P from its start) of rise h, the outer member P or N
        let shapes = |xs: f64, h: f64, p_out: bool| -> (Vec<(f64, f64)>, Vec<(f64, f64)>) {
            let o = if p_out { (-sgn * nrm.0, -sgn * nrm.1) } else { (sgn * nrm.0, sgn * nrm.1) };
            let (lp, ln) = ((a.1, a.2), (a.1 + d * nrm.0, a.2 + d * nrm.1));
            let (oa, ob) = if p_out { (lp, ln) } else { (ln, lp) };
            let at = |org: (f64, f64), x: f64, y: f64| (org.0 + u.0 * x + o.0 * y, org.1 + u.1 * x + o.1 * y);
            let e = xs + s_ + pd;
            let outer = vec![at(oa, xs - c0, 0.0), at(oa, xs, c0), at(oa, xs, h - co), at(oa, xs + co, h), at(oa, e - co, h), at(oa, e, h - co), at(oa, e, c0), at(oa, e + c0, 0.0)];
            let (i0, i1) = (xs + pd, xs + s_);
            let inner = vec![at(ob, i0 - co, 0.0), at(ob, i0, co), at(ob, i0, h - c0), at(ob, i0 + c0, h), at(ob, i1 - c0, h), at(ob, i1, h - c0), at(ob, i1, co), at(ob, i1 + co, 0.0)];
            if p_out { (outer, inner) } else { (inner, outer) }
        };
        let fits = |xs: f64, h: f64, p_out: bool| -> bool {
            let (pp, np) = shapes(xs, h, p_out);
            ok(true, a.0, &pp) && ok(false, a.0, &np)
                && far(&pp, a.0, a.5, own, &mut pr.iter().enumerate().filter(|&(q, r)| q != i && !touch(r, &a)).map(|(_, r)| r))
                && far(&pp, a.0, a.5, clr, &mut nr.iter().enumerate().filter(|&(q, _)| q != j).map(|(_, r)| r))
                && far(&np, a.0, b.5, own, &mut nr.iter().enumerate().filter(|&(q, r)| q != j && !touch(r, &b)).map(|(_, r)| r))
                && far(&np, a.0, b.5, clr, &mut pr.iter().enumerate().filter(|&(q, _)| q != i).map(|(_, r)| r))
                // the bumps of earlier stretches are both members': the larger of the two distances
                && far(&pp, a.0, a.5, own, &mut done.iter().filter(|q| q.0 != ci).map(|q| &q.1))
                && far(&np, a.0, b.5, own, &mut done.iter().filter(|q| q.0 != ci).map(|q| &q.1))
        };
        // the bump at xs: per side the tallest that fits and then each time the tallest of at most half that, all of
        // them asked of `accept` from the tallest down (P outside first where two are as tall)
        let mut tallest = |xs: f64| -> Option<(f64, bool)> {
            let mut tries: Vec<(f64, bool)> = Vec::new();
            for p_out in [true, false] {
                let mut h = heights.iter().copied().find(|&h| h >= hmin && fits(xs, h, p_out));
                while let Some(q) = h {
                    tries.push((q, p_out));
                    h = heights.iter().copied().find(|&r| r <= q / 2.0 + 1e-9 && r >= hmin && fits(xs, r, p_out));
                }
            }
            tries.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap());
            tries.into_iter().find(|&(h, p_out)| {
                let (pp, np) = shapes(xs, h, p_out);
                accept(a.0, &pp, &np)
            })
        };
        let mut bumps: Vec<(f64, f64, bool)> = Vec::new(); // where along P, rise, outer member
        let mut xs = lo + c0 + ((hi - lo) - (fit as f64 * slot + (fit - 1) as f64 * between)) / 2.0;
        for _ in 0..fit {
            if left <= 1e-4 {
                break;
            }
            if let Some((hf, po)) = tallest(xs) {
                if gain(hf) <= left + 1e-9 {
                    bumps.push((xs, hf, po));
                    left -= gain(hf);
                } else {
                    let he = (left + k2 * (2.0 * c0 + 2.0 * co)) / 2.0;
                    if he >= hmin - 1e-9 {
                        if fits(xs, he, po) {
                            bumps.push((xs, he, po));
                            left = 0.0;
                        }
                    } else if let Some(&(px, ph, ppo)) = bumps.last() {
                        // less is left than the smallest bump adds: the bump before gives up the difference
                        let hp = ph + (left - gain(hmin)) / 2.0;
                        if hp >= hmin - 1e-9 && fits(px, hp, ppo) && fits(xs, hmin, po) {
                            *bumps.last_mut().unwrap() = (px, hp, ppo);
                            bumps.push((xs, hmin, po));
                            left = 0.0;
                        }
                    }
                }
            }
            xs += pitch;
        }
        let lb = len_of(&b);
        let v = ((b.3 - b.1) / lb, (b.4 - b.2) / lb);
        for &(x, h, po) in &bumps {
            let (pp, mut np) = shapes(x, h, po);
            if u.0 * v.0 + u.1 * v.1 < 0.0 {
                np.reverse();
            }
            for wv in pp.windows(2) {
                done.push((ci, (a.0, wv[0].0, wv[0].1, wv[1].0, wv[1].1, a.5)));
            }
            for wv in np.windows(2) {
                done.push((ci, (a.0, wv[0].0, wv[0].1, wv[1].0, wv[1].1, b.5)));
            }
            bp[i].push(((pp[0].0 - a.1) * u.0 + (pp[0].1 - a.2) * u.1, pp));
            bn[j].push(((np[0].0 - b.1) * v.0 + (np[0].1 - b.2) * v.1, np));
        }
    }
    let rebuild = |runs: &[Seg], bumps: &mut [Vec<(f64, Vec<(f64, f64)>)>]| -> Vec<Seg> {
        let mut out = Vec::new();
        for (r, bs) in runs.iter().zip(bumps.iter_mut()) {
            if bs.is_empty() {
                out.push(*r);
                continue;
            }
            bs.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
            let mut pts = vec![(r.1, r.2)];
            for (_, q) in bs.iter() {
                pts.extend(q.iter().copied());
            }
            pts.push((r.3, r.4));
            out.extend(pts.windows(2).filter(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1) > 1e-9).map(|w| (r.0, w[0].0, w[0].1, w[1].0, w[1].1, r.5)));
        }
        out
    };
    (rebuild(&pr, &mut bp), rebuild(&nr, &mut bn), delta - left)
}

/// consecutive segments that continue each other in a straight line (same layer and width) as one segment
pub fn merge_collinear(segs: &[Seg]) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    for &q in segs {
        if let Some(l) = out.last_mut() {
            let (ux, uy) = (l.3 - l.1, l.4 - l.2);
            let (vx, vy) = (q.3 - q.1, q.4 - q.2);
            let (lu, lv) = (ux.hypot(uy), vx.hypot(vy));
            if l.0 == q.0 && (l.5 - q.5).abs() < 1e-9 && (l.3 - q.1).hypot(l.4 - q.2) < 1e-6 && lu > 1e-9 && lv > 1e-9
                && ((ux * vy - uy * vx) / (lu * lv)).abs() < 1e-4 && ux * vx + uy * vy > 0.0 {
                l.3 = q.3;
                l.4 = q.4;
                continue;
            }
        }
        out.push(q);
    }
    out
}

/// a segment this long is a run already - it carries a row of bumps as it is - and `straighten` leaves it alone
pub const STRAIGHT_KEEP: f64 = 2.0;

/// pull a net's staircases straight: along each chain of connected segments (same layer and width) the longest
/// straight replacement that stays within `tol` mm of the chain's points and passes `ok` (clearance) is taken.
/// A segment of STRAIGHT_KEEP mm or more is not part of a replacement: a long run followed by a step of one cell lies
/// within `tol` of the chord to the step's end, and the run was turned by that cell (board G n27b11p's model:
/// R1_LVDS_D0_N 40.5 mm turned by 0.025 mm, the pair's distance drifting from 0.300 to 0.325 mm along it)
pub fn straighten(segs: &[Seg], tol: f64, ok: &dyn Fn(usize, &[(f64, f64)]) -> bool) -> Vec<Seg> {
    // chains: consecutive segments in order that share endpoints, layer and width
    let mut chains: Vec<Vec<Seg>> = Vec::new();
    for &q in segs {
        match chains.last_mut() {
            Some(c) if { let l = c.last().unwrap(); l.0 == q.0 && (l.5 - q.5).abs() < 1e-9 && (l.3 - q.1).hypot(l.4 - q.2) < 1e-6 } => c.push(q),
            _ => chains.push(vec![q]),
        }
    }
    let mut out = Vec::new();
    for c in chains {
        let pts: Vec<(f64, f64)> = std::iter::once((c[0].1, c[0].2)).chain(c.iter().map(|q| (q.3, q.4))).collect();
        let (lay, w) = (c[0].0, c[0].5);
        let long = |k: usize| (pts[k + 1].0 - pts[k].0).hypot(pts[k + 1].1 - pts[k].1) >= STRAIGHT_KEEP;
        let mut i = 0;
        while i + 1 < pts.len() {
            let mut best = i + 1;
            // the replacement ends before the next run (a run itself stays as it is)
            let stop = (i..pts.len() - 1).find(|&k| long(k)).unwrap_or(pts.len() - 1);
            for j in (i + 2..=stop).rev() {
                let (a, b) = (pts[i], pts[j]);
                let near = pts[i + 1..j].iter().all(|p| seg_dist(p.0, p.1, a.0, a.1, b.0, b.1) <= tol);
                if near && ok(lay, &[a, b]) {
                    best = j;
                    break;
                }
            }
            out.push((lay, pts[i].0, pts[i].1, pts[best].0, pts[best].1, w));
            i = best;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smd(r: &str, x: f64, y: f64, layer: usize) -> Pad {
        Pad { refdes: r.to_string(), num: "1".to_string(), net: "N".to_string(), pos: [x, y], layers: vec![layer],
              polys: vec![(vec![layer], vec![vec![[x - 0.3, y - 0.3], [x + 0.3, y - 0.3], [x + 0.3, y + 0.3], [x - 0.3, y + 0.3]]])],
              drill: None, plated: true, zone_conn: None }
    }

    #[test]
    fn the_way_between_two_pads_leaves_a_branch_out() {
        // A (0, 0) - B (10, 0) in two tracks, and a 3 mm branch from their joint to a third pad: the whole net is 13
        // mm, the way from A to B 10, the way from A to the third pad 8
        let (a, b, c) = (smd("A", 0.0, 0.0, 0), smd("B", 10.0, 0.0, 0), smd("C", 5.0, 3.0, 0));
        let segs = vec![(0usize, 0.0, 0.0, 5.0, 0.0, 0.1), (0, 5.0, 0.0, 10.0, 0.0, 0.1), (0, 5.0, 0.0, 5.0, 3.0, 0.1)];
        let (l, used) = pad_path(&segs, &[], &[&a], &[&b], &[], &|_| 1.0, &|_, _| 0.0).unwrap();
        assert!((l - 10.0).abs() < 1e-9 && used == vec![0, 1], "{l} {used:?}");
        let (l, used) = pad_path(&segs, &[], &[&a], &[&c], &[], &|_| 1.0, &|_, _| 0.0).unwrap();
        assert!((l - 8.0).abs() < 1e-9 && used == vec![0, 2], "{l} {used:?}");
        assert!((trimmed_len(segs, &[], &[&a, &b, &c]) - 13.0).abs() < 1e-9);
    }

    #[test]
    fn a_branch_that_leaves_a_track_at_its_middle_is_followed() {
        // one track A - B, and a branch that starts on it at x = 4 (a T, no joint there): A to the branch's pad is 4 + 3
        let (a, c) = (smd("A", 0.0, 0.0, 0), smd("C", 4.0, 3.0, 0));
        let segs = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.1), (0, 4.0, 0.0, 4.0, 3.0, 0.1)];
        let (l, used) = pad_path(&segs, &[], &[&a], &[&c], &[], &|_| 1.0, &|_, _| 0.0).unwrap();
        assert!((l - 7.0).abs() < 1e-9 && used == vec![0, 1], "{l} {used:?}");
    }

    #[test]
    fn the_way_through_a_via_costs_its_layers_and_its_barrel() {
        // 5 mm on layer 0 at 6 per mm, a via down to layer 3 (three barrels of 3.5 each), 5 mm there at 8 per mm
        let (a, b) = (smd("A", 0.0, 0.0, 0), smd("B", 10.0, 0.0, 3));
        let segs = vec![(0usize, 0.0, 0.0, 5.0, 0.0, 0.1), (3, 5.0, 0.0, 10.0, 0.0, 0.1)];
        let vias = [(5.0, 0.0, 0.15, 0usize, 3usize)];
        let wt = |l: usize| if l == 0 { 6.0 } else { 8.0 };
        let (c, used) = pad_path(&segs, &vias, &[&a], &[&b], &[], &wt, &|_, _| 3.5).unwrap();
        assert!((c - (30.0 + 10.5 + 40.0)).abs() < 1e-9 && used == vec![0, 1], "{c} {used:?}");
        // without the via the two layers are not joined
        assert!(pad_path(&segs, &[], &[&a], &[&b], &[], &wt, &|_, _| 3.5).is_none());
        // a via that does not reach layer 3 joins nothing either
        assert!(pad_path(&segs, &[(5.0, 0.0, 0.15, 0, 2)], &[&a], &[&b], &[], &wt, &|_, _| 3.5).is_none());
    }

    #[test]
    fn two_tracks_that_meet_only_in_a_third_pad_are_joined_through_it() {
        // board G 2026-12-09, R1_SYNC_IN: FPGA ball -> the pull's pad -> radar chip, in two pieces that end apart
        // inside the pull's pad. Without the net's other pads the ends were "NOT JOINED" and the group's way 0
        let (a, b, r) = (smd("A", 0.0, 0.0, 0), smd("B", 10.0, 5.0, 0), smd("R", 5.0, 0.0, 0));
        let segs = vec![(0usize, 0.0, 0.0, 4.8, 0.0, 0.1), (0, 5.0, 0.25, 5.0, 5.0, 0.1), (0, 5.0, 5.0, 10.0, 5.0, 0.1)];
        assert!(pad_path(&segs, &[], &[&a], &[&b], &[], &|_| 1.0, &|_, _| 0.0).is_none());
        let (l, used) = pad_path(&segs, &[], &[&a], &[&b], &[&r], &|_| 1.0, &|_, _| 0.0).unwrap();
        assert!((l - (4.8 + 4.75 + 5.0)).abs() < 1e-9 && used == vec![0, 1, 2], "{l} {used:?}");
        // a third pad the copper does not touch joins nothing
        let far = smd("R", 5.0, -2.0, 0);
        assert!(pad_path(&segs, &[], &[&a], &[&b], &[&far], &|_| 1.0, &|_, _| 0.0).is_none());
    }

    #[test]
    fn copper_that_overlaps_a_pad_is_joined_to_it() {
        // a 0.12 mm track that ends 0.02 mm outside pad A (0.3 mm square about its middle), and a via on pad B's edge
        // with its centre 0.1 mm outside (radius 0.15): both are joined, the way is the track + the run on layer 2
        let (a, b) = (smd("A", 0.0, 0.0, 0), smd("B", 10.4, 5.0, 0));
        let segs = vec![(0usize, 0.0, 0.32, 0.0, 5.0, 0.12), (2, 0.0, 5.0, 10.0, 5.0, 0.1)];
        let vias = [(0.0, 5.0, 0.15, 0usize, 2usize), (10.0, 5.0, 0.15, 0, 2)];
        let (l, used) = pad_path(&segs, &vias, &[&a], &[&b], &[], &|_| 1.0, &|_, _| 0.0).unwrap();
        assert!((l - 14.68).abs() < 1e-9 && used == vec![0, 1], "{l} {used:?}");
        // farther out than its own copper reaches, the track is not joined
        let segs = vec![(0usize, 0.0, 0.4, 0.0, 5.0, 0.12), (2, 0.0, 5.0, 10.0, 5.0, 0.1)];
        assert!(pad_path(&segs, &vias, &[&a], &[&b], &[], &|_| 1.0, &|_, _| 0.0).is_none());
        // and so is a via whose ring does not reach the pad
        let segs = vec![(0usize, 0.0, 0.32, 0.0, 5.0, 0.12), (2, 0.0, 5.0, 9.9, 5.0, 0.1)];
        let vias = [(0.0, 5.0, 0.15, 0usize, 2usize), (9.9, 5.0, 0.15, 0, 2)];
        assert!(pad_path(&segs, &vias, &[&a], &[&b], &[], &|_| 1.0, &|_, _| 0.0).is_none());
    }

    #[test]
    fn bumps_add_the_length_asked_for() {
        let member = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
        let (out, got) = bump(&member, &[], 0.5, 0.3, &|_, _| true);
        let len: f64 = out.iter().map(|s| (s.3 - s.1).hypot(s.4 - s.2)).sum();
        assert!((got - 0.5).abs() < 1e-6, "got {got}");
        assert!((len - 10.5).abs() < 1e-6, "length {len}");
    }

    #[test]
    fn bumps_come_off_again_largest_first_and_the_last_one_is_made_lower_by_the_rest() {
        // a 10 mm run with 0.5 mm of bumps (a row of equal ones) beside a partner 0.3 mm below it
        let member = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
        let partner = vec![(0usize, 0.0, -0.3, 10.0, -0.3, 0.1)];
        let (bumped, got) = bump(&member, &partner, 0.5, 0.1, &|_, _| true);
        assert!((got - 0.5).abs() < 1e-6, "got {got}");
        let len = |s: &[Seg]| -> f64 { s.iter().map(|q| (q.3 - q.1).hypot(q.4 - q.2)).sum() };
        let one = BUMP_GAIN * 0.1;      // each of the row is 0.1 mm high or a little less
        // all of it: the run is one straight piece again
        let (flat, off) = unbump(&bumped, &partner, 0.5, 0.1, &|_, _| true);
        assert!((off - 0.5).abs() < 1e-6 && flat.len() == 1 && (len(&flat) - 10.0).abs() < 1e-6, "off {off}: {flat:?}");
        // two bumps and 0.03 mm: two go whole, a third is made lower by the rest - the length asked for exactly, and the
        // member has one top lower than any it had
        let tops = |s: &[Seg]| -> Vec<f64> { s.iter().filter(|q| (q.2 - q.4).abs() < 1e-9 && q.2 > 1e-6).map(|q| q.2).collect() };
        let each = 0.5 / tops(&bumped).len() as f64;
        assert!(each > 0.05 && each <= one + 1e-9, "a row of equal bumps: {each}");
        let (part, off) = unbump(&bumped, &partner, 2.0 * each + 0.03, 0.1, &|_, _| true);
        assert!((off - 2.0 * each - 0.03).abs() < 1e-6, "off {off}");
        assert!((len(&bumped) - len(&part) - off).abs() < 1e-6, "the length taken off is the length reported: {off}");
        let low0 = tops(&bumped).into_iter().fold(f64::INFINITY, f64::min);
        let lows: Vec<f64> = tops(&part).into_iter().filter(|h| *h < low0 - 1e-6).collect();
        assert!(lows.len() == 1 && tops(&part).len() + 2 == tops(&bumped).len(), "two bumps gone, one lower: {:?} of {:?}", tops(&part), tops(&bumped));
        // a rest that is a whole bump to within the tolerance: that bump goes whole
        let (_, off) = unbump(&bumped, &partner, 2.0 * each - 0.01, 0.1, &|_, _| true);
        assert!((off - 2.0 * each).abs() < 1e-6, "off {off}");
        // the lower bump may not stand (its base may): no bump is cut, the rest stays for the other member
        let (_, off) = unbump(&bumped, &partner, 2.0 * each + 0.03, 0.1, &|_, pts| pts.len() == 2);
        assert!((off - 2.0 * each).abs() < 1e-6, "off {off}");
        // less than the tolerance: nothing
        assert_eq!(unbump(&bumped, &partner, 0.01, 0.1, &|_, _| true).1, 0.0);
        // a bump whose base may not stand (copper there now) stays
        let (kept, off) = unbump(&bumped, &partner, 0.5, 0.1, &|_, _| false);
        assert!(off == 0.0 && (len(&kept) - len(&bumped)).abs() < 1e-9, "off {off}");
        // and a member with no mate beside it: which of its two lines is the run cannot be told, nothing goes
        assert_eq!(unbump(&bumped, &[], 0.5, 0.1, &|_, _| true).1, 0.0);
        // one bump less leaves the others standing on the run's line (not a plateau between two tops)
        let (part, _) = unbump(&bumped, &partner, one, 0.1, &|_, _| true);
        let on_line: f64 = part.iter().filter(|q| q.2.abs() < 1e-9 && q.4.abs() < 1e-9).map(|q| (q.3 - q.1).abs()).sum();
        let on_line0: f64 = bumped.iter().filter(|q| q.2.abs() < 1e-9 && q.4.abs() < 1e-9).map(|q| (q.3 - q.1).abs()).sum();
        assert!(on_line > on_line0 + 0.2, "more of the member on its run's line than before: {on_line} / {on_line0}");
    }

    #[test]
    fn a_corner_and_a_jog_that_does_not_come_back_are_no_bumps() {
        // a 45-degree corner, a step to a parallel line (a jog) and a detour higher than a skew bump: all stay
        let w = 0.1;
        let corner = vec![(0usize, 0.0, 0.0, 5.0, 0.0, w), (0, 5.0, 0.0, 6.0, 1.0, w), (0, 6.0, 1.0, 6.0, 5.0, w)];
        let jog = vec![(0usize, 0.0, 0.0, 5.0, 0.0, w), (0, 5.0, 0.0, 5.1, 0.1, w), (0, 5.1, 0.1, 9.0, 0.1, w)];
        let high = vec![(0usize, 0.0, 0.0, 4.0, 0.0, w), (0, 4.0, 0.0, 4.5, 0.5, w), (0, 4.5, 0.5, 5.0, 0.5, w), (0, 5.0, 0.5, 5.5, 0.0, w), (0, 5.5, 0.0, 9.0, 0.0, w)];
        for (what, m) in [("corner", corner), ("jog", jog), ("high detour", high)] {
            let mate: Vec<Seg> = m.iter().map(|q| (q.0, q.1, q.2 - 0.3, q.3, q.4 - 0.3, q.5)).collect();
            let (out, off) = unbump(&m, &mate, 1.0, 0.1, &|_, _| true);
            assert!(off == 0.0 && out.len() == m.len(), "{what}: {off} {out:?}");
        }
        // the bumps of a member routed on a 0.025 mm grid along a bumped line (legs of 0.1, a top of 0.1): found
        let routed = vec![(0usize, 81.8, 168.5, 81.8, 163.55, w), (0, 81.8, 163.55, 81.9, 163.45, w), (0, 81.9, 163.45, 81.9, 163.35, w),
                          (0, 81.9, 163.35, 81.8, 163.25, w), (0, 81.8, 163.25, 81.8, 161.0, w)];
        let mate = vec![(0usize, 81.55, 168.5, 81.55, 161.0, w)];
        let (out, off) = unbump(&routed, &mate, 0.09, 0.1, &|_, _| true);
        assert!((off - (2.0 * 0.1 * std::f64::consts::SQRT_2 + 0.1 - 0.3)).abs() < 1e-6 && out.len() == 1, "{off} {out:?}");
        // 0.05 mm asked of it: the bump stays, lower by that much
        let (out, off) = unbump(&routed, &mate, 0.05, 0.1, &|_, _| true);
        assert!((off - 0.05).abs() < 1e-6 && out.len() == 5 && out.iter().all(|q| q.1 < 81.9 - 0.02 && q.3 < 81.9 - 0.02), "{off} {out:?}");
        // where the member's neck ends the pieces differ in width (class width 0.091, neck 0.09): the bump is one all the same
        let mut mixed = routed.clone();
        mixed[2].5 = 0.09;
        mixed[3].5 = 0.09;
        mixed[4].5 = 0.09;
        let (out, off) = unbump(&mixed, &mate, 0.09, 0.1, &|_, _| true);
        assert!(off > 0.08 && out.len() == 2 && out.iter().all(|q| (q.1 - 81.8).abs() < 1e-9 && (q.3 - 81.8).abs() < 1e-9), "{off} {out:?}");
    }

    #[test]
    fn no_room_no_bumps() {
        let member = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
        let (out, got) = bump(&member, &[], 0.5, 0.3, &|_, _| false);
        assert_eq!(got, 0.0);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn meanders_add_more_than_a_fifth_of_the_run() {
        let member = vec![(0usize, 0.0, 0.0, 6.0, 0.0, 0.15)];
        let (out, got) = meander(&member, 3.0, 1.5, 0.15, &|_, _| true);
        let len: f64 = out.iter().map(|s| (s.3 - s.1).hypot(s.4 - s.2)).sum();
        assert!((got - 3.0).abs() < 1e-6, "got {got}");
        assert!((len - 9.0).abs() < 1e-6, "length {len}");
        // the path stays connected end to end
        for w in out.windows(2) {
            assert!((w[0].3 - w[1].1).hypot(w[0].4 - w[1].2) < 1e-9);
        }
        // one side blocked: the meanders go to the other
        let (out, got) = meander(&member, 3.0, 1.5, 0.15, &|_, q| q.iter().all(|p| p.1 <= 1e-9));
        assert!((got - 3.0).abs() < 1e-6 && out.iter().all(|s| s.2 <= 1e-9 && s.4 <= 1e-9));
    }

    #[test]
    fn a_run_is_bent_where_there_is_room_whatever_stands_beside_its_middle() {
        // 10 mm run, 0.1 mm track; nothing may come within 0.6 mm of x = 5 (a via row across the run). A row of equal
        // bumps centred on the run always touched the band: nothing was added
        let member = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
        let free = |_: usize, q: &[(f64, f64)]| q.iter().all(|p| (p.0 - 5.0).abs() >= 0.6);
        let (out, got) = meander(&member, 12.0, 1.5, 0.1, &free);
        let len: f64 = out.iter().map(|s| (s.3 - s.1).hypot(s.4 - s.2)).sum();
        assert!((got - 12.0).abs() < 1e-6 && (len - 22.0).abs() < 1e-6, "got {got}, length {len}");
        assert!(out.iter().all(|s| s.2.abs() < 1e-9 && s.4.abs() < 1e-9 || ((s.1 - 5.0).abs() >= 0.6 && (s.3 - 5.0).abs() >= 0.6)), "no bump in the band");
        for w in out.windows(2) {
            assert!((w[0].3 - w[1].1).hypot(w[0].4 - w[1].2) < 1e-9, "one path end to end");
        }
    }

    #[test]
    fn each_bump_is_as_tall_as_its_own_spot_allows() {
        // left half of the run under a ceiling of 0.5 mm on both sides, right half free: low bumps left, tall ones
        // right (11 spots: 6 x 0.88 + 5 x 2.88 = 19.7 mm at most). Equal bumps for the whole run were 0.5 mm tall
        // everywhere: 9.7 mm of the 18 asked for
        let member = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
        let free = |_: usize, q: &[(f64, f64)]| q.iter().all(|p| p.0 >= 5.0 || p.1.abs() <= 0.5 + 1e-9);
        let (out, got) = meander(&member, 18.0, 1.5, 0.1, &free);
        assert!((got - 18.0).abs() < 1e-6, "got {got}");
        let top = |lo: f64, hi: f64| out.iter().filter(|s| s.1 >= lo && s.1 <= hi).map(|s| s.2.abs().max(s.4.abs())).fold(0.0, f64::max);
        assert!(top(0.0, 4.9) <= 0.5 + 1e-9 && top(5.1, 10.0) > 1.4, "left {} right {}", top(0.0, 4.9), top(5.1, 10.0));
    }

    /// the narrowest slot of one net's copper: two parallel tracks that do not lie in one line, side by side for more
    /// than 0.2 mm - their gap, edge to edge
    fn slot(s: &[Seg]) -> f64 {
        let mut best = f64::INFINITY;
        for (i, a) in s.iter().enumerate() {
            let la = (a.3 - a.1).hypot(a.4 - a.2);
            if la < 1e-9 { continue; }
            let u = ((a.3 - a.1) / la, (a.4 - a.2) / la);
            for b in s.iter().skip(i + 1).filter(|b| b.0 == a.0) {
                let lb = (b.3 - b.1).hypot(b.4 - b.2);
                if lb < 1e-9 || ((b.3 - b.1) / lb * u.1 - (b.4 - b.2) / lb * u.0).abs() > 1e-6 { continue; }
                let d = (-(b.1 - a.1) * u.1 + (b.2 - a.2) * u.0).abs();
                let (t0, t1) = ((b.1 - a.1) * u.0 + (b.2 - a.2) * u.1, (b.3 - a.1) * u.0 + (b.4 - a.2) * u.1);
                if d > 1e-6 && t0.max(t1).min(la) - t0.min(t1).max(0.0) > 0.2 {
                    best = best.min(d - (a.5 + b.5) / 2.0);
                }
            }
        }
        best
    }

    #[test]
    fn a_pair_s_bumps_keep_the_same_net_spacing_between_one_member_s_legs() {
        // board G n27b11q, the DDR clock pair: members 0.1 mm wide, 0.305 mm apart. The inner member's two legs
        // stood as far apart as the pair is, 0.205 mm edge to edge, where the fab asks 0.25 between two tracks of one
        // net (KiCad's DRC knows no such rule: three bumps, no finding)
        let p = vec![(1usize, 0.0, 0.0, 12.0, 0.0, 0.1)];
        let n = vec![(1usize, 0.0, 0.305, 12.0, 0.305, 0.1)];
        let len = |s: &[Seg]| -> f64 { s.iter().map(|q| (q.3 - q.1).hypot(q.4 - q.2)).sum() };
        let (p0, n0, got0) = pair_meander(&p, &n, 6.0, 2.0, 0.1, 0.0, &|_, _, _| true, &mut |_, _, _| true);
        assert!((got0 - 6.0).abs() < 1e-6 && (slot(&p0).min(slot(&n0)) - 0.205).abs() < 1e-6, "no rule: {} / {}", slot(&p0), slot(&n0));
        let (p1, n1, got1) = pair_meander(&p, &n, 6.0, 2.0, 0.1, 0.25, &|_, _, _| true, &mut |_, _, _| true);
        assert!((got1 - 6.0).abs() < 1e-6 && (len(&p1) - 18.0).abs() < 1e-6 && (len(&n1) - 18.0).abs() < 1e-6, "got {got1}, P {} N {}", len(&p1), len(&n1));
        assert!(slot(&p1) >= 0.25 && slot(&n1) >= 0.25, "P's legs {:.4} mm apart, N's {:.4}", slot(&p1), slot(&n1));
        // narrow members (0.075 mm, 0.2 mm apart): the outer legs of two bumps in a row stood 4 widths apart, 0.225
        let p = vec![(1usize, 0.0, 0.0, 12.0, 0.0, 0.075)];
        let n = vec![(1usize, 0.0, 0.2, 12.0, 0.2, 0.075)];
        let (p0, n0, _) = pair_meander(&p, &n, 9.0, 1.0, 0.09, 0.0, &|_, _, _| true, &mut |_, _, _| true);
        assert!(slot(&p0).min(slot(&n0)) < 0.25 - 1e-6, "no rule: {} / {}", slot(&p0), slot(&n0));
        let (p1, n1, got) = pair_meander(&p, &n, 9.0, 1.0, 0.09, 0.25, &|_, _, _| true, &mut |_, _, _| true);
        assert!(got > 8.9 && slot(&p1) >= 0.25 && slot(&n1) >= 0.25, "got {got}, P {:.4} N {:.4}", slot(&p1), slot(&n1));
    }

    #[test]
    fn a_group_s_meanders_keep_the_same_net_spacing() {
        // a 0.06 mm track: legs 0.3 mm apart leave 0.24 between their edges
        let member = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.06)];
        let (out, got) = meander_w(&member, 12.0, 1.5, 0.06, 0.0, &[], &|_| 1.0, &|_, _| true);
        assert!((got - 12.0).abs() < 1e-6 && (slot(&out) - 0.24).abs() < 1e-6, "no rule: {}", slot(&out));
        let (out, got) = meander_w(&member, 12.0, 1.5, 0.06, 0.25, &[], &|_| 1.0, &|_, _| true);
        assert!((got - 12.0).abs() < 1e-6 && slot(&out) >= 0.25, "legs {:.4} mm apart", slot(&out));
        // the net's own copper beside the run (a branch 0.7 mm above it, a fixed track 0.7 mm below): no bump comes
        // nearer to it than the spacing - without the rule the bumps cross both
        let own = vec![(0usize, 0.0, 0.7, 10.0, 0.7, 0.06), (0usize, 0.0, -0.7, 10.0, -0.7, 0.06)];
        let top = |s: &[Seg]| s.iter().map(|q| q.2.abs().max(q.4.abs())).fold(0.0, f64::max);
        let (out, _) = meander_w(&member, 12.0, 1.5, 0.06, 0.0, &own, &|_| 1.0, &|_, _| true);
        assert!(top(&out) > 1.4, "no rule: bumps {} mm tall", top(&out));
        let (out, got) = meander_w(&member, 12.0, 1.5, 0.06, 0.25, &own, &|_| 1.0, &|_, _| true);
        assert!(got > 1.0 && top(&out) <= 0.7 - 0.06 - 0.25 + 1e-9, "got {got}, bumps {:.3} mm tall beside the net's own tracks at 0.7", top(&out));
        // a second run of the member itself, 0.5 mm beside the first: the bumps of each keep the spacing from the
        // other run and from its bumps
        let two = vec![(0usize, 0.0, 0.0, 10.0, 0.0, 0.06), (0usize, 10.0, 0.0, 10.5, 0.5, 0.06), (0usize, 10.5, 0.5, 20.0, 0.5, 0.06)];
        let (out, got) = meander_w(&two, 30.0, 1.5, 0.06, 0.25, &[], &|_| 1.0, &|_, _| true);
        assert!(got > 20.0 && slot(&out) >= 0.25 - 1e-9, "got {got}, slot {:.4}", slot(&out));
    }

    #[test]
    fn a_pair_is_bent_as_one_and_keeps_its_distance_and_its_skew() {
        // P along y = 0, N 0.3 mm beside it, 10 mm side by side; N once listed the other way round
        let len = |s: &[Seg]| -> f64 { s.iter().map(|q| (q.3 - q.1).hypot(q.4 - q.2)).sum() };
        for n in [vec![(1usize, 0.0, 0.3, 10.0, 0.3, 0.1)], vec![(1usize, 10.0, 0.3, 0.0, 0.3, 0.1)]] {
            let p = vec![(1usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
            let (p2, n2, got) = pair_meander(&p, &n, 6.0, 2.0, 0.1, 0.0, &|_, _, _| true, &mut |_, _, _| true);
            assert!((got - 6.0).abs() < 1e-6, "got {got}");
            assert!((len(&p2) - 16.0).abs() < 1e-6 && (len(&n2) - 16.0).abs() < 1e-6, "P {} N {}", len(&p2), len(&n2));
            for s in [&p2, &n2] {
                for w in s.windows(2) {
                    assert!((w[0].3 - w[1].1).hypot(w[0].4 - w[1].2) < 1e-9, "one path end to end");
                }
            }
            // the members stay 0.3 mm apart all the way: never nearer, and every point of P has N that near (at the
            // outside of a 45 degree corner the mitre makes it 1.082 x 0.3)
            for q in &p2 {
                let k = ((q.3 - q.1).hypot(q.4 - q.2) / 0.01).ceil() as usize + 1;
                for t in 0..=k {
                    let f = t as f64 / k as f64;
                    let (x, y) = (q.1 + (q.3 - q.1) * f, q.2 + (q.4 - q.2) * f);
                    let d = n2.iter().map(|r| seg_dist(x, y, r.1, r.2, r.3, r.4)).fold(f64::MAX, f64::min);
                    assert!(d > 0.3 - 1e-6 && d < 0.3 * 1.0825, "P at ({x:.3}, {y:.3}): N {d:.4} mm away");
                }
            }
        }
    }

    #[test]
    fn a_pair_s_bumps_go_to_the_side_with_room_and_only_where_the_members_run_side_by_side() {
        let p = vec![(1usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
        let n = vec![(1usize, 0.0, 0.3, 10.0, 0.3, 0.1)];
        // nothing may go below y = -0.2 (P's free side): the bumps go to N's side, N outside
        let (p2, n2, got) = pair_meander(&p, &n, 6.0, 2.0, 0.1, 0.0, &|_, _, q| q.iter().all(|c| c.1 > -0.2), &mut |_, _, _| true);
        assert!((got - 6.0).abs() < 1e-6, "got {got}");
        assert!(p2.iter().chain(&n2).all(|q| q.2 > -0.2 && q.4 > -0.2));
        assert!(n2.iter().map(|q| q.2.max(q.4)).fold(0.0, f64::max) > p2.iter().map(|q| q.2.max(q.4)).fold(0.0, f64::max), "N is the outer member");
        // no room at all, members on different layers, members not parallel: nothing is bent
        let (p2, n2, got) = pair_meander(&p, &n, 6.0, 2.0, 0.1, 0.0, &|_, _, _| false, &mut |_, _, _| true);
        assert!(got == 0.0 && p2 == p && n2 == n);
        let (_, _, got) = pair_meander(&p, &[(2usize, 0.0, 0.3, 10.0, 0.3, 0.1)], 6.0, 2.0, 0.1, 0.0, &|_, _, _| true, &mut |_, _, _| true);
        assert_eq!(got, 0.0);
        let (_, _, got) = pair_meander(&p, &[(1usize, 0.0, 0.3, 10.0, 3.3, 0.1)], 6.0, 2.0, 0.1, 0.0, &|_, _, _| true, &mut |_, _, _| true);
        assert_eq!(got, 0.0);
    }

    #[test]
    fn a_bump_the_caller_turns_down_goes_to_the_other_side_or_lower() {
        let p = vec![(1usize, 0.0, 0.0, 10.0, 0.0, 0.1)];
        let n = vec![(1usize, 0.0, 0.3, 10.0, 0.3, 0.1)];
        let low = |s: &[Seg]| s.iter().map(|q| q.2.min(q.4)).fold(0.0, f64::min);
        let high = |s: &[Seg]| s.iter().map(|q| q.2.max(q.4)).fold(0.0, f64::max);
        // room on both sides, and the caller lets nothing stand that reaches below y = -0.8 (P's side, asked first):
        // the 2 mm bump there is turned down and the one as tall on N's side stands - not a lower one on P's side
        let mut asked = 0;
        let (p2, n2, got) = pair_meander(&p, &n, 6.0, 2.0, 0.1, 0.0, &|_, _, _| true, &mut |_, pp, np| {
            asked += 1;
            pp.iter().chain(np).all(|c| c.1 > -0.8)
        });
        assert!((got - 6.0).abs() < 1e-6 && asked == 4, "got {got}, asked {asked}");
        assert!(low(&p2) > -1e-9 && low(&n2) > -1e-9 && high(&n2) > 2.0, "low {} / {}, high {}", low(&p2), low(&n2), high(&n2));
        // N's side closed by copper: on P's side the bumps are asked at 2, 1 and 0.5 mm, and the 0.5 mm ones stand
        let mut heard: Vec<f64> = Vec::new();
        let (p2, _, got) = pair_meander(&p, &n, 6.0, 2.0, 0.1, 0.0, &|_, _, q| q.iter().all(|c| c.1 < 0.6), &mut |_, pp, np| {
            heard.push(pp.iter().chain(np).map(|c| c.1).fold(0.0, f64::min));
            *heard.last().unwrap() > -0.8
        });
        assert!(heard.len() >= 3 && (heard[0] + 2.0).abs() < 1e-9 && (heard[1] + 1.0).abs() < 1e-9 && (heard[2] + 0.5).abs() < 1e-9, "{heard:?}");
        assert!((low(&p2) + 0.5).abs() < 1e-9 && got > 3.0 && got < 6.0 - 1e-6, "low {}, got {got}", low(&p2));
    }

    #[test]
    fn a_long_run_is_not_turned_by_a_step_at_its_end_and_a_staircase_of_short_steps_still_is_pulled_straight() {
        let all = |_: usize, _: &[(f64, f64)]| true;
        // 40 mm straight, one cell (0.025) to the side, 0.5 mm on: the step's end lies 0.025 off the run's line, within
        // the 0.04 tolerance - the chord to it took the run along (0.025 mm over 40 mm)
        let run = vec![(0usize, 0.0, 0.0, 0.0, 40.0, 0.1), (0, 0.0, 40.0, 0.025, 40.025, 0.1), (0, 0.025, 40.025, 0.025, 40.5, 0.1)];
        let s = straighten(&run, 0.04, &all);
        assert!(s.contains(&run[0]), "the run as it was: {s:?}");
        assert!(s.iter().all(|q| (q.3 - q.1).hypot(q.4 - q.2) < STRAIGHT_KEEP || (q.1 - q.3).abs() < 1e-9), "no long piece off its line: {s:?}");
        // a run between two staircases: the staircases are pulled straight up to the run's ends, the run stands
        let mut st: Vec<Seg> = Vec::new();
        let (mut x, mut y) = (0.0, 0.0);
        let step = |st: &mut Vec<Seg>, len: f64, x: &mut f64, y: &mut f64| {
            st.push((0, *x, *y, *x, *y + len, 0.1));
            st.push((0, *x, *y + len, *x + 0.025, *y + len + 0.025, 0.1));
            (*x, *y) = (*x + 0.025, *y + len + 0.025);
        };
        for _ in 0..4 {
            step(&mut st, 0.5, &mut x, &mut y);
        }
        let run_at = st.len();
        step(&mut st, 10.0, &mut x, &mut y);
        for _ in 0..4 {
            step(&mut st, 0.5, &mut x, &mut y);
        }
        let s = straighten(&st, 0.04, &all);
        assert!(s.contains(&st[run_at]), "the 10 mm run as it was: {s:?}");
        assert!(s.len() <= 5, "each staircase one or two pieces, not eight: {} pieces {s:?}", s.len());
        assert!((s[0].1, s[0].2) == (0.0, 0.0) && (s[0].3 - st[run_at].1).abs() < 1e-9 && (s[0].4 - st[run_at].2).abs() < 1e-9, "the first staircase is one piece up to the run: {s:?}");
    }

    #[test]
    fn a_dangling_end_is_not_counted() {
        let p: Pad = serde_json::from_value(serde_json::json!({"ref": "U1", "num": "1", "net": "A", "pos": [0.0, 0.0], "layers": [0],
            "polys": [[[0], [[[-0.2, -0.2], [0.2, -0.2], [0.2, 0.2], [-0.2, 0.2]]]]], "drill": null})).unwrap();
        let q: Pad = serde_json::from_value(serde_json::json!({"ref": "U2", "num": "1", "net": "A", "pos": [5.0, 0.0], "layers": [0],
            "polys": [[[0], [[[4.8, -0.2], [5.2, -0.2], [5.2, 0.2], [4.8, 0.2]]]]], "drill": null})).unwrap();
        // pad to pad 5 mm, plus a 1 mm stub off the middle that ends nowhere
        let segs = vec![(0usize, 0.0, 0.0, 5.0, 0.0, 0.1), (0, 2.5, 0.0, 2.5, 1.0, 0.1)];
        let l = trimmed_len(segs, &[], &[&p, &q]);
        assert!((l - 5.0).abs() < 1e-6, "{l}");
    }
}
