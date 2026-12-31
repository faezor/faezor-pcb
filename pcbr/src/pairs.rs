//! Differential pairs: the coupled middle of a pair is ONE fat net in the negotiation (centreline width 2w + gap over
//! both members, a via pair as one disk of via_pitch + via_d), between two ports just clear of the members' own copper
//! at both ends. After routing, the centreline is offset into the P and N tracks (per-layer width / gap from the
//! impedance solve, a narrower neck near the ends) with a via pair at every layer change. The members' breakouts
//! (stub end / pad -> offset line end) are routed afterwards as ordinary nets (main.rs phase 0b). A port is never
//! taken where the neck fits but cannot leave (a pocket between ball vias): see `setup`.

use crate::field::{Fields, Grid};
use crate::route::{Node, Route};
use serde::Deserialize;

#[derive(Deserialize, Clone)]
pub struct PairSpec {
    pub p: String,
    pub n: String,
    /// per routing layer (index into route_layers): member width / gap; 0 = layer not allowed
    pub w: Vec<f64>,
    pub gap: Vec<f64>,
    pub via_pitch: f64,
    pub max_skew: f64,
    pub neck_w: f64,
    pub neck_gap: f64,
    pub neck_len: f64,
    /// the neck's length at the end that stands at a part, by the part's reference ({"U28": 6.9}): a pair whose port
    /// lies deep in one part's pin field needs a long neck there and none of that at its other end. An end not named
    /// keeps neck_len
    #[serde(default)]
    pub neck_at: std::collections::HashMap<String, f64>,
    /// what a member may run apart from its mate, mm (routes.yaml class `max_uncoupled`: the limit tools/lencheck.py
    /// judges the routed board by, asked after phase 0b). None: 5 mm or 10 % of the pair's longer member, the larger
    #[serde(default)]
    pub max_uncoupled: Option<f64>,
    #[serde(default)]
    pub after: Option<String>,
    /// the parts (by reference; "C1+C2" for a station of two parts, one per member) the pair's line runs from and to, in order along it: a pair whose members pass through
    /// pads on the way (an AC coupling capacitor, a connector's twin pins, an ESD clamp beside the line, a bias resistor)
    /// has more than two islands per member and is no pair for `setup`. With stations it is planned station by station
    /// (station_legs): each leg a pair plan between two consecutive stations; a pad that is at no station, or the second
    /// pad of a part at a station (a USB-C receptacle's mirrored pin), stays an island of its member and is joined by the
    /// members' own routes (phase 0b), as the shortest stub. Empty: as before
    #[serde(default)]
    pub stations: Vec<String>,
}

pub const MARGIN: f64 = 0.03; // offset corners reach a little past 2w + gap
/// the pair has left the place its port stands in when it gets this far beyond its neck's length from its tip (mm), or
/// half the way to the pair's other end
const OPEN_R: f64 = 1.0;

/// where a plan's search starts: out of the port along the leave direction, at the first of 12, 8, 16, 6, 20, 4 cells
/// where the neck fits, else at the port; and the direction's index in route::DIRS
/// How far a pair's neck reaches from its port, in the steps of the neck zone's measure (3 a straight cell, 4 a diagonal
/// one: main.rs neck_zone): the pair's neck length, and at least to the tip its plan's search starts from. One rule for
/// the port test (setup), the plan's search (the fat net's neck zone) and the drawn pair (emit).
pub fn neck_reach(neck_cells: f64, port: (i32, i32), tip: (i32, i32)) -> i32 {
    let (dx, dy) = ((tip.0 - port.0).abs(), (tip.1 - port.1).abs());
    ((neck_cells * 3.0) as i32).max(3 * dx.max(dy) + dx.min(dy) + 3)
}

pub fn tip_of(g: &Grid, f: &Fields, port: (u8, i32, i32), u: (f64, f64), r_neck_units: u16) -> ((u8, i32, i32), u8) {
    let d = (0..8u8).max_by(|&a, &b| {
        let (ax_, ay_) = crate::route::DIRS[a as usize];
        let (bx_, by_) = crate::route::DIRS[b as usize];
        let da = (ax_ as f64 * u.0 + ay_ as f64 * u.1) / ((ax_ * ax_ + ay_ * ay_) as f64).sqrt();
        let db = (bx_ as f64 * u.0 + by_ as f64 * u.1) / ((bx_ * bx_ + by_ * by_) as f64).sqrt();
        da.partial_cmp(&db).unwrap()
    }).unwrap();
    let (dx, dy) = crate::route::DIRS[d as usize];
    let (l, px, py) = port;
    for k in [12, 8, 16, 6, 20, 4] {
        let (tx, ty) = (px + dx * k, py + dy * k);
        if tx >= 0 && ty >= 0 && tx < g.w as i32 && ty < g.h as i32 && f.at(g, l as usize, tx as usize, ty as usize).d1 >= r_neck_units {
            return ((l, tx, ty), d);
        }
    }
    (port, d)
}

pub struct End {
    pub ap: (f64, f64), // P attachment (mm)
    pub an: (f64, f64),
    pub lp: u8, // their routing layers
    pub ln: u8,
    pub port: (u8, i32, i32), // routing layer, cell
    pub u: (f64, f64),        // direction the pair leaves in (towards the other end)
    pub pp: (f64, f64),       // P / N offset points at the port (breakout stub ends, coupled tracks start there)
    pub pnn: (f64, f64),
    /// 0: the port is the first place the neck fits; 1: taken past a pocket (a place the neck fits and cannot leave);
    /// 2: in a pocket, nothing else in reach
    pub pocket: u8,
}

pub struct Pair {
    pub spec: PairSpec,
    pub ends: [End; 2],
    /// the neck's length at each end whose part the spec names (PairSpec.neck_at), mm; None: the pair's neck_len
    pub neck_at: [Option<f64>; 2],
    /// breakout stubs reserved before routing: (member is P, routing layer, a, b) straight from the member's
    /// attachment point to its offset point at the port
    pub stubs: Vec<(bool, u8, (f64, f64), (f64, f64))>,
    /// +1: P on the left of the travel direction end 0 -> end 1, -1: right
    pub side: f64,
    /// the P side at end 1 disagrees with end 0 (the pinout needs a crossover)
    pub crossed: bool,
    /// per end: the port lies on the pads' own layer and a member's straight way from its pad to it crosses other
    /// copper - no stub is reserved there, and nothing says yet that the members can reach the port at all
    /// (board G t44q, SS_RX at U36: the port 1.65 mm off in front of the next pair's pins, the straight ways
    /// over two other pins; the pair's plan had no path)
    pub blocked: [bool; 2],
    /// (index, count) of this plan among its pair's legs: a pair whose members have fixed via pairs between their ends
    /// is planned leg by leg (split_legs); (0, 1) for every other pair
    pub leg: (usize, usize),
}

pub fn centroid(g: &Grid, is: &[(u8, u32)]) -> (f64, f64) {
    let (mut sx, mut sy) = (0.0, 0.0);
    for &(_, c) in is {
        let (x, y) = g.mm((c as usize % g.w) as i32, (c as usize / g.w) as i32);
        sx += x;
        sy += y;
    }
    (sx / is.len() as f64, sy / is.len() as f64)
}

