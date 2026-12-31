//! pcbplace's live view (--live <dir>): chain 0's parts as they move, a few steps per epoch, the temperature steps and
//! selections, the routed epochs (--route) and the final placement - written by pcbr's live writer
//! (pcbr/src/live.rs: base.json once, k<seq>.json checkpoints, head.json; format in docs/pcbr.md "Live view").
//! Only chain 0 records, and only between its moves (the move loop is cut into LIVE_STEPS pieces per epoch): the
//! search is the same with or without it.

use super::{Model, Pose};
use pcbr::live::{ints, json_str, um, Chunk, Writer};
use std::fmt::Write as _;

/// samples of chain 0 per epoch
pub const LIVE_STEPS: usize = 16;

const OP_POSE: i32 = 0;
const OP_EPOCH: i32 = 1;
const OP_STAGE: i32 = 2;
const OP_ROUTED: i32 = 3;

pub const ST_ANNEAL: i32 = 0;
pub const ST_ROUTE: i32 = 1;
pub const ST_FINAL: i32 = 2;
pub const ST_DONE: i32 = 3;
const STAGES: [&str; 4] = ["annealing", "routing placements", "final placements", "done"];

/// past this many numbers in a checkpoint, the pose steps are merged (each part's latest pose)
const CAP_INTS: usize = 200_000;

/// what chain 0 recorded in an epoch: steps of [n, (part, x, y, variant)*] (micrometres)
#[derive(Default, Clone)]
pub struct Trace {
    pub on: bool,
    pub steps: Vec<i32>,
    last: Vec<(i32, i32, u8)>,
    /// seconds spent sampling (on chain 0's thread)
    pub spent: f64,
}

impl Trace {
    pub fn new(on: bool, start: &[Pose]) -> Trace {
        Trace { on, steps: Vec::new(), last: start.iter().map(|p| (um(p.x), um(p.y), p.k)).collect(), spent: 0.0 }
    }
    /// the parts that moved since the last sample
    pub fn sample(&mut self, st: &[Pose]) {
        let t = std::time::Instant::now();
        let at = self.steps.len();
        self.steps.push(0);
        let mut n = 0;
        for (i, p) in st.iter().enumerate() {
            let q = (um(p.x), um(p.y), p.k);
            if q != self.last[i] {
                self.last[i] = q;
                self.steps.extend_from_slice(&[i as i32, q.0, q.1, q.2 as i32]);
                n += 1;
            }
        }
        if n == 0 {
            self.steps.truncate(at);
        } else {
            self.steps[at] = n;
        }
        self.spent += t.elapsed().as_secs_f64();
    }
}

#[derive(Clone, Default)]
pub struct Stats {
    pub stage: i32,
    pub epoch: usize,
    pub epochs: usize,
    pub temp: f64,
    pub cost: f64,
    pub best: f64,
    pub wl: f64,
    pub crossings: usize,
    pub rules: f64,
    pub overlap: f64,
    pub routed: Option<(f64, usize, usize)>,
}

pub struct PlaceLive {
    w: Writer,
    /// the poses as last recorded (the state)
    state: Vec<(i32, i32, u8)>,
    /// ops: [kind, len, numbers..]*
    ops: Vec<i32>,
    pub stats: Stats,
    chains: usize,
    seed: u64,
    stage_end: bool,
    /// seconds spent on the search's threads (chain 0's samples, the epoch ends)
    pub spent: f64,
}

fn stats_json(s: &Stats, chains: usize, seed: u64) -> String {
    let mut o = format!(
        "{{\"stage\":{},\"epoch\":{},\"epochs\":{},\"temp\":{:.4},\"cost\":{:.2},\"best\":{:.2},\"wl\":{:.2},\"crossings\":{},\"rules\":{:.2},\"overlap\":{:.3},\"chains\":{chains},\"seed\":{seed}",
        json_str(STAGES[s.stage as usize]),
        s.epoch,
        s.epochs,
        s.temp,
        s.cost,
        s.best,
        s.wl,
        s.crossings,
        s.rules,
        s.overlap
    );
    if let Some((mm, vias, open)) = s.routed {
        let _ = write!(o, ",\"routed\":{{\"mm\":{mm:.1},\"vias\":{vias},\"open\":{open}}}");
    }
    o.push('}');
    o
}

