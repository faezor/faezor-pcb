//! The router in the search: a placement routed by pcbr in quick mode without KiCad. The
//! board model is exported once for the current placement (tools/board_export.py) with its routing spec
//! (tools/pcbr.py spec); for another placement each footprint's pads are moved with it - checked against the pad
//! offsets KiCad computed for every rotation (place_export.py), so a wrong rotation sense fails loudly instead of
//! routing a different board.

use super::{Model as Placer, Pose};
use pcbr::model::{self, Model};
use std::process::{Command, Stdio};
use std::time::Instant;

pub struct RouteCtx {
    base: Model,
    spec: String,
    /// per placer part: its pads in the model
    pads_of: Vec<Vec<usize>>,
    pub via_cost: f64,
}

#[derive(Clone, Debug)]
pub struct Routed {
    pub length_mm: f64,
    pub vias: usize,
    pub unrouted: usize,
    pub secs: f64,
}

const TOL: f64 = 2e-3;

/// a footprint turned by `d` radians; `s` the sense (+1 as KiCad on the front, -1 mirrored)
fn turn(s: f64, d: f64, x: f64, y: f64) -> (f64, f64) {
    (x * d.cos() + s * y * d.sin(), -s * x * d.sin() + y * d.cos())
}

impl RouteCtx {
    pub fn new(pl: &Placer, start: &[Pose], model: &str, spec: &str, via_cost: f64) -> RouteCtx {
        let mut base: Model = model::load(model);
        let spec = spec.to_owned();
        // pours as KiCad refills them round any placement: filled to their outline (the router predicts the refill
        // of a yield net from there and joins what it would cut off)
        for z in base.zones.iter_mut() {
            if z.keepout.is_none() && !z.net.is_empty() {
                z.filled = z.layers.iter().map(|l| (l.to_string(), z.outline.clone())).collect();
            }
        }
        let pads_of: Vec<Vec<usize>> =
            pl.parts.iter().map(|p| (0..base.pads.len()).filter(|&i| base.pads[i].refdes == p.refdes).collect()).collect();
        // the model's pads must sit where the placer's current pose puts them
        for (i, p) in pl.parts.iter().enumerate() {
            let (x0, y0) = (start[i].x, start[i].y);
            for &q in &pads_of[i] {
                let pd = &base.pads[q];
                let (ox, oy) = (pd.pos[0] - x0, pd.pos[1] - y0);
                let ok = p.var[start[i].k as usize].1.iter().any(|v| (v.dx - ox).abs() < TOL && (v.dy - oy).abs() < TOL);
                assert!(ok, "pcbplace --route: {}.{} at {:.3},{:.3} in the model is not where the placement problem has it \
                             (model and problem from different boards?)", p.refdes, pd.num, pd.pos[0], pd.pos[1]);
            }
        }
        RouteCtx { base, spec, pads_of, via_cost }
    }

    /// the router's model of a placement
    pub fn model_for(&self, pl: &Placer, start: &[Pose], st: &[Pose]) -> Model {
        let mut out = self.base.clone();
        for (i, p) in pl.parts.iter().enumerate() {
            let (a, b) = (start[i], st[i]);
            if a == b {
                continue;
            }
            let (va, vb) = (&p.var[a.k as usize], &p.var[b.k as usize]);
            let d = (vb.0 - va.0).to_radians();
            // the sense that takes the pad offsets of the start rotation onto the new one (KiCad's offsets)
            let fits = |s: f64| {
                va.1.iter().zip(&vb.1).all(|(u, w)| {
                    let (x, y) = turn(s, d, u.dx, u.dy);
                    (x - w.dx).abs() < TOL && (y - w.dy).abs() < TOL
                })
            };
            let s = if fits(1.0) {
                1.0
            } else if fits(-1.0) {
                -1.0
            } else {
                panic!("pcbplace --route: no rotation of {} from {} to {} degrees gives KiCad's pad offsets", p.refdes, va.0, vb.0)
            };
            let mv = |x: f64, y: f64| -> [f64; 2] {
                let (u, w) = turn(s, d, x - a.x, y - a.y);
                [b.x + u, b.y + w]
            };
            for &q in &self.pads_of[i] {
                let pd = &mut out.pads[q];
                pd.pos = mv(pd.pos[0], pd.pos[1]);
                for (_, polys) in pd.polys.iter_mut() {
                    for poly in polys.iter_mut() {
                        for pt in poly.iter_mut() {
                            *pt = mv(pt[0], pt[1]);
                        }
                    }
                }
            }
        }
        for fp in &mut out.fps {
            if let Some(i) = pl.parts.iter().position(|p| p.refdes == fp.refdes) {
                fp.pos = [st[i].x, st[i].y];
            }
        }
        out
    }

    /// Each chain gets its own single-threaded pcbr process. Stream the moved
    /// model and solution so parallel placements never share scratch files.
    pub fn route(&self, pl: &Placer, start: &[Pose], st: &[Pose]) -> Routed {
        let model = self.model_for(pl, start, st);
        let t = Instant::now();
        let bin = std::env::var_os("PCBR_LOCAL").or_else(|| std::env::var_os("PCBR_BIN"))
            .unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/../pcbr/target/release/pcbr").into());
        let mut child = Command::new(&bin).args(["-", &self.spec, "-"])
            .env("PCBR_QUICK", "1").env_remove("PCBR_LIVE")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().unwrap_or_else(|e| panic!("pcbplace: cannot run {bin:?}: {e}"));
        let sent = serde_json::to_writer(child.stdin.take().unwrap(), &model);
        let result = child.wait_with_output().expect("wait for pcbr");
        assert!(result.status.success(), "pcbr failed: {}", String::from_utf8_lossy(&result.stderr));
        sent.expect("send placement to pcbr");
        let sol: serde_json::Value = serde_json::from_slice(&result.stdout).expect("pcbr solution");
        Routed {
            length_mm: sol["length_mm"].as_f64().expect("pcbr length"),
            vias: sol["vias"].as_u64().expect("pcbr vias") as usize,
            unrouted: sol["unrouted"].as_u64().expect("pcbr unrouted") as usize,
            secs: t.elapsed().as_secs_f64(),
        }
    }

    /// the score a routed placement is ranked by (as tools/autoplace.py ranks): length + via cost x vias + the rule
    /// penalty, plus 100 mm per net the router left open
    pub fn score(&self, r: &Routed, rules: f64) -> f64 {
        r.length_mm + self.via_cost * r.vias as f64 + 100.0 * r.unrouted as f64 + rules
    }
}