/// the island's cell nearest to `to` on the layers of `lmask`: (layer, x, y). A via's land is the same cell on every layer, so
/// on the via the layers tie: the first one found wins, unless `prefer` (a mask of layers) holds one of the tied layers and
/// not the one found first - the end of a plan on a via takes the layer the plan comes from (the other end's)
fn nearest(g: &Grid, is: &[(u8, u32)], to: (f64, f64), lmask: u32, prefer: u32) -> Option<(u8, f64, f64)> {
    let mut best: Option<(f64, u8, f64, f64)> = None;
    for &(l, c) in is {
        if (lmask >> l) & 1 == 0 {
            continue;
        }
        let (x, y) = g.mm((c as usize % g.w) as i32, (c as usize / g.w) as i32);
        let d = (x - to.0).hypot(y - to.1);
        let take = best.map_or(true, |b| {
            let nearer = d < b.0 - if prefer == 0 { 0.0 } else { TIE };
            let preferred_tie = prefer != 0 && (d - b.0).abs() <= TIE && (prefer >> l) & 1 == 1 && (prefer >> b.1) & 1 == 0;
            nearer || preferred_tie
        });
        if take {
            best = Some((d, l, x, y));
        }
    }
    best.map(|b| (b.1, b.2, b.3))
}

/// two cells of one island at the same distance (mm): the same place on two layers
const TIE: f64 = 1e-9;