/// the static problem: outline, parts with their variants (rotation, courtyard incl. the routing gap, pads), nets
pub fn base_json(m: &Model) -> String {
    let mut out = String::with_capacity(1 << 16);
    out.push_str("{\"outline\":[");
    ints(&mut out, &m.outline.iter().flat_map(|p| [um(p[0]), um(p[1])]).collect::<Vec<_>>());
    let _ = write!(out, "],\"edge\":{},\"parts\":[", um(m.edge));
    for (i, p) in m.parts.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"ref\":{},\"side\":{},\"fixed\":{},\"var\":[", json_str(&p.refdes), p.side, p.fixed);
        for (k, (rot, pads, crt)) in p.var.iter().enumerate() {
            if k > 0 {
                out.push(',');
            }
            let _ = write!(out, "[{},", (rot * 10.0).round() as i32);
            ints(&mut out, &crt.iter().map(|&c| um(c)).collect::<Vec<_>>());
            out.push(',');
            // pads: dx, dy, half w, half h, radius (a pad at an odd angle: its inscribed circle), net
            ints(&mut out, &pads.iter().flat_map(|q| [um(q.dx), um(q.dy), um(q.hw), um(q.hh), um(q.r), q.net]).collect::<Vec<_>>());
            out.push(']');
        }
        out.push_str("]}");
    }
    out.push_str("],\"nets\":[");
    for (k, (name, w, pads)) in m.nets.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        let _ = write!(out, "[{},{:.3},", json_str(name), w);
        ints(&mut out, &pads.iter().flat_map(|&(a, b)| [a as i32, b as i32]).collect::<Vec<_>>());
        out.push(']');
    }
    out.push_str("]}");
    out
}

impl PlaceLive {
    pub fn start(dir: &str, m: &Model, start: &[Pose], chains: usize, seed: u64, epochs: usize) -> Option<PlaceLive> {
        let w = Writer::start(dir, "place", "pcbplace", &base_json(m))?;
        let c = m.cost(start);
        let mut l = PlaceLive {
            w,
            state: start.iter().map(|p| (um(p.x), um(p.y), p.k)).collect(),
            ops: Vec::with_capacity(1 << 14),
            stats: Stats { epochs, cost: c.total, best: c.total, wl: c.wl, crossings: c.crossings, rules: c.rules, overlap: c.overlap_mm2, ..Default::default() },
            chains,
            seed,
            stage_end: false,
            spent: 0.0,
        };
        l.stage(ST_ANNEAL);
        l.flush(true);
        Some(l)
    }

    fn op(&mut self, k: i32, v: &[i32]) {
        self.ops.push(k);
        self.ops.push(v.len() as i32);
        self.ops.extend_from_slice(v);
    }

    pub fn stage(&mut self, st: i32) {
        self.stats.stage = st;
        self.op(OP_STAGE, &[st]);
        self.stage_end = true;
    }

    /// chain 0's steps of an epoch (the trace emptied)
    pub fn steps(&mut self, tr: &mut Trace) {
        let t = std::time::Instant::now();
        self.spent += std::mem::take(&mut tr.spent);
        let mut k = 0;
        while k < tr.steps.len() {
            let n = tr.steps[k] as usize;
            let s = &tr.steps[k + 1..k + 1 + 4 * n];
            for q in s.chunks(4) {
                self.state[q[0] as usize] = (q[1], q[2], q[3] as u8);
            }
            self.ops.push(OP_POSE);
            self.ops.push((4 * n) as i32);
            self.ops.extend_from_slice(s);
            k += 1 + 4 * n;
        }
        tr.steps.clear();
        if self.ops.len() > CAP_INTS {
            self.merge();
        }
        self.spent += t.elapsed().as_secs_f64();
    }

    /// an epoch's end: its stats (temperature, chain 0's cost terms, the best of all chains)
    pub fn epoch(&mut self, s: Stats) {
        let r = s.routed;
        self.stats = Stats { stage: self.stats.stage, epochs: self.stats.epochs, routed: r.or(self.stats.routed), ..s };
        let st = &self.stats;
        let v = [
            st.epoch as i32,
            (st.temp * 1000.0) as i32,
            (st.cost * 100.0) as i32,
            (st.best * 100.0) as i32,
            (st.wl * 100.0) as i32,
            st.crossings as i32,
            (st.rules * 100.0) as i32,
            (st.overlap * 1000.0) as i32,
        ];
        self.op(OP_EPOCH, &v);
        if let Some((mm, vias, open)) = r {
            self.op(OP_ROUTED, &[(mm * 10.0) as i32, vias as i32, open as i32]);
        }
    }

