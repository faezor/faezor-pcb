//! Pruning: copper of a routed net that joins nothing, as KiCad's DRC would flag it after the refill - vias that touch
//! the net's copper on fewer than two layers (unused escape fan-out vias), track ends that touch nothing (pulled back to
//! the last contact, or dropped). The predicted zone fills (fill.rs) count as copper. New copper is pruned in the
//! solution; fixed copper is dropped for plane nets, and of the other routed nets a fixed via the routing left unused
//! (pcbr_apply --trim pulls their fixed stubs back, it removes no via), and listed for pcbr_apply ("drop_tracks",
//! "drop_vias").

use crate::geom::seg_dist;
use crate::model::Pad;
use crate::skew::pad_dist;

pub type Seg = (usize, f64, f64, f64, f64, f64); // copper layer, x1, y1, x2, y2, width

/// one net's copper for pruning
pub struct NetCu<'a> {
    pub segs: Vec<(Seg, bool)>,              // (segment, fixed)
    pub vias: Vec<((f64, f64), f64, usize, usize, bool)>, // (centre, radius, top layer, bottom layer, fixed)
    pub pads: Vec<&'a Pad>,
    /// per copper layer the net's predicted fill cells (sorted lists, one per zone)
    pub fills: Vec<Vec<&'a [u32]>>,
    pub grid: (usize, f64, f64, f64), // (w, res, x0, y0)
    pub h: usize,
}

impl NetCu<'_> {
    fn in_fill(&self, l: usize, x: f64, y: f64) -> bool {
        let (w, res, x0, y0) = self.grid;
        let (ix, iy) = (((x - x0) / res).round() as i64, ((y - y0) / res).round() as i64);
        if ix < 0 || iy < 0 || ix as usize >= w || iy as usize >= self.h || l >= self.fills.len() {
            return false;
        }
        // the cell or one of its 4 neighbours (the fill's edge lies within half a cell of a cell centre)
        [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dy)| {
            let (xx, yy) = (ix + dx, iy + dy);
            xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < self.h && {
                let c = (yy as usize * w + xx as usize) as u32;
                self.fills[l].iter().any(|f| f.binary_search(&c).is_ok())
            }
        })
    }

    /// does a point on layer l touch the net's copper other than segment `skip`?
    fn touches(&self, l: usize, x: f64, y: f64, pr: f64, skip: usize) -> bool {
        self.segs.iter().enumerate().any(|(j, (o, _))| j != skip && o.0 == l && seg_dist(x, y, o.1, o.2, o.3, o.4) <= o.5 / 2.0 + pr)
            || self.vias.iter().any(|v| l >= v.2 && l <= v.3 && (x - v.0 .0).hypot(y - v.0 .1) <= v.1 + pr)
            || self.pads.iter().any(|p| pad_dist(p, l, x, y) <= pr)
            || self.in_fill(l, x, y)
    }
}