/// the two ends of a pair from the members' islands (2 each), with ports; None (and why) if it cannot be a pair.
/// `pair_ends`: where the ends of all the board's pairs lie (their P islands' centres)
#[allow(clippy::too_many_arguments)]
pub fn setup(g: &Grid, f: &Fields, sp: &PairSpec, ip: &[Vec<(u8, u32)>], inn: &[Vec<(u8, u32)>], r_neck_units: u16, r_full_units: u16,
             neck_cells: f64, neck_at: &[((f64, f64), f64)], lmask: u32, clr_q: f64, own_lab: &dyn Fn(&str) -> u16, tend_p: &[(u8, f64, f64)], tend_n: &[(u8, f64, f64)],
             pair_ends: &[(f64, f64)]) -> Result<Pair, String> {
    let mut ip: Vec<&Vec<(u8, u32)>> = ip.iter().filter(|i| !i.is_empty()).collect();
    let inn: Vec<&Vec<(u8, u32)>> = inn.iter().filter(|i| !i.is_empty()).collect();
    if ip.len() != 2 || inn.len() != 2 {
        return Err(format!("{} / {} islands (need 2 / 2)", ip.len(), inn.len()));
    }
    // end 0 is chosen by where the ends lie, not by which the board file lists first: the plan's search starts at end 0
    // and the P / N sides are taken from it, so one board got other plans when a rebuild listed the pads in another
    // order (board G: 10 of 16 LVDS pairs changed direction between two builds). End 0 is the end with more pair
    // ends within HUB_R of it (the part the pairs converge on), then the smaller (y, x). Radar board, 22 pairs, phase 0:
    // from the FPGA 5 plans left in conflict after 136 s; from the radar chips 9 after 57 rounds and 800 s; as the pads
    // were listed (mixed) 5 after 232 s
    const HUB_R: f64 = 10.0;
    let key = |i: &[(u8, u32)]| -> (std::cmp::Reverse<usize>, i64, i64) {
        let c = centroid(g, i);
        let near = pair_ends.iter().filter(|e| (e.0 - c.0).hypot(e.1 - c.1) < HUB_R).count();
        (std::cmp::Reverse(near), (c.1 / g.res).round() as i64, (c.0 / g.res).round() as i64)
    };
    if key(ip[1]) < key(ip[0]) {
        ip.swap(0, 1);
    }
    // an end's own neck length (neck_at: the P pads at the parts the spec names, with their lengths): a pad belongs to
    // the end whose P island lies nearer to it
    let mut nat: [Option<f64>; 2] = [None, None];
    for &(q, len) in neck_at {
        let dist = |i: &[(u8, u32)]| i.iter().map(|&(_, c)| {
            let (x, y) = g.mm((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            (x - q.0).hypot(y - q.1)
        }).fold(f64::INFINITY, f64::min);
        let k = if dist(ip[0]) <= dist(ip[1]) { 0 } else { 1 };
        nat[k] = Some(nat[k].map_or(len, |l: f64| l.max(len)));
    }
    let cp: Vec<(f64, f64)> = ip.iter().map(|i| centroid(g, i)).collect();
    let cn: Vec<(f64, f64)> = inn.iter().map(|i| centroid(g, i)).collect();
    let d = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let (n0, n1) = if d(cp[0], cn[0]) + d(cp[1], cn[1]) <= d(cp[0], cn[1]) + d(cp[1], cn[0]) { (0, 1) } else { (1, 0) };
    let mids = [((cp[0].0 + cn[n0].0) / 2.0, (cp[0].1 + cn[n0].1) / 2.0), ((cp[1].0 + cn[n1].0) / 2.0, (cp[1].1 + cn[n1].1) / 2.0)];
    // an end on a via (a leg's end at a fixed via pair, or a via in a pad) is the same cell on every layer: the attachment
    // takes the layer the other end is on (its first-pass layers), so the plan arrives on the layer it leaves its other
    // end on and needs no layer change of its own (a via it does not have is no way: via_cost_mult inf)
    let inn_of = [n0, n1];
    let first_layers: Vec<u32> = (0..2).map(|k| {
        [nearest(g, ip[k], mids[1 - k], lmask, 0), nearest(g, inn[inn_of[k]], mids[1 - k], lmask, 0)]
            .iter().flatten().fold(0u32, |m, a| m | 1 << a.0)
    }).collect();
    let mut ends = Vec::new();
    for k in 0..2 {
        let other = mids[1 - k];
        let prefer = first_layers[1 - k];
        let (lp, mut apx, mut apy) = nearest(g, ip[k], other, lmask, prefer).ok_or("P end off the pair's layers")?;
        let (ln, mut anx, mut any) = nearest(g, inn[inn_of[k]], other, lmask, prefer).ok_or("N end off the pair's layers")?;
        // an fixed stub ends here: attach at its centreline end (a cell at the edge of its copper would make the
        // breakout stick out past it)
        let snap = |l: u8, x: f64, y: f64, te: &[(u8, f64, f64)]| -> Option<(f64, f64)> {
            te.iter().filter(|e| e.0 == l).map(|e| (e.1, e.2)).min_by(|a, b| {
                (a.0 - x).hypot(a.1 - y).partial_cmp(&(b.0 - x).hypot(b.1 - y)).unwrap()
            }).filter(|e| (e.0 - x).hypot(e.1 - y) < 0.15)
        };
        let (sp_, sn_) = (snap(lp, apx, apy, tend_p), snap(ln, anx, any, tend_n));
        if let Some(q) = sp_ { (apx, apy) = q; }
        if let Some(q) = sn_ { (anx, any) = q; }
        let pad_p = sp_.is_none();
        let pad_n = sn_.is_none();
        let m = ((apx + anx) / 2.0, (apy + any) / 2.0);
        let (ux, uy) = (other.0 - m.0, other.1 - m.1);
        let ul = ux.hypot(uy).max(1e-9);
        let uo = (ux / ul, uy / ul);
        // the pair leaves perpendicular to its P-N axis at the pins (towards the other end): the breakout stubs then run
        // straight out of their own pins, side by side
        let ax = (apx - anx, apy - any);
        let al = ax.0.hypot(ax.1).max(1e-9);
        let pn_ = (-ax.1 / al, ax.0 / al);
        let u = if pn_.0 * uo.0 + pn_.1 * uo.1 >= 0.0 { pn_ } else { (-pn_.0, -pn_.1) };
        let (apx, apy) = if pad_p { (apx - 0.06 * u.0, apy - 0.06 * u.1) } else { (apx, apy) };
        let (anx, any) = if pad_n { (anx - 0.06 * u.0, any - 0.06 * u.1) } else { (anx, any) };
        let m = ((apx + anx) / 2.0, (apy + any) / 2.0);
        // port: walk from the attachment midpoint towards the other end (then fanned by up to 60 degrees) until the fat
        // neck fits clear of all copper (the members' own included); on the attachment layer, else any pair layer.
        // A place where the neck fits and that it cannot leave is no port: between four ball vias 0.8 mm apart under a
        // hole clearance of 0.2 the neck fits in the middle and passes between no two of them (board G b11i: the
        // four LVDS pairs of chip 1 had their ports in such pockets and no plan). The walk goes on past a pocket, then
        // wider (to the P-N axis and round to the back); the pair then leaves the way the walk found, and phase 0b
        // brings each member to the port as a single track
        let nck = nat[k].map_or(neck_cells, |l| l / g.res); // this end's neck length, cells
        let fits = |l: u8, ix: i32, iy: i32| -> bool {
            ix >= 0 && iy >= 0 && ix < g.w as i32 && iy < g.h as i32 && f.at(g, l as usize, ix as usize, iy as usize).d1 >= r_neck_units
        };
        let half = d(mids[0], mids[1]) / 2.0 / g.res;
        let mut dead: std::collections::HashSet<(u8, i32, i32)> = std::collections::HashSet::new();
        // the plan's own rule, from the tip its search starts at: at neck width as far from the port as the neck is long
        // (the plan's neck zone: neck_reach), at full width from there - a channel only the neck fits in is no way out
        // beyond the neck's length. Left: OPEN_R past the neck zone, or half the way to the other end. A layer
        // change counts wherever the pair fits on both layers (a via pair asks for more room: the test errs towards
        // keeping a port)
        let mut leaves = |l: u8, ix: i32, iy: i32, uc: (f64, f64)| -> bool {
            if dead.contains(&(l, ix, iy)) {
                return false;
            }
            let ((tl, tx, ty), _) = tip_of(g, f, (l, ix, iy), uc, r_neck_units);
            let open_r = (nck + OPEN_R / g.res).min(half).max(1.0);
            let reach = neck_reach(nck, (ix, iy), (tx, ty));
            let goes = |cl: u8, x: i32, y: i32| -> Option<bool> {
                if !fits(cl, x, y) {
                    return None;
                }
                let (dx, dy) = ((x - ix).abs(), (y - iy).abs());
                let in_zone = 3 * dx.max(dy) + dx.min(dy) <= reach;
                Some(in_zone || f.at(g, cl as usize, x as usize, y as usize).d1 >= r_full_units)
            };
            let mut cut = false; // the neck fits farther on, beyond its length: no pocket whatever the tip
            let mut seen = std::collections::HashSet::from([(tl, tx, ty)]);
            let mut q = std::collections::VecDeque::from([(tl, tx, ty)]);
            while let Some((cl, x, y)) = q.pop_front() {
                if ((x - ix) as f64).hypot((y - iy) as f64) >= open_r {
                    return true;
                }
                let mut next: Vec<(u8, i32, i32)> = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)].iter().map(|&(dx, dy)| (cl, x + dx, y + dy)).collect();
                next.extend((0..f.nl as u8).filter(|&l2| l2 != cl && (lmask >> l2) & 1 == 1).map(|l2| (l2, x, y)));
                for c in next {
                    match goes(c.0, c.1, c.2) {
                        Some(true) => {
                            if seen.insert(c) {
                                q.push_back(c);
                            }
                        }
                        Some(false) => cut = true,
                        None => {}
                    }
                }
            }
            if !cut {
                dead.extend(seen);
                dead.insert((l, ix, iy));
            }
            false
        };
        let snap = |v: (f64, f64)| -> (f64, f64) {
            let a = (v.1.atan2(v.0) / std::f64::consts::FRAC_PI_4).round() * std::f64::consts::FRAC_PI_4;
            (a.cos(), a.sin())
        };
        let mut port: Option<((u8, i32, i32), (f64, f64))> = None;
        let mut in_pocket: Option<(u8, i32, i32)> = None;
        // the attachment layer over the whole search range first (the members' breakouts stay on it), then the others
        let mut ls: Vec<u8> = vec![lp];
        ls.extend((0..f.nl as u8).filter(|&l| l != lp && (lmask >> l) & 1 == 1));
        const FAN: [f64; 9] = [0.0, 15.0, -15.0, 30.0, -30.0, 45.0, -45.0, 60.0, -60.0];
        const WIDE: [f64; 13] = [75.0, -75.0, 90.0, -90.0, 105.0, -105.0, 120.0, -120.0, 135.0, -135.0, 150.0, -150.0, 180.0];
        'search: for fan in [&FAN[..], &WIDE[..]] {
            for &l in &ls {
                for step in 0..100 {
                    let t = step as f64 * g.res;
                    for &ang in fan {
                        let (c, s) = (ang.to_radians().cos(), ang.to_radians().sin());
                        let v = (u.0 * c - u.1 * s, u.0 * s + u.1 * c);
                        let (qx, qy) = (m.0 + v.0 * t, m.1 + v.1 * t);
                        let (ix, iy) = (((qx - g.x0) / g.res).round() as i32, ((qy - g.y0) / g.res).round() as i32);
                        if !fits(l, ix, iy) {
                            continue;
                        }
                        // past a pocket the pair leaves along the walk's direction (to the nearest 45 degrees), not
                        // across its axis
                        let uc = if in_pocket.is_some() { snap(v) } else { u };
                        if leaves(l, ix, iy, uc) {
                            port = Some(((l, ix, iy), uc));
                            break 'search;
                        }
                        in_pocket.get_or_insert((l, ix, iy));
                    }
                }
            }
            if in_pocket.is_none() {
                break; // the neck fits nowhere in the fan: no port, as before (the wide fan is for pockets only)
            }
        }
        let (port, u, pocket) = match (port, in_pocket) {
            (Some((p, _)), None) => (p, u, 0u8),
            (Some((p, uc)), Some(_)) => (p, uc, 1u8),
            // nothing but pockets in reach: the port as it was (the plan says that it has no path)
            (None, Some(p)) => (p, u, 2u8),
            (None, None) => return Err("no room for a port".into()),
        };
        ends.push(End { ap: (apx, apy), an: (anx, any), lp, ln, port, u, pp: (0.0, 0.0), pnn: (0.0, 0.0), pocket });
    }
    let cross = |u: (f64, f64), v: (f64, f64)| u.0 * v.1 - u.1 * v.0;
    // travel end 0 -> end 1: at end 0 along u0, at end 1 along -u1
    // (an end that leaves along its P-N axis - past a pocket, straight out over its own outer pin - has no side of its
    // own: 0, the other end's side holds)
    let sg = |c: f64| if c.abs() < 1e-9 { 0.0 } else { c.signum() };
    let s0 = sg(cross(ends[0].u, (ends[0].ap.0 - ends[0].an.0, ends[0].ap.1 - ends[0].an.1)));
    let u1 = (-ends[1].u.0, -ends[1].u.1);
    let s1 = sg(cross(u1, (ends[1].ap.0 - ends[1].an.0, ends[1].ap.1 - ends[1].an.1)));
    let side = if s0 != 0.0 { s0 } else if s1 != 0.0 { s1 } else { 1.0 };
    let dn0 = (sp.neck_w + sp.neck_gap) / 2.0;
    for (k, e) in ends.iter_mut().enumerate() {
        let pm = g.mm(e.port.1, e.port.2);
        let t = if k == 0 { e.u } else { (-e.u.0, -e.u.1) };
        let lt = (-t.1, t.0);
        e.pp = (pm.0 + side * dn0 * lt.0, pm.1 + side * dn0 * lt.1);
        e.pnn = (pm.0 - side * dn0 * lt.0, pm.1 - side * dn0 * lt.1);
    }
    let e1 = ends.pop().unwrap();
    let e0 = ends.pop().unwrap();
    // breakout stubs: attachment point -> offset point at the port (same layer only), clear of all other copper
    let mut stubs = Vec::new();
    let mut blocked = [false; 2];
    let r_stub = crate::field::DQ * (sp.neck_w / 2.0 + clr_q) / g.res;
    let dn = (sp.neck_w + sp.neck_gap) / 2.0;
    let _ = dn;
    for (k, e) in [&e0, &e1].iter().enumerate() {
        let (pl, _px, _py) = e.port;
        let (pp, pn) = (e.pp, e.pnn);
        let clear = |a: (f64, f64), b: (f64, f64), own: &str| -> bool {
            let _ = own;
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            let n = (len / 0.01).ceil() as usize + 1;
            (0..=n).all(|i| {
                let f_ = i as f64 / n as f64;
                let (x, y) = (a.0 + (b.0 - a.0) * f_, a.1 + (b.1 - a.1) * f_);
                let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h && {
                    let lf = f.at(g, pl as usize, ix as usize, iy as usize);
                    // deep inside own copper: the stub adds nothing there
                    (lf.lab == own_lab(own) && lf.d1 == 0 && i * 10 < n)
                        || (lf.foreign(own_lab(own)).min(f.keep(pl as usize, g.t(ix as usize, iy as usize))) as f64) >= r_stub
                }
            })
        };
        let seg_gap = crate::geom::seg_dist(e.ap.0, e.ap.1, pn.0, pn.1, e.an.0, e.an.1)
            .min(crate::geom::seg_dist(pp.0, pp.1, e.an.0, e.an.1, pn.0, pn.1))
            .min(crate::geom::seg_dist(e.an.0, e.an.1, e.ap.0, e.ap.1, pp.0, pp.1))
            .min(crate::geom::seg_dist(pn.0, pn.1, e.ap.0, e.ap.1, pp.0, pp.1));
        let (c1, c2) = (clear(e.ap, pp, &sp.p), clear(e.an, pn, &sp.n));
        if std::env::var("PCBR_PAIR_DEBUG").is_ok() {
            for (a, b, own) in [(e.ap, pp, &sp.p), (e.an, pn, &sp.n)] {
                let len = (b.0 - a.0).hypot(b.1 - a.1);
                let n = (len / 0.01).ceil() as usize + 1;
                let mut worst = (u16::MAX, 0.0, 0.0, 0u16);
                for i in 0..=n {
                    let f_ = i as f64 / n as f64;
                    let (x, y) = (a.0 + (b.0 - a.0) * f_, a.1 + (b.1 - a.1) * f_);
                    let (ix, iy) = (((x - g.x0) / g.res).round() as usize, ((y - g.y0) / g.res).round() as usize);
                    let lf = f.at(g, pl as usize, ix, iy);
                    let d = lf.foreign(own_lab(own));
                    if d < worst.0 {
                        worst = (d, x, y, lf.lab);
                    }
                }
                eprintln!("    {own}: min foreign {:.3} mm at ({:.3},{:.3}) nearest label {} (need {:.3})", worst.0 as f64 / crate::field::DQ * g.res,
                          worst.1, worst.2, worst.3, r_stub / crate::field::DQ * g.res);
            }
            eprintln!("  pair {} end {}: layers {} {} port {}, ap {:?} -> {:?} clear {}, an {:?} -> {:?} clear {}, gap {:.3}",
                      sp.p, k, e.lp, e.ln, pl, e.ap, pp, c1, e.an, pn, c2, seg_gap);
        }
        blocked[k] = e.lp == pl && e.ln == pl && !(c1 && c2);
        if e.lp == pl && e.ln == pl && c1 && c2 && seg_gap >= sp.neck_w + clr_q {
            stubs.push((true, pl, e.ap, pp));
            stubs.push((false, pl, e.an, pn));
        }
    }
    Ok(Pair { spec: sp.clone(), ends: [e0, e1], neck_at: nat, stubs, side, crossed: s0 != 0.0 && s1 != 0.0 && s0 != s1, blocked,
              leg: (0, 1) })
}

