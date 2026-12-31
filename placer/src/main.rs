//! pcbplace: simulated-annealing placer driven by derived placement rules.
//!
//!   pcbplace <problem.json> <rules.json> <out.json> [--chains N] [--moves N] [--top K] [--seed S]
//!            [--select F] [--epochs N] [--gap MM] [--eval] [--route <model.json> <spec.json> [--route-every N] [--via-cost MM]]
//!            [--live <dir>]
//!
//! --route: the router in the search (route.rs) - every N-th epoch (default 5) from half way on each chain's placement is routed by
//! pcbr (limited rounds, no repair; no KiCad: the model's pads moved with their footprints) and the selection goes by
//! the routed length + via cost x vias + rule penalty instead of the estimate; at the end every chain's best placement
//! (by the estimate, and by its routes) is routed and the candidates are ranked by that.
//!
//! Cost = wire length (HPWL per net) + airwire crossings (predicts vias on 2
//! layers) + rule penalties (near: pad centres, or pad edge to pad edge with `edge`; closer / loop / apart) + hard terms
//! (courtyard overlap, outside the board / edge band). Fixed parts never move.
//! Chains run in parallel from the current placement; the best distinct
//! results are written as candidates for routing. `--eval` only scores the
//! current placement and lists every rule with its value.
//!
//! --live <dir>: the live view's step log (live.rs: chain 0's parts as they move, the epochs, the final placement).

use rayon::prelude::*;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;

mod live;
mod route;
use live::{PlaceLive, Trace};
use route::{RouteCtx, Routed};

#[derive(Deserialize, Clone)]
struct PadIn {
    num: String,
    net: String,
    dx: f64,
    dy: f64,
    /// half size of the pad's bounding box in this variant (place_export: KiCad's)
    hw: f64,
    hh: f64,
    /// a pad turned by another angle than a right one (place_export: > 1 degree off): its inscribed circle's radius
    #[serde(default)]
    r: f64,
}
#[derive(Deserialize, Clone)]
struct VariantIn {
    rot: f64,
    pads: Vec<PadIn>,
    crt: [f64; 4],
}
#[derive(Deserialize, Clone)]
struct PartIn {
    #[serde(rename = "ref")]
    refdes: String,
    fpid: String,
    x: f64,
    y: f64,
    side: String,
    variants: Vec<VariantIn>,
}
#[derive(Deserialize)]
struct ProblemIn {
    outline: Vec<[f64; 2]>,
    edge_clearance: f64,
    zone_nets: Vec<String>,
    parts: Vec<PartIn>,
}

#[derive(Clone, Copy)]
struct Pad {
    net: i32, // -1 = no net
    dx: f64,
    dy: f64,
    /// the pad's copper for edge distances (`near` rules with `edge`): a box (hw, hh) grown by a radius r - the pad's
    /// bounding box at right angles (exact for rectangles); turned by another angle (45 degrees) the inscribed circle
    /// of the pad (hw = hh = 0): never nearer than the real pad, so a turn never makes a rule look met
    hw: f64,
    hh: f64,
    r: f64,
}
struct Part {
    refdes: String,
    fpid: String,
    side: u8, // 1 = F, 2 = B, 3 = both
    fixed: bool,
    var: Vec<(f64, Vec<Pad>, [f64; 4])>, // (rot deg, pads, courtyard)
    pad_index: HashMap<String, usize>,
    /// the variants a move may pick (all of them with 45-degree steps, else the right angles + the start)
    rots: Vec<u8>,
    /// per variant: not at a right angle (costs `Weights::angle`: odd angles are a risk at assembly)
    angled: Vec<bool>,
}

#[derive(Clone)]
enum Rule {
    /// `edge`: max applies to the gap between the two pads' copper (pad edge to pad edge), else to their centres
    Near { a: (usize, usize), b: (usize, usize), max: f64, w: f64, edge: bool },
    Closer { a: (usize, usize), b: (usize, usize), c: (usize, usize), w: f64 },
    Loop { pads: Vec<(usize, usize)>, max: f64, w: f64 },
    Apart { a: Vec<(usize, usize)>, b: Vec<(usize, usize)>, min: f64, w: f64 },
}

struct Model {
    parts: Vec<Part>,
    rules: Vec<(Rule, String)>,
    nets: Vec<(String, f64, Vec<(usize, usize)>)>, // name, weight, pads
    outline: Vec<[f64; 2]>,
    edge: f64,
    w: Weights,
}

#[derive(Clone, Copy)]
struct Weights {
    wl: f64,
    cross: f64,
    overlap: f64,
    board: f64,
    /// per movable part at a 45-degree angle
    angle: f64,
}

#[derive(Clone, Copy, PartialEq)]
struct Pose {
    x: f64,
    y: f64,
    k: u8,
}

#[derive(Clone, Default, Debug)]
struct Cost {
    total: f64,
    wl: f64,
    cross: f64,
    rules: f64,
    overlap: f64,
    board: f64,
    crossings: usize,
    overlap_mm2: f64,
    angle: f64,
    angled: usize,
}

impl Model {
    #[inline]
    fn pad_xy(&self, st: &[Pose], p: (usize, usize)) -> (f64, f64) {
        let s = st[p.0];
        let pad = &self.parts[p.0].var[s.k as usize].1[p.1];
        (s.x + pad.dx, s.y + pad.dy)
    }

    /// the gap between two pads' copper (0 when they overlap) - see `Pad`
    fn pad_gap(&self, st: &[Pose], a: (usize, usize), b: (usize, usize)) -> f64 {
        let (sa, sb) = (st[a.0], st[b.0]);
        let pa = &self.parts[a.0].var[sa.k as usize].1[a.1];
        let pb = &self.parts[b.0].var[sb.k as usize].1[b.1];
        let gx = ((sa.x + pa.dx - sb.x - pb.dx).abs() - pa.hw - pb.hw).max(0.0);
        let gy = ((sa.y + pa.dy - sb.y - pb.dy).abs() - pa.hh - pb.hh).max(0.0);
        (gx.hypot(gy) - pa.r - pb.r).max(0.0)
    }

    fn rect(&self, st: &[Pose], i: usize) -> [f64; 4] {
        let s = st[i];
        let c = self.parts[i].var[s.k as usize].2;
        [s.x + c[0], s.y + c[1], s.x + c[2], s.y + c[3]]
    }

    fn cost(&self, st: &[Pose]) -> Cost {
        self.cost_s(st, 1.0)
    }