/// prune in place; returns (new vias dropped, new segments dropped or shortened, fixed segments dropped, fixed vias
/// dropped). `prune_fixed`: fixed copper may go too (plane nets). `fixed_vias`: fixed vias may go (a routed net
/// without a zone: an escape via the build placed and the route did not take - board G b7i: 20 of them under the
/// radar chips, each a "via is not connected or connected on only one layer" in KiCad's DRC and a hole in the supply
/// areas. A net with a zone keeps its vias: one that misses its area is the area's fault, and the report's).
pub fn prune(cu: &mut NetCu, prune_fixed: bool, fixed_vias: bool) -> (usize, usize, Vec<Seg>, Vec<(f64, f64)>) {
    let (mut nv, mut ns) = (0, 0);
    let (mut dseg, mut dvia) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        let mut changed = false;
        // vias touching the net's copper on fewer than two layers
        for k in 0..cu.vias.len() {
            let ((x, y), r, top, bot, fixed) = cu.vias[k];
            if fixed && !prune_fixed && !fixed_vias {
                continue;
            }
            let mut layers = 0;
            for l in top..=bot {
                let hit = cu.segs.iter().any(|(o, _)| o.0 == l && seg_dist(x, y, o.1, o.2, o.3, o.4) <= o.5 / 2.0 + r)
                    || cu.pads.iter().any(|p| pad_dist(p, l, x, y) <= r)
                    || cu.in_fill(l, x, y);
                if hit {
                    layers += 1;
                }
            }
            if layers < 2 {
                // copper that met only in the via's disk on that one layer stays joined: every track end inside the
                // disk is carried on to the via's centre first (board-a p6: a route that began inside its escape via,
                // on the stub's layer, lost everything back to the connector when the via went)
                let mut bridges: Vec<Seg> = Vec::new();
                for (o, _) in cu.segs.iter() {
                    if o.0 < top || o.0 > bot {
                        continue;
                    }
                    for (ex, ey) in [(o.1, o.2), (o.3, o.4)] {
                        let d = (ex - x).hypot(ey - y);
                        if d > 1e-6 && d <= r {
                            bridges.push((o.0, ex, ey, x, y, o.5));
                        }
                    }
                }
                cu.segs.extend(bridges.into_iter().map(|b| (b, false)));
                cu.vias.remove(k);
                if fixed {
                    dvia.push((x, y));
                } else {
                    nv += 1;
                }
                changed = true;
                break;
            }
        }
        if changed {
            continue;
        }
        // track ends that touch nothing: pulled back to the farthest contact along the segment, or dropped
        'segs: for i in 0..cu.segs.len() {
            let (s, fixed) = cu.segs[i];
            if fixed && !prune_fixed {
                continue;
            }
            for e in 0..2 {
                let (ex, ey) = if e == 0 { (s.1, s.2) } else { (s.3, s.4) };
                let pr = s.5 / 4.0;
                if cu.touches(s.0, ex, ey, pr, i) {
                    continue;
                }
                let (a, b) = if e == 0 { ((s.3, s.4), (s.1, s.2)) } else { ((s.1, s.2), (s.3, s.4)) };
                let l2 = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).max(1e-12);
                let mut best: Option<f64> = None;
                let pts = cu.segs.iter().enumerate().filter(|(j, (o, _))| *j != i && o.0 == s.0)
                    .flat_map(|(_, (o, _))| [(o.1, o.2), (o.3, o.4)]).chain(cu.vias.iter().filter(|v| s.0 >= v.2 && s.0 <= v.3).map(|v| v.0));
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
                if fixed {
                    // fixed copper is only dropped whole, and only when nothing touches it anywhere along it
                    let along = (0..=8).any(|k| {
                        let f = k as f64 / 8.0;
                        let (x, y) = (s.1 + f * (s.3 - s.1), s.2 + f * (s.4 - s.2));
                        cu.pads.iter().any(|p| pad_dist(p, s.0, x, y) <= s.5 / 2.0) || cu.in_fill(s.0, x, y)
                    });
                    if best.is_none() && !along {
                        dseg.push(s);
                        cu.segs.remove(i);
                        changed = true;
                        break 'segs;
                    }
                    continue;
                }
                if let Some(t) = best {
                    let nq = (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
                    if e == 0 {
                        cu.segs[i].0 .1 = nq.0;
                        cu.segs[i].0 .2 = nq.1;
                    } else {
                        cu.segs[i].0 .3 = nq.0;
                        cu.segs[i].0 .4 = nq.1;
                    }
                    ns += 1;
                    changed = true;
                    break 'segs;
                }
                // its free end touches nothing, and nothing along it: dropped (a stub off a pad as well)
                cu.segs.remove(i);
                ns += 1;
                changed = true;
                break 'segs;
            }
        }
        if !changed {
            break;
        }
    }
    (nv, ns, dseg, dvia)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(x: f64, y: f64) -> Pad {
        let h = 0.2;
        serde_json::from_value(serde_json::json!({"ref": "U1", "num": "1", "net": "A", "pos": [x, y], "layers": [0],
            "polys": [[[0], [[[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]]]]], "drill": null})).unwrap()
    }

    #[test]
    fn a_via_on_one_layer_and_its_stub_go() {
        // pad (0,0) - track to (2,0) - via there that nothing else touches; a track pad - pad (0,0)-(0,3) stays
        let (p1, p2) = (pad(0.0, 0.0), pad(0.0, 3.0));
        let mut cu = NetCu {
            segs: vec![((0, 0.0, 0.0, 2.0, 0.0, 0.1), false), ((0, 0.0, 0.0, 0.0, 3.0, 0.1), false)],
            vias: vec![((2.0, 0.0), 0.175, 0, 1, false)],
            pads: vec![&p1, &p2],
            fills: vec![Vec::new(), Vec::new()],
            grid: (100, 0.05, -1.0, -1.0),
            h: 100,
        };
        let (nv, ns, dseg, dvia) = prune(&mut cu, false, false);
        assert_eq!(nv, 1, "the via joins copper on one layer only");
        assert!(ns >= 1, "the stub to it dangles then");
        assert_eq!(cu.segs.len(), 1);
        assert!(dseg.is_empty() && dvia.is_empty());
    }

    #[test]
    fn copper_that_met_in_a_dropped_via_stays_joined() {
        // a stub from pad (0,0) ends at the via (2,0); the route on to pad (5,0) starts inside the via's disk at
        // (2.1,0) on the same layer: the via joins one layer only and goes, the two stay joined through a bridge
        let (p1, p2) = (pad(0.0, 0.0), pad(5.0, 0.0));
        let mut cu = NetCu {
            segs: vec![((0, 0.0, 0.0, 2.0, 0.0, 0.1), false), ((0, 2.1, 0.0, 5.0, 0.0, 0.1), false)],
            vias: vec![((2.0, 0.0), 0.175, 0, 1, false)],
            pads: vec![&p1, &p2],
            fills: vec![Vec::new(), Vec::new()],
            grid: (200, 0.05, -1.0, -1.0),
            h: 100,
        };
        let (nv, _, _, _) = prune(&mut cu, false, false);
        assert_eq!(nv, 1);
        let len: f64 = cu.segs.iter().map(|(s, _)| (s.3 - s.1).hypot(s.4 - s.2)).sum();
        assert!((len - 5.0).abs() < 1e-6, "pad to pad still joined, nothing lost: {len}");
    }

    #[test]
    fn a_via_joining_two_layers_stays() {
        let p1 = pad(0.0, 0.0);
        let p2: Pad = serde_json::from_value(serde_json::json!({"ref": "U2", "num": "1", "net": "A", "pos": [4.0, 0.0], "layers": [1],
            "polys": [[[1], [[[3.8, -0.2], [4.2, -0.2], [4.2, 0.2], [3.8, 0.2]]]]], "drill": null})).unwrap();
        let mut cu = NetCu {
            segs: vec![((0, 0.0, 0.0, 2.0, 0.0, 0.1), false), ((1, 2.0, 0.0, 4.0, 0.0, 0.1), false)],
            vias: vec![((2.0, 0.0), 0.175, 0, 1, false)],
            pads: vec![&p1, &p2],
            fills: vec![Vec::new(), Vec::new()],
            grid: (100, 0.05, -1.0, -1.0),
            h: 100,
        };
        let (nv, ns, _, _) = prune(&mut cu, false, false);
        assert_eq!((nv, ns), (0, 0));
    }

    #[test]
    fn a_fixed_via_the_route_left_unused_goes_only_where_fixed_vias_may() {
        // the board's own via in pad (0,0); the route runs on that pad's layer to pad (3,0)
        let (p1, p2) = (pad(0.0, 0.0), pad(3.0, 0.0));
        let cu = || NetCu {
            segs: vec![((0, 0.0, 0.0, 3.0, 0.0, 0.1), false)],
            vias: vec![((0.0, 0.0), 0.125, 0, 1, true)],
            pads: vec![&p1, &p2],
            fills: vec![Vec::new(), Vec::new()],
            grid: (100, 0.05, -1.0, -1.0),
            h: 100,
        };
        let mut a = cu();
        let (nv, ns, dseg, dvia) = prune(&mut a, false, false);
        assert_eq!((nv, ns, dseg.len(), dvia.len()), (0, 0, 0, 0), "fixed copper stays");
        let mut b = cu();
        let (nv, ns, dseg, dvia) = prune(&mut b, false, true);
        assert_eq!((nv, ns, dseg.len()), (0, 0, 0), "nothing new goes, no fixed track either");
        assert_eq!(dvia, vec![(0.0, 0.0)], "the unused fixed via is listed for pcbr_apply");
        assert_eq!(b.segs.len(), 1, "the route stays");
    }
}