/// most legs a pair is split into (MAX_LEGS - 1 fixed via pairs between its ends)
pub const MAX_LEGS: usize = 4;

/// A pair whose members have fixed via pairs between their ends - the board's script laid them, they carry no pad - is
/// a chain end A - via pair - ... - end B. A plan runs between two ends, and the members' islands there are not two but
/// two plus the vias: here the chain is cut into legs, each a pair of two islands per member (A - first via pair, first -
/// second, ..., last - B), planned one by one. The fixed vias are the pair's layer changes: no leg needs a via of its
/// own (via_cost_mult inf is no obstacle), and the plans meet at them - each leg's end at a via takes the layer its other
/// end is on (setup, `nearest`). None when the islands do not form such a chain: a member with other than two ends of
/// pads or other copper (islands that are not just vias), the members' via counts differing, a via of one member with no
/// via of the other within 1.5 via pitches, more than MAX_LEGS - 1 via pairs. (island lists per member as setup gets them;
/// vias_*: the fixed vias of each member's net, via_r: their land's radius)
pub fn split_legs(g: &Grid, ip: &[Vec<(u8, u32)>], inn: &[Vec<(u8, u32)>], vias_p: &[(f64, f64)], vias_n: &[(f64, f64)], via_r: f64,
                  pitch: f64) -> Option<Vec<(Vec<Vec<(u8, u32)>>, Vec<Vec<(u8, u32)>>)>> {
    let via_only = |is: &Vec<(u8, u32)>, vs: &[(f64, f64)]| -> bool {
        is.iter().all(|&(_, c)| {
            let (x, y) = g.mm((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            vs.iter().any(|v| (x - v.0).hypot(y - v.1) <= via_r + 1.5 * g.res)
        })
    };
    let split = |is: &[Vec<(u8, u32)>], vs: &[(f64, f64)]| -> (Vec<Vec<(u8, u32)>>, Vec<Vec<(u8, u32)>>) {
        is.iter().filter(|i| !i.is_empty()).cloned().partition(|i| !via_only(i, vs))
    };
    let (ends_p, vp) = split(ip, vias_p);
    let (ends_n, vn) = split(inn, vias_n);
    if ends_p.len() != 2 || ends_n.len() != 2 || vp.is_empty() || vp.len() != vn.len() || vp.len() + 1 > MAX_LEGS {
        return None;
    }
    let d = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let cen = |i: &Vec<(u8, u32)>| centroid(g, i);
    // the chain from P's end with the smaller (y, x) - not the one the board file lists first, so that a rebuild that lists
    // the pads in another order plans the same legs (as setup's choice of end 0); N's end nearer to it starts N's chain
    let mut ends_p = ends_p;
    let key = |i: &Vec<(u8, u32)>| { let c = cen(i); ((c.1 / g.res).round() as i64, (c.0 / g.res).round() as i64) };
    ends_p.sort_by_key(|i| key(i));
    let a_p = cen(&ends_p[0]);
    let mut vp = vp;
    vp.sort_by(|x, y| d(a_p, cen(x)).partial_cmp(&d(a_p, cen(y))).unwrap());
    let (a_n, b_n) = if d(a_p, cen(&ends_n[0])) <= d(a_p, cen(&ends_n[1])) { (0, 1) } else { (1, 0) };
    let mut left_n = vn;
    let mut nodes_p = vec![ends_p[0].clone()];
    let mut nodes_n = vec![ends_n[a_n].clone()];
    for v in vp {
        let k = (0..left_n.len()).min_by(|&i, &j| d(cen(&v), cen(&left_n[i])).partial_cmp(&d(cen(&v), cen(&left_n[j]))).unwrap())?;
        if d(cen(&v), cen(&left_n[k])) > 1.5 * pitch {
            return None;
        }
        nodes_p.push(v);
        nodes_n.push(left_n.remove(k));
    }
    nodes_p.push(ends_p[1].clone());
    nodes_n.push(ends_n[b_n].clone());
    Some((0..nodes_p.len() - 1).map(|i| (vec![nodes_p[i].clone(), nodes_p[i + 1].clone()], vec![nodes_n[i].clone(), nodes_n[i + 1].clone()])).collect())
}

/// a pad of a pair member as the station test needs it: the part, the pad's number (for the message), its centre and the
/// routing layers (indices into the spec's route_layers) it has copper on
pub struct StationPad<'a> {
    pub refdes: &'a str,
    pub num: &'a str,
    pub pos: (f64, f64),
    pub layers: Vec<u8>,
}

/// how far a pad's centre may lie from the cells of the island it belongs to, mm: a pad's own cells cover its centre
const STATION_PAD_REACH: f64 = 0.35;

/// the island of each station for one member: per station (in the order of `stations`) the indices into `is` of the
/// islands that hold one of the member's pads at that part - two when a part has two pads of the net that nothing joins
/// (a USB-C receptacle's A6 / B6, a connector's twin pins), one when something does. Err (with the reason) when a part
/// has no pad of the net, or a pad has no copper on a routing layer: such a spec is wrong, not a pair to be left alone
pub fn station_islands(g: &Grid, is: &[Vec<(u8, u32)>], pads: &[StationPad], stations: &[String], net: &str) -> Result<Vec<Vec<usize>>, String> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); stations.len()];
    for p in pads {
        // a station of two parts (the AC coupling capacitors of a line, one per member) is written "C1+C2"
        let Some(k) = stations.iter().position(|s| s.split('+').any(|r| r == p.refdes)) else { continue };
        let dist = |isl: &[(u8, u32)]| -> f64 {
            isl.iter().filter(|&&(l, _)| p.layers.contains(&l)).map(|&(_, c)| {
                let (x, y) = g.mm((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                (x - p.pos.0).hypot(y - p.pos.1)
            }).fold(f64::INFINITY, f64::min)
        };
        let best = (0..is.len()).filter(|&i| !is[i].is_empty()).map(|i| (dist(&is[i]), i)).min_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        match best {
            Some((d, i)) if d <= STATION_PAD_REACH => {
                if !out[k].contains(&i) {
                    out[k].push(i);
                }
            }
            _ => return Err(format!("pad {}.{} of {} has no copper on a routing layer", p.refdes, p.num, net)),
        }
    }
    for (k, s) in stations.iter().enumerate() {
        if out[k].is_empty() {
            return Err(format!("station {} has no pad of {}", s, net));
        }
    }
    Ok(out)
}

/// one leg of a pair planned station by station: the two islands of P and the two of N it runs between
pub type Leg = (Vec<Vec<(u8, u32)>>, Vec<Vec<(u8, u32)>>);

/// A pair planned station by station: the line runs from station to station (the parts of PairSpec.stations, in order),
/// each leg a plan between two islands of each member, as split_legs makes them between fixed via pairs. A station
/// holds the island(s) of P and of N that have a pad at that part (station_islands); where there are several the leg
/// takes the P islands of its two stations that lie nearest to each other, and at each station the N island nearest to
/// that P island. The islands no leg ends on are not lost: they stay islands of their member and its route joins them.
/// A pad that sits between the legs' ends (an ESD clamp 9 mm off the line) is such an island, joined by the shortest
/// stub - the legs are the pair's coupled copper and nothing else. Err when two consecutive stations come to one island
/// of a member (a part's pads joined to the next part's by copper the board already has: no leg between them)
pub fn station_legs(g: &Grid, ip: &[Vec<(u8, u32)>], inn: &[Vec<(u8, u32)>], st_p: &[Vec<usize>], st_n: &[Vec<usize>]) -> Result<Vec<Leg>, String> {
    if st_p.len() < 2 || st_p.len() != st_n.len() || st_p.len() > MAX_LEGS + 1 {
        return Err(format!("{} stations (need 2 to {})", st_p.len(), MAX_LEGS + 1));
    }
    let d = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let cp: Vec<(f64, f64)> = ip.iter().map(|i| if i.is_empty() { (f64::NAN, f64::NAN) } else { centroid(g, i) }).collect();
    let cn: Vec<(f64, f64)> = inn.iter().map(|i| if i.is_empty() { (f64::NAN, f64::NAN) } else { centroid(g, i) }).collect();
    let mut legs = Vec::new();
    for k in 0..st_p.len() - 1 {
        let mut best: Option<(f64, usize, usize)> = None;
        for &a in &st_p[k] {
            for &b in &st_p[k + 1] {
                let dd = d(cp[a], cp[b]);
                if a != b && best.is_none_or(|q| dd < q.0) {
                    best = Some((dd, a, b));
                }
            }
        }
        let Some((_, pa, pb)) = best else { return Err(format!("stations {} and {} are one island of P", k + 1, k + 2)) };
        let near = |cands: &[usize], to: (f64, f64)| -> usize {
            *cands.iter().min_by(|&&x, &&y| d(cn[x], to).partial_cmp(&d(cn[y], to)).unwrap()).unwrap()
        };
        let (na, nb) = (near(&st_n[k], cp[pa]), near(&st_n[k + 1], cp[pb]));
        if na == nb {
            return Err(format!("stations {} and {} are one island of N", k + 1, k + 2));
        }
        legs.push((vec![ip[pa].clone(), ip[pb].clone()], vec![inn[na].clone(), inn[nb].clone()]));
    }
    Ok(legs)
}

/// P / N geometry of a routed pair: tracks (routing layer, a, b, width) and vias per member
pub struct Emitted {
    pub tp: Vec<(u8, (f64, f64), (f64, f64), f64)>,
    pub tn: Vec<(u8, (f64, f64), (f64, f64), f64)>,
    pub vp: Vec<(f64, f64)>,
    pub vn: Vec<(f64, f64)>,
}

fn unit(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx.hypot(dy).max(1e-12);
    (dx / l, dy / l)
}

fn left(u: (f64, f64)) -> (f64, f64) {
    (-u.1, u.0)
}

/// how far both members' lines are moved to the same side so that they come to lie the right number of cells apart.
/// Each member is routed on the cells nearest to its line, and the planned centreline runs through cell centres: the
/// two are then an even number of cells apart, whatever the pitch - 10 for a pitch of 10.84 cells (0.121 / 0.150 on a
/// 0.025 mm grid: 0.250 instead of 0.271 mm, the gap 14 % short). Where the pitch is nearer to an odd number, half a
/// cell to the side puts one member a cell farther out and leaves the other: 11 cells. On a diagonal the same shift
/// gives the nearest count of its finer steps
pub fn grid_shift(pitch: f64, res: f64) -> f64 {
    let hc = pitch / 2.0 / res;
    if (hc - hc.round()).abs() >= 0.25 { res / 2.0 } else { 0.0 }
}

/// polyline offset with a per-vertex distance (mitre joins; bends are 45 / 90 degrees)
fn offset_var(pts: &[(f64, f64)], ds: &[f64]) -> Vec<(f64, f64)> {
    let ns: Vec<(f64, f64)> = pts.windows(2).map(|w| left(unit(w[0], w[1]))).collect();
    let mut out = Vec::with_capacity(pts.len());
    for (i, q) in pts.iter().enumerate() {
        let m = if i == 0 {
            ns[0]
        } else if i == pts.len() - 1 {
            ns[ns.len() - 1]
        } else {
            let (n1, n2) = (ns[i - 1], ns[i]);
            let k = 1.0 + n1.0 * n2.0 + n1.1 * n2.1;
            if k > 1e-6 { ((n1.0 + n2.0) / k, (n1.1 + n2.1) / k) } else { n1 }
        };
        out.push((q.0 + ds[i] * m.0, q.1 + ds[i] * m.1));
    }
    out
}

pub fn emit(g: &Grid, pr: &Pair, route: &Route) -> Result<Emitted, String> {
    if route.paths.len() != 1 || route.paths[0].len() < 2 {
        return Err(format!("expected one centreline, got {} paths", route.paths.len()));
    }
    let mut path: Vec<Node> = route.paths[0].clone();
    // start at end 0
    let p0 = pr.ends[0].port;
    let d0 = |n: &Node| ((n.x - p0.1) as f64).hypot((n.y - p0.2) as f64);
    if d0(&path[0]) > d0(&path[path.len() - 1]) {
        path.reverse();
    }
    if std::env::var("PCBR_DUMP_PAIRS").is_ok() {
        for i in 0..path.len().saturating_sub(1) {
            if path[i].l != path[i + 1].l {
                let lo = i.saturating_sub(3);
                let hi = (i + 4).min(path.len());
                eprintln!("  {} via at node {}: {:?}", pr.spec.p, i, &path[lo..hi].iter().map(|n| (n.l, n.x, n.y)).collect::<Vec<_>>());
            }
        }
    }
    if std::env::var("PCBR_DUMP_PAIRS").is_ok() {
        eprintln!("  {} path head {:?} tail {:?} ports {:?} side {}", pr.spec.p, &path[..path.len().min(16)].iter().map(|n| (n.l, n.x, n.y)).collect::<Vec<_>>(),
                  &path[path.len().saturating_sub(6)..].iter().map(|n| (n.l, n.x, n.y)).collect::<Vec<_>>(), (pr.ends[0].port, pr.ends[1].port), pr.side);
    }
    let mm = |n: &Node| g.mm(n.x, n.y);
    let ports = [g.mm(pr.ends[0].port.1, pr.ends[0].port.2), g.mm(pr.ends[1].port.1, pr.ends[1].port.2)];
    let tips = [mm(&path[0]), mm(&path[path.len() - 1])];
    // the straight port -> tip pieces: the centreline runs port 0 -> tip 0 -> ... -> tip 1 -> port 1
    let mut path = path;
    let (l0, l1) = (path[0].l, path[path.len() - 1].l);
    let to_cell = |q: (f64, f64)| (((q.0 - g.x0) / g.res).round() as i32, ((q.1 - g.y0) / g.res).round() as i32);
    let c0 = to_cell(ports[0]);
    let c1 = to_cell(ports[1]);
    if (c0.0, c0.1) != (path[0].x, path[0].y) {
        path.insert(0, Node { l: l0, x: c0.0, y: c0.1, narrow: true });
    }
    if (c1.0, c1.1) != (path[path.len() - 1].x, path[path.len() - 1].y) {
        path.push(Node { l: l1, x: c1.0, y: c1.1, narrow: true });
    }
    let sp = &pr.spec;
    // the neck: within the pair's neck length of a port, and at least as far as the tip (the plan's neck zone, neck_reach;
    // a pair without a neck of its own has none drawn)
    // An end the spec names (neck_at) has its own length
    let nlen: Vec<f64> = (0..2).map(|i| {
        let own = pr.neck_at[i].unwrap_or(sp.neck_len);
        if own > 0.0 { own.max((ports[i].0 - tips[i].0).hypot(ports[i].1 - tips[i].1) + g.res) } else { 0.0 }
    }).collect();
    let near_end = |q: (f64, f64)| (0..2).any(|i| (ports[i].0 - q.0).hypot(ports[i].1 - q.1) < nlen[i]);
    // layer runs: simplified to their corner points
    let mut runs: Vec<(u8, Vec<(f64, f64)>)> = Vec::new();
    for (i, nd) in path.iter().enumerate() {
        let q = mm(nd);
        match runs.last_mut() {
            Some((l, pts)) if *l == nd.l => {
                // drop collinear middle points
                if pts.len() >= 2 {
                    let a = pts[pts.len() - 2];
                    let b = pts[pts.len() - 1];
                    let c1 = (b.0 - a.0) * (q.1 - b.1) - (b.1 - a.1) * (q.0 - b.0);
                    if c1.abs() < 1e-9 && ((b.0 - a.0) * (q.0 - b.0) + (b.1 - a.1) * (q.1 - b.1)) > 0.0 {
                        pts.pop();
                    }
                }
                pts.push(q);
            }
            _ => {
                let _ = i;
                runs.push((nd.l, vec![q]));
            }
        }
    }
    // a run of one point between two vias cannot be offset: extend it by the via pair's axis (rare)
    let mut out = Emitted { tp: vec![], tn: vec![], vp: vec![], vn: vec![] };
    let s = pr.side;
    let mut prev_via: Option<((f64, f64), (f64, f64))> = None;
    let nr = runs.len();
    for ri in 0..nr {
        let (l, pts) = &runs[ri];
        let l = *l;
        let li = l as usize;
        let (w, gap) = (sp.w[li], sp.gap[li]);
        let geom = |q: (f64, f64)| if near_end(q) { (sp.neck_w, sp.neck_gap) } else { (w, gap) };
        // densify so the neck -> normal transition happens where it should
        let mut dp: Vec<(f64, f64)> = vec![pts[0]];
        for wv in pts.windows(2) {
            let (a, b) = (wv[0], wv[1]);
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            let k = ((len / 0.2).ceil() as usize).max(1);
            for j in 1..=k {
                dp.push((a.0 + (b.0 - a.0) * j as f64 / k as f64, a.1 + (b.1 - a.1) * j as f64 / k as f64));
            }
        }
        let mut sides: [Vec<(f64, f64)>; 2] = [Vec::new(), Vec::new()];
        let mut widths: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
        for (k, sg) in [s, -s].iter().enumerate() {
            let mut line = if dp.len() >= 2 {
                let ds: Vec<f64> = dp.iter().map(|&q| {
                    let (ww, gg) = geom(q);
                    sg * (ww + gg) / 2.0 + grid_shift(ww + gg, g.res)
                }).collect();
                offset_var(&dp, &ds)
            } else {
                Vec::new()
            };
            let mut ws: Vec<f64> = dp.windows(2).map(|wv| if near_end(wv[0]) || near_end(wv[1]) { sp.neck_w } else { w }).collect();
            if let Some((vpp, vnn)) = prev_via {
                line.insert(0, if k == 0 { vpp } else { vnn });
                ws.insert(0, geom(dp[0]).0);
            }
            sides[k] = line;
            widths[k] = ws;
        }
        if ri + 1 < nr {
            // via pair across the path at the layer change
            let v = *pts.last().unwrap();
            let nxt = &runs[ri + 1].1;
            let uin = if pts.len() > 1 { unit(pts[pts.len() - 2], v) } else if nxt.len() > 1 { unit(v, nxt[1]) } else { (1.0, 0.0) };
            let uout = if nxt.len() > 1 { unit(nxt[0], nxt[1]) } else { uin };
            let um = if (uin.0 + uout.0).abs() + (uin.1 + uout.1).abs() > 1e-6 { unit((0.0, 0.0), (uin.0 + uout.0, uin.1 + uout.1)) } else { uin };
            let nl = left(um);
            let h = sp.via_pitch / 2.0;
            let vpp = (v.0 + s * h * nl.0, v.1 + s * h * nl.1);
            let vnn = (v.0 - s * h * nl.0, v.1 - s * h * nl.1);
            for (k, pos) in [vpp, vnn].iter().enumerate() {
                let wlast = *widths[k].last().unwrap_or(&w);
                sides[k].push(*pos);
                widths[k].push(wlast);
            }
            if std::env::var("PCBR_DUMP_PAIRS").is_ok() {
                eprintln!("  {} via pair at {:?}: uin {:?} uout {:?} P {:?} N {:?}", sp.p, v, uin, uout, vpp, vnn);
            }
            out.vp.push(vpp);
            out.vn.push(vnn);
            prev_via = Some((vpp, vnn));
        }
        // the members start / end at the breakout stub ends (a short jog when the centreline leaves the port turning)
        if ri == 0 {
            sides[0].insert(0, pr.ends[0].pp);
            sides[1].insert(0, pr.ends[0].pnn);
            widths[0].insert(0, sp.neck_w);
            widths[1].insert(0, sp.neck_w);
        }
        if ri + 1 == nr {
            sides[0].push(pr.ends[1].pp);
            sides[1].push(pr.ends[1].pnn);
            widths[0].push(sp.neck_w);
            widths[1].push(sp.neck_w);
        }
        for k in 0..2 {
            let line = &sides[k];
            for (j, wv) in line.windows(2).enumerate() {
                if (wv[0].0 - wv[1].0).hypot(wv[0].1 - wv[1].1) < 1e-4 {
                    continue;
                }
                let wd = widths[k].get(j).copied().unwrap_or(w);
                let seg = (l, wv[0], wv[1], wd);
                if k == 0 { out.tp.push(seg) } else { out.tn.push(seg) }
            }
        }
    }
    Ok(out)
}

pub fn length(t: &[(u8, (f64, f64), (f64, f64), f64)]) -> f64 {
    t.iter().map(|s| (s.2 .0 - s.1 .0).hypot(s.2 .1 - s.1 .1)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_lines_move_half_a_cell_where_the_pitch_is_nearer_to_an_odd_number_of_cells() {
        assert_eq!(grid_shift(0.271, 0.025), 0.0125); // 10.84 cells: 11, not 10
        assert_eq!(grid_shift(0.295, 0.025), 0.0); // 11.8: 12
        assert_eq!(grid_shift(0.260, 0.025), 0.0); // 10.4: 10
        assert_eq!(grid_shift(0.19, 0.025), 0.0); // 7.6: 8
        assert_eq!(grid_shift(0.30, 0.05), 0.0); // 6
        assert_eq!(grid_shift(0.25, 0.05), 0.025); // 5
    }

    fn grid() -> Grid {
        Grid { w: 100, h: 100, res: 0.1, x0: 0.0, y0: 0.0 }
    }

    /// the cells within r mm of (x, y) on the given layers
    fn disk(g: &Grid, x: f64, y: f64, r: f64, layers: &[u8]) -> Vec<(u8, u32)> {
        let mut out = Vec::new();
        for cy in 0..g.h {
            for cx in 0..g.w {
                let (px, py) = g.mm(cx as i32, cy as i32);
                if (px - x).hypot(py - y) <= r {
                    out.extend(layers.iter().map(|&l| (l, (cy * g.w + cx) as u32)));
                }
            }
        }
        out
    }

    #[test]
    fn the_end_of_a_plan_on_a_via_takes_the_layer_the_other_end_is_on() {
        let g = grid();
        // a via's land: the same cells on three layers - the layers tie
        let via = disk(&g, 5.0, 5.0, 0.2, &[0, 1, 2]);
        let east = (9.0, 5.0);
        let lay = |prefer: u32| nearest(&g, &via, east, 0b111, prefer).unwrap().0;
        assert_eq!(lay(0), via[0].0, "no preference: the first cell found, as before");
        assert_eq!(lay(0b100), 2, "the other end is on layer 2");
        assert_eq!(lay(0b010), 1);
        assert_eq!(lay(0b101), via[0].0, "the layer found first is preferred already: it stays");
        // a layer off the pair's own never wins
        assert_eq!(nearest(&g, &via, east, 0b011, 0b100).unwrap().0, via[0].0);
        // a cell nearer on another layer beats the preference
        let mut isl = via.clone();
        isl.push((1, 50 * 100 + 53)); // (5.3, 5.0): 0.1 nearer than the via's nearest cell (5.2, 5.0)
        assert_eq!(nearest(&g, &isl, east, 0b111, 0b100).unwrap().0, 1, "a nearer cell is not a tie");
    }

    #[test]
    fn a_pair_with_fixed_via_pairs_between_its_ends_is_cut_into_legs() {
        let g = grid();
        let (pa, pb) = (disk(&g, 1.0, 5.0, 0.4, &[0]), disk(&g, 9.0, 5.0, 0.4, &[1]));
        let (na, nb) = (disk(&g, 1.0, 5.8, 0.4, &[0]), disk(&g, 9.0, 5.8, 0.4, &[1]));
        let (vp, vn) = (disk(&g, 5.0, 5.0, 0.225, &[0, 1]), disk(&g, 5.0, 5.8, 0.225, &[0, 1]));
        let (vps, vns) = ([(5.0, 5.0)], [(5.0, 5.8)]);
        // the islands as the board lists them: any order
        let legs = split_legs(&g, &[vp.clone(), pb.clone(), pa.clone()], &[nb.clone(), vn.clone(), na.clone()], &vps, &vns, 0.225, 0.8).unwrap();
        assert_eq!(legs.len(), 2);
        let c = |i: &Vec<(u8, u32)>| centroid(&g, i);
        // leg 1: end A - the via pair, leg 2: the via pair - end B, each member's islands with its own kind
        assert!((c(&legs[0].0[0]).0 - 1.0).abs() < 0.2 && (c(&legs[0].0[1]).0 - 5.0).abs() < 0.2, "P leg 1: {:?}", legs[0].0.iter().map(c).collect::<Vec<_>>());
        assert!((c(&legs[1].0[0]).0 - 5.0).abs() < 0.2 && (c(&legs[1].0[1]).0 - 9.0).abs() < 0.2);
        for l in &legs {
            assert!((c(&l.0[0]).1 - 5.0).abs() < 0.2 && (c(&l.1[0]).1 - 5.8).abs() < 0.2, "P on its own row, N on its: {:?} {:?}", c(&l.0[0]), c(&l.1[0]));
            assert!((c(&l.0[1]).1 - 5.0).abs() < 0.2 && (c(&l.1[1]).1 - 5.8).abs() < 0.2);
        }
        // N's chain starts at the end nearer to P's first one, whatever order N's islands come in
        assert!((c(&legs[0].1[0]).0 - 1.0).abs() < 0.2);
        // two via pairs: three legs, the nearer first
        let (vp2, vn2) = (disk(&g, 7.0, 5.0, 0.225, &[0, 1]), disk(&g, 7.0, 5.8, 0.225, &[0, 1]));
        let legs = split_legs(&g, &[pa.clone(), vp2.clone(), vp.clone(), pb.clone()], &[na.clone(), vn2.clone(), vn.clone(), nb.clone()],
                              &[(5.0, 5.0), (7.0, 5.0)], &[(5.0, 5.8), (7.0, 5.8)], 0.225, 0.8).unwrap();
        assert_eq!(legs.len(), 3);
        assert!((c(&legs[1].0[0]).0 - 5.0).abs() < 0.2 && (c(&legs[1].0[1]).0 - 7.0).abs() < 0.2);
    }

    #[test]
    fn islands_that_are_no_chain_of_via_pairs_are_left_to_setup() {
        let g = grid();
        let (pa, pb) = (disk(&g, 1.0, 5.0, 0.4, &[0]), disk(&g, 9.0, 5.0, 0.4, &[1]));
        let (na, nb) = (disk(&g, 1.0, 5.8, 0.4, &[0]), disk(&g, 9.0, 5.8, 0.4, &[1]));
        let (vp, vn) = (disk(&g, 5.0, 5.0, 0.225, &[0, 1]), disk(&g, 5.0, 5.8, 0.225, &[0, 1]));
        let (vps, vns) = ([(5.0, 5.0)], [(5.0, 5.8)]);
        // two islands each: nothing to cut
        assert!(split_legs(&g, &[pa.clone(), pb.clone()], &[na.clone(), nb.clone()], &vps, &vns, 0.225, 0.8).is_none());
        // a via on P's side only
        assert!(split_legs(&g, &[pa.clone(), vp.clone(), pb.clone()], &[na.clone(), nb.clone()], &vps, &[], 0.225, 0.8).is_none());
        // N's via is no mate of P's: 3 mm away
        let far = disk(&g, 5.0, 8.8, 0.225, &[0, 1]);
        assert!(split_legs(&g, &[pa.clone(), vp.clone(), pb.clone()], &[na.clone(), far, nb.clone()], &vps, &[(5.0, 8.8)], 0.225, 0.8).is_none());
        // three islands that are not vias (a stub of track beside the via): the vias are not alone on their island
        let stub = disk(&g, 5.0, 5.0, 0.8, &[0, 1]);
        assert!(split_legs(&g, &[pa.clone(), stub, pb.clone()], &[na.clone(), vn.clone(), nb.clone()], &vps, &vns, 0.225, 0.8).is_none());
        // a chain longer than MAX_LEGS
        let mut ip = vec![pa.clone(), pb.clone()];
        let mut inn = vec![na.clone(), nb.clone()];
        let (mut vps, mut vns) = (vec![], vec![]);
        for k in 0..MAX_LEGS {
            let x = 3.0 + k as f64;
            ip.push(disk(&g, x, 5.0, 0.225, &[0, 1]));
            inn.push(disk(&g, x, 5.8, 0.225, &[0, 1]));
            vps.push((x, 5.0));
            vns.push((x, 5.8));
        }
        assert!(split_legs(&g, &ip, &inn, &vps, &vns, 0.225, 0.8).is_none());
    }
    fn pad<'a>(refdes: &'a str, num: &'a str, x: f64, y: f64, layers: &[u8]) -> StationPad<'a> {
        StationPad { refdes, num, pos: (x, y), layers: layers.to_vec() }
    }

    #[test]
    fn a_pair_with_stations_is_cut_into_one_leg_a_station_pair_and_the_pads_off_the_line_are_left_out() {
        let g = grid();
        // P: two pads at J (the second 1.3 mm behind the first), one at K, one at an ESD clamp E 4 mm off the line
        let ip = vec![disk(&g, 1.0, 5.0, 0.3, &[0]), disk(&g, 0.2, 5.3, 0.3, &[0]), disk(&g, 9.0, 5.0, 0.3, &[0]), disk(&g, 5.0, 9.0, 0.3, &[0])];
        let inn = vec![disk(&g, 1.0, 6.0, 0.3, &[0]), disk(&g, 0.2, 5.7, 0.3, &[0]), disk(&g, 9.0, 6.0, 0.3, &[0]), disk(&g, 5.5, 9.0, 0.3, &[0])];
        let pads = |p: bool| -> Vec<StationPad<'static>> {
            let d = if p { 0.0 } else { 1.0 };
            vec![pad("J", "A6", 1.0, 5.0 + d, &[0]), pad("J", "B6", 0.2, 5.3 + 0.4 * d, &[0]), pad("K", "1", 9.0, 5.0 + d, &[0]), pad("E", "1", 5.0 + 0.5 * d, 9.0, &[0])]
        };
        let st: Vec<String> = ["J", "K"].iter().map(|s| s.to_string()).collect();
        let sp_ = station_islands(&g, &ip, &pads(true), &st, "P").unwrap();
        let sn_ = station_islands(&g, &inn, &pads(false), &st, "N").unwrap();
        assert_eq!(sp_, vec![vec![0, 1], vec![2]], "J holds two P islands, K one; E is at no station");
        assert_eq!(sn_, vec![vec![0, 1], vec![2]]);
        let legs = station_legs(&g, &ip, &inn, &sp_, &sn_).unwrap();
        assert_eq!(legs.len(), 1);
        let c = |i: &Vec<(u8, u32)>| centroid(&g, i);
        // the leg takes J's pad nearer to K (x 1.0, not 0.2) and N's pad beside it
        assert!((c(&legs[0].0[0]).0 - 1.0).abs() < 0.2 && (c(&legs[0].0[1]).0 - 9.0).abs() < 0.2, "P: {:?}", legs[0].0.iter().map(c).collect::<Vec<_>>());
        assert!((c(&legs[0].1[0]).0 - 1.0).abs() < 0.2 && (c(&legs[0].1[0]).1 - 6.0).abs() < 0.2, "N at J: {:?}", c(&legs[0].1[0]));
        assert!((c(&legs[0].1[1]).0 - 9.0).abs() < 0.2);
        // three stations: two legs, the middle one's pads end the first and start the second
        let ip3 = vec![ip[0].clone(), disk(&g, 5.0, 5.0, 0.3, &[0]), ip[2].clone()];
        let in3 = vec![inn[0].clone(), disk(&g, 5.0, 6.0, 0.3, &[0]), inn[2].clone()];
        let st3: Vec<String> = ["J", "M", "K"].iter().map(|s| s.to_string()).collect();
        let legs = station_legs(&g, &ip3, &in3, &[vec![0], vec![1], vec![2]], &[vec![0], vec![1], vec![2]]).unwrap();
        assert_eq!(legs.len(), 2, "{st3:?}");
        assert!((c(&legs[0].0[1]).0 - 5.0).abs() < 0.2 && (c(&legs[1].0[0]).0 - 5.0).abs() < 0.2 && (c(&legs[1].0[1]).0 - 9.0).abs() < 0.2);
    }

    #[test]
    fn a_station_the_board_does_not_have_or_that_is_one_island_is_a_spec_error() {
        let g = grid();
        let ip = vec![disk(&g, 1.0, 5.0, 0.3, &[0]), disk(&g, 9.0, 5.0, 0.3, &[0])];
        let st: Vec<String> = ["J", "K"].iter().map(|s| s.to_string()).collect();
        // no pad of the net at K
        let e = station_islands(&g, &ip, &[pad("J", "1", 1.0, 5.0, &[0])], &st, "P").unwrap_err();
        assert!(e.contains("station K has no pad of P"), "{e}");
        // a pad far from every island of its net (the copper is not where the pad is)
        let e = station_islands(&g, &ip, &[pad("J", "1", 1.0, 5.0, &[0]), pad("K", "7", 9.0, 9.0, &[0])], &st, "P").unwrap_err();
        assert!(e.contains("pad K.7 of P has no copper on a routing layer"), "{e}");
        // a pad on a layer the island has no cell on
        let e = station_islands(&g, &ip, &[pad("J", "1", 1.0, 5.0, &[0]), pad("K", "1", 9.0, 5.0, &[1])], &st, "P").unwrap_err();
        assert!(e.contains("pad K.1"), "{e}");
        // both stations on one island (copper the board has joins the two parts): no leg between them
        let e = station_legs(&g, &ip, &ip, &[vec![0], vec![0]], &[vec![0], vec![1]]).unwrap_err();
        assert!(e.contains("one island of P"), "{e}");
        let e = station_legs(&g, &ip, &ip, &[vec![0], vec![1]], &[vec![1], vec![1]]).unwrap_err();
        assert!(e.contains("one island of N"), "{e}");
        // a station of two parts: P's pad at C1, N's at C2
        let st2: Vec<String> = ["J", "C1+C2"].iter().map(|s| s.to_string()).collect();
        let a = station_islands(&g, &ip, &[pad("J", "1", 1.0, 5.0, &[0]), pad("C1", "2", 9.0, 5.0, &[0])], &st2, "P").unwrap();
        assert_eq!(a, vec![vec![0], vec![1]]);
        let b = station_islands(&g, &ip, &[pad("J", "1", 1.0, 5.0, &[0]), pad("C2", "2", 9.0, 5.0, &[0]), pad("C3", "2", 5.0, 5.0, &[0])], &st2, "N").unwrap();
        assert_eq!(b, vec![vec![0], vec![1]], "the third part is at no station");
        // one station is no pair; more than MAX_LEGS + 1 is too many
        assert!(station_legs(&g, &ip, &ip, &[vec![0]], &[vec![0]]).is_err());
    }
}