    /// `hard`: multiplier on the overlap / board terms (legalisation uses >> 1).
    fn cost_s(&self, st: &[Pose], hard: f64) -> Cost {
        let mut c = Cost::default();
        // wire length + MST edges for crossings
        let mut edges: Vec<(usize, (f64, f64), (f64, f64))> = Vec::new();
        for (ni, (_, w, pads)) in self.nets.iter().enumerate() {
            if *w <= 0.0 || pads.len() < 2 {
                continue;
            }
            let pts: Vec<(f64, f64)> = pads.iter().map(|&p| self.pad_xy(st, p)).collect();
            let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for &(x, y) in &pts {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            c.wl += w * ((x1 - x0) + (y1 - y0));
            // Prim MST (as net_eval: only nets up to MAXP pins)
            let n = pts.len();
            if n > MAXP {
                continue;
            }
            let mut in_t = vec![false; n];
            let mut best = vec![f64::MAX; n];
            let mut from = vec![0usize; n];
            in_t[0] = true;
            for j in 1..n {
                best[j] = dist(pts[0], pts[j]);
            }
            for _ in 1..n {
                let mut m = usize::MAX;
                let mut bv = f64::MAX;
                for j in 0..n {
                    if !in_t[j] && best[j] < bv {
                        bv = best[j];
                        m = j;
                    }
                }
                in_t[m] = true;
                edges.push((ni, pts[from[m]], pts[m]));
                for j in 0..n {
                    if !in_t[j] {
                        let d = dist(pts[m], pts[j]);
                        if d < best[j] {
                            best[j] = d;
                            from[j] = m;
                        }
                    }
                }
            }
        }
        for i in 0..edges.len() {
            for j in i + 1..edges.len() {
                if edges[i].0 != edges[j].0 && seg_cross(edges[i].1, edges[i].2, edges[j].1, edges[j].2) {
                    c.crossings += 1;
                }
            }
        }
        c.wl *= self.w.wl;
        c.cross = self.w.cross * c.crossings as f64;
        // rules
        for (r, _) in &self.rules {
            c.rules += self.rule_pen(st, r).0;
        }
        // courtyard overlap
        let n = self.parts.len();
        let rects: Vec<[f64; 4]> = (0..n).map(|i| self.rect(st, i)).collect();
        for i in 0..n {
            for j in i + 1..n {
                if self.parts[i].side & self.parts[j].side == 0 {
                    continue;
                }
                if self.parts[i].fixed && self.parts[j].fixed {
                    continue;
                }
                let (a, b) = (rects[i], rects[j]);
                let ox = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
                let oy = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
                c.overlap_mm2 += ox * oy;
            }
        }
        c.overlap = self.w.overlap * hard * c.overlap_mm2;
        // board outline: courtyard corners must be inside, edge band respected
        for i in 0..n {
            if self.parts[i].fixed {
                continue;
            }
            let r = rects[i];
            for &(x, y) in &[(r[0], r[1]), (r[2], r[1]), (r[0], r[3]), (r[2], r[3])] {
                let inside = point_in_poly(&self.outline, x, y);
                let d = dist_to_poly(&self.outline, x, y);
                let v = if inside { (self.edge - d).max(0.0) } else { d + self.edge };
                c.board += v * v;
            }
        }
        c.board *= self.w.board * hard;
        c.angled = (0..n).filter(|&i| self.ang(i, st[i].k)).count();
        c.angle = self.w.angle * c.angled as f64;
        c.total = c.wl + c.cross + c.rules + c.overlap + c.board + c.angle;
        c
    }

    /// a movable part at a 45-degree angle in variant k
    #[inline]
    fn ang(&self, i: usize, k: u8) -> bool {
        !self.parts[i].fixed && self.parts[i].angled[k as usize]
    }

    /// (penalty, measured value, limit)
    fn rule_pen(&self, st: &[Pose], r: &Rule) -> (f64, f64, f64) {
        match r {
            Rule::Near { a, b, max, w, edge } => {
                // linear in the excess: w mm of wire per mm too far (squared, a cap 5 mm off outweighed 250 mm of
                // wire - a 4-layer board's placements traded 100-370 mm of track for cap distances)
                let d = if *edge { self.pad_gap(st, *a, *b) } else { dist(self.pad_xy(st, *a), self.pad_xy(st, *b)) };
                let e = (d - max).max(0.0);
                (w * e, d, *max)
            }
            Rule::Closer { a, b, c, w } => {
                let pb = self.pad_xy(st, *b);
                let dab = dist(self.pad_xy(st, *a), pb);
                let dcb = dist(self.pad_xy(st, *c), pb);
                (w * (dab - dcb).max(0.0), dab - dcb, 0.0)
            }
            Rule::Loop { pads, max, w } => {
                let pts: Vec<(f64, f64)> = pads.iter().map(|&p| self.pad_xy(st, p)).collect();
                let mut s = 0.0;
                for i in 0..pts.len() {
                    let (x1, y1) = pts[i];
                    let (x2, y2) = pts[(i + 1) % pts.len()];
                    s += x1 * y2 - x2 * y1;
                }
                let a = s.abs() / 2.0;
                (w * (a - max).max(0.0), a, *max)
            }
            Rule::Apart { a, b, min, w } => {
                let mut d = f64::MAX;
                for &p in a {
                    let pa = self.pad_xy(st, p);
                    for &q in b {
                        d = d.min(dist(pa, self.pad_xy(st, q)));
                    }
                }
                let e = (min - d).max(0.0);
                (w * e, d, *min)
            }
        }
    }
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn orient(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> f64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

#[inline]
fn seg_cross(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    if a.0.max(b.0) < c.0.min(d.0) || c.0.max(d.0) < a.0.min(b.0) || a.1.max(b.1) < c.1.min(d.1) || c.1.max(d.1) < a.1.min(b.1) {
        return false;
    }
    let (o1, o2, o3, o4) = (orient(a, b, c), orient(a, b, d), orient(c, d, a), orient(c, d, b));
    o1 * o2 < -1e-12 && o3 * o4 < -1e-12
}

fn point_in_poly(p: &[[f64; 2]], x: f64, y: f64) -> bool {
    let mut inside = false;
    let n = p.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi, xj, yj) = (p[i][0], p[i][1], p[j][0], p[j][1]);
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi + 1e-300) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn dist_to_poly(p: &[[f64; 2]], x: f64, y: f64) -> f64 {
    let mut best = f64::MAX;
    let n = p.len();
    for i in 0..n {
        let (a, b) = (p[i], p[(i + 1) % n]);
        let (vx, vy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = vx * vx + vy * vy;
        let t = if l2 > 0.0 { (((x - a[0]) * vx + (y - a[1]) * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        best = best.min(dist((x, y), (a[0] + t * vx, a[1] + t * vy)));
    }
    best
}

#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.unit().max(1e-12), self.unit());
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// most pins of a net that gets an MST (airwire crossings): a 4-layer board's GND had 83
const MAXP: usize = 128;

#[allow(clippy::too_many_arguments)]
fn load(problem: &str, rules: &str, gap: f64, rot_step: f64, angle_cost: f64, pour_w: f64, rule_w: f64) -> Model {
    let p: ProblemIn = serde_json::from_slice(&std::fs::read(problem).expect("problem")).expect("parse problem");
    let rj: Vec<Value> = serde_json::from_slice(&std::fs::read(rules).expect("rules")).expect("parse rules");
    let fixed_refs: std::collections::HashSet<String> =
        rj.iter().filter(|r| r["type"] == "fixed").map(|r| r["ref"].as_str().unwrap().to_string()).collect();
    let mut net_id: HashMap<String, i32> = HashMap::new();
    let mut parts = Vec::new();
    for pi in &p.parts {
        let mut var = Vec::new();
        for v in &pi.variants {
            let pads = v
                .pads
                .iter()
                .map(|pd| {
                    let net = if pd.net.is_empty() {
                        -1
                    } else {
                        let k = net_id.len() as i32;
                        *net_id.entry(pd.net.clone()).or_insert(k)
                    };
                    let (hw, hh) = if pd.r > 0.0 { (0.0, 0.0) } else { (pd.hw, pd.hh) };
                    Pad { net, dx: pd.dx, dy: pd.dy, hw, hh, r: pd.r }
                })
                .collect();
            // routing gap: room for tracks out of a chip's pins; 2- and 3-pad parts get none (their box already keeps
            // 0.3 mm between pads, place_export PAD_MARGIN) - a flat gap spread a dense board's placements out (the
            // committed placement, which routes completely, had 66 mm2 of "overlap" with it)
            let g = if v.pads.len() > 3 { gap } else { 0.0 };
            var.push((v.rot, pads, [v.crt[0] - g, v.crt[1] - g, v.crt[2] + g, v.crt[3] + g]));
        }
        let pad_index = pi.variants[0].pads.iter().enumerate().map(|(i, pd)| (pd.num.clone(), i)).collect();
        let angled: Vec<bool> = var.iter().map(|v| { let r = v.0.rem_euclid(90.0); r > 1e-6 && r < 90.0 - 1e-6 }).collect();
        let rots: Vec<u8> = (0..var.len()).filter(|&k| k == 0 || rot_step < 90.0 - 1e-6 || !angled[k]).map(|k| k as u8).collect();
        parts.push(Part {
            refdes: pi.refdes.clone(),
            fpid: pi.fpid.clone(),
            side: match pi.side.as_str() {
                "F" => 1,
                "B" => 2,
                _ => 3,
            },
            fixed: fixed_refs.contains(&pi.refdes),
            var,
            pad_index,
            rots,
            angled,
        });
    }
    let by_ref: HashMap<String, usize> = parts.iter().enumerate().map(|(i, p)| (p.refdes.clone(), i)).collect();
    let pad = |s: &str| -> (usize, usize) {
        let (r, n) = s.split_once('.').expect("REF.PIN");
        let pi = *by_ref.get(r).unwrap_or_else(|| panic!("no part {r}"));
        let k = *parts[pi].pad_index.get(n).unwrap_or_else(|| panic!("no pad {s}"));
        (pi, k)
    };
    let mut nets: Vec<(String, f64, Vec<(usize, usize)>)> = Vec::new();
    let mut names: Vec<(String, i32)> = net_id.iter().map(|(k, v)| (k.clone(), *v)).collect();
    names.sort_by_key(|x| x.1);
    for (name, id) in &names {
        let mut pads = Vec::new();
        for (pi, part) in parts.iter().enumerate() {
            for (k, pd) in part.var[0].1.iter().enumerate() {
                if pd.net == *id {
                    pads.push((pi, k));
                }
            }
        }
        // pour nets: the zone connects them, but only where the routing leaves the pour whole - a small weight, and
        // their airwires count in the crossings (a signal crossing GND's is where the pour gets cut: a dense board's
        // automatic placements left 1-17 GND pieces unconnected with weight 0); big nets weigh less per pin
        let w = if p.zone_nets.contains(name) { pour_w } else if pads.len() > 8 { 0.5 } else { 1.0 };
        nets.push((name.clone(), w, pads));
    }
    let net_pads = |name: &str| -> Vec<(usize, usize)> {
        nets.iter().find(|n| n.0 == name).map(|n| n.2.clone()).unwrap_or_default()
    };
    let mut rules = Vec::new();
    for r in &rj {
        let why = r["why"].as_str().unwrap_or("").to_string();
        let w = r["w"].as_f64().unwrap_or(1.0) * rule_w;
        let rule = match r["type"].as_str().unwrap() {
            "near" => Rule::Near {
                a: pad(r["a"].as_str().unwrap()),
                b: pad(r["b"].as_str().unwrap()),
                max: r["max"].as_f64().unwrap(),
                w,
                edge: r["edge"].as_bool().unwrap_or(false),
            },
            "closer" => Rule::Closer {
                a: pad(r["a"].as_str().unwrap()),
                b: pad(r["b"].as_str().unwrap()),
                c: pad(r["c"].as_str().unwrap()),
                w,
            },
            "loop" => Rule::Loop {
                pads: r["pads"].as_array().unwrap().iter().map(|x| pad(x.as_str().unwrap())).collect(),
                max: r["max"].as_f64().unwrap(),
                w,
            },
            "apart" => Rule::Apart {
                a: net_pads(r["a"].as_str().unwrap()),
                b: net_pads(r["b"].as_str().unwrap()),
                min: r["min"].as_f64().unwrap(),
                w,
            },
            _ => continue,
        };
        rules.push((rule, why));
    }
    Model {
        parts,
        rules,
        nets,
        outline: p.outline.iter().map(|q| *q).collect(),
        edge: p.edge_clearance,
        w: Weights { wl: 1.0, cross: 2.0, overlap: 400.0, board: 400.0, angle: angle_cost },
    }
}

type Seg = ((f64, f64), (f64, f64));

/// Incremental cost: every component cached, a move re-evaluates only the nets,
/// rules, overlaps and board terms of the parts it touches. Scratch buffers are
/// reused, so a proposal allocates nothing in steady state.
#[derive(Clone)]
struct Eval {
    st: Vec<Pose>,
    hpwl: Vec<f64>,       // per net, weighted
    edges: Vec<Vec<Seg>>, // per net MST edges
    nbox: Vec<[f64; 4]>,  // per net pin bbox (for crossing culling)
    cross: i64,
    rpen: Vec<f64>,
    bpen: Vec<f64>, // per part (raw, squared distance)
    rects: Vec<[f64; 4]>,
    wl: f64,
    rules: f64,
    ov: f64,
    board: f64,
    ang: f64, // movable parts at a 45-degree angle
    // scratch
    mark_net: Vec<u32>,
    mark_rule: Vec<u32>,
    epoch: u32,
    aff_nets: Vec<usize>,
    aff_rules: Vec<usize>,
    alt_edges: Vec<Vec<Seg>>,
    alt_hpwl: Vec<f64>,
    alt_box: Vec<[f64; 4]>,
    alt_rpen: Vec<f64>,
    moved: Vec<(usize, Pose)>,
    kept: Vec<Vec<bool>>, // per affected net: which of its old MST edges the move kept
    oi: Vec<usize>,
    ni: Vec<usize>,
    rem: Vec<(usize, Seg)>,
    add: Vec<(usize, Seg)>,
    new_rects: Vec<[f64; 4]>,
    new_bpen: Vec<f64>,
    pts: Vec<(f64, f64)>,
    prop: (f64, i64, f64, f64, f64, f64), // wl, cross, rules, ov, board, ang of the pending proposal
}

struct Index {
    part_nets: Vec<Vec<usize>>,
    part_rules: Vec<Vec<usize>>,
}

fn build_index(m: &Model) -> Index {
    let n = m.parts.len();
    let mut part_nets = vec![Vec::new(); n];
    for (ni, (_, w, pads)) in m.nets.iter().enumerate() {
        if *w <= 0.0 || pads.len() < 2 {
            continue;
        }
        for &(pi, _) in pads {
            if !part_nets[pi].contains(&ni) {
                part_nets[pi].push(ni);
            }
        }
    }
    let mut part_rules = vec![Vec::new(); n];
    for (ri, (r, _)) in m.rules.iter().enumerate() {
        let mut ps: Vec<usize> = match r {
            Rule::Near { a, b, .. } => vec![a.0, b.0],
            Rule::Closer { a, b, c, .. } => vec![a.0, b.0, c.0],
            Rule::Loop { pads, .. } => pads.iter().map(|p| p.0).collect(),
            Rule::Apart { a, b, .. } => a.iter().chain(b.iter()).map(|p| p.0).collect(),
        };
        ps.sort_unstable();
        ps.dedup();
        for pi in ps {
            part_rules[pi].push(ri);
        }
    }
    Index { part_nets, part_rules }
}

impl Model {
    /// weighted HPWL of net `ni`; MST edges written into `out`
    fn net_eval(&self, st: &[Pose], ni: usize, pts: &mut Vec<(f64, f64)>, out: &mut Vec<Seg>) -> f64 {
        let (_, w, pads) = &self.nets[ni];
        out.clear();
        pts.clear();
        for &p in pads {
            pts.push(self.pad_xy(st, p));
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for &(x, y) in pts.iter() {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let n = pts.len();
        // Prim on at most MAXP pins: fixed-size stack arrays, no allocation
        if n <= MAXP {
            let mut in_t = [false; MAXP];
            let mut best = [f64::MAX; MAXP];
            let mut from = [0usize; MAXP];
            in_t[0] = true;
            for j in 1..n {
                best[j] = dist(pts[0], pts[j]);
            }
            for _ in 1..n {
                let mut mi = 0;
                let mut bv = f64::MAX;
                for j in 1..n {
                    if !in_t[j] && best[j] < bv {
                        bv = best[j];
                        mi = j;
                    }
                }
                in_t[mi] = true;
                out.push((pts[from[mi]], pts[mi]));
                for j in 1..n {
                    if !in_t[j] {
                        let d = dist(pts[mi], pts[j]);
                        if d < best[j] {
                            best[j] = d;
                            from[j] = mi;
                        }
                    }
                }
            }
        }
        w * ((x1 - x0) + (y1 - y0))
    }

    fn overlap_pair(&self, i: usize, j: usize, a: &[f64; 4], b: &[f64; 4]) -> f64 {
        if self.parts[i].side & self.parts[j].side == 0 || (self.parts[i].fixed && self.parts[j].fixed) {
            return 0.0;
        }
        let ox = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
        let oy = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
        ox * oy
    }

    fn board_pen(&self, i: usize, r: &[f64; 4]) -> f64 {
        if self.parts[i].fixed {
            return 0.0;
        }
        let mut s = 0.0;
        for &(x, y) in &[(r[0], r[1]), (r[2], r[1]), (r[0], r[3]), (r[2], r[3])] {
            let inside = point_in_poly(&self.outline, x, y);
            let d = dist_to_poly(&self.outline, x, y);
            let v = if inside { (self.edge - d).max(0.0) } else { d + self.edge };
            s += v * v;
        }
        s
    }

    #[allow(clippy::too_many_arguments)]
    fn total(&self, wl: f64, cross: i64, rules: f64, ov: f64, board: f64, ang: f64, hard: f64) -> f64 {
        wl * self.w.wl + cross as f64 * self.w.cross + rules + hard * (ov * self.w.overlap + board * self.w.board) + ang * self.w.angle
    }
}

fn seg_box(v: &[Seg]) -> [f64; 4] {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (p, q) in v {
        b[0] = b[0].min(p.0.min(q.0));
        b[1] = b[1].min(p.1.min(q.1));
        b[2] = b[2].max(p.0.max(q.0));
        b[3] = b[3].max(p.1.max(q.1));
    }
    b
}

#[inline]
fn boxes_meet(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

#[inline]
fn count_cross(e: &Seg, f: &Seg) -> bool {
    seg_cross(e.0, e.1, f.0, f.1)
}

impl Eval {
    fn new(m: &Model, st: &[Pose]) -> Eval {
        let nn = m.nets.len();
        let np = m.parts.len();
        let mut e = Eval {
            st: st.to_vec(),
            hpwl: vec![0.0; nn],
            edges: vec![Vec::new(); nn],
            nbox: vec![[0.0; 4]; nn],
            cross: 0,
            rpen: vec![0.0; m.rules.len()],
            bpen: vec![0.0; np],
            rects: (0..np).map(|i| m.rect(st, i)).collect(),
            wl: 0.0,
            rules: 0.0,
            ov: 0.0,
            board: 0.0,
            ang: 0.0,
            mark_net: vec![0; nn],
            mark_rule: vec![0; m.rules.len()],
            epoch: 0,
            aff_nets: Vec::new(),
            aff_rules: Vec::new(),
            alt_edges: vec![Vec::new(); nn],
            alt_hpwl: vec![0.0; nn],
            alt_box: vec![[0.0; 4]; nn],
            alt_rpen: vec![0.0; m.rules.len()],
            moved: Vec::new(),
            kept: vec![Vec::new(); nn],
            oi: Vec::new(),
            ni: Vec::new(),
            rem: Vec::new(),
            add: Vec::new(),
            new_rects: Vec::new(),
            new_bpen: Vec::new(),
            pts: Vec::new(),
            prop: (0.0, 0, 0.0, 0.0, 0.0, 0.0),
        };
        for ni in 0..nn {
            if m.nets[ni].1 > 0.0 && m.nets[ni].2.len() >= 2 {
                let mut ed = Vec::new();
                e.hpwl[ni] = m.net_eval(st, ni, &mut e.pts, &mut ed);
                e.nbox[ni] = seg_box(&ed);
                e.edges[ni] = ed;
            }
        }
        e.wl = e.hpwl.iter().sum();
        let all: Vec<(usize, &Seg)> = e.edges.iter().enumerate().flat_map(|(n, v)| v.iter().map(move |s| (n, s))).collect();
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                if all[i].0 != all[j].0 && count_cross(all[i].1, all[j].1) {
                    e.cross += 1;
                }
            }
        }
        for (ri, (r, _)) in m.rules.iter().enumerate() {
            e.rpen[ri] = m.rule_pen(st, r).0;
        }
        e.rules = e.rpen.iter().sum();
        for i in 0..np {
            e.bpen[i] = m.board_pen(i, &e.rects[i]);
            for j in i + 1..np {
                e.ov += m.overlap_pair(i, j, &e.rects[i], &e.rects[j]);
            }
        }
        e.board = e.bpen.iter().sum();
        e.ang = (0..np).filter(|&i| m.ang(i, st[i].k)).count() as f64;
        e
    }

    fn cost(&self, m: &Model, hard: f64) -> f64 {
        m.total(self.wl, self.cross, self.rules, self.ov, self.board, self.ang, hard)
    }

    fn as_cost(&self, m: &Model) -> Cost {
        Cost {
            total: self.cost(m, 1.0),
            wl: self.wl * m.w.wl,
            cross: self.cross as f64 * m.w.cross,
            rules: self.rules,
            overlap: self.ov * m.w.overlap,
            board: self.board * m.w.board,
            crossings: self.cross.max(0) as usize,
            overlap_mm2: self.ov.max(0.0),
            angle: self.ang * m.w.angle,
            angled: self.ang as usize,
        }
    }

    /// Apply `changes` (part, new pose) tentatively and return the new total.
    fn propose(&mut self, m: &Model, ix: &Index, changes: &[(usize, Pose)], hard: f64) -> f64 {
        self.epoch = self.epoch.wrapping_add(1);
        let ep = self.epoch;
        self.moved.clear();
        self.aff_nets.clear();
        self.aff_rules.clear();
        for &(i, p) in changes {
            self.moved.push((i, self.st[i]));
            self.st[i] = p;
            for &ni in &ix.part_nets[i] {
                if self.mark_net[ni] != ep {
                    self.mark_net[ni] = ep;
                    self.aff_nets.push(ni);
                }
            }
            for &ri in &ix.part_rules[i] {
                if self.mark_rule[ri] != ep {
                    self.mark_rule[ri] = ep;
                    self.aff_rules.push(ri);
                }
            }
        }
        // nets
        let mut wl = self.wl;
        for k in 0..self.aff_nets.len() {
            let ni = self.aff_nets[k];
            let mut ed = std::mem::take(&mut self.alt_edges[ni]);
            let h = m.net_eval(&self.st, ni, &mut self.pts, &mut ed);
            self.alt_box[ni] = seg_box(&ed);
            self.alt_edges[ni] = ed;
            self.alt_hpwl[ni] = h;
            wl += h - self.hpwl[ni];
        }
        // crossings: only the MST edges the move changed are counted again (a big net's tree - GND's 82 edges -
        // mostly stays; re-counting all of it was 110 us per move): the change is (added x unchanged + added pairs)
        // - (removed x unchanged + removed pairs), with "unchanged" every edge of an unaffected net and the kept
        // edges of the affected ones - exact, as a full count
        let Eval { edges, alt_edges, nbox, mark_net, kept, oi, ni, rem, add, .. } = self;
        rem.clear();
        add.clear();
        let key = |s: &Seg| -> (f64, f64, f64, f64) {
            let (p, q) = (s.0, s.1);
            if (p.0, p.1) <= (q.0, q.1) { (p.0, p.1, q.0, q.1) } else { (q.0, q.1, p.0, p.1) }
        };
        for &a in self.aff_nets.iter() {
            let (old, new) = (&edges[a], &alt_edges[a]);
            let kp = &mut kept[a];
            kp.clear();
            kp.resize(old.len(), false);
            oi.clear();
            oi.extend(0..old.len());
            ni.clear();
            ni.extend(0..new.len());
            oi.sort_unstable_by(|&x, &y| key(&old[x]).partial_cmp(&key(&old[y])).unwrap());
            ni.sort_unstable_by(|&x, &y| key(&new[x]).partial_cmp(&key(&new[y])).unwrap());
            let (mut i, mut j) = (0, 0);
            while i < oi.len() || j < ni.len() {
                let ord = if i == oi.len() {
                    std::cmp::Ordering::Greater
                } else if j == ni.len() {
                    std::cmp::Ordering::Less
                } else {
                    key(&old[oi[i]]).partial_cmp(&key(&new[ni[j]])).unwrap()
                };
                match ord {
                    std::cmp::Ordering::Less => {
                        rem.push((a, old[oi[i]]));
                        i += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        add.push((a, new[ni[j]]));
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        kp[oi[i]] = true;
                        i += 1;
                        j += 1;
                    }
                }
            }
        }
        let vs_unchanged = |x: &(usize, Seg)| -> i64 {
            let bx = seg_box(std::slice::from_ref(&x.1));
            let mut c = 0;
            for b in 0..edges.len() {
                if b == x.0 {
                    continue;
                }
                if mark_net[b] == ep {
                    for (k, f) in edges[b].iter().enumerate() {
                        if kept[b][k] && count_cross(&x.1, f) {
                            c += 1;
                        }
                    }
                } else if boxes_meet(&bx, &nbox[b]) {
                    for f in &edges[b] {
                        if count_cross(&x.1, f) {
                            c += 1;
                        }
                    }
                }
            }
            c
        };
        let pairs = |v: &[(usize, Seg)]| -> i64 {
            let mut c = 0;
            for i in 0..v.len() {
                for j in i + 1..v.len() {
                    if v[i].0 != v[j].0 && count_cross(&v[i].1, &v[j].1) {
                        c += 1;
                    }
                }
            }
            c
        };
        let new_c: i64 = add.iter().map(&vs_unchanged).sum::<i64>() + pairs(add);
        let old_c: i64 = rem.iter().map(&vs_unchanged).sum::<i64>() + pairs(rem);
        let cross = self.cross - old_c + new_c;
        // rules
        let mut rules = self.rules;
        for &ri in &self.aff_rules {
            let p = m.rule_pen(&self.st, &m.rules[ri].0).0;
            self.alt_rpen[ri] = p;
            rules += p - self.rpen[ri];
        }
        // overlap + board for moved parts
        self.new_rects.clear();
        self.new_bpen.clear();
        let mut board = self.board;
        for k in 0..self.moved.len() {
            let i = self.moved[k].0;
            let r = m.rect(&self.st, i);
            self.new_rects.push(r);
            let b = m.board_pen(i, &r);
            self.new_bpen.push(b);
            board += b - self.bpen[i];
        }
        let mut ov = self.ov;
        for k in 0..self.moved.len() {
            let i = self.moved[k].0;
            let (ro, rn) = (self.rects[i], self.new_rects[k]);
            for j in 0..m.parts.len() {
                if j == i {
                    continue;
                }
                let jm = self.moved.iter().position(|&(q, _)| q == j);
                if let Some(kj) = jm {
                    if kj < k {
                        continue; // pair already handled from the other side
                    }
                    ov += m.overlap_pair(i, j, &rn, &self.new_rects[kj]) - m.overlap_pair(i, j, &ro, &self.rects[j]);
                } else {
                    ov += m.overlap_pair(i, j, &rn, &self.rects[j]) - m.overlap_pair(i, j, &ro, &self.rects[j]);
                }
            }
        }
        let mut ang = self.ang;
        for &(i, old) in &self.moved {
            ang += m.ang(i, self.st[i].k) as u8 as f64 - m.ang(i, old.k) as u8 as f64;
        }
        self.prop = (wl, cross, rules, ov.max(0.0), board.max(0.0), ang);
        m.total(wl, cross, rules, ov.max(0.0), board.max(0.0), ang, hard)
    }

    fn accept(&mut self) {
        let (wl, cross, rules, ov, board, ang) = self.prop;
        for k in 0..self.aff_nets.len() {
            let ni = self.aff_nets[k];
            std::mem::swap(&mut self.edges[ni], &mut self.alt_edges[ni]);
            self.hpwl[ni] = self.alt_hpwl[ni];
            self.nbox[ni] = self.alt_box[ni];
        }
        for &ri in &self.aff_rules {
            self.rpen[ri] = self.alt_rpen[ri];
        }
        for k in 0..self.moved.len() {
            let i = self.moved[k].0;
            self.rects[i] = self.new_rects[k];
            self.bpen[i] = self.new_bpen[k];
        }
        self.wl = wl;
        self.cross = cross;
        self.rules = rules;
        self.ov = ov;
        self.board = board;
        self.ang = ang;
    }

    fn reject(&mut self) {
        for k in (0..self.moved.len()).rev() {
            let (i, p) = self.moved[k];
            self.st[i] = p;
        }
    }
}

struct Chain {
    ev: Eval,
    rng: Rng,
    best: (Vec<Pose>, f64),
    /// with --route: its best routed placement (legal), the routed score
    routed: Option<(Vec<Pose>, f64, Routed)>,
    /// --live: chain 0's steps of the epoch
    trace: Trace,
}

/// Propose one random move for chain `c` (returns the changes, or None).
fn random_move(m: &Model, c: &mut Chain, free: &[usize], near: &[(usize, (usize, usize), (usize, usize), f64)],
               same_fp: &[Vec<usize>], sigma: f64) -> Option<([(usize, Pose); 2], usize)> {
    let st = &c.ev.st;
    let rng = &mut c.rng;
    let r = rng.unit();
    let i = free[rng.below(free.len())];
    let mut p = st[i];
    if r < 0.55 {
        p.x += rng.normal() * sigma;
        p.y += rng.normal() * sigma;
        Some(([(i, p), (usize::MAX, p)], 1))
    } else if r < 0.7 {
        // another of the part's allowed rotations (all four right angles before: the same draws)
        let opts = &m.parts[i].rots;
        if opts.len() < 2 {
            return None;
        }
        let cur = opts.iter().position(|&k| k == p.k).unwrap_or(0);
        p.k = opts[(cur + 1 + rng.below(opts.len() - 1)) % opts.len()];
        Some(([(i, p), (usize::MAX, p)], 1))
    } else if r < 0.8 {
        let same = &same_fp[i];
        if same.is_empty() {
            return None;
        }
        let j = same[rng.below(same.len())];
        let (pi, pj) = (st[i], st[j]);
        Some(([(i, Pose { x: pj.x, y: pj.y, k: pi.k }), (j, Pose { x: pi.x, y: pi.y, k: pj.k })], 2))
    } else if !near.is_empty() {
        let (pi, a, b, max) = near[rng.below(near.len())];
        if m.parts[pi].fixed {
            return None;
        }
        let mut q = st[pi];
        if rng.unit() < 0.3 {
            q.k = m.parts[pi].rots[rng.below(m.parts[pi].rots.len())];
        }
        let tb = m.pad_xy(st, b);
        let off = m.parts[pi].var[q.k as usize].1[a.1];
        let ang = rng.unit() * std::f64::consts::TAU;
        let rad = rng.unit() * max;
        q.x = tb.0 + rad * ang.cos() - off.dx;
        q.y = tb.1 + rad * ang.sin() - off.dy;
        Some(([(pi, q), (usize::MAX, q)], 1))
    } else {
        None
    }
}

/// Population annealing: `chains` annealers share one temperature schedule; after
/// every epoch the worst `select` fraction is replaced by copies of the best
/// (selection) and diverges again through its own random moves. select = 0 is
/// plain independent annealing.
#[allow(clippy::too_many_arguments)]
fn search(m: &Model, start: &[Pose], chains: usize, moves: usize, epochs: usize, select: f64, seed: u64,
          rt: Option<(&RouteCtx, usize)>, mut live: Option<&mut PlaceLive>) -> Vec<(Vec<Pose>, Cost, Option<(f64, Routed)>)> {
    let ix = build_index(m);
    let (free, near, same_fp) = move_tables(m);
    let base = Eval::new(m, start);
    if free.is_empty() {
        return vec![(start.to_vec(), base.as_cost(m), None)];
    }
    let (t0, span) = schedule(m, &ix, start, &free, &near, &same_fp, seed);
    let t_end = t0 * 1e-4;
    let mut pop: Vec<Chain> = (0..chains)
        .map(|k| {
            let ev = base.clone();
            let c0 = ev.cost(m, 1.0);
            Chain { ev, rng: Rng((seed.wrapping_mul(0x9E3779B97F4A7C15) ^ (k as u64 + 1).wrapping_mul(0xBF58476D1CE4E5B9)) | 1),
                    best: (start.to_vec(), c0), routed: None, trace: Trace::new(k == 0 && live.is_some(), start) }
        })
        .collect();
    let per_epoch = (moves / epochs.max(1)).max(1);
    for ep in 0..epochs.max(1) {
        pop.par_iter_mut().for_each(|c| {
            let mut cur = c.ev.cost(m, 1.0);
            // the live view's chain: its moves in LIVE_STEPS pieces, a sample of its parts after each (the same moves)
            let pieces = if c.trace.on { live::LIVE_STEPS.min(per_epoch) } else { 1 };
            for pc in 0..pieces {
                for it in per_epoch * pc / pieces..per_epoch * (pc + 1) / pieces {
                    let frac = (ep * per_epoch + it) as f64 / (per_epoch * epochs.max(1)) as f64;
                    let t = t0 * (t_end / t0).powf(frac);
                    let sigma = (span / 6.0 * (1.0 - frac).powi(2)).max(0.1);
                    let Some((ch, n)) = random_move(m, c, &free, &near, &same_fp, sigma) else { continue };
                    let v = c.ev.propose(m, &ix, &ch[..n], 1.0);
                    let d = v - cur;
                    if d <= 0.0 || c.rng.unit() < (-d / t).exp() {
                        c.ev.accept();
                        cur = v;
                        if cur < c.best.1 {
                            c.best = (c.ev.st.clone(), cur);
                        }
                    } else {
                        c.ev.reject();
                    }
                }
                if c.trace.on {
                    c.trace.sample(&c.ev.st);
                }
            }
        });
        if let Some(lv) = live.as_deref_mut() {
            let frac = ((ep + 1) * per_epoch) as f64 / (per_epoch * epochs.max(1)) as f64;
            let c0 = pop[0].ev.as_cost(m);
            let best = pop.iter().map(|c| c.best.1).fold(f64::INFINITY, f64::min);
            let mut tr = std::mem::take(&mut pop[0].trace);
            lv.steps(&mut tr);
            pop[0].trace = tr;
            lv.epoch(live::Stats { epoch: ep + 1, epochs, temp: t0 * (t_end / t0).powf(frac), cost: c0.total, best, wl: c0.wl,
                                   crossings: c0.crossings, rules: c0.rules, overlap: c0.overlap_mm2, ..Default::default() });
            lv.tick();
        }
        if select > 0.0 && ep + 1 < epochs {
            // the score the selection goes by: routed every `every`-th epoch (--route), else the estimate
            let score: Vec<f64> = match rt {
                // routed only from half way on: a hot placement is slow to route and says little
                Some((rc, every)) if (ep + 1) % every.max(1) == 0 && 2 * (ep + 1) >= epochs => {
                    if let Some(lv) = live.as_deref_mut() {
                        lv.stage(live::ST_ROUTE);
                        lv.tick();
                    }
                    let tr = Instant::now();
                    let res: Vec<(Vec<Pose>, f64, Routed)> = pop
                        .par_iter()
                        .map(|c| {
                            let (mut ev, mut rng) = (c.ev.clone(), c.rng.clone());
                            if ev.ov > 0.0 || ev.board > 0.0 {
                                legalize_ev(m, &ix, &mut ev, &free, &mut rng);
                            }
                            let r = rc.route(m, start, &ev.st);
                            let sc = rc.score(&r, ev.as_cost(m).rules);
                            (ev.st.clone(), sc, r)
                        })
                        .collect();
                    let bi = (0..res.len()).min_by(|&a, &b| res[a].1.partial_cmp(&res[b].1).unwrap()).unwrap();
                    let est_rank = {
                        let mut o: Vec<usize> = (0..pop.len()).collect();
                        o.sort_by(|&a, &b| pop[a].ev.cost(m, 1.0).partial_cmp(&pop[b].ev.cost(m, 1.0)).unwrap());
                        o.iter().position(|&x| x == bi).unwrap()
                    };
                    eprintln!("  epoch {}: {} placements routed in {:.0} s; best {:.1} mm, {} vias, {} open (score {:.1}; {} by the estimate)",
                              ep + 1, res.len(), tr.elapsed().as_secs_f64(), res[bi].2.length_mm, res[bi].2.vias, res[bi].2.unrouted,
                              res[bi].1, est_rank + 1);
                    if let Some(lv) = live.as_deref_mut() {
                        let s = lv.stats.clone();
                        lv.stage(live::ST_ANNEAL);
                        lv.epoch(live::Stats { routed: Some((res[bi].2.length_mm, res[bi].2.vias, res[bi].2.unrouted)), ..s });
                        lv.tick();
                    }
                    let sc: Vec<f64> = res.iter().map(|x| x.1).collect();
                    for (c, (st, v, r)) in pop.iter_mut().zip(res) {
                        if c.routed.as_ref().is_none_or(|b| v < b.1) {
                            c.routed = Some((st, v, r));
                        }
                    }
                    sc
                }
                _ => pop.iter().map(|c| c.ev.cost(m, 1.0)).collect(),
            };
            let mut order: Vec<usize> = (0..pop.len()).collect();
            order.sort_by(|&a, &b| score[a].partial_cmp(&score[b]).unwrap());
            let k = ((pop.len() as f64 * select) as usize).min(pop.len() / 2);
            for r in 0..k {
                let (good, bad) = (order[r % k.max(1)], order[pop.len() - 1 - r]);
                let ev = pop[good].ev.clone();
                pop[bad].ev = ev;
            }
            if let Some(lv) = live.as_deref_mut() {
                // chain 0 replaced by a better one: its parts jump there
                let st = pop[0].ev.st.clone();
                pop[0].trace.sample(&st);
                let mut tr = std::mem::take(&mut pop[0].trace);
                lv.steps(&mut tr);
                pop[0].trace = tr;
            }
        }
    }
    let routed: Vec<(Vec<Pose>, f64, Routed)> = pop.iter().filter_map(|c| c.routed.clone()).collect();
    let done = finish(m, &ix, &free, pop.into_iter().map(|c| (c.best.0, c.rng)).collect());
    let Some((rc, _)) = rt else { return done.into_iter().map(|(st, c)| (st, c, None)).collect() };
    if let Some(lv) = live.as_deref_mut() {
        lv.stage(live::ST_FINAL);
        lv.tick();
    }
    // every chain's best by the estimate routed too; with the best routed placements of the epochs, ranked by routes
    let tr = Instant::now();
    let mut out: Vec<(Vec<Pose>, Cost, Option<(f64, Routed)>)> = done
        .into_par_iter()
        .map(|(st, c)| {
            let r = rc.route(m, start, &st);
            let v = rc.score(&r, c.rules);
            (st, c, Some((v, r)))
        })
        .collect();
    eprintln!("  final: {} placements routed in {:.0} s", out.len(), tr.elapsed().as_secs_f64());
    for (st, v, r) in routed {
        let c = Eval::new(m, &st).as_cost(m);
        out.push((st, c, Some((v, r))));
    }
    out
}

/// each chain's best placement legalised (greedy, hard terms x100) and scored exactly
fn finish(m: &Model, ix: &Index, free: &[usize], bests: Vec<(Vec<Pose>, Rng)>) -> Vec<(Vec<Pose>, Cost)> {
    bests.into_par_iter()
        .map(|(st, mut rng)| {
            let mut ev = Eval::new(m, &st);
            if ev.ov > 0.0 || ev.board > 0.0 {
                legalize_ev(m, ix, &mut ev, free, &mut rng);
            }
            (ev.st.clone(), ev.as_cost(m))
        })
        .collect()
}

/// the move tables: free parts, near rules (part, its pad, the target pad, max centre distance), parts with the same
/// footprint; an edge rule's jump radius is its max plus both pads' reach (their largest half size in the start variant)
#[allow(clippy::type_complexity)]
fn move_tables(m: &Model) -> (Vec<usize>, Vec<(usize, (usize, usize), (usize, usize), f64)>, Vec<Vec<usize>>) {
    let free: Vec<usize> = (0..m.parts.len()).filter(|&i| !m.parts[i].fixed).collect();
    let near = m
        .rules
        .iter()
        .filter_map(|(r, _)| match r {
            Rule::Near { a, b, max, edge, .. } => {
                let reach = |p: (usize, usize)| {
                    let q = &m.parts[p.0].var[0].1[p.1];
                    q.hw.max(q.hh) + q.r
                };
                Some((a.0, *a, *b, if *edge { max + reach(*a) + reach(*b) } else { *max }))
            }
            _ => None,
        })
        .collect();
    let same_fp = (0..m.parts.len())
        .map(|i| free.iter().copied().filter(|&j| j != i && m.parts[j].fpid == m.parts[i].fpid).collect())
        .collect();
    (free, near, same_fp)
}

/// the annealing schedule's start temperature (median uphill delta of large random moves) and the board span
#[allow(clippy::type_complexity)]
fn schedule(m: &Model, ix: &Index, start: &[Pose], free: &[usize], near: &[(usize, (usize, usize), (usize, usize), f64)],
            same_fp: &[Vec<usize>], seed: u64) -> (f64, f64) {
    let span = {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in &m.outline {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
        (x1 - x0).max(y1 - y0)
    };
    // T0 = median uphill delta of large random moves
    let base = Eval::new(m, start);
    let t0 = {
        let mut c = Chain { ev: base.clone(), rng: Rng(seed | 1), best: (start.to_vec(), 0.0), routed: None, trace: Trace::default() };
        let cur = c.ev.cost(m, 1.0);
        let mut ups = Vec::new();
        for _ in 0..300 {
            if let Some((ch, n)) = random_move(m, &mut c, &free, &near, &same_fp, span / 8.0) {
                let v = c.ev.propose(m, &ix, &ch[..n], 1.0);
                if v > cur {
                    ups.push(v - cur);
                }
                c.ev.reject();
            }
        }
        ups.sort_by(|a, b| a.partial_cmp(b).unwrap());
        ups.get(ups.len() / 2).copied().unwrap_or(1.0).max(1e-3)
    };
    (t0, span)
}

/// Greedy repair with the hard terms weighted 100x until nothing overlaps.
fn legalize_ev(m: &Model, ix: &Index, ev: &mut Eval, free: &[usize], rng: &mut Rng) {
    let mut cur = ev.cost(m, 100.0);
    for it in 0..60000 {
        if ev.ov <= 0.0 && ev.board <= 0.0 {
            break;
        }
        let i = free[rng.below(free.len())];
        let s = if it < 30000 { 0.25 } else { 0.6 };
        let mut p = ev.st[i];
        p.x += rng.normal() * s;
        p.y += rng.normal() * s;
        let v = ev.propose(m, ix, &[(i, p)], 100.0);
        if v < cur {
            ev.accept();
            cur = v;
        } else {
            ev.reject();
        }
    }
}

fn breakdown(c: &Cost) -> Value {
    json!({"total": c.total, "wirelength": c.wl, "crossings": c.crossings, "crossing_cost": c.cross,
           "rules": c.rules, "overlap_mm2": c.overlap_mm2, "board": c.board, "angled_parts": c.angled})
}

fn rule_report(m: &Model, st: &[Pose]) -> Vec<Value> {
    m.rules
        .iter()
        .map(|(r, why)| {
            let (pen, val, lim) = m.rule_pen(st, r);
            let kind = match r {
                Rule::Near { .. } => "near",
                Rule::Closer { .. } => "closer",
                Rule::Loop { .. } => "loop",
                Rule::Apart { .. } => "apart",
            };
            let edge = matches!(r, Rule::Near { edge: true, .. });
            json!({"type": kind, "why": why, "value": (val * 100.0).round() / 100.0, "limit": lim,
                   "penalty": (pen * 100.0).round() / 100.0, "ok": pen <= 1e-9, "edge": edge})
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: pcbplace <problem.json> <rules.json> <out.json> [--chains N] [--moves N] [--top K] [--seed S] [--eval]");
        std::process::exit(2);
    }
    let opt = |name: &str, d: usize| -> usize {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(d)
    };
    let eval_only = args.iter().any(|a| a == "--eval");
    let (chains, moves, top, seed) = (opt("--chains", 36), opt("--moves", 200_000), opt("--top", 6), opt("--seed", 1) as u64);
    let epochs = opt("--epochs", 20);
    let select: f64 = args.iter().position(|a| a == "--select").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(0.5);
    let t0 = Instant::now();
    let gap: f64 = args.iter().position(|a| a == "--gap").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(0.25);
    // rotations: 45-degree steps where the export has them (place_export.py: 8 variants), --rot-step 90 for right
    // angles only; every movable part at 45 degrees costs --angle-cost (about one airwire crossing)
    let fopt = |name: &str, d: f64| -> f64 { args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(d) };
    let m = load(&args[1], &args[2], gap, fopt("--rot-step", 45.0), fopt("--angle-cost", 2.0), fopt("--pour-weight", 0.25),
                 fopt("--rule-weight", 1.0));
    let start: Vec<Pose> = {
        let p: ProblemIn = serde_json::from_slice(&std::fs::read(&args[1]).unwrap()).unwrap();
        p.parts.iter().map(|q| Pose { x: q.x, y: q.y, k: 0 }).collect()
    };
    // --route <model.json> <spec.json>: the router in the search
    let rt: Option<RouteCtx> = args.iter().position(|a| a == "--route").map(|i| {
        let (mo, sp) = (args.get(i + 1).expect("--route <model.json> <spec.json>"), args.get(i + 2).expect("--route <model.json> <spec.json>"));
        RouteCtx::new(&m, &start, mo, sp, fopt("--via-cost", 1.5))
    });
    let route_every = opt("--route-every", 5);
    let c0 = m.cost(&start);
    let free = m.parts.iter().filter(|p| !p.fixed).count();
    eprintln!(
        "pcbplace: {} parts ({} free), {} nets, {} rules; current cost {:.1} (wl {:.1}, {} crossings, rules {:.1}, overlap {:.2} mm2)",
        m.parts.len(),
        free,
        m.nets.len(),
        m.rules.len(),
        c0.total,
        c0.wl,
        c0.crossings,
        c0.rules,
        c0.overlap_mm2
    );
    let parts_json = |st: &[Pose]| -> Vec<Value> {
        st.iter()
            .enumerate()
            .map(|(i, s)| json!({"ref": m.parts[i].refdes, "x": s.x, "y": s.y, "rot": m.parts[i].var[s.k as usize].0}))
            .collect()
    };
    let mut out = json!({"current": {"cost": breakdown(&c0), "rules": rule_report(&m, &start)}});
    if !eval_only {
        {
            // speed report: full evaluation vs incremental proposal
            let ix = build_index(&m);
            let n1 = 2000;
            let tb = Instant::now();
            for _ in 0..n1 {
                std::hint::black_box(m.cost(&start));
            }
            let full = tb.elapsed().as_secs_f64() / n1 as f64 * 1e6;
            let mut ev = Eval::new(&m, &start);
            let free: Vec<usize> = (0..m.parts.len()).filter(|&i| !m.parts[i].fixed).collect();
            let mut rng = Rng(7);
            let tb = Instant::now();
            for _ in 0..20000 {
                if free.is_empty() { break; }
                let i = free[rng.below(free.len())];
                let mut p = ev.st[i];
                p.x += rng.normal() * 0.5;
                std::hint::black_box(ev.propose(&m, &ix, &[(i, p)], 1.0));
                ev.reject();
            }
            let inc = tb.elapsed().as_secs_f64() / 20000.0 * 1e6;
            eprintln!("  cost: full {:.1} us, incremental {:.2} us per move -> {} chains x {} moves, {} epochs, select {}",
                      full, inc, chains, moves, epochs, select);
        }
        let ts = Instant::now();
        // --live <dir>: the live view's step log (live.rs)
        let mut live = args.iter().position(|a| a == "--live").and_then(|i| args.get(i + 1)).and_then(|d| {
            let l = PlaceLive::start(d, &m, &start, chains, seed, epochs);
            if l.is_none() {
                eprintln!("pcbplace: --live {d}: cannot write there - no live view");
            }
            l
        });
        let mut res = search(&m, &start, chains, moves, epochs, select, seed, rt.as_ref().map(|r| (r, route_every)), live.as_mut());
        eprintln!("  search {:.2} s ({:.2} M moves/s over all chains)", ts.elapsed().as_secs_f64(),
                  chains as f64 * moves as f64 / ts.elapsed().as_secs_f64() / 1e6);
        // legal results first, then by the routed score (--route) or the cost
        let key = |x: &(Vec<Pose>, Cost, Option<(f64, Routed)>)| x.2.as_ref().map_or(x.1.total, |r| r.0);
        res.sort_by(|a, b| {
            let la = a.1.overlap_mm2 <= 0.0 && a.1.board <= 0.0;
            let lb = b.1.overlap_mm2 <= 0.0 && b.1.board <= 0.0;
            lb.cmp(&la).then(key(a).partial_cmp(&key(b)).unwrap())
        });
        let mut cands: Vec<Value> = Vec::new();
        let mut kept: Vec<Vec<Pose>> = Vec::new();
        for (st, c, r) in &res {
            let distinct = kept.iter().all(|k| k.iter().zip(st).map(|(a, b)| dist((a.x, a.y), (b.x, b.y))).sum::<f64>() > 1.0);
            if !distinct {
                continue;
            }
            kept.push(st.clone());
            let routed = r.as_ref().map(|(v, x)| json!({"score": v, "length_mm": x.length_mm, "vias": x.vias, "unrouted": x.unrouted, "secs": x.secs}));
            cands.push(json!({"cost": breakdown(c), "legal": c.overlap_mm2 <= 0.0 && c.board <= 0.0,
                              "rules": rule_report(&m, st), "parts": parts_json(st), "routed": routed}));
            if cands.len() >= top {
                break;
            }
        }
        if let Some(lv) = live.take() {
            let (bytes, spent) = lv.finish(&res[0].0);
            eprintln!("  live: {:.2} MB, {:.3}s on the search threads", bytes as f64 / 1e6, spent);
        }
        if let Some((v, r)) = &res[0].2 {
            eprintln!("pcbplace: best routed {:.1} mm, {} vias, {} open (score {:.1})", r.length_mm, r.vias, r.unrouted, v);
        }
        let b = &res[0].1;
        eprintln!(
            "pcbplace: best cost {:.1} (wl {:.1}, {} crossings, rules {:.1}, overlap {:.3} mm2, board {:.3}) in {:.1}s",
            b.total,
            b.wl,
            b.crossings,
            b.rules,
            b.overlap_mm2,
            b.board,
            t0.elapsed().as_secs_f64()
        );
        out["candidates"] = Value::Array(cands);
    }
    std::fs::write(&args[3], serde_json::to_vec_pretty(&out).unwrap()).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn toy() -> Model {
        // 6 parts on a 20x20 board, 3 nets, one near rule
        let mk = |r: &str, pads: Vec<(i32, f64, f64)>| Part {
            refdes: r.into(),
            fpid: "x".into(),
            side: 1,
            fixed: false,
            var: (0..8)
                .map(|k| {
                    let a = std::f64::consts::FRAC_PI_4 * k as f64;
                    let rot = |x: f64, y: f64| (x * a.cos() + y * a.sin(), -x * a.sin() + y * a.cos());
                    let h = if k % 2 == 1 { 1.0 } else if k % 4 == 0 { 1.0 } else { 0.6 };
                    let v = if k % 2 == 1 { 1.0 } else if k % 4 == 0 { 0.6 } else { 1.0 };
                    // pads 0.6 x 0.5 mm: their box at right angles, the inscribed circle at 45 degrees
                    let (hw, hh, r) = if k % 2 == 1 { (0.0, 0.0, 0.25) } else if k % 4 == 0 { (0.3, 0.25, 0.0) } else { (0.25, 0.3, 0.0) };
                    (45.0 * k as f64,
                     pads.iter().map(|&(n, x, y)| { let (a, b) = rot(x, y); Pad { net: n, dx: a, dy: b, hw, hh, r } }).collect(),
                     [-h, -v, h, v])
                })
                .collect(),
            pad_index: [("1".to_string(), 0), ("2".to_string(), 1)].into_iter().collect(),
            rots: (0..8).collect(),
            angled: (0..8).map(|k| k % 2 == 1).collect(),
        };
        let parts = vec![mk("A", vec![(0, -0.7, 0.0), (1, 0.7, 0.0)]), mk("B", vec![(1, -0.7, 0.0), (2, 0.7, 0.0)]),
                         mk("C", vec![(2, -0.7, 0.0), (0, 0.7, 0.0)]), mk("D", vec![(0, -0.7, 0.0), (2, 0.7, 0.0)]),
                         mk("E", vec![(1, -0.7, 0.0), (0, 0.7, 0.0)]), mk("F", vec![(2, -0.7, 0.0), (1, 0.7, 0.0)])];
        let mut nets = Vec::new();
        for n in 0..3 {
            let mut pads = Vec::new();
            for (pi, p) in parts.iter().enumerate() {
                for (k, pd) in p.var[0].1.iter().enumerate() {
                    if pd.net == n { pads.push((pi, k)); }
                }
            }
            nets.push((format!("N{n}"), 1.0, pads));
        }
        Model {
            parts,
            rules: vec![(Rule::Near { a: (0, 0), b: (3, 1), max: 1.5, w: 10.0, edge: false }, "t".into()),
                        (Rule::Near { a: (1, 1), b: (5, 0), max: 0.8, w: 10.0, edge: true }, "e".into()),
                        (Rule::Loop { pads: vec![(1, 0), (2, 0), (4, 1)], max: 2.0, w: 3.0 }, "l".into())],
            nets,
            outline: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            edge: 0.3,
            w: Weights { wl: 1.0, cross: 2.0, overlap: 400.0, board: 400.0, angle: 2.0 },
        }
    }

    #[test]
    fn incremental_matches_full() {
        let m = toy();
        let ix = build_index(&m);
        let start: Vec<Pose> = (0..6).map(|i| Pose { x: 3.0 + 2.5 * i as f64, y: 5.0 + (i % 2) as f64 * 3.0, k: 0 }).collect();
        let mut ev = Eval::new(&m, &start);
        let mut rng = Rng(42);
        for step in 0..3000 {
            let i = rng.below(6);
            let mut p = ev.st[i];
            p.x += rng.normal() * 2.0;
            p.y += rng.normal() * 2.0;
            if step % 3 == 0 { p.k = rng.below(8) as u8; }
            let ch: Vec<(usize, Pose)> = if step % 5 == 0 {
                let j = (i + 1) % 6;
                let (pi, pj) = (ev.st[i], ev.st[j]);
                vec![(i, Pose { x: pj.x, y: pj.y, k: pi.k }), (j, Pose { x: pi.x, y: pi.y, k: pj.k })]
            } else { vec![(i, p)] };
            let v = ev.propose(&m, &ix, &ch, 1.0);
            if rng.unit() < 0.5 { ev.accept() } else { ev.reject() }
            let full = m.cost(&ev.st).total;
            let incr = ev.cost(&m, 1.0);
            if rng.unit() < 2.0 { let _ = v; }
            assert!((full - incr).abs() < 1e-6 * full.abs().max(1.0), "step {step}: full {full} vs incremental {incr}");
        }
    }

    /// pad edge to pad edge: boxes at right angles, the inscribed circle at 45 degrees, 0 when the pads overlap
    #[test]
    fn pad_gap_edge_to_edge() {
        let m = toy();
        let at = |x: f64, y: f64, k: u8| Pose { x, y, k };
        let mut st: Vec<Pose> = (0..6).map(|i| at(3.0 * i as f64, 15.0, 0)).collect();
        // A pad 1 at x + 0.7 (box half 0.3 x 0.25); D pad 2 at x + 0.7: side by side along x, 2.0 mm between centres
        st[0] = at(5.0, 5.0, 0);
        st[3] = at(7.0, 5.0, 0);
        let (a, d) = ((0, 1), (3, 1));
        assert!((m.pad_gap(&st, a, d) - (2.0 - 0.6)).abs() < 1e-9);
        // diagonal: 1.0 / 0.8 mm between centres -> gaps 0.4 / 0.3 -> 0.5
        st[3] = at(6.0, 5.8, 0);
        assert!((m.pad_gap(&st, a, d) - 0.5).abs() < 1e-9);
        // overlapping copper
        st[3] = at(5.3, 5.1, 0);
        assert_eq!(m.pad_gap(&st, a, d), 0.0);
        // a long pad (2.0 x 0.6 mm, end-on): 1.6 mm between centres, 0.3 mm of gap - what the centre rule could not see
        let mut m2 = toy();
        for v in m2.parts[3].var.iter_mut().step_by(2) {
            for p in v.1.iter_mut() {
                (p.hw, p.hh) = (1.0, 0.3);
            }
        }
        st[3] = at(7.3 - 0.7, 5.0, 0);
        assert!((m2.pad_gap(&st, a, d) - 0.3).abs() < 1e-9 && (dist(m2.pad_xy(&st, a), m2.pad_xy(&st, d)) - 1.6).abs() < 1e-9);
        // 45 degrees: the pad is its inscribed circle (r 0.25) - never nearer than the turned pad
        st[0] = at(5.0, 5.0, 1);
        st[3] = at(9.0, 5.0, 0);
        let (pa, pd) = (m.pad_xy(&st, a), m.pad_xy(&st, d));
        let box_gap = ((pa.0 - pd.0).abs() - 0.3).max(0.0).hypot(((pa.1 - pd.1).abs() - 0.25).max(0.0));
        assert!((m.pad_gap(&st, a, d) - (box_gap - 0.25)).abs() < 1e-9);
        // the rule: value and limit are the gap and max, the centre rule on the same pads is unchanged
        let r = Rule::Near { a, b: d, max: 0.8, w: 10.0, edge: true };
        let (pen, val, lim) = m.rule_pen(&st, &r);
        assert!((val - m.pad_gap(&st, a, d)).abs() < 1e-12 && lim == 0.8 && (pen - 10.0 * (val - 0.8)).abs() < 1e-9);
        let (_, vc, _) = m.rule_pen(&st, &Rule::Near { a, b: d, max: 0.8, w: 10.0, edge: false });
        assert!((vc - dist(pa, pd)).abs() < 1e-12);
    }

    /// --live records chain 0 between its moves: the search gives the same placements with and without it, and the
    /// step log ends in the placement ranked first
    #[test]
    fn live_does_not_change_the_search() {
        let m = toy();
        let start: Vec<Pose> = (0..6).map(|i| Pose { x: 3.0 + 2.5 * i as f64, y: 5.0 + (i % 2) as f64 * 3.0, k: 0 }).collect();
        let a = search(&m, &start, 4, 4000, 5, 0.5, 7, None, None);
        let dir = std::env::temp_dir().join(format!("pcbplace_live_{}", std::process::id()));
        let mut lv = PlaceLive::start(dir.to_str().unwrap(), &m, &start, 4, 7, 5).unwrap();
        let b = search(&m, &start, 4, 4000, 5, 0.5, 7, None, Some(&mut lv));
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert!(x.0 == y.0 && x.1.total == y.1.total, "live changed the search");
        }
        lv.finish(&b[0].0);
        let read = |f: &str| -> Value { serde_json::from_slice(&std::fs::read(dir.join(f)).unwrap()).unwrap() };
        let head = read("head.json");
        assert_eq!(head["done"], true);
        assert_eq!(head["kind"], "place");
        let last = read(&format!("k{}.json", head["seq"]));
        let parts = last["state"]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 18);
        for (i, p) in b[0].0.iter().enumerate() {
            assert_eq!(parts[3 * i].as_i64().unwrap(), (p.x * 1000.0).round() as i64);
            assert_eq!(parts[3 * i + 2].as_u64().unwrap(), p.k as u64);
        }
        // the steps: parts with poses, epochs with their numbers
        let steps: usize = (1..=head["seq"].as_u64().unwrap())
            .map(|k| read(&format!("k{k}.json"))["ops"].as_array().unwrap().iter().filter(|o| o[0] == "p").count())
            .sum();
        assert!(steps >= 5, "{steps} pose steps");
        assert_eq!(read("base.json")["parts"].as_array().unwrap().len(), 6);
        std::fs::remove_dir_all(&dir).ok();
    }
}