    /// past the cap: all pose steps of this checkpoint as one (each part's latest pose)
    fn merge(&mut self) {
        let mut latest: Vec<Option<[i32; 3]>> = vec![None; self.state.len()];
        let mut rest = Vec::new();
        let mut k = 0;
        while k < self.ops.len() {
            let (kind, n) = (self.ops[k], self.ops[k + 1] as usize);
            let v = &self.ops[k + 2..k + 2 + n];
            if kind == OP_POSE {
                for q in v.chunks(4) {
                    latest[q[0] as usize] = Some([q[1], q[2], q[3]]);
                }
            } else {
                rest.extend_from_slice(&self.ops[k..k + 2 + n]);
            }
            k += 2 + n;
        }
        let pose: Vec<i32> = latest.iter().enumerate().filter_map(|(i, p)| p.map(|p| [i as i32, p[0], p[1], p[2]])).flatten().collect();
        self.ops.clear();
        self.op(OP_POSE, &pose);
        self.ops.extend_from_slice(&rest);
    }

    /// the whole placement (a selection replaced chain 0, the final placement): one step, every part that moved
    pub fn jump(&mut self, st: &[Pose]) {
        let mut tr = Trace { on: true, steps: Vec::new(), last: self.state.clone(), spent: 0.0 };
        tr.sample(st);
        self.steps(&mut tr);
    }

    /// a checkpoint if one is due
    pub fn tick(&mut self) {
        let t = std::time::Instant::now();
        if self.w.due(self.stage_end) {
            self.flush(false);
        }
        self.spent += t.elapsed().as_secs_f64();
    }

    fn chunk(&mut self, key: bool) -> Chunk {
        let ops = std::mem::replace(&mut self.ops, Vec::with_capacity(1 << 14));
        let state = key.then(|| self.state.clone());
        Chunk {
            key,
            done: false,
            stats: stats_json(&self.stats, self.chains, self.seed),
            body: Box::new(move |out: &mut String| {
                out.push_str("\"ops\":[");
                let mut k = 0;
                let mut first = true;
                while k < ops.len() {
                    let (kind, n) = (ops[k], ops[k + 1] as usize);
                    let v = &ops[k + 2..k + 2 + n];
                    k += 2 + n;
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    match kind {
                        OP_POSE => {
                            out.push_str("[\"p\",");
                            ints(out, v);
                            out.push(']');
                        }
                        OP_EPOCH => {
                            let _ = write!(
                                out,
                                "[\"e\",{},{:.3},{:.2},{:.2},{:.2},{},{:.2},{:.3}]",
                                v[0],
                                v[1] as f64 / 1000.0,
                                v[2] as f64 / 100.0,
                                v[3] as f64 / 100.0,
                                v[4] as f64 / 100.0,
                                v[5],
                                v[6] as f64 / 100.0,
                                v[7] as f64 / 1000.0
                            );
                        }
                        OP_ROUTED => {
                            let _ = write!(out, "[\"r\",{:.1},{},{}]", v[0] as f64 / 10.0, v[1], v[2]);
                        }
                        _ => {
                            let _ = write!(out, "[\"s\",{}]", json_str(STAGES[v[0] as usize]));
                        }
                    }
                }
                out.push(']');
                if let Some(st) = state {
                    out.push_str(",\"state\":{\"parts\":");
                    ints(out, &st.iter().flat_map(|q| [q.0, q.1, q.2 as i32]).collect::<Vec<_>>());
                    out.push('}');
                }
            }),
        }
    }

    fn flush(&mut self, force_key: bool) {
        self.stage_end = false;
        let key = force_key || self.w.key_next();
        let c = self.chunk(key);
        self.w.send(c);
    }

    /// the final placement as the last state; (bytes written, seconds spent on the search's threads)
    pub fn finish(mut self, best: &[Pose]) -> (u64, f64) {
        self.stage(ST_DONE);
        self.jump(best);
        let c = self.chunk(true);
        let spent = self.spent;
        (self.w.finish(c), spent)
    }
}
