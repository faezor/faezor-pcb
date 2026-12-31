//! pcbr: whole-board negotiated router for boards exported by tools/board_export.py.
//!
//!   pcbr <model.json> <spec.json> <solution.json>
//!
//! 1. exact distance fields of the fixed copper on the routing layers (field.rs)
//! 2. per net: its copper islands (the terminals), a window, the neck zone round its own copper; per differential
//!    pair one fat net between two ports (pairs.rs)
//! 3. phase 1: global routing -> guides (groute.rs), PathFinder negotiation of all nets + pair middles together
//!    (route.rs), then legalize: every net clean or unrouted
//! 4. the pairs' P / N tracks and via pairs from their centrelines
//! 5. phase 2: the fixed copper now includes everything routed; the pair members' breakouts (stub / pad -> pair) and
//!    the nets phase 1 left open are negotiated on it
//! 6. solution.json: per net its new segments (copper layer, mm, width) and vias; pair lengths / skew


use pcbr::emit::{group_offsets, prune_net, route_items, route_segs};
use pcbr::env::{bbox, build_fast_grid, chamfer, channels, fat_name, make_ctx, make_net, mult_s, neck_zone, noref_masks, peak_gb, plan_edge_reach, run_phase, seg_len, solution_into, stop_no_way, via_keep, via_types, Acc, Env, Seg};
use pcbr::lengths::{apart_len, lengthen_pair, length_room, lengths, lengths_with_fields, main_layer_ps_mm, net_len_of, pair_len_measure, same_net_fill, same_net_fill_with_fields, BESIDE_TOL, SKEW_BUMP_H};
use pcbr::plane_heal::{apart, plane_heal, plane_islands, plane_mask, refill_why, stitch_net, stitch_todo, Apart, Mask, JOIN_REACH};
use pcbr::walled_in::{walled_in, WallState};
use pcbr::widen::{widen, widen_segs};
use pcbr::{congestion, field, fill, geom, model, pairs, repair, route, skew, why_export};
use field::{Grid, Items, Shape, NONET};
use model::{Model, NetSpec, Spec};
use route::{NetR, Route, State};
use serde_json::json;
use std::collections::HashMap;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut pos: Vec<String> = Vec::new();
    let mut gate_only_path: Option<String> = std::env::var("PCBR_CONGESTION_GATE").ok().filter(|s| !s.is_empty());
    let mut gate_report_path: Option<String> = None;
    let mut why_json_path: Option<String> = std::env::var("PCBR_WHY_JSON").ok().filter(|s| !s.is_empty());
    let mut fail_on_gate: bool = std::env::var("PCBR_FAIL_ON_GATE").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false);
    let mut i_arg = 1usize;
    while i_arg < a.len() {
        match a[i_arg].as_str() {
            "--congestion-gate" => {
                if i_arg + 1 < a.len() && !a[i_arg + 1].starts_with("--") {
                    gate_only_path = Some(a[i_arg + 1].clone());
                    i_arg += 2;
                } else {
                    gate_only_path = Some(String::new());
                    i_arg += 1;
                }
            }
            "--congestion-report" => {
                if i_arg + 1 >= a.len() {
                    eprintln!("--congestion-report requires a file path");
                    std::process::exit(2);
                }
                gate_report_path = Some(a[i_arg + 1].clone());
                i_arg += 2;
            }
            "--why-json" => {
                if i_arg + 1 >= a.len() {
                    eprintln!("--why-json requires a file path");
                    std::process::exit(2);
                }
                why_json_path = Some(a[i_arg + 1].clone());
                i_arg += 2;
            }
            "--fail-on-gate" => {
                fail_on_gate = true;
                i_arg += 1;
            }
            _ => {
                pos.push(a[i_arg].clone());
                i_arg += 1;
            }
        }
    }
    if pos.len() < 2 || (gate_only_path.is_none() && pos.len() < 3) {
        eprintln!("usage: pcbr <model.json> <spec.json> <solution.json> [--congestion-gate <report.json>] [--congestion-report <report.json>] [--fail-on-gate]");
        std::process::exit(2);
    }
    let a: Vec<String> = std::iter::once(a[0].clone()).chain(pos).collect();
    let t0 = Instant::now();
    let log = |s: &str| eprintln!("[{:7.2}s] {}", t0.elapsed().as_secs_f64(), s);
    let mut m: Model = if a[1] == "-" {
        serde_json::from_reader(std::io::stdin().lock()).expect("placement model on stdin")
    } else {
        model::load(&a[1])
    };
    // PCBR_REPAIR_FROM=<a finished solution.json>: a repair of that route (repair.rs) - its open nets and the nets
    // PCBR_REPAIR_NETS names are routed again with the nets in their way, every other net keeps its copper as it is
    let mut spec_v: serde_json::Value = model::load(&a[2]);
    // Score placements independently with bounded negotiation and no rip-up rounds.
    if std::env::var("PCBR_QUICK").as_deref() == Ok("1") {
        let p = &mut spec_v["params"];
        p["max_iters"] = json!(p["max_iters"].as_u64().unwrap_or(12).min(12));
        p["gr_iters"] = json!(p["gr_iters"].as_u64().unwrap_or(6).min(6));
        p["threads"] = json!(1);
        p["candidates"] = json!(1);
        p["rrr_rounds"] = json!(0);
        p["local_rounds"] = json!(0);
    }
    let model_nets: std::collections::HashSet<String> = m.pads.iter().map(|p| p.net.clone()).chain(m.tracks.iter().map(|t| t.0.clone()))
        .chain(m.vias.iter().map(|v| v.0.clone())).chain(m.zones.iter().map(|z| z.net.clone())).collect();
    let repair: Option<repair::Repair> = repair::setup(&a, &mut spec_v, &model_nets, m.layers.len(), &log).map(|(r, kept)| {
        solution_into(&mut m, &kept);
        r
    });
    let sp: Spec = serde_json::from_value(spec_v).unwrap_or_else(|e| panic!("parse {}: {e}", a[2]));
    // PCBR_REFILL_CHECK=<a solution.json>: no routing, nothing written - that finished solution's copper is put on
    // the board and the refill is predicted for it, with the reason for every piece it leaves apart (refill_why)
    let checked: Option<serde_json::Value> = std::env::var("PCBR_REFILL_CHECK").ok().map(|p| {
        let sol: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("PCBR_REFILL_CHECK: cannot read {p}: {e}")))
            .expect("the solution's json");
        solution_into(&mut m, &sol);
        sol
    });
    let pr = sp.params.clone();
    // the searches' memory budget (Ss + heap headroom per state)
    route::SEARCH_CAP.store(((if pr.search_gb > 0.0 { pr.search_gb } else { 8.0 }) * 1e9 / route::SEARCH_BYTES as f64) as usize, std::sync::atomic::Ordering::Relaxed);
    if pr.threads > 0 {
        rayon::ThreadPoolBuilder::new().num_threads(pr.threads).build_global().ok();
    }
    // labels: every net name of the model; pair middles get labels past them (no copper carries those)
    let mut names: Vec<String> = Vec::new();
    let mut lab: HashMap<String, u16> = HashMap::new();
    let add = |s: &str, names: &mut Vec<String>, lab: &mut HashMap<String, u16>| {
        if !s.is_empty() && !lab.contains_key(s) {
            lab.insert(s.to_string(), names.len() as u16);
            names.push(s.to_string());
        }
    };
    for p in &m.pads {
        add(&p.net, &mut names, &mut lab);
    }
    for t in &m.tracks {
        add(&t.0, &mut names, &mut lab);
    }
    for v in &m.vias {
        add(&v.0, &mut names, &mut lab);
    }
    for z in &m.zones {
        add(&z.net, &mut names, &mut lab);
    }
    for ns in &sp.nets {
        add(&ns.name, &mut names, &mut lab);
    }
    let n_real = names.len();
    for ps in &sp.pairs {
        for leg in 0..pairs::MAX_LEGS {
            add(&fat_name(&ps.p, &ps.n, leg), &mut names, &mut lab);
        }
    }
    let mut live = pcbr::live::RouteView::start(&m, &names[..n_real], &sp.route_layers);
    let label = |s: &str| -> u16 { if s.is_empty() { NONET } else { lab[s] } };
    // grid over the outline
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in &m.outline {
        for q in p {
            x0 = x0.min(q[0]);
            y0 = y0.min(q[1]);
            x1 = x1.max(q[0]);
            y1 = y1.max(q[1]);
        }
    }
    let res = sp.res;
    let g = Grid { w: ((x1 - x0) / res).ceil() as usize + 3, h: ((y1 - y0) / res).ceil() as usize + 3, res, x0: x0 - res, y0: y0 - res };
    let nl = sp.route_layers.len();
    let clr = sp.clearance + sp.quant;
    let geo = {
        let mut cells = Vec::new();
        field::poly_cells(&g, &m.outline, 0.0, &mut cells);
        route::Geo::new(&g, &cells, ((0.8 / res).log2().round() as i64).clamp(2, 7) as u32)
    };
    if let Some(d) = &sp.delay {
        assert!(d.layer_ps_mm.len() == m.layers.len() && d.layer_z.len() == m.layers.len(),
                "spec delay: layer_ps_mm and layer_z take one value per copper layer ({} layers, {} / {} given)", m.layers.len(), d.layer_ps_mm.len(), d.layer_z.len());
    }
    for lg in sp.length_groups.iter().filter(|lg| lg.ps) {
        assert!(sp.delay.is_some(), "length group {}: ps needs the spec's delay (layer_ps_mm, layer_z, via_ps_mm)", lg.name);
    }
    for pl in &sp.pair_lengths {
        assert!(!pl.ps || sp.delay.is_some(), "pair length {}: ps needs the spec's delay (layer_ps_mm, layer_z, via_ps_mm)", pl.name);
        assert!(pl.between.is_empty() || pl.between.len() == 2, "pair length {}: between takes two lists of part references", pl.name);
    }
    let mut env = Env {
        geo,
        neck_cost: std::env::var("PCBR_NECK_COST").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0),
        vts: Vec::new(), g, nl, ncu: m.layers.len(), res, clr, radii: Vec::new(), k_via: 0, route_layers: sp.route_layers.clone(), neck_len: sp.neck_len,
        neck_lens: sp.nets.iter().filter(|n| n.neck_len > 0.0).map(|n| (n.name.clone(), n.neck_len)).collect(),
        margin: (pr.margin / res).round() as i32, via_d: sp.via_d, via_hw: via_keep(sp.via_d, sp.via_drill, m.rules.hole_clearance, clr),
        hole_clr: m.rules.hole_clearance, vh_units: 0, hole_to_hole: m.rules.hole_to_hole.max(0.2),
        stitch_neck: m.rules.min_width.max(0.1),
        vgroups: HashMap::new(),
        vbetween: HashMap::new(),
        via_mult: sp.nets.iter().filter(|n| n.via_cost_mult != 1.0).map(|n| (n.name.clone(), n.via_cost_mult as f32)).collect(),
    };
    env.vh_units = env.u(m.rules.hole_to_hole.max(0.2) + sp.via_drill / 2.0 + sp.quant);
    let via_hw = env.via_hw;
    env.k_via = env.class(via_hw + clr);
    // via groups (NetSpec.via_n), all at the pitch round the path's point
    assert!(sp.via_types.is_empty() || sp.nets.iter().all(|n| n.via_n <= 1), "nets[].via_n > 1 is for boards without via_types (a group is made of through vias)");
    for ns in sp.nets.iter().filter(|n| n.via_n > 1) {
        assert!(ns.via_n <= 9, "net {}: via_n {} - a group has 2 to 9 vias", ns.name, ns.via_n);
        assert!(!sp.pairs.iter().any(|p| p.p == ns.name || p.n == ns.name), "net {}: via_n > 1 is not for a pair's members", ns.name);
        let pmin = sp.via_drill + env.hole_to_hole + sp.quant;
        let p = if ns.via_pitch > 0.0 { ns.via_pitch } else { pmin };
        assert!(p >= pmin - 1e-9, "net {}: via_pitch {} mm is under the hole-to-hole distance ({:.3} mm centre to centre)", ns.name, p, pmin);
        let offs = group_offsets(ns.via_n, p);
        let reach = offs.iter().map(|o| o.0.hypot(o.1)).fold(0.0, f64::max);
        env.class(reach + via_hw + clr);
        env.vgroups.insert(ns.name.clone(), (offs, reach));
        if !ns.via_between.is_empty() {
            let cells: Vec<u32> = ns.via_between.iter().map(|rp| {
                let p = m.pads.iter().find(|p| p.net == ns.name && format!("{}.{}", p.refdes, p.num) == *rp)
                    .unwrap_or_else(|| panic!("net {}: via_between names {rp}, which is not a pad of the net", ns.name));
                (((p.pos[1] - env.g.y0) / res).round() as usize * env.g.w + ((p.pos[0] - env.g.x0) / res).round() as usize) as u32
            }).collect();
            env.vbetween.insert(ns.name.clone(), cells);
        }
    }
    if !env.via_mult.is_empty() {
        let mut v: Vec<String> = env.via_mult.iter().map(|(n, f)| format!("{n} x{}", mult_s(*f))).collect();
        v.sort();
        log(&format!("via price factors (via_cost_mult): {} nets, a new via of theirs costs that many times via_cost (inf: none at all, the net changes layer only at vias it already has) {:?}",
                     v.len(), v));
    }
    let wn_of = |ns: &NetSpec| if ns.neck > 0.0 && ns.neck < ns.width { ns.neck } else { ns.width };
    for ns in &sp.nets {
        env.class(ns.width / 2.0 + clr);
        env.class(wn_of(ns) / 2.0 + clr);
    }
    // pair classes (fat centreline, its neck, the via pair)
    // the plan's width: both members + the gap, plus room on each side for the length bumps (the pairs leave the SoC
    // from balls one behind the other: the inner member is ~0.5 mm longer, and the bumps need a free side)
    let bump_room = std::env::var("PCBR_BUMP_ROOM").ok().and_then(|v| v.parse().ok()).unwrap_or(pr.bump_room);
    let fat_w = |ps: &pairs::PairSpec| -> (f64, f64) {
        let wf = (0..ps.w.len()).filter(|&l| ps.w[l] > 0.0).map(|l| 2.0 * ps.w[l] + ps.gap[l]).fold(0.0, f64::max) + 2.0 * pairs::MARGIN
            + 2.0 * bump_room;
        (wf, (2.0 * ps.neck_w + ps.neck_gap + 2.0 * pairs::MARGIN).min(wf))
    };
    for ps in &sp.pairs {
        let (wf, wnk) = fat_w(ps);
        env.class(wf / 2.0 + clr);
        env.class(wnk / 2.0 + clr);
        // the two vias are different nets: one's hole keeps the hole clearance from the other's ring
        assert!(ps.via_pitch + 1e-9 >= sp.via_d / 2.0 + sp.via_drill / 2.0 + m.rules.hole_clearance,
                "pair {} / {}: via_pitch {} mm leaves a via's hole under the hole clearance ({} mm) from the other member's via ({:.3} mm centre to centre)",
                ps.p, ps.n, ps.via_pitch, m.rules.hole_clearance, sp.via_d / 2.0 + sp.via_drill / 2.0 + m.rules.hole_clearance);
        env.class(ps.via_pitch / 2.0 + via_hw + clr);
    }
    env.class(sp.stitch_width / 2.0 + clr);
    for stp in &sp.stitches {
        if stp.width > 0.0 {
            env.class(stp.width / 2.0 + clr);
        }
    }
    for &w in sp.plane_widths.values() {
        env.class(w.max(sp.stitch_width) / 2.0 + clr);
    }
    env.class(env.stitch_neck / 2.0 + clr);
    for v in &sp.via_types {
        env.class(via_keep(v.d, v.drill, m.rules.hole_clearance, clr) + clr);
    }
    // the fields saturate at dmax, the hole field too: it has to reach as far as a via (or a via group) asks of other
    // holes. With a ring thinner than hole-to-hole less the clearance (0.3 / 0.25 with 0.25 and 0.1) every cell's hole
    // distance read "dmax", under what the via asked: no via site anywhere on the board, and no word why
    let vh_mm = env.hole_to_hole + sp.via_types.iter().map(|v| v.drill).fold(sp.via_drill, f64::max) / 2.0 + sp.quant
        + env.vgroups.values().map(|v| v.1).fold(0.0, f64::max);
    let dmax = env.radii.iter().cloned().fold(0.0, f64::max).max(vh_mm) + 2.0 * res;
    env.vts = via_types(&env, &sp, m.layers.len());
    // PCBR_LENGTHS=<a solution.json>: no routing - the spec's pair_lengths and length_groups are made on that finished
    // solution's copper, as at the end of its run, and the solution is written with the new tracks and reports. A rule
    // added or changed after a run costs seconds, not the run again (board G: the clock pair's margin over the
    // strobes, found on the routed board)
    // PCBR_SAME_NET=<a solution.json>: as PCBR_LENGTHS, but the lengths stay as they are - the same-net fill alone is
    // made again on that solution's copper, and the solution is written with the new fillers. A fill that learned a
    // case costs a pass, not the routes again (board G, 2026-12-09: the gap with a bend between two ground
    // stitches, slot.rs in_parts, left on every route of that board)
    let fill_only = std::env::var("PCBR_SAME_NET").ok();
    if let Some(p) = fill_only.clone().or_else(|| std::env::var("PCBR_LENGTHS").ok()) {
        let mut sol: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("PCBR_LENGTHS: cannot read {p}: {e}")))
            .expect("the solution's json");
        let f = |v: &serde_json::Value| v.as_f64().expect("a number in the solution");
        let mut per: std::collections::BTreeMap<String, Acc> = Default::default();
        for n in sol["nets"].as_array().expect("nets in the solution") {
            per.insert(n["name"].as_str().expect("a net's name").to_string(), Acc {
                segs: n["segments"].as_array().into_iter().flatten().map(|s| (s[0].as_u64().unwrap() as usize, f(&s[1]), f(&s[2]), f(&s[3]), f(&s[4]), f(&s[5]))).collect(),
                vias: n["vias"].as_array().into_iter().flatten().map(|v| (f(&v[0]), f(&v[1]))).collect(),
                tvias: n["tvias"].as_array().into_iter().flatten().map(|v| (f(&v[0]), f(&v[1]), v[2].as_u64().unwrap() as u8)).collect(),
                routed: n["routed"].as_bool().unwrap_or(false), islands: 0, conf: vec![] });
        }
        let net_len = |net: &str, segs: &[Seg], vias: &[(f64, f64)]| -> f64 { net_len_of(&m, &sp, net, segs, vias) };
        let per_pre = per.clone();
        let (mut groups, mut pair_lengths) = if fill_only.is_some() {
            (sol["groups"].as_array().cloned().unwrap_or_default(), sol["pair_lengths"].as_array().cloned().unwrap_or_default())
        } else {
            lengths(&env, &m, &sp, &label, dmax, &net_len, &mut per, &log)
        };
        // room for the bumps a group's net had none for (length_room): the nets that gave way are routed again
        let (mut dt, mut dv): (Vec<serde_json::Value>, Vec<serde_json::Value>) = (sol["drop_tracks"].as_array().cloned().unwrap_or_default(), sol["drop_vias"].as_array().cloned().unwrap_or_default());
        // (the fill alone makes no length, so none needs room)
        let roomed = if fill_only.is_some() { None } else { length_room(&env, &m, &sp, &label, dmax, &net_len, &per_pre, &mut per, &groups, &pair_lengths, &mut dt, &mut dv, &pr, t0, &[], &log) };
        if let Some((g2, p2, room)) = roomed {
            groups = g2;
            pair_lengths = p2;
            sol["length_room"] = room;
            sol["drop_tracks"] = json!(dt);
            sol["drop_vias"] = json!(dv);
        }
        let same_net = same_net_fill(&env, &m, &sp, &label, dmax, &mut per, &log);
        // the fill alone: the earlier fill's fillers and ties are in the solution's tracks, so its report keeps them
        let same_net = match (&fill_only, sol["same_net"].as_object()) {
            (Some(_), Some(old)) if same_net.is_object() => {
                let both = |k: &str| -> Vec<serde_json::Value> {
                    old.get(k).and_then(|v| v.as_array()).into_iter().flatten().chain(same_net[k].as_array().into_iter().flatten()).cloned().collect()
                };
                json!({"spacing": same_net["spacing"], "filled": both("filled"), "ties": both("ties"), "left": same_net["left"]})
            }
            _ => same_net,
        };
        let mut total = 0.0;
        for n in sol["nets"].as_array_mut().unwrap() {
            let e = &per[n["name"].as_str().unwrap()];
            total += e.segs.iter().map(seg_len).sum::<f64>();
            n["segments"] = json!(e.segs.iter().map(|s| json!([s.0, s.1, s.2, s.3, s.4, s.5])).collect::<Vec<_>>());
            n["vias"] = json!(e.vias.iter().map(|v| json!([v.0, v.1])).collect::<Vec<_>>());
            n["tvias"] = json!(e.tvias.iter().map(|v| json!([v.0, v.1, v.2])).collect::<Vec<_>>());
        }
        // a bent pair's members gained the same length each: its channel's lengths with it, the skew as it was
        for pl in pair_lengths.iter().filter(|_| fill_only.is_none()) {
            let (tag, add) = (format!("{}/", sp.pair_lengths.iter().find(|q| q.name == pl["name"].as_str().unwrap_or("")).map_or("", |q| q.p.as_str())), f(&pl["added"]));
            for c in sol["pairs"].as_array_mut().into_iter().flatten() {
                if add > 0.0 && c["channel"].as_array().into_iter().flatten().any(|x| x.as_str().is_some_and(|x| x.starts_with(&tag))) {
                    c["len_p"] = json!(f(&c["len_p"]) + add);
                    c["len_n"] = json!(f(&c["len_n"]) + add);
                }
            }
        }
        sol["groups"] = json!(groups);
        sol["pair_lengths"] = json!(pair_lengths);
        sol["same_net"] = same_net;
        sol["length_mm"] = json!(total);
        sol[if fill_only.is_some() { "same_net_pass" } else { "lengths_pass" }] = json!(p);
        std::fs::write(&a[3], serde_json::to_vec(&sol).unwrap()).expect("write solution");
        if fill_only.is_some() {
            let n = |k: &str| sol["same_net"][k].as_array().map_or(0, |v| v.len());
            log(&format!("PCBR_SAME_NET_DONE the same-net fill made again on {p}: {} fillers and {} ties in all, {} gaps left -> {}", n("filled"), n("ties"), n("left"), a[3]));
            return;
        }
        log(&format!("PCBR_LENGTHS_DONE {} pair lengths, {} length groups made on {p} -> {}", sp.pair_lengths.len(), sp.length_groups.len(), a[3]));
        return;
    }
    log(&format!("grid {}x{}x{} @ {} mm, {} nets + {} pairs, {} keep-out classes {:?}, dmax {:.3} mm", g.w, g.h, nl, res,
                 sp.nets.len(), sp.pairs.len(), env.radii.len(),
                 env.radii.iter().map(|r| (r * 1000.0).round() / 1000.0).collect::<Vec<_>>(), dmax));
    let items = field::items(&m);
    if let Some(sol) = &checked {
        let open: std::collections::HashSet<String> = sol["nets"].as_array().into_iter().flatten().filter(|n| n["routed"] == false)
            .filter_map(|n| n["name"].as_str().map(String::from)).collect();
        let sim = fill::simulate(&g, &m, &items, &label);
        let ap = apart(&g, &m, &sp, &items, &sim, &open);
        let what = ap.what();
        if what.is_empty() {
            log("refill predicted: every pour and plane piece joined");
        } else {
            log(&format!("refill predicted: {} pieces still not joined {:?}", what.len(), what));
            refill_why(&g, &m, &sp, &ap, &log);
        }
        log(&format!("PCBR_REFILL_CHECK {} pieces not joined", what.len()));
        return;
    }
    if let Ok(net) = std::env::var("PCBR_ISLANDS") {
        // a net's islands with the model's own (KiCad) fills, each fill split into its pieces: does pcbr's notion of
        // connected copper match KiCad's on a finished board?
        let fl: Vec<(usize, usize, Vec<u32>)> = m.zones.iter().enumerate().filter(|(_, z)| z.keepout.is_none() && z.net == net)
            .flat_map(|(zi, z)| z.filled.iter().map(move |(l, polys)| (zi, l.parse::<usize>().unwrap(), polys.clone())))
            .map(|(zi, l, polys)| {
                let mut cells = Vec::new();
                field::poly_cells(&g, &polys, 0.0, &mut cells);
                let mut c: Vec<u32> = cells.into_iter().map(|c| c as u32).collect();
                c.sort_unstable();
                c.dedup();
                (zi, l, c)
            }).collect();
        let it = items.with_fills(&g, &fl, &m);
        let isl = field::islands(&g, &it, &net, &sp.route_layers);
        let pieces: Vec<usize> = (0..it.fills.len()).map(|l| it.fills[l].iter().filter(|f| f.1 == net).count()).collect();
        log(&format!("ISLANDS {net}: {} islands {:?} (cells), fill pieces per copper layer {:?}", isl.len(),
                     isl.iter().map(|i| i.len()).collect::<Vec<_>>(), pieces));
        return;
    }
    if std::env::var("PCBR_FILL_CHECK").is_ok() {
        // the zone filler's prediction against the model's own (KiCad) fills: per zone and layer the overlap
        let sim = fill::simulate(&g, &m, &items, &label);
        log(&format!("fills predicted: {} zone layers", sim.len()));
        if let Ok(path) = std::env::var("PCBR_FILL_DUMP") {
            let j: Vec<_> = sim.iter().map(|(z, l, c)| json!([z, l, c])).collect();
            std::fs::write(&path, serde_json::to_vec(&json!({"grid": [g.w, g.h, g.res, g.x0, g.y0], "fills": j})).unwrap()).unwrap();
        }
        let (mut tk, mut ts, mut tb, mut bad) = (0usize, 0usize, 0usize, 0usize);
        for (zi, l, k, s_, b, pk, ps) in fill::compare(&g, &m, &sim) {
            tk += k;
            ts += s_;
            tb += b;
            let iou = if k + s_ > b { b as f64 / (k + s_ - b) as f64 } else { 1.0 };
            if pk != ps || iou < 0.97 {
                bad += 1;
            }
            eprintln!("zone {zi:3} {:>14} {:>7}: kicad {k:8} cells {pk:3} pieces, predicted {s_:8} cells {ps:3} pieces, overlap {:.4}{}",
                      m.zones[zi].net, m.layers[l], iou, if pk != ps { "  PIECES DIFFER" } else { "" });
        }
        log(&format!("FILL_CHECK overlap {:.4} ({} of {} kicad cells, {} predicted), {} zone layers differ", tb as f64 / (tk + ts - tb).max(1) as f64,
                     tb, tk, ts, bad));
        return;
    }
    let (fields, (edge_band_res, noref)) = rayon::join(
        || field::build(&g, &m, &sp, &items, &label, dmax),
        || {
            rayon::join(
                || {
                    (sp.params.plan_edge > 0.0).then(|| {
                        let words = g.n().div_ceil(64);
                        let mut inside = vec![0u64; words];
                        let mut cells = Vec::new();
                        field::poly_cells(&g, &m.outline, 0.0, &mut cells);
                        for &c in &cells {
                            inside[c >> 6] |= 1 << (c & 63);
                        }
                        let outside: Vec<u64> = inside.iter().map(|w| !w).collect();
                        let d = chamfer(&g, &outside);
                        let lim = (3.0 * sp.params.plan_edge / g.res).round() as u16;
                        let band: Vec<u64> = (0..words).map(|w| {
                            let mut v = 0u64;
                            for b in 0..64 {
                                let c = w * 64 + b;
                                if c < g.n() && d[c] > 0 && d[c] <= lim {
                                    v |= 1 << b;
                                }
                            }
                            v
                        }).collect();
                        let tot: usize = band.iter().map(|w| w.count_ones() as usize).sum();
                        (std::sync::Arc::new(band), tot, cells.len())
                    })
                },
                || noref_masks(&g, &sp, &items),
            )
        },
    );
    log("fields built");
    if !fields.kept_tracks.is_empty() {
        let lay: Vec<&str> = fields.kept_tracks.iter().map(|&l| m.layers[l].as_str()).collect();
        let nt = m.tracks.iter().filter(|t| fields.kept_tracks.contains(&t.1)).count();
        log(&format!("tracks on a layer without routing: {nt} on {lay:?} - no via of another net within its clearance of them"));
    }
    if !sp.keep_fills.is_empty() {
        let lay: Vec<&str> = fields.kept_cu.iter().filter(|&&l| items.fills[l].iter().any(|(_, n, _)| sp.keep_fills.contains(n))).map(|&l| m.layers[l].as_str()).collect();
        let without: Vec<&str> = sp.keep_fills.iter().filter(|n| !m.zones.iter().any(|z| z.keepout.is_none() && &z.net == *n && z.filled.values().any(|p| !p.is_empty())))
            .map(|s| s.as_str()).collect();
        let mut edges: Vec<f64> = sp.keep_fill_edge.iter().filter(|(n, e)| **e > 0.0 && sp.keep_fills.contains(*n)).map(|(_, e)| *e).collect();
        edges.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let soft = if edges.is_empty() { String::new() } else {
            format!("; {} of them let a via in where {} mm of their own copper stays between it and their edge (keep_fill_edge)", edges.len(),
                    if edges[0] == edges[edges.len() - 1] { format!("{}", edges[0]) } else { format!("{} to {}", edges[0], edges[edges.len() - 1]) })
        };
        log(&format!("kept fills (keep_fills): {} nets, their fills on {:?} - no via of another net within its clearance of them{}{}", sp.keep_fills.len(), lay, soft,
                     if without.is_empty() { String::new() } else { format!("; named but without a fill: {:?}", without) }));
    }
    if !fields.pth.is_empty() || sp.pad_hole_clearance.iter().any(|&x| x > m.rules.hole_clearance) {
        let np = m.pads.iter().filter(|p| p.plated && p.drill.is_some()).count();
        log(&format!("plated pad holes (pad_hole_clearance): other nets' copper keeps {} mm (outer layers) / {} mm (inner layers) from the hole of {} plated pads{}",
                     sp.pad_hole_clearance[0].max(m.rules.hole_clearance), sp.pad_hole_clearance[1].max(m.rules.hole_clearance), np,
                     if fields.pth.is_empty() { String::new() } else { format!(", a new via's hole {} mm from their copper", sp.pad_hole_clearance[0].max(sp.pad_hole_clearance[1])) }));
    }
    if sp.pad_clearance > sp.clearance {
        let skip: std::collections::HashSet<&str> = sp.pad_clearance_skip.iter().map(|s| s.as_str()).collect();
        let (mut held, mut left) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for p in &m.pads {
            if skip.contains(p.refdes.as_str()) { left.insert(p.refdes.as_str()); } else { held.insert(p.refdes.as_str()); }
        }
        log(&format!("pads (pad_clearance): other nets' tracks and new vias keep {} mm from the pads of {} parts{}", sp.pad_clearance, held.len(),
                     if left.is_empty() { String::new() } else { format!("; the clearance {} mm holds at the pads of {} parts left out", sp.clearance, left.len()) }));
    }
    // params plan_edge: the cells inside the outline within that distance of it - a pair plan takes no step there, but
    // for the reach round its own ends (each plan's own copy of the band, below)
    let edge_band: Option<std::sync::Arc<Vec<u64>>> = edge_band_res.map(|(band, tot, ncells)| {
        log(&format!("pair plans (plan_edge): a plan keeps {} mm off the board's edge, but for {} mm round its own ends; the band is {:.1} % of the board's cells",
                     sp.params.plan_edge, plan_edge_reach(&sp.params), 100.0 * tot as f64 / ncells.max(1) as f64));
        band
    });
    if let Some(nr) = &noref {
        let tot: usize = nr.iter().map(|b| b.iter().map(|w| w.count_ones() as usize).sum::<usize>()).sum();
        log(&format!("reference planes: {:?} per routing layer; {:.1} % of the routing layers' cells without one (pair members{} keep off them)",
                     sp.ref_layers, 100.0 * tot as f64 / (g.n() * nl) as f64, if sp.ref_nets.is_empty() { String::new() } else { format!(" + {} nets", sp.ref_nets.len()) }));
    }
    let all_mask = (1u32 << nl) - 1;
    let lmask_of = |ls: &[usize]| -> u32 {
        if ls.is_empty() { all_mask } else { sp.route_layers.iter().enumerate().filter(|(_, l)| ls.contains(l)).fold(0, |m, (k, _)| m | 1 << k) }
    };
    if let Ok(v) = std::env::var("PCBR_BENCH") {
        // the search alone, in seconds (no pairs, guides or negotiation): every <v>-th net routed once and stamped, then
        // each again against the others (ripped up first, as a negotiation round) - per thread; PCBR_BENCH_PAR copies
        // side by side, each with its own occupancy (as candidates). Prints ns per expansion and a checksum of the routes
        use rayon::prelude::*;
        let every: usize = v.parse().unwrap_or(4).max(1);
        let par: usize = std::env::var("PCBR_BENCH_PAR").ok().and_then(|x| x.parse().ok()).unwrap_or(1).max(1);
        let ctx = make_ctx(&env, &fields, &sp, &pr);
        let bn_all: Vec<NetR> = sp.nets.par_iter().filter(|ns| !sp.planes.contains(&ns.name)).filter_map(|ns| {
            let isl = field::islands(&g, &items, &ns.name, &sp.route_layers);
            if isl.iter().filter(|i| !i.is_empty()).count() >= 2 {
                Some(make_net(&env, &ns.name, label(&ns.name), ns.width, wn_of(ns), lmask_of(&ns.layers), isl, 0.0, ns.length_cost, None, env.margin))
            } else {
                None
            }
        }).collect();
        let bn: Vec<NetR> = bn_all.into_iter().step_by(every).collect();
        let t_all = Instant::now();
        let res: Vec<(f64, u64, u64)> = (0..par).into_par_iter().map(|_| {
            let st = State::new(env.radii.len(), &g, nl);
            st.touch();
            let mut srch = route::Search::new();
            let mut routes: Vec<Option<Route>> = Vec::new();
            let exp = std::sync::atomic::AtomicU64::new(0);
            let soft = route::Costs { pres: 0.5, hard: false };
            for n in &bn {
                let r = route::route_net(&ctx, &st, n, &mut srch, &soft, n.win, false, None);
                if let Some(r) = &r {
                    ctx.stamp(&st, n, r, true);
                }
                routes.push(r);
            }
            // history where routes overlap, as a negotiation round adds it
            let mut st = st;
            for (n, r) in bn.iter().zip(&routes) {
                if let Some(r) = r {
                    let c = ctx.conflicts(&st, n, r);
                    st.add_hist(&ctx, &c, 1.0);
                }
            }
            let t = Instant::now();
            let soft2 = route::Costs { pres: 2.0, hard: false };
            let mut sum = 0u64;
            for (n, r) in bn.iter().zip(routes.iter_mut()) {
                if let Some(old) = r.take() {
                    ctx.stamp(&st, n, &old, false);
                }
                *r = route::route_net(&ctx, &st, n, &mut srch, &soft2, n.win, false, None);
                exp.fetch_add(srch.expanded as u64, std::sync::atomic::Ordering::Relaxed);
                if let Some(rr) = r.as_ref() {
                    ctx.stamp(&st, n, rr, true);
                    for nd in rr.paths.iter().flatten() {
                        sum = sum.wrapping_mul(1_000_003).wrapping_add((nd.l as u64) << 40 | (nd.x as u64) << 20 | nd.y as u64);
                    }
                }
            }
            (t.elapsed().as_secs_f64(), exp.load(std::sync::atomic::Ordering::Relaxed), sum)
        }).collect();
        for (i, (secs, e, sum)) in res.iter().enumerate() {
            log(&format!("BENCH copy {}: {} nets, {:.1} M expansions in {:.2} s = {:.0} ns per expansion, checksum {:016x}", i + 1, bn.len(),
                         *e as f64 / 1e6, secs, secs * 1e9 / (*e).max(1) as f64, sum));
        }
        route::print_coarse_stats();
        log(&format!("BENCH_OK {} copies in {:.2} s, peak memory {:.2} GB", par, t_all.elapsed().as_secs_f64(), peak_gb()));
        return;
    }
    if gate_only_path.is_some() || gate_report_path.is_some() {
        use rayon::prelude::*;
        let ctx_g = make_ctx(&env, &fields, &sp, &pr);
        let mut gate_nets: Vec<NetR> = sp.nets.par_iter().filter(|ns| !sp.planes.contains(&ns.name)).filter_map(|ns| {
            let isl = field::islands(&g, &items, &ns.name, &sp.route_layers);
            if isl.iter().filter(|i| !i.is_empty()).count() >= 2 {
                Some(make_net(&env, &ns.name, label(&ns.name), ns.width, wn_of(ns), lmask_of(&ns.layers), isl, ns.priority, ns.length_cost, None, env.margin))
            } else {
                None
            }
        }).collect();
        // Also include pair member nets in the gate if not already listed in sp.nets
        let mut seen_g: std::collections::HashSet<String> = gate_nets.iter().map(|n| n.name.clone()).collect();
        let snap_w = |w: f64| -> f64 {
            let r = w / 2.0 + env.clr;
            let best = env.radii.iter().copied()
                .min_by(|a, b| (a - r).abs().partial_cmp(&(b - r).abs()).unwrap())
                .unwrap_or(r);
            (best - env.clr) * 2.0
        };
        for pair in &sp.pairs {
            let pw = pair.w.iter().copied().filter(|&x| x > 0.0).fold(f64::INFINITY, f64::min);
            let pw = snap_w(if pw.is_finite() { pw } else { pair.neck_w.max(0.1) });
            let wn = snap_w(if pair.neck_w > 0.0 { pair.neck_w.min(pw) } else { pw });
            let pmask = pair.w.iter().enumerate().filter(|&(_, &x)| x > 0.0).fold(0u32, |m, (k, _)| m | (1 << k)) & all_mask;
            let pmask = if pmask == 0 { all_mask } else { pmask };
            for nm in [&pair.p, &pair.n] {
                if seen_g.insert(nm.clone()) {
                    let isl = field::islands(&g, &items, nm, &sp.route_layers);
                    if isl.iter().filter(|i| !i.is_empty()).count() >= 2 {
                        gate_nets.push(make_net(&env, nm, label(nm), pw, wn, pmask, isl, 0.0, 0.0, None, env.margin));
                    }
                }
            }
        }
        let std_w = sp.nets.iter().map(|n| n.width).fold(f64::INFINITY, f64::min).min(0.15).max(0.09);
        let r_std = env.u(std_w / 2.0 + env.clr);
        let rep = congestion::evaluate(
            &g, &m, &sp, &fields, &gate_nets, nl, r_std, ctx_g.r_via, ctx_g.r_hole,
            std_w + sp.clearance, 2.0 * env.via_hw + sp.clearance, pr.gr_cap, pr.gr_iters, &log,
        );
        log(&rep.summary_line());
        let out_json = serde_json::to_string_pretty(&rep.to_json()).unwrap();
        if let Some(p) = gate_report_path.as_deref() {
            std::fs::write(p, &out_json).unwrap_or_else(|e| panic!("write {p}: {e}"));
        }
        if let Some(p) = gate_only_path.as_deref() {
            let target = if !p.is_empty() { p } else if a.len() >= 4 { a[3].as_str() } else { "" };
            if !target.is_empty() {
                std::fs::write(target, &out_json).unwrap_or_else(|e| panic!("write {target}: {e}"));
            } else {
                println!("{out_json}");
            }
            if fail_on_gate && !rep.gate_pass {
                std::process::exit(1);
            }
            return;
        }
        if fail_on_gate && !rep.gate_pass {
            std::process::exit(1);
        }
    }
    // pairs
    let mut pairs_ok: Vec<(pairs::Pair, usize)> = Vec::new(); // (pair, index of its fat net among the fats)
    let mut members: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut fats: Vec<NetR> = Vec::new();
    // where all the pairs' ends lie: a pair is planned from its end with more of them round it (pairs::setup)
    // (a pair planned by stations is left out: its pads at other parts than its ends would count as ends and move the
    // end 0 of the pairs round them, which plans the other pairs another way than without it)
    let pair_ends: Vec<(f64, f64)> = sp.pairs.iter().filter(|ps| ps.stations.is_empty()).flat_map(|ps| field::islands(&g, &items, &ps.p, &sp.route_layers))
        .filter(|i| !i.is_empty()).map(|i| pairs::centroid(&g, &i)).collect();
    for (pi, ps) in sp.pairs.iter().enumerate() {
        let lm = (0..nl).filter(|&l| ps.w[l] > 0.0).fold(0u32, |m, l| m | 1 << l);
        let ip = field::islands(&g, &items, &ps.p, &sp.route_layers);
        let inn = field::islands(&g, &items, &ps.n, &sp.route_layers);
        if ip.iter().filter(|i| !i.is_empty()).count() == 1 && inn.iter().filter(|i| !i.is_empty()).count() == 1 {
            log(&format!("pair {}/{}: routed already (kept)", ps.p, ps.n));
            continue;
        }
        let (wf, wnk) = fat_w(ps);
        let r_neck = env.u(wnk / 2.0 + clr);
        let r_full = env.u(wf / 2.0 + clr);
        let tends = |net: &str| -> Vec<(u8, f64, f64)> {
            m.tracks.iter().filter(|t| t.0 == net).flat_map(|t| {
                let l = sp.route_layers.iter().position(|&x| x == t.1);
                l.map(|l| vec![(l as u8, t.2, t.3), (l as u8, t.4, t.5)]).unwrap_or_default()
            }).collect()
        };
        // the plan's neck zone: the pair's own neck length round its ports, as pairs::emit draws the neck (below; a pair
        // without a neck of its own keeps the board's length: its plan gives up only its bump room there)
        let neck_cells = (if ps.neck_len > 0.0 { ps.neck_len } else { env.neck_len }) / env.res;
        // an end's own neck length (the pair's neck_at): the pair's P pads at the parts it names. A part the pair has
        // no pad at stops the run: a neck that was asked for and is not there is found late otherwise
        if let Some(r) = ps.neck_at.keys().find(|r| !m.pads.iter().any(|p| p.net == ps.p && &p.refdes == *r)) {
            log(&format!("pair {}/{}: neck_at names {}, and {} has no pad at that part", ps.p, ps.n, r, ps.p));
            std::process::exit(2);
        }
        let neck_at: Vec<((f64, f64), f64)> = m.pads.iter().filter(|p| p.net == ps.p)
            .filter_map(|p| ps.neck_at.get(&p.refdes).map(|&l| ((p.pos[0], p.pos[1]), l))).collect();
        // fixed via pairs between the members' ends (islands of nothing but vias): the pair is a chain, planned leg by leg
        // (pairs::split_legs); every other pair is one leg
        let vias_of = |net: &str| -> Vec<(f64, f64)> { m.vias.iter().filter(|v| v.0 == net).map(|v| (v.1, v.2)).collect() };
        // a pair with stations (routes.yaml: the parts its line runs from and to) is planned station by station instead:
        // pairs::station_legs. A station the board does not have, or one with no pad of a member, stops the run: the spec
        // names parts that are not there
        let legs = if ps.stations.is_empty() {
            pairs::split_legs(&g, &ip, &inn, &vias_of(&ps.p), &vias_of(&ps.n), sp.via_d / 2.0, ps.via_pitch)
                .unwrap_or_else(|| vec![(ip.clone(), inn.clone())])
        } else {
            let spads = |net: &str| -> Vec<pairs::StationPad> {
                m.pads.iter().filter(|p| p.net == net).map(|p| pairs::StationPad {
                    refdes: p.refdes.as_str(), num: p.num.as_str(), pos: (p.pos[0], p.pos[1]),
                    layers: p.layers.iter().filter_map(|&l| sp.route_layers.iter().position(|&x| x == l)).map(|i| i as u8).collect(),
                }).collect()
            };
            let planned = pairs::station_islands(&g, &ip, &spads(&ps.p), &ps.stations, &ps.p)
                .and_then(|sp_| pairs::station_islands(&g, &inn, &spads(&ps.n), &ps.stations, &ps.n).map(|sn_| (sp_, sn_)))
                .and_then(|(sp_, sn_)| pairs::station_legs(&g, &ip, &inn, &sp_, &sn_));
            match planned {
                Ok(l) => {
                    let (np, nn) = (ip.iter().filter(|i| !i.is_empty()).count(), inn.iter().filter(|i| !i.is_empty()).count());
                    log(&format!("pair {}/{}: stations {:?}: planned in {} leg(s); {} P / {} N islands in all, {} / {} of them not at a leg's end are joined by the members' own routes",
                                 ps.p, ps.n, ps.stations, l.len(), np, nn, np.saturating_sub(l.len() + 1), nn.saturating_sub(l.len() + 1)));
                    l
                }
                Err(e) => {
                    log(&format!("pair {}/{}: stations {:?}: {e}", ps.p, ps.n, ps.stations));
                    std::process::exit(2);
                }
            }
        };
        if legs.len() > 1 && ps.stations.is_empty() {
            log(&format!("pair {}/{}: {} fixed via pair(s) between its ends: planned in {} legs, the vias are its layer changes", ps.p, ps.n, legs.len() - 1, legs.len()));
        }
        for (leg, (lip, linn)) in legs.iter().enumerate() {
            let leg_tag = if legs.len() > 1 { format!("leg {} of {}: ", leg + 1, legs.len()) } else { String::new() };
            // a leg's neck_at pads: those at its own ends
            let neck_at_leg: Vec<((f64, f64), f64)> = neck_at.iter().filter(|(q, _)| legs.len() == 1 || [&lip[0], &lip[1]].iter().any(|isl| isl.iter().any(|&(_, c)| {
                let (x, y) = g.mm((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                (x - q.0).hypot(y - q.1) <= 0.3
            }))).cloned().collect();
            match pairs::setup(&g, &fields, ps, lip, linn, r_neck, r_full, neck_cells, &neck_at_leg, lm, clr, &label, &tends(&ps.p), &tends(&ps.n), &pair_ends) {
                Ok(mut p) => {
                    p.leg = (leg, legs.len());
                    // the search runs tip to tip: 0.3 mm out of each port along its leave direction (the port -> tip pieces are
                    // added straight when the pair is emitted, so both ends leave / enter their pins head-on)
                    let mut tips = Vec::new();
                    let mut dirs = Vec::new();
                    for e in &p.ends {
                        let (tip, d) = pairs::tip_of(&g, &fields, e.port, e.u, r_neck);
                        tips.push(tip);
                        dirs.push(d);
                    }
                    let isl = vec![vec![(tips[0].0, (tips[0].2 as usize * g.w + tips[0].1 as usize) as u32)],
                                   vec![(tips[1].0, (tips[1].2 as usize * g.w + tips[1].1 as usize) as u32)]];
                    let fname = fat_name(&ps.p, &ps.n, leg);
                    let fl = label(&fname);
                    let _ = (pi, n_real);
                    // the via pair: two ordinary vias +-pitch/2 across the path (checked / stamped one by one)
                    let mut fat = make_net(&env, &fname, fl, wf, wnk, lm, isl, 100.0, 1.0, None,
                                           (4.0 / res) as i32);
                    // its neck zone: round the ports (pairs::neck_reach), not make_net's round the tips with the board's length
                    let pisl: Vec<Vec<(u8, u32)>> = p.ends.iter().map(|e| vec![(e.port.0, (e.port.2 as usize * g.w + e.port.1 as usize) as u32)]).collect();
                    let reach: Vec<i32> = p.ends.iter().zip(&tips).enumerate()
                        .map(|(k, (e, t))| pairs::neck_reach(p.neck_at[k].map_or(neck_cells, |l| l / env.res), (e.port.1, e.port.2), (t.1, t.2))).collect();
                    let nm = reach.iter().max().unwrap() / 3 + 2;
                    let (bx0, by0, bx1, by1) = bbox(&g, &pisl);
                    fat.nwin = ((bx0 - nm).max(0), (by0 - nm).max(0), (bx1 + nm).min(g.w as i32 - 1), (by1 + nm).min(g.h as i32 - 1));
                    fat.neck = neck_zone(&g, &pisl[..1], fat.nwin, (reach[0] as f64 + 0.5) / 3.0);
                    for (a, b) in fat.neck.iter_mut().zip(neck_zone(&g, &pisl[1..], fat.nwin, (reach[1] as f64 + 0.5) / 3.0)) {
                        *a |= b;
                    }
                    fat.vpair = ps.via_pitch / 2.0 / res;
                    // the plan's via pair is both members' layer change: the larger of their factors
                    fat.via_mult = [&ps.p, &ps.n].iter().map(|n| env.via_mult.get(*n).copied().unwrap_or(1.0)).fold(1.0, f32::max);
                    // the plan runs straight through its via pair, half a via pitch before and after it. The members' via
                    // spots lie across the plan's direction there, the two places the search asked about. A plan that
                    // turned at its via pair got its spots across the mean of its two directions - places nobody had
                    // asked about (board G n27t40: SS_RX's plan turned by 90 degrees at its vias beside a row of
                    // pads, N's spot came out 0.26 mm from the pads, where no via stands) (PCBR_PLAN_STRAIGHT=0: a plan
                    // may turn at its via pair as before, to compare)
                    fat.vstraight = if std::env::var("PCBR_PLAN_STRAIGHT").as_deref() == Ok("0") { 0 } else { fat.vpair.ceil().min(127.0) as u8 };
                    fat.pres_scale = 1.0; // phase 0 routes the pairs among themselves: they negotiate at the full price
                    // the port -> tip pieces (+2 cells) are off limits for the pair's own search: it may not come back over
                    // its port (a 180-degree turn at the tip folds P onto N)
                    for (e, tip) in p.ends.iter().zip(&tips) {
                        let (l, px, py) = e.port;
                        let (_, tx, ty) = *tip;
                        let steps = (tx - px).abs().max((ty - py).abs());
                        for k_ in 0..steps.max(1) {
                            let (cx, cy) = (px + (tx - px) * k_ / steps.max(1), py + (ty - py) * k_ / steps.max(1));
                            for dy in -2..=2 {
                                for dx in -2..=2 {
                                    let (qx, qy) = (cx + dx, cy + dy);
                                    if (qx - tx).abs() <= 1 && (qy - ty).abs() <= 1 {
                                        continue; // the tip itself (and its neighbours) stay reachable
                                    }
                                    let _ = (l, qx, qy);
                                }
                            }
                        }
                    }
                    fat.src_dir = dirs;
                    fat.noref = noref.clone();
                    // the board's edge band is shut to the plan, but for the reach round its own ports and tips: there it
                    // comes from or goes to a pad near the edge and leaves the band
                    fat.edge = edge_band.as_ref().map(|band| {
                        let mut own: Vec<u64> = (**band).clone();
                        let rc = (plan_edge_reach(&sp.params) / g.res).ceil() as i32;
                        for (e, tip) in p.ends.iter().zip(&tips) {
                            for (cx, cy) in [(e.port.1, e.port.2), (tip.1, tip.2)] {
                                for y in (cy - rc).max(0)..=(cy + rc).min(g.h as i32 - 1) {
                                    for x in (cx - rc).max(0)..=(cx + rc).min(g.w as i32 - 1) {
                                        if (x - cx) * (x - cx) + (y - cy) * (y - cy) <= rc * rc {
                                            let c = y as usize * g.w + x as usize;
                                            own[c >> 6] &= !(1u64 << (c & 63));
                                        }
                                    }
                                }
                            }
                        }
                        std::sync::Arc::new(own)
                    });
                    let pk = |k: usize| match p.ends[k].pocket {
                        1 => format!("  (end {k}: port taken past a pocket the neck cannot leave)"),
                        2 => format!("  (end {k}: port in a pocket the neck cannot leave, nothing else in reach)"),
                        _ => String::new(),
                    };
                    let bl = |k: usize| if p.blocked[k] { format!("  (end {k}: no straight way from the pads to the port on their layer)") } else { String::new() };
                    log(&format!("pair {}/{}: {}ports {:?} -> {:?}, {} breakout stubs reserved{}{}{}{}{}", ps.p, ps.n, leg_tag, p.ends[0].port, p.ends[1].port,
                                 p.stubs.len(), if p.crossed { "  (P/N sides swap between the ends: needs a crossover)" } else { "" }, pk(0), pk(1), bl(0), bl(1)));
                    members.insert(ps.p.clone());
                    members.insert(ps.n.clone());
                    pairs_ok.push((p, fats.len()));
                    fats.push(fat);
                }
                Err(e) => log(&format!("pair {}/{}: {}NOT set up as a pair ({e}) - members routed as ordinary nets{}", ps.p, ps.n, leg_tag,
                                       if legs.len() > 1 { " (the pair's other legs are planned)" } else { "" })),
            }
        }
    }
    if std::env::var("PCBR_SETUP_ONLY").is_ok() {
        return;
    }
    let stub_segs: HashMap<String, Vec<Seg>> = HashMap::new(); // (breakout stubs: no longer reserved, see phase 0b)
    // phase 0: the pair middles first, among themselves on the fixed copper (they need the room for their via pairs:
    // the six pairs to J2 arrive there in nearly reversed order)
    // the fixed copper + the pairs' tracks (their members' copper)
    // `planned`: nets whose copper here is their plan, not a route. A planned via is its pad on every layer and no
    // hole: the distance to a hole is asked of every net alike, the via's own too, so a member whose plan stood in the
    // field with its hole could put its via anywhere but on its planned spot - no nearer than the hole-to-hole reach,
    // 0.32 mm on the board G (n27t33, window round U36: SS_RX's vias 0.36 and 0.40 mm from their spots, 0.66 mm
    // from each other for a pitch of 0.5; on the whole board, where other nets pushed, 2.6 mm). The pad keeps every
    // other net's copper and vias off the spot as before
    let pair_items_x = |pc: &HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>, planned: &std::collections::HashSet<String>| -> Items {
        let mut it = field::items(&m);
        let ncu = it.by_layer.len();
        for (net, (segs, vias)) in pc {
            for s_ in segs {
                it.by_layer[s_.0].push((Shape::Seg { a: [s_.1, s_.2], b: [s_.3, s_.4], hw: s_.5 / 2.0 }, net.clone()));
            }
            for v in vias {
                for l in 0..ncu {
                    it.by_layer[l].push((Shape::Disk { c: [v.0, v.1], r: sp.via_d / 2.0 }, net.clone()));
                }
                if !planned.contains(net) {
                    it.holes.push(([v.0, v.1], sp.via_drill / 2.0, net.clone()));
                }
            }
        }
        it
    };
    let no_plans: std::collections::HashSet<String> = std::collections::HashSet::new();
    let pair_items = |pc: &HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>| -> Items { pair_items_x(pc, &no_plans) };
    let mut nets0 = fats;
    let nfat = nets0.len();
    log(&format!("phase 0: {} pair middles", nfat));
    // nets the plans walled in and that were planned with them (below); looked at again when the pairs are routed
    let mut walled0: Vec<NetR> = Vec::new();
    // the nets routed after the pairs and the early nets (phase 1), as each is tried alone below
    let cands: Vec<NetR> = if nfat == 0 && sp.early.is_empty() { Vec::new() } else {
        use rayon::prelude::*;
        sp.nets.par_iter().filter(|ns| {
            !members.contains(&ns.name) && !sp.pairs.iter().any(|q| q.p == ns.name || q.n == ns.name)
                && !sp.early.contains(&ns.name) && !sp.planes.contains(&ns.name)
        }).filter_map(|ns| {
            let isl = field::islands(&g, &items, &ns.name, &sp.route_layers);
            if isl.len() < 2 || isl.iter().any(|i| i.is_empty()) {
                return None;
            }
            let mut n_ = make_net(&env, &ns.name, label(&ns.name), ns.width, wn_of(ns), lmask_of(&ns.layers), isl, ns.priority,
                                  ns.length_cost, None, env.margin);
            if sp.ref_nets.contains(&ns.name) {
                n_.noref = noref.clone();
            }
            Some(n_)
        }).collect()
    };
    // Persistent exact cache + bare Ctx + empty State for all walled_in checks across phases 0, 0b, and pair_length.
    let mut wall_state: Option<WallState> = (nfat > 0 || !sp.early.is_empty())
        .then(|| WallState::new(&env, &fields, &sp, &pr));
    // the early nets are routed in phase 0b, on the fixed copper: one with no path there stays open whatever comes
    // after (board G build 10: R2_1V0; the check below asks the nets of phase 1 only, and the gate said GATE_OK)
    if !sp.early.is_empty() {
        let early_c: Vec<NetR> = sp.nets.iter().filter(|ns| sp.early.contains(&ns.name) && !sp.planes.contains(&ns.name)).filter_map(|ns| {
            let isl = field::islands(&g, &items, &ns.name, &sp.route_layers);
            if isl.len() < 2 || isl.iter().any(|i| i.is_empty()) {
                return None;
            }
            Some(make_net(&env, &ns.name, label(&ns.name), ns.width, wn_of(ns), lmask_of(&ns.layers), isl, 50.0, ns.length_cost, None, env.margin))
        }).collect();
        if !early_c.is_empty() {
            let t_w = Instant::now();
            let (verdict, cut) = walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, &fields, None, &early_c, None, true);
            let pathless: Vec<&str> = early_c.iter().zip(&verdict).filter(|&(_, &q)| q != 0).map(|(n, _)| n.name.as_str()).collect();
            log(&format!("phase 0: {} early nets tried alone on the fixed copper in {:.1} s: {} with no path {:?} ({} not decided)",
                         early_c.len(), t_w.elapsed().as_secs_f64(), pathless.len(), pathless, cut));
            if !pathless.is_empty() {
                log(&format!("  what refuses them: PCBR_WALL_DEEP={} prints each island's answer and the why report (WHY <net> ...: the steps and the vias refused, by whose copper or kept fill)", pathless.join(",")));
            }
            if !pathless.is_empty() && stop_no_way() {
                log(&format!("PCBR_NO_WAY {} early nets have no path on the fixed copper {:?}: stopped, no solution written (PCBR_STOP_NO_WAY=1 / PCBR_STOP_AFTER=gate). Without it the run goes on and its WHY <net> NEED lines (PCBR_TRACE=1 or PCBR_WHY=<net>) say which neck gets each through",
                             pathless.len(), pathless));
                std::process::exit(3);
            }
        }
    }
    // every other net alone on the fixed copper, before the plans are made: one with an island that has no path there
    // stays open whatever comes after. The check after the plans says the same - 16 minutes later where the plans take
    // that long (board G b11i under a hole clearance of 0.2: R1_1V2_L, no early net, was not in the 12 s gate)
    if !cands.is_empty() {
        let t_w = Instant::now();
        let (verdict, cut) = walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, &fields, None, &cands, None, true);
        let pathless: Vec<&str> = cands.iter().zip(&verdict).filter(|&(_, &q)| q != 0).map(|(n, _)| n.name.as_str()).collect();
        log(&format!("phase 0: {} nets tried alone on the fixed copper in {:.1} s: {} with an island that has no path {:?} ({} islands not decided)",
                     cands.len(), t_w.elapsed().as_secs_f64(), pathless.len(), pathless, cut));
        if !pathless.is_empty() {
            log(&format!("  what refuses them: PCBR_WALL_DEEP={} prints each island's answer and the why report (WHY <net> ...: the steps and the vias refused, by whose copper or kept fill)", pathless.join(",")));
        }
        if !pathless.is_empty() && stop_no_way() {
            log(&format!("PCBR_NO_WAY {} nets have an island with no path on the fixed copper {:?}: stopped before the pair plans, no solution written (PCBR_STOP_NO_WAY=1 / PCBR_STOP_AFTER=gate). Without it the run goes on and its WHY <net> NEED lines (PCBR_TRACE=1 or PCBR_WHY=<net>) say which neck passes",
                         pathless.len(), pathless));
            std::process::exit(3);
        }
    }
    if nfat > 0 {
        let mut pr0 = pr.clone();
        pr0.max_iters = pr.max_iters.max(60);
        // PCBR_PLAN_ITERS=<n>: the plans' rounds cut to n - for a test of the step after a negotiation that ends with
        // plans in conflict (route.rs, plan_repair)
        if let Some(n) = std::env::var("PCBR_PLAN_ITERS").ok().and_then(|v| v.parse().ok()) {
            pr0.max_iters = n;
        }
        // a plan is only the members' guide (phase 0b routes them legally): the few cells where two plans still
        // overlap at the end (next to the connector's pins) do not cost a pair its plan
        pr0.legalize = false;
        pr0.plan_repair = true; // two plans left on each other's cells: the repair step is tried, kept only if all come clean
        pr0.stall_iters = 0; // cheap (seconds): all its rounds, as the plans were made for run 28
        run_phase(&env, &fields, &mut nets0, &sp, &pr0, pr.gr_iters, t0, &log);
        // a plan with no way under the edge rule (params plan_edge: the board is narrower than two bands where the
        // plan has to pass, or an end lies deeper in the band than the reach): the rule is dropped for that plan and
        // the plans are made again - a pair without a plan is worse than a pair at the edge
        let shut: Vec<usize> = (0..nfat).filter(|&i| nets0[i].route.is_none() && nets0[i].edge.is_some()).collect();
        if !shut.is_empty() {
            log(&format!("pair plans (plan_edge): {} plans found no way that keeps {} mm off the board's edge {:?} - the plans are made again, these without the rule",
                         shut.len(), sp.params.plan_edge, shut.iter().map(|&i| nets0[i].name.as_str()).collect::<Vec<_>>()));
            let mut again: Vec<NetR> = nets0.iter().map(route::fresh).collect();
            for &i in &shut {
                again[i].edge = None;
            }
            run_phase(&env, &fields, &mut again, &sp, &pr0, pr.gr_iters, t0, &log);
            nets0 = again;
        }
        // the pairs are planned among themselves and are fixed copper from phase 0b on, so a net their plans wall in
        // stays open whatever the negotiation does later (board G: three pairs across the memory's ball field took
        // the via spots of DDR_DQ2 and DDR_DQ6). Every other net is tried alone against the plans' copper; those
        // with a path on the fixed copper but none past the plans negotiate with the plans, which are made again
        let mut wit: Vec<usize> = Vec::new();
        for pass in 0..3 {
            let mut pc: HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)> = HashMap::new();
            for (p, fi) in &pairs_ok {
                let Some(r) = &nets0[*fi].route else { continue };
                if let Ok(e) = pairs::emit(&g, p, r) {
                    let seg = |l: &[(u8, (f64, f64), (f64, f64), f64)]| -> Vec<Seg> {
                        l.iter().map(|q| (sp.route_layers[q.0 as usize], q.1 .0, q.1 .1, q.2 .0, q.2 .1, q.3)).collect()
                    };
                    // a pair planned in legs has the copper of every leg
                    for (net, tr, vs) in [(&p.spec.p, &e.tp, &e.vp), (&p.spec.n, &e.tn, &e.vn)] {
                        let ent = pc.entry(net.clone()).or_default();
                        ent.0.extend(seg(tr));
                        ent.1.extend(vs.iter().copied());
                    }
                }
            }
            if pc.is_empty() || cands.is_empty() {
                break;
            }
            let t_w = Instant::now();
            let fields_p = field::build(&g, &m, &sp, &pair_items(&pc), &label, dmax);
            let (verdict, cut) = walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, &fields_p, None, &cands, None, true);
            let walled: Vec<usize> = (0..cands.len()).filter(|&i| verdict[i] == 1).collect();
            let name = |v: &[usize]| -> Vec<&str> { v.iter().map(|&i| cands[i].name.as_str()).collect() };
            let (stay, new): (Vec<usize>, Vec<usize>) = walled.iter().partition(|i| wit.contains(i));
            let pathless: Vec<usize> = (0..cands.len()).filter(|&i| verdict[i] == 2).collect();
            log(&format!("phase 0: {} nets tried alone against the pair plans in {:.1} s: {} walled in by them {:?}, {} with an island that has no path on the fixed copper either {:?} ({} islands not decided)",
                         cands.len(), t_w.elapsed().as_secs_f64(), walled.len(), name(&walled), pathless.len(), name(&pathless), cut));
            // PCBR_STOP_NO_WAY=1: a net without a path on the fixed copper stays open whatever the routing does - the run
            // ends here instead of routing the rest (board G b9i: R1_1V0's neck was 3 um wider than the gap it has
            // to pass; the line above stood in the log at 125 s of a 90 minute run that could not end clean)
            if !pathless.is_empty() && stop_no_way() {
                log(&format!("PCBR_NO_WAY {} nets have an island with no path on the fixed copper {:?}: stopped, no solution written (PCBR_STOP_NO_WAY=1). Without it the run goes on and its WHY <net> NEED lines (PCBR_TRACE=1 or PCBR_WHY=1) say which neck passes",
                             pathless.len(), name(&pathless)));
                std::process::exit(3);
            }
            if !stay.is_empty() {
                log(&format!("phase 0: still walled in after the plans were made with them: {:?}", name(&stay)));
            }
            if new.is_empty() {
                break;
            }
            wit.extend(new);
            log(&format!("phase 0 again (pass {}): {} pair middles with the nets they walled in {:?}", pass + 2, nfat, name(&wit)));
            let mut again: Vec<NetR> = nets0[..nfat].iter().map(route::fresh).collect();
            again.extend(wit.iter().map(|&i| route::fresh(&cands[i])));
            run_phase(&env, &fields, &mut again, &sp, &pr0, pr.gr_iters, t0, &log);
            nets0 = again;
        }
        walled0 = wit.iter().map(|&i| route::fresh(&cands[i])).collect();
    }
    let open0 = nets0[..nfat].iter().filter(|n| n.route.is_none()).count();
    // a plan that ends its negotiation on another plan's cells is no plan: the two pairs cross on a layer both are
    // tied to (one track does not pass another on its layer), or there is no room for both. Its members stay open in
    // phase 0b, or - before the plans stood as walls there - left their plan (board G b11i: 10 of 22 plans,
    // nine crossings, counted as "22 of 22 pairs planned")
    let crossing: Vec<String> = nets0[..nfat].iter().filter(|n| n.route.is_some() && !n.conf_cells.is_empty()).map(|n| {
        let (l, x, y) = n.conf_cells[n.conf_cells.len() / 2];
        let (a, b) = g.mm(x, y);
        format!("{} at ({:.1}, {:.1}) on {}", n.name, a, b, m.layers[sp.route_layers[l as usize]])
    }).collect();
    if !crossing.is_empty() {
        log(&format!("phase 0: {} pair plans end on another plan's cells {:?}: they cross on a layer both pairs are tied to, or there is no room for both - no plan there for either (a layer change for one of them, or their ends in another order)",
                     crossing.len(), crossing));
        if stop_no_way() && std::env::var("PCBR_STOP_AFTER").as_deref() != Ok("0") {
            log(&format!("PCBR_PLAN_CROSSING {} pair plans end on another plan's cells {:?}: stopped before the members are routed, no solution written (PCBR_STOP_NO_WAY=1 / PCBR_STOP_AFTER=gate). PCBR_STOP_AFTER=0 writes the plans with their conflict cells",
                         crossing.len(), crossing));
            std::process::exit(3);
        }
    }
    if std::env::var("PCBR_STOP_AFTER").as_deref() == Ok("0") {
        // debug view of the plans: the fat centrelines (+ conflicts) as nets of the solution
        let mut out = Vec::new();
        for n in &nets0 {
            let (mut sg, mut vs) = (Vec::new(), Vec::new());
            if let Some(r) = &n.route {
                route_segs(&env, n, r, &mut sg, &mut vs, &mut Vec::new());
            }
            let conf: Vec<_> = n.conf_cells.iter().map(|&(l, x, y)| { let (a, b) = g.mm(x, y); json!([sp.route_layers[l as usize], a, b]) }).collect();
            out.push(json!({"name": n.name, "routed": n.route.is_some(), "segments": sg.iter().map(|s| json!([s.0, s.1, s.2, s.3, s.4, s.5])).collect::<Vec<_>>(),
                            "vias": vs.iter().map(|v| json!([v.0, v.1])).collect::<Vec<_>>(), "conf": conf}));
        }
        std::fs::write(&a[3], serde_json::to_vec(&json!({"nets": out, "via": {"d": sp.via_d, "drill": sp.via_drill}})).unwrap()).unwrap();
        log(&format!("PCBR_STOP_AFTER 0: {} of {} plans open", open0, nfat));
        return;
    }
    // the plans -> each member's ideal line (the offset of the planned centreline) -> phase 0b: the members are routed
    // as ordinary nets (clearance by construction), each pulled onto its ideal line (cells on it cost a quarter)
    // per member: the band's cells (the line's own and one cell round them), the planned via spots, the line's own cells,
    // what a layer change costs away from the planned via spots (NetR.via_plan)
    type Cells = route::FxSet<u64>;
    type ViaPlan = std::sync::Arc<(route::FxMap<u64, f32>, f32)>;
    // a layer change one cell farther from the member's planned spot costs as much as this many steps
    const VIA_OFF_SPOT: f32 = 4.0;
    let mut ideal: HashMap<String, (Cells, Cells, Cells, ViaPlan)> = HashMap::new();
    let mut coupled: HashMap<String, f64> = HashMap::new();
    let mut emitted: Vec<usize> = Vec::new();
    type Line = Vec<(u8, (f64, f64), (f64, f64), f64)>; // routing layer, a, b, width
    let mut lines: HashMap<String, (Line, Vec<(f64, f64)>)> = HashMap::new();
    for (k, (p, fi)) in pairs_ok.iter().enumerate() {
        let fat = &nets0[*fi];
        let Some(r) = &fat.route else {
            log(&format!("pair {}/{}: no plan (members routed without one)", p.spec.p, p.spec.n));
            continue;
        };
        match pairs::emit(&g, p, r) {
            Ok(e) => {
                // a pair planned in legs (pairs::split_legs) has the lines of every leg
                for (net, tr, vs) in [(&p.spec.p, &e.tp, &e.vp), (&p.spec.n, &e.tn, &e.vn)] {
                    let ent = lines.entry(net.clone()).or_default();
                    ent.0.extend(tr.iter().cloned());
                    ent.1.extend(vs.iter().copied());
                }
                *coupled.entry(p.spec.p.clone()).or_insert(0.0) += pairs::length(&e.tp);
                emitted.push(k);
            }
            Err(er) => log(&format!("pair {}/{}: plan NOT usable ({er})", p.spec.p, p.spec.n)),
        }
    }
    // length matching in the plan: per channel the expected lengths (the fixed escape stubs + the ideal lines); the
    // shorter side's ideal line gets the bumps, inside its plan's corridor (bump_room), so phase 0b routes the member
    // along them with the room negotiated
    let chans = channels(&m, &sp);
    let model_len = |net: &str| -> f64 { m.tracks.iter().filter(|t| t.0 == net).map(|t| (t.4 - t.2).hypot(t.5 - t.3)).sum() };
    {
        for chain in &chans {
            let side = |ci: usize, want_p: bool| -> String {
                let (pi, sw) = chain[ci];
                if want_p != sw { sp.pairs[pi].p.clone() } else { sp.pairs[pi].n.clone() }
            };
            if (0..chain.len()).any(|ci| !lines.contains_key(&side(ci, true)) || !lines.contains_key(&side(ci, false))) {
                continue;
            }
            let exp_len = |lines: &HashMap<String, (Line, Vec<(f64, f64)>)>, want_p: bool| -> f64 {
                (0..chain.len()).map(|ci| { let nm = side(ci, want_p); model_len(&nm) + pairs::length(&lines[&nm].0) }).sum()
            };
            let (lp, ln) = (exp_len(&lines, true), exp_len(&lines, false));
            log(&format!("plan skew: channel {}: expected P {:.3} N {:.3} mm", side(0, true), lp, ln));
            if (lp - ln).abs() < 0.05 {
                continue;
            }
            let want_p = lp < ln;
            let mut left = (lp - ln).abs();
            for ci in (0..chain.len()).rev() {
                if left < 0.02 {
                    break;
                }
                let member = side(ci, want_p);
                let partner = side(ci, !want_p);
                let lab = label(&member);
                let to_seg = |l: &Line| -> Vec<skew::Seg> { l.iter().map(|q| (sp.route_layers[q.0 as usize], q.1 .0, q.1 .1, q.2 .0, q.2 .1, q.3)).collect() };
                let (ml, mv) = lines[&member].clone();
                let cpl = to_seg(&ml);
                let psegs = to_seg(&lines[&partner].0);
                let w = cpl.iter().map(|s| s.5).fold(0.0, f64::max);
                let r_units = env.u(w / 2.0 + clr);
                let ok = |l: usize, pts: &[(f64, f64)]| -> bool {
                    let ri = sp.route_layers.iter().position(|&x| x == l).unwrap();
                    pts.windows(2).all(|wv| {
                        let n_ = (((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1)) / 0.01).ceil() as usize + 1;
                        (0..=n_).all(|t| {
                            let f_ = t as f64 / n_ as f64;
                            let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f_, wv[0].1 + (wv[1].1 - wv[0].1) * f_);
                            let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                            ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                                && fields.at(&g, ri, ix as usize, iy as usize).foreign(lab) >= r_units
                                && psegs.iter().all(|q| q.0 != l || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w + clr)
                        })
                    })
                };
                let (newc, got) = skew::bump(&cpl, &psegs, left, (bump_room + 0.1).min(SKEW_BUMP_H), &ok);
                if got <= 0.0 {
                    let lens: Vec<String> = cpl.iter().map(|q| format!("{:.2}", (q.3 - q.1).hypot(q.4 - q.2))).collect();
                    log(&format!("plan skew: {member}: no bump fits on its ideal line (runs {:?})", lens));
                }
                if got > 0.0 {
                    let nl: Line = newc.iter().map(|q| (sp.route_layers.iter().position(|&x| x == q.0).unwrap() as u8, (q.1, q.2), (q.3, q.4), q.5)).collect();
                    lines.insert(member.clone(), (nl, mv));
                    log(&format!("plan skew: {member} +{got:.3} mm of bumps on its ideal line"));
                    left -= got;
                }
            }
        }
    }
    for (net, (tr, vs)) in &lines {
        let mut cells = route::FxSet::default();
        let mut core = route::FxSet::default();
        for s_ in tr {
            let (a, b) = (s_.1, s_.2);
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            let nstep = (len / (0.5 * res)).ceil() as usize + 1;
            for t in 0..=nstep {
                let f_ = t as f64 / nstep as f64;
                let (x, y) = (a.0 + (b.0 - a.0) * f_, a.1 + (b.1 - a.1) * f_);
                let (ix, iy) = (((x - g.x0) / res).round() as i64, ((y - g.y0) / res).round() as i64);
                for dy in -1..=1i64 {
                    for dx in -1..=1i64 {
                        let (qx, qy) = (ix + dx, iy + dy);
                        if qx >= 0 && qy >= 0 && (qx as usize) < g.w && (qy as usize) < g.h {
                            let c = (s_.0 as usize * g.n() + qy as usize * g.w + qx as usize) as u64;
                            cells.insert(c);
                            if dx == 0 && dy == 0 {
                                core.insert(c);
                            }
                        }
                    }
                }
            }
        }
        let mut vc = route::FxSet::default();
        for v in vs {
            let (ix, iy) = (((v.0 - g.x0) / res).round() as i64, ((v.1 - g.y0) / res).round() as i64);
            for dy in -2..=2i64 {
                for dx in -2..=2i64 {
                    vc.insert(((iy + dy) as usize * g.w + (ix + dx) as usize) as u64);
                }
            }
        }
        // the price of a layer change away from the member's planned spots: VIA_OFF_SPOT steps a cell of distance,
        // up to two via pitches away, and that most everywhere else. A plan without a layer change: that most for
        // every via. A spot can lie off the grid (a plan on a diagonal) or where the member's via does not fit after
        // all; the nearest cell that is legal for a via is the cheapest
        let vpitch = sp.pairs.iter().find(|q| &q.p == net || &q.n == net).map_or(0.0, |q| q.via_pitch);
        let rz = (2.0 * vpitch / res).max(8.0);
        let mut vz: route::FxMap<u64, f32> = route::FxMap::default();
        for v in vs {
            let (fx, fy) = ((v.0 - g.x0) / res, (v.1 - g.y0) / res);
            let (ix, iy, k) = (fx.round() as i64, fy.round() as i64, rz.ceil() as i64);
            for dy in -k..=k {
                for dx in -k..=k {
                    let (qx, qy) = (ix + dx, iy + dy);
                    let d = (qx as f64 - fx).hypot(qy as f64 - fy);
                    if d <= rz && qx >= 0 && qy >= 0 && (qx as usize) < g.w && (qy as usize) < g.h {
                        let c = VIA_OFF_SPOT * d as f32;
                        let e = vz.entry((qy as usize * g.w + qx as usize) as u64).or_insert(c);
                        if c < *e {
                            *e = c;
                        }
                    }
                }
            }
        }
        ideal.insert(net.clone(), (cells, vc, core, std::sync::Arc::new((vz, VIA_OFF_SPOT * rz as f32))));
    }
    log(&format!("phase 0 done: {} of {} pairs planned ({} middles open), peak memory {:.2} GB", emitted.len(), pairs_ok.len(), open0, peak_gb()));
    let net_len = |net: &str, segs: &[Seg], vias: &[(f64, f64)]| -> f64 { net_len_of(&m, &sp, net, segs, vias) };
    if let Some(view) = &mut live { view.stage("pairs"); }
    // phase 0b: all pair members together (they negotiate with each other: P and N keep their gap by construction),
    // in rounds: after each, the channels' shorter sides get length bumps where there is room; a channel still short
    // gets them where only the fixed copper is in the way, its pairs are frozen, and the next round re-routes the other
    // members round them
    let mut pair_copper: HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)> = HashMap::new();
    let mut frozen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out0b;
    let rounds = std::env::var("PCBR_SKEW_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(4usize);
    // the members (re-)routed this round: all in the first, then those the forced bumps displaced
    let mut reroute: Option<std::collections::HashSet<String>> = None;
    // pairs whose members could not both be routed on their plan: routed again without it
    let mut noplan: std::collections::HashSet<String> = std::collections::HashSet::new();
    // the nets the plans had walled in go along in every round: the members are pulled onto their plans, not bound to
    // them, and leave room only for what they negotiate with. Their routes count as copper while the members are
    // widened and bumped, and are dropped after the last round (phase 1 routes these nets with all the others)
    let mut walled_names: std::collections::HashSet<String> = walled0.iter().map(|n| n.name.clone()).collect();
    let via_free: std::collections::HashSet<&str> = if std::env::var("PCBR_VIA_PLAN").as_deref() == Ok("0") {
        sp.pairs.iter().flat_map(|q| [q.p.as_str(), q.n.as_str()]).collect()
    } else {
        pairs_ok.iter().filter(|(p, _)| p.crossed).flat_map(|(p, _)| [p.spec.p.as_str(), p.spec.n.as_str()]).collect()
    };
    let (mut round, mut wpass) = (0usize, 0usize);
    while round < rounds {
        let fixed_pc: HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)> = pair_copper.iter()
            .filter(|(k, _)| !walled_names.contains(*k) && (frozen.contains(*k) || reroute.as_ref().is_some_and(|r| !r.contains(*k))))
            .map(|(k, v)| (k.clone(), v.clone())).collect();
        // the plans stand as their members' copper while the members and the early nets are routed: a member is at
        // home on its own line, every other net keeps off it - a rail link negotiating as an equal pushed members off
        // their plans (board G b11i: R1_LVDS_D0's members 66 mm apart on In7, both "routed"). Every such net
        // has a way past the plans: the walled-in check asked that before (PCBR_PLAN_WALLS=0: as before, to compare)
        let mut plan_pc = fixed_pc.clone();
        let mut planned: std::collections::HashSet<String> = std::collections::HashSet::new();
        if std::env::var("PCBR_PLAN_WALLS").as_deref() != Ok("0") {
            for (net, (ln, vs)) in &lines {
                if !plan_pc.contains_key(net) && !noplan.contains(net) && !walled_names.contains(net) {
                    plan_pc.insert(net.clone(), (ln.iter().map(|q| (sp.route_layers[q.0 as usize], q.1 .0, q.1 .1, q.2 .0, q.2 .1, q.3)).collect(), vs.clone()));
                    planned.insert(net.clone());
                }
            }
        }
        if std::env::var("PCBR_VIA_PLAN").as_deref() == Ok("0") {
            planned.clear(); // as before: the planned vias with their holes
        }
        let fields_r = if plan_pc.is_empty() { None } else { Some(field::build(&g, &m, &sp, &pair_items_x(&plan_pc, &planned), &label, dmax)) };
        let fields_0b = fields_r.as_ref().unwrap_or(&fields);
        let mut mem_nets: Vec<NetR> = Vec::new();
        for ns in &sp.nets {
            if !members.contains(&ns.name) && !sp.pairs.iter().any(|q| q.p == ns.name || q.n == ns.name) && !sp.early.contains(&ns.name) {
                continue;
            }
            if frozen.contains(&ns.name) || reroute.as_ref().is_some_and(|r| !r.contains(&ns.name)) {
                continue;
            }
            let isl = field::islands(&g, &items, &ns.name, &sp.route_layers);
            let mut n_ = make_net(&env, &ns.name, label(&ns.name), ns.width, wn_of(ns), lmask_of(&ns.layers), isl, 50.0,
                                  ns.length_cost, None, env.margin);
            if let Some((c, v, core, vz)) = ideal.get(&ns.name).filter(|_| !noplan.contains(&ns.name)) {
                n_.attract = c.clone();
                n_.attract_v = v.clone();
                n_.attract_core = core.clone();
                // a member with a plan changes layer as near to its planned spots as a via is legal there: every
                // cell farther costs (NetR.via_plan). Not a pair whose sides swap between its ends: its crossover is
                // a via of one member the plan does not have (PCBR_VIA_PLAN=0: no such price, as before, to compare)
                if !via_free.contains(ns.name.as_str()) {
                    n_.via_plan = Some(vz.clone());
                }
            }
            if members.contains(&ns.name) || sp.ref_nets.contains(&ns.name) {
                n_.noref = noref.clone();
            }
            mem_nets.push(n_);
        }
        log(&format!("phase 0b round {}: {} pair members + early nets ({} with a plan, {} frozen){}", round + 1, mem_nets.len(),
                     mem_nets.iter().filter(|n| !n.attract.is_empty()).count(), frozen.len(),
                     if walled0.is_empty() { String::new() } else { format!(" + {} nets that were walled in", walled0.len()) }));
        mem_nets.extend(walled0.iter().map(route::fresh));
        let mut prb = pr.clone();
        prb.max_iters = pr.max_iters.max(40);
        prb.seed = pr.seed + round as u64;
        out0b = if mem_nets.is_empty() { route::Outcome { iters: 0, conflicts: 0, unrouted: 0 } } else {
            run_phase(&env, fields_0b, &mut mem_nets, &sp, &prb, 0, t0, &log)
        };
        let routed_now: std::collections::HashSet<String> = mem_nets.iter().map(|n| n.name.clone()).collect();
        pair_copper.retain(|k, _| !routed_now.contains(k));
        for n_ in &mem_nets {
            if let Some(r) = &n_.route {
                let (mut sg, mut vs) = (Vec::new(), Vec::new());
                route_segs(&env, n_, r, &mut sg, &mut vs, &mut Vec::new());
                pair_copper.insert(n_.name.clone(), (sg, vs));
            }
        }
        let open_now: Vec<&str> = mem_nets.iter().filter(|n| n.route.is_none()).map(|n| n.name.as_str()).collect();
        log(&format!("phase 0b round {} done: {} members open{}", round + 1, out0b.unrouted,
                     if open_now.is_empty() { String::new() } else { format!(" {:?}", &open_now[..open_now.len().min(40)]) }));
        // the same question for what this phase fixes: a net the routed members and early nets wall in stays open
        // in phase 1 whatever is negotiated there (board G n27 build 4: two chip rails got necks, were routed here
        // for the first time and left 1.44 mm of the 1.5 mm their sibling rails need). Such a net goes along like
        // those the plans walled in, and the round is routed again
        if round == 0 && wpass < 2 && !pair_copper.is_empty() {
            let rest: Vec<NetR> = cands.iter().filter(|n| !walled_names.contains(&n.name)).map(route::fresh).collect();
            if !rest.is_empty() {
                let t_w = Instant::now();
                let routed: HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)> = pair_copper.iter().filter(|(k, _)| !walled_names.contains(*k))
                    .map(|(k, v)| (k.clone(), v.clone())).collect();
                let fields_c = field::build(&g, &m, &sp, &pair_items(&routed), &label, dmax);
                let (verdict, cut) = walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, &fields_c, None, &rest, None, true);
                let new: Vec<&NetR> = rest.iter().zip(&verdict).filter(|&(_, &q)| q == 1).map(|(n, _)| n).collect();
                let names: Vec<&str> = new.iter().map(|n| n.name.as_str()).collect();
                log(&format!("phase 0b: {} nets tried alone against the routed members and early nets in {:.1} s: {} walled in by them {:?} ({} islands not decided)",
                             rest.len(), t_w.elapsed().as_secs_f64(), new.len(), names, cut));
                if !new.is_empty() {
                    wpass += 1;
                    log(&format!("phase 0b round 1 again (pass {}): with the nets walled in {:?}", wpass + 1, names));
                    walled_names.extend(new.iter().map(|n| n.name.clone()));
                    let add: Vec<NetR> = new.iter().map(|n| route::fresh(n)).collect();
                    walled0.extend(add);
                    pair_copper.clear();
                    continue;
                }
            }
        }
    // impedance: the members are routed at the neck width; away from their ends (neck_len from their pads) each piece
    // gets its layer's class width where the clearance allows it (the ideal lines are offset for the class width)
    {
        let items_w = pair_items(&pair_copper);
        let fields_w = field::build(&g, &m, &sp, &items_w, &label, dmax);
        let mut wide: Vec<(Seg, u16)> = Vec::new();
        let (mut nw, mut nall) = (0usize, 0usize);
        for ps in &sp.pairs {
            let pads: Vec<&model::Pad> = m.pads.iter().filter(|p| p.net == ps.p || p.net == ps.n).collect();
            for member in [&ps.p, &ps.n] {
                if !routed_now.contains(member) {
                    continue;
                }
                let Some((segs, vias)) = pair_copper.get(member).cloned() else { continue };
                let lab = label(member);
                let mut out: Vec<Seg> = Vec::new();
                for s_ in segs {
                    let Some(ri) = sp.route_layers.iter().position(|&x| x == s_.0) else { out.push(s_); continue };
                    let tw = ps.w[ri];
                    let len = (s_.3 - s_.1).hypot(s_.4 - s_.2);
                    if tw <= s_.5 + 1e-6 || len < 1e-6 {
                        out.push(s_);
                        continue;
                    }
                    // pieces of <= 0.25 mm, each widened on its own; runs of equal width merged back into one segment
                    let k = (len / 0.25).ceil().max(1.0) as usize;
                    let mut pieces: Vec<Seg> = Vec::new();
                    for i in 0..k {
                        let (f0, f1) = (i as f64 / k as f64, (i + 1) as f64 / k as f64);
                        let q = (s_.0, s_.1 + (s_.3 - s_.1) * f0, s_.2 + (s_.4 - s_.2) * f0, s_.1 + (s_.3 - s_.1) * f1, s_.2 + (s_.4 - s_.2) * f1, s_.5);
                        nall += 1;
                        let far = pads.iter().all(|p| {
                            let d = (0..=4).map(|t| {
                                let f = t as f64 / 4.0;
                                (q.1 + (q.3 - q.1) * f - p.pos[0]).hypot(q.2 + (q.4 - q.2) * f - p.pos[1])
                            }).fold(f64::INFINITY, f64::min);
                            d >= ps.neck_at.get(&p.refdes).copied().unwrap_or(ps.neck_len)
                        });
                        let r_units = env.u(tw / 2.0 + clr);
                        let fits = far && {
                            let n_ = ((q.3 - q.1).hypot(q.4 - q.2) / 0.01).ceil() as usize + 1;
                            (0..=n_).all(|t| {
                                let f = t as f64 / n_ as f64;
                                let (x, y) = (q.1 + (q.3 - q.1) * f, q.2 + (q.4 - q.2) * f);
                                let (ix, iy) = (((x - g.x0) / res).round() as i64, ((y - g.y0) / res).round() as i64);
                                ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                                    && fields_w.at(&g, ri, ix as usize, iy as usize).foreign(lab) >= r_units
                                    && wide.iter().all(|(o, ol)| *ol == lab || o.0 != q.0
                                        || geom::seg_dist(x, y, o.1, o.2, o.3, o.4) >= tw / 2.0 + o.5 / 2.0 + clr)
                            })
                        };
                        if fits {
                            let qw = (q.0, q.1, q.2, q.3, q.4, tw);
                            wide.push((qw, lab));
                            pieces.push(qw);
                            nw += 1;
                        } else {
                            pieces.push(q);
                        }
                    }
                    for q in pieces {
                        match out.last_mut() {
                            Some(l) if l.0 == q.0 && (l.5 - q.5).abs() < 1e-9 && (l.3 - q.1).abs() < 1e-9 && (l.4 - q.2).abs() < 1e-9
                                && ((l.3 - l.1) * (q.4 - q.2) - (l.4 - l.2) * (q.3 - q.1)).abs() < 1e-9 => {
                                l.3 = q.3;
                                l.4 = q.4;
                            }
                            _ => out.push(q),
                        }
                    }
                }
                pair_copper.insert(member.clone(), (out, vias));
            }
        }
        log(&format!("pair widths: {} of {} member pieces off their ends' neck widened to the class width", nw, nall));
    }
        // skew: per channel, bumps on the shorter side where there is room (fixed copper + all members)
        let mut short: Vec<(usize, bool, f64)> = Vec::new(); // (channel, P side short, mm)
        {
            let items_b = pair_items(&pair_copper);
            let fields_b = field::build(&g, &m, &sp, &items_b, &label, dmax);
            let mut placed: Vec<(Seg, u16)> = Vec::new(); // bumps of earlier channels (not in fields_b)
            for (chi, chain) in chans.iter().enumerate() {
                let side = |ci: usize, want_p: bool| -> String {
                    let (pi, sw) = chain[ci];
                    if want_p != sw { sp.pairs[pi].p.clone() } else { sp.pairs[pi].n.clone() }
                };
                let chan_len = |pc: &HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)>, want_p: bool| -> f64 {
                    (0..chain.len()).map(|ci| {
                        let nm = side(ci, want_p);
                        pc.get(&nm).map_or_else(|| net_len(&nm, &[], &[]), |(sg, vs)| net_len(&nm, sg, vs))
                    }).sum()
                };
                if (0..chain.len()).any(|ci| !pair_copper.contains_key(&side(ci, true)) || !pair_copper.contains_key(&side(ci, false))) {
                    continue; // a member without copper (open this round): routed again next round, judged then
                }
                let (lp0, ln0) = (chan_len(&pair_copper, true), chan_len(&pair_copper, false));
                if (lp0 - ln0).abs() <= 0.02 {
                    continue;
                }
                // the longer side first gives back bumps it carries: the plan's, which the member drew as it was
                // routed along its ideal line, or an earlier round's. The plan's lengths are the ideal lines'; the
                // routed members differ at their ends and vias, and where the plan was wrong about the shorter side
                // both members ended with a row of bumps (board G n27t33: SS_RX plan N +0.379, routed P +0.932;
                // DDR_DQS1 plan P +0.407, routed N +0.434; twelve more channels with 0.06 to 0.73 mm on the other
                // side). What is then missing - on either side - the bumps below make up
                {
                    let long_p = lp0 > ln0;
                    let mut over = (lp0 - ln0).abs();
                    for ci in 0..chain.len() {
                        if over <= skew::UNBUMP_REST {
                            break;
                        }
                        let member = side(ci, long_p);
                        if frozen.contains(&member) {
                            continue;
                        }
                        let lab = label(&member);
                        let Some((cpl, cvias)) = pair_copper.get(&member).cloned() else { continue };
                        let mate_segs = pair_copper.get(&side(ci, !long_p)).map(|x| x.0.clone()).unwrap_or_default();
                        let w = cpl.iter().map(|s| s.5).fold(0.0, f64::max);
                        let r_units = env.u(w / 2.0 + clr);
                        let ps = &sp.pairs[chain[ci].0];
                        // the piece under a bump: clear of the other copper, and no nearer to the mate than the pair runs
                        let ok = |l: usize, pts: &[(f64, f64)]| -> bool {
                            let ri = sp.route_layers.iter().position(|&x| x == l).unwrap();
                            let pitch = if ps.w[ri] > 0.0 { (ps.w[ri] + ps.gap[ri]).min(ps.neck_w + ps.neck_gap) } else { ps.neck_w + ps.neck_gap } - 0.03;
                            pts.windows(2).all(|wv| {
                                let n_ = (((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1)) / 0.01).ceil() as usize + 1;
                                (0..=n_).all(|t| {
                                    let f_ = t as f64 / n_ as f64;
                                    let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f_, wv[0].1 + (wv[1].1 - wv[0].1) * f_);
                                    let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                                    ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                                        && fields_b.at(&g, ri, ix as usize, iy as usize).foreign(lab) >= r_units
                                        && mate_segs.iter().all(|q| q.0 != l || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= pitch)
                                        && placed.iter().all(|(q, ql)| *ql == lab || q.0 != l
                                            || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w / 2.0 + q.5 / 2.0 + clr)
                                })
                            })
                        };
                        let (newc, got) = skew::unbump(&cpl, &mate_segs, over, SKEW_BUMP_H, &ok);
                        if got > 0.0 {
                            pair_copper.insert(member.clone(), (newc, cvias));
                            log(&format!("skew: {member} -{got:.3} mm, bumps taken off the longer side"));
                            over -= got;
                        }
                    }
                }
                let (lp0, ln0) = (chan_len(&pair_copper, true), chan_len(&pair_copper, false));
                if (lp0 - ln0).abs() <= 0.02 {
                    continue;
                }
                let want_p = lp0 < ln0;
                let mut left = (lp0 - ln0).abs();
                for ci in (0..chain.len()).rev() {
                    if left <= 0.01 {
                        break;
                    }
                    let member = side(ci, want_p);
                    if frozen.contains(&member) {
                        continue;
                    }
                    let partner = side(ci, !want_p);
                    let lab = label(&member);
                    let Some((cpl, cvias)) = pair_copper.get(&member).cloned() else { continue };
                    let partner_segs = pair_copper.get(&partner).map(|x| x.0.clone()).unwrap_or_default();
                    let w = cpl.iter().map(|s| s.5).fold(0.0, f64::max);
                    let r_units = env.u(w / 2.0 + clr);
                    let ok = |l: usize, pts: &[(f64, f64)]| -> bool {
                        let ri = sp.route_layers.iter().position(|&x| x == l).unwrap();
                        pts.windows(2).all(|wv| {
                            let n_ = (((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1)) / 0.01).ceil() as usize + 1;
                            (0..=n_).all(|t| {
                                let f_ = t as f64 / n_ as f64;
                                let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f_, wv[0].1 + (wv[1].1 - wv[0].1) * f_);
                                let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                                ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                                    && fields_b.at(&g, ri, ix as usize, iy as usize).foreign(lab) >= r_units
                                    && placed.iter().all(|(q, ql)| *ql == lab || q.0 != l
                                        || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w / 2.0 + q.5 / 2.0 + clr)
                            })
                        })
                    };
                    // the bumps go onto the member as it is where all of them fit. Only where they do not, the router's
                    // staircases (a member on a not quite octilinear ideal line) are pulled straight first: bumps need
                    // straight runs. Straightening takes length off, and the bumps then make up for that as well - done
                    // for every member, one that was 0.05 mm short got 1.3 mm of bumps (board G n27t40:
                    // R1_LVDS_D0_P +1.329 mm). The straightened form stays only where it brings the member nearer
                    let (mut newc, mut got) = skew::bump(&cpl, &partner_segs, left, SKEW_BUMP_H, &ok);
                    let mut cpl = cpl;
                    if left - got > 0.01 {
                        let len0: f64 = cpl.iter().map(seg_len).sum();
                        let st = skew::straighten(&cpl, 0.04, &ok);
                        let more = len0 - st.iter().map(seg_len).sum::<f64>();
                        let (n2, g2) = skew::bump(&st, &partner_segs, left + more, SKEW_BUMP_H, &ok);
                        if left + more - g2 < left - got - 1e-9 {
                            left += more;
                            pair_copper.insert(member.clone(), (st.clone(), cvias.clone()));
                            cpl = st;
                            newc = n2;
                            got = g2;
                        }
                    }
                    if got > 0.0 {
                        for q in newc.iter().filter(|q| !cpl.contains(q)) {
                            placed.push((*q, lab));
                        }
                        pair_copper.insert(member.clone(), (newc, cvias));
                        log(&format!("skew: {member} +{got:.3} mm of bumps"));
                        left -= got;
                    }
                }
                let max_skew = sp.pairs[chain[0].0].max_skew;
                if left > max_skew {
                    log(&format!("skew: channel {} still {:.3} mm short on the {} side: no room for more bumps", side(0, true),
                                 left, if want_p { "P" } else { "N" }));
                    short.push((chi, want_p, left));
                }
            }
        }
        // members left open this round go again (with their partners)
        let open_m: Vec<String> = sp.pairs.iter().flat_map(|ps| [ps.p.clone(), ps.n.clone()])
            .filter(|nm| !pair_copper.contains_key(nm) && sp.nets.iter().any(|n| &n.name == nm)).collect();
        if (short.is_empty() && open_m.is_empty()) || round + 1 == rounds {
            break;
        }
        // the short channels: bumps where only the fixed copper (+ the frozen pairs, the partner, each other) is in
        // the way; their pairs are frozen and the next round re-routes the other members round them
        let fields_f = fields_r.as_ref().unwrap_or(&fields);
        let mut placed: Vec<(Seg, u16)> = Vec::new();
        for &(chi, want_p, mut left) in &short {
            let chain = &chans[chi];
            let side = |ci: usize, want_p: bool| -> String {
                let (pi, sw) = chain[ci];
                if want_p != sw { sp.pairs[pi].p.clone() } else { sp.pairs[pi].n.clone() }
            };
            for ci in (0..chain.len()).rev() {
                if left <= 0.01 {
                    break;
                }
                let member = side(ci, want_p);
                if frozen.contains(&member) {
                    continue;
                }
                let partner = side(ci, !want_p);
                let lab = label(&member);
                let Some((cpl, cvias)) = pair_copper.get(&member).cloned() else { continue };
                let partner_segs = pair_copper.get(&partner).map(|x| x.0.clone()).unwrap_or_default();
                let w = cpl.iter().map(|s| s.5).fold(0.0, f64::max);
                let r_units = env.u(w / 2.0 + clr);
                // the channel's other members (its partner, the pair across the AC caps) are kept clear too
                let chain_segs: Vec<Seg> = (0..chain.len()).flat_map(|c2| [side(c2, true), side(c2, false)])
                    .filter(|nm| nm != &member).flat_map(|nm| pair_copper.get(&nm).map(|x| x.0.clone()).unwrap_or_default()).collect();
                let chain_vias: Vec<(f64, f64)> = (0..chain.len()).flat_map(|c2| [side(c2, true), side(c2, false)])
                    .filter(|nm| nm != &member).flat_map(|nm| pair_copper.get(&nm).map(|x| x.1.clone()).unwrap_or_default()).collect();
                let ok = |l: usize, pts: &[(f64, f64)]| -> bool {
                    let ri = sp.route_layers.iter().position(|&x| x == l).unwrap();
                    pts.windows(2).all(|wv| {
                        let n_ = (((wv[1].0 - wv[0].0).hypot(wv[1].1 - wv[0].1)) / 0.01).ceil() as usize + 1;
                        (0..=n_).all(|t| {
                            let f_ = t as f64 / n_ as f64;
                            let (x, y) = (wv[0].0 + (wv[1].0 - wv[0].0) * f_, wv[0].1 + (wv[1].1 - wv[0].1) * f_);
                            let (ix, iy) = (((x - g.x0) / g.res).round() as i64, ((y - g.y0) / g.res).round() as i64);
                            ix >= 0 && iy >= 0 && (ix as usize) < g.w && (iy as usize) < g.h
                                && fields_f.at(&g, ri, ix as usize, iy as usize).foreign(lab) >= r_units
                                && chain_segs.iter().all(|q| q.0 != l || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w / 2.0 + q.5 / 2.0 + clr)
                                && chain_vias.iter().all(|v| (x - v.0).hypot(y - v.1) >= w / 2.0 + env.via_hw + clr)
                                && placed.iter().all(|(q, ql)| *ql == lab || q.0 != l
                                    || geom::seg_dist(x, y, q.1, q.2, q.3, q.4) >= w / 2.0 + q.5 / 2.0 + clr)
                        })
                    })
                };
                // pulled straight harder here (the others make room next round): long runs for the bumps
                let len0: f64 = cpl.iter().map(seg_len).sum();
                let cpl = skew::straighten(&cpl, 0.12, &ok);
                left += len0 - cpl.iter().map(seg_len).sum::<f64>();
                pair_copper.insert(member.clone(), (cpl.clone(), cvias.clone()));
                let (newc, got) = skew::bump(&cpl, &partner_segs, left, SKEW_BUMP_H, &ok);
                if got > 0.0 {
                    for q in newc.iter().filter(|q| !cpl.contains(q)) {
                        placed.push((*q, lab));
                    }
                    pair_copper.insert(member.clone(), (newc, cvias));
                    log(&format!("skew (round {}): {member} +{got:.3} mm of bumps, its pairs frozen", round + 1));
                    left -= got;
                }
            }
            for &(pi, _) in chain {
                frozen.insert(sp.pairs[pi].p.clone());
                frozen.insert(sp.pairs[pi].n.clone());
            }
        }
        // the members the forced bumps collide with are routed again (round them); everything else stays
        let mut displaced: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (net, (sg, vs)) in &pair_copper {
            if frozen.contains(net) {
                continue;
            }
            let lab = label(net);
            let hit = placed.iter().any(|(q, ql)| *ql != lab && (sg.iter().any(|o| o.0 == q.0 && {
                let d = [geom::seg_dist(o.1, o.2, q.1, q.2, q.3, q.4), geom::seg_dist(o.3, o.4, q.1, q.2, q.3, q.4),
                         geom::seg_dist(q.1, q.2, o.1, o.2, o.3, o.4), geom::seg_dist(q.3, q.4, o.1, o.2, o.3, o.4)]
                    .into_iter().fold(f64::INFINITY, f64::min);
                d < o.5 / 2.0 + q.5 / 2.0 + clr + 0.05
            }) || vs.iter().any(|v| geom::seg_dist(v.0, v.1, q.1, q.2, q.3, q.4) < env.via_hw + q.5 / 2.0 + clr)));
            if hit {
                displaced.insert(net.clone());
            }
        }
        // a displaced member goes again with its partner (re-routed alone it leaves its pair: run 26, 1.8 mm of skew)
        for ps in &sp.pairs {
            if (displaced.contains(&ps.p) || displaced.contains(&ps.n)) && !frozen.contains(&ps.p) && !frozen.contains(&ps.n) {
                displaced.insert(ps.p.clone());
                displaced.insert(ps.n.clone());
            }
        }
        for nm in &open_m {
            displaced.insert(nm.clone());
            if let Some(ps) = sp.pairs.iter().find(|q| &q.p == nm || &q.n == nm) {
                noplan.insert(ps.p.clone());
                noplan.insert(ps.n.clone());
            }
            if let Some(ps) = sp.pairs.iter().find(|q| &q.p == nm || &q.n == nm) {
                if !frozen.contains(&ps.p) && !frozen.contains(&ps.n) {
                    displaced.insert(ps.p.clone());
                    displaced.insert(ps.n.clone());
                }
            }
        }
        log(&format!("skew (round {}): {} members to route again (displaced by the forced bumps / open) {:?}", round + 1, displaced.len(), displaced));
        // an open member: all members not frozen go again (alone, the open pair finds no room among the others)
        reroute = if open_m.is_empty() { Some(displaced) } else { None };
        round += 1;
    }
    // pair lengths, before phase 1: with only the pairs and the early nets routed the room is still there - at the end
    // of the run a pair inside its bus has none (board G n27b9l: the DDR3 clock pair got 0.95 of the 10 mm it has
    // to be longer than the strobes). Only the margin asked for (`by`) is taken here, in bumps of 2 mm at most: the
    // rest of the board has to go round them. Nets the bumps would wall in are asked like after round 1, and then the
    // bumps are taken back; `aim` and whatever is still missing are tried for at the end of the run
    for pl in &sp.pair_lengths {
        let (Some(cp), Some(cn)) = (pair_copper.get(&pl.p).cloned(), pair_copper.get(&pl.n).cloned()) else { continue };
        if pl.over.iter().any(|q| !pair_copper.contains_key(q)) {
            log(&format!("pair length {} (before phase 1): not every net of {:?} is routed yet - left to the end of the run", pl.name, pl.over));
            continue;
        }
        // the rule's measure (PairLength.ps / between / offsets) as at the end of the run; the bumps in mm of the layer
        // the pair mostly runs on
        let len_pc = |nm: &str| -> f64 {
            pair_copper.get(nm).map_or_else(|| pair_len_measure(&env, &m, &sp, pl, &net_len, nm, &[], &[], &[]),
                                            |(sg, vs)| pair_len_measure(&env, &m, &sp, pl, &net_len, nm, sg, vs, &[]))
        };
        let reff = pl.over.iter().map(|q| len_pc(q)).fold(0.0, f64::max);
        let (lp0, ln0) = (len_pc(&pl.p), len_pc(&pl.n));
        if !pl.between.is_empty() && (lp0 <= 0.0 || ln0 <= 0.0 || reff <= 0.0) {
            log(&format!("pair length {} (before phase 1): not joined pad to pad {:?} yet - left to the end of the run", pl.name, pl.between));
            continue;
        }
        let (u, per_mm) = if pl.ps { ("ps", main_layer_ps_mm(&sp, &cp.0)) } else { ("mm", 1.0) };
        let want = (reff + pl.by - lp0.min(ln0)) / per_mm;
        if want <= 1e-4 {
            continue;
        }
        let standing: HashMap<String, (Vec<Seg>, Vec<(f64, f64)>)> = pair_copper.iter().filter(|(k, _)| !walled_names.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone())).collect();
        let vr = |c: &(Vec<Seg>, Vec<(f64, f64)>)| -> Vec<(f64, f64, f64)> { c.1.iter().map(|v| (v.0, v.1, env.via_hw)).collect() };
        // every bump is asked of the walled-in check before it stands: the nets of phase 1 with a search window within
        // 1 mm of it, each alone against the pairs + the bumps let stand so far + this one. A bump that walls a net in
        // is turned down - the pair tries the other side and lower there, or goes without. Radar board build 10: the
        // clock pair runs under the memory's ball rows; 2 mm bumps there took the via sites of two balls (1V35,
        // DDR_CS_N), and taking all bumps back for it gave up the 10 mm that had found room
        // The plane stitches phase 1 will make are asked like nets: a bump on a pad's only via site leaves the pad off
        // its plane (board G n27b10p: a GND pad under the memory, "via possible on 0" in phase 1's first round and
        // in every round after - the bumps are fixed copper by then)
        let it_s = pair_items(&standing);
        let mut rest: Vec<NetR> = cands.iter().filter(|q| !walled_names.contains(&q.name)).map(route::fresh).collect();
        let mut rest_names: Vec<String> = rest.iter().map(|q| q.name.clone()).collect();
        let mut masks_s: HashMap<String, Mask> = HashMap::new();
        for (net, isl, what, sw) in stitch_todo(&g, &m, &sp, &it_s, &mut masks_s, &|_: &str| {}).0 {
            let mask = masks_s.entry(net.clone()).or_insert_with(|| plane_mask(&g, &sp, &it_s, &net)).clone();
            rest.push(stitch_net(&env, &net, label(&net), sw, isl, &mask, all_mask));
            rest_names.push(format!("{net} stitch {what}"));
        }
        // Build fields_s + fast_s ONCE for this pair_length rule, then patch locally per trial bump (< 1 ms)
        // instead of rebuilding the full-board SDF + FastGrid on every bump.
        let mut fields_s = if rest.is_empty() { None } else { Some(field::build(&g, &m, &sp, &it_s, &label, dmax)) };
        let mut fast_s = fields_s.as_ref().map(|fs| build_fast_grid(&env, fs, &sp));
        let before: Vec<u8> = if rest.is_empty() {
            Vec::new()
        } else {
            let fs = fields_s.as_ref().unwrap();
            let fgs = fast_s.as_ref().unwrap();
            walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, fs, Some(fgs), &rest, None, true).0
        };
        let base_epoch = wall_state.as_ref().map_or(0, |ws| ws.epoch);
        let mut accepted_bboxes: Vec<(i32, i32, i32, i32)> = Vec::new();
        let (wp, wn) = (cp.0.iter().map(|q| q.5).fold(0.0, f64::max), cn.0.iter().map(|q| q.5).fold(0.0, f64::max));
        // at most this many bumps are asked (each costs a field of the board and the searches of the nets round it)
        const ASK_MAX: usize = 30;
        let mut stood: (Vec<Seg>, Vec<Seg>) = (Vec::new(), Vec::new());
        let (mut asked, mut turned, mut unasked) = (0usize, 0usize, 0usize);
        let mut named: Vec<String> = Vec::new();
        let t_ask = std::time::Instant::now();
        let (lab_p, lab_n) = (label(&pl.p), label(&pl.n));
        let (np, nn, got) = {
            let mut accept = |l: usize, pp: &[(f64, f64)], pn: &[(f64, f64)]| -> bool {
                let as_segs = |pts: &[(f64, f64)], w: f64| -> Vec<Seg> { pts.windows(2).map(|q| (l, q[0].0, q[0].1, q[1].0, q[1].1, w)).collect() };
                let (bp_, bn_) = (as_segs(pp, wp), as_segs(pn, wn));
                let k = (1.0 / res).ceil() as i32;
                let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for c in pp.iter().chain(pn) {
                    let (cx, cy) = (((c.0 - g.x0) / res).round() as i32, ((c.1 - g.y0) / res).round() as i32);
                    (x0, y0, x1, y1) = (x0.min(cx - k), y0.min(cy - k), x1.max(cx + k), y1.max(cy + k));
                }
                let near_i: Vec<usize> = (0..rest.len()).filter(|&i| {
                    let q = &rest[i];
                    before[i] != 1 && q.win.0 <= x1 && q.win.2 >= x0 && q.win.1 <= y1 && q.win.3 >= y0
                }).collect();
                let near: Vec<NetR> = near_i.iter().map(|&i| route::fresh(&rest[i])).collect();
                let ri_opt = sp.route_layers.iter().position(|&x| x == l);
                if near.is_empty() {
                    // Still keep incremental fields_s + fast_s synchronized with accepted bumps!
                    if let (Some(fs), Some(fgs), Some(ri)) = (fields_s.as_mut(), fast_s.as_mut(), ri_opt) {
                        let mut add_s: Vec<([f64; 2], [f64; 2], f64, u16)> = Vec::with_capacity(bp_.len() + bn_.len());
                        for s_ in &bp_ { add_s.push(([s_.1, s_.2], [s_.3, s_.4], s_.5 / 2.0, lab_p)); }
                        for s_ in &bn_ { add_s.push(([s_.1, s_.2], [s_.3, s_.4], s_.5 / 2.0, lab_n)); }
                        let fp = fs.patch_add_segs(&g, ri, &add_s, dmax);
                        let _ = fgs.patch_bbox(&g, fs, nl, fp.bbox);
                        if fp.bbox.0 <= fp.bbox.2 {
                            accepted_bboxes.push(fp.bbox);
                        }
                    }
                    stood.0.extend(bp_);
                    stood.1.extend(bn_);
                    return true;
                }
                if asked >= ASK_MAX {
                    unasked += 1;
                    return false;
                }
                asked += 1;
                let shut: Vec<String> = if let (Some(ws), Some(fs), Some(fgs), Some(ri)) =
                    (wall_state.as_mut(), fields_s.as_mut(), fast_s.as_mut(), ri_opt)
                {
                    let mut add_s: Vec<([f64; 2], [f64; 2], f64, u16)> = Vec::with_capacity(bp_.len() + bn_.len());
                    for s_ in &bp_ { add_s.push(([s_.1, s_.2], [s_.3, s_.4], s_.5 / 2.0, lab_p)); }
                    for s_ in &bn_ { add_s.push(([s_.1, s_.2], [s_.3, s_.4], s_.5 / 2.0, lab_n)); }
                    let fp = fs.patch_add_segs(&g, ri, &add_s, dmax);
                    let fgp = fgs.patch_bbox(&g, fs, nl, fp.bbox);
                    let mut all_bb = accepted_bboxes.clone();
                    if fp.bbox.0 <= fp.bbox.2 {
                        all_bb.push(fp.bbox);
                    }
                    let v = walled_in(ws, &env, &sp, &pr, &fields, fs, Some(fgs), &near, Some((base_epoch, &all_bb)), false).0;
                    let shut_: Vec<String> = near_i.iter().zip(&v).filter(|&(_, &a_)| a_ == 1).map(|(&i, _)| rest_names[i].clone()).collect();
                    if !shut_.is_empty() {
                        fgs.undo_patch(fgp);
                        fs.undo_patch(fp);
                    } else if fp.bbox.0 <= fp.bbox.2 {
                        accepted_bboxes.push(fp.bbox);
                    }
                    shut_
                } else {
                    let mut trial = standing.clone();
                    let tp = &mut trial.get_mut(&pl.p).unwrap().0;
                    tp.extend(stood.0.iter().copied());
                    tp.extend(bp_.iter().copied());
                    let tn = &mut trial.get_mut(&pl.n).unwrap().0;
                    tn.extend(stood.1.iter().copied());
                    tn.extend(bn_.iter().copied());
                    let fs_t = field::build(&g, &m, &sp, &pair_items(&trial), &label, dmax);
                    let v = walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, &fs_t, None, &near, None, false).0;
                    near_i.iter().zip(&v).filter(|&(_, &a_)| a_ == 1).map(|(&i, _)| rest_names[i].clone()).collect()
                };
                if !shut.is_empty() {
                    turned += 1;
                    for s_ in shut {
                        if !named.contains(&s_) {
                            named.push(s_);
                        }
                    }
                    return false;
                }
                stood.0.extend(bp_);
                stood.1.extend(bn_);
                true
            };
            lengthen_pair(&env, &m, &sp, &label, dmax, &it_s, &pl.p, &pl.n, &cp.0, &cn.0, &vr(&cp), &vr(&cn), want, 2.0, &[], &mut accept)
        };
        let asks = if asked == 0 { String::new() } else {
            format!("; {} bumps asked of the walled-in check in {:.1} s, {} turned down{}{}", asked, t_ask.elapsed().as_secs_f64(), turned,
                    if named.is_empty() { String::new() } else { format!(" (they wall in {:?})", named) },
                    if unasked == 0 { String::new() } else { format!(", {} more not asked and not placed (at most {} are asked)", unasked, ASK_MAX) })
        };
        if got <= 0.0 {
            log(&format!("pair length {} (before phase 1): no room for a pair bump where its members run side by side ({:.3} mm asked){}", pl.name, want, asks));
            continue;
        }
        // and all of phase 1's nets once against the bumps as placed (a bump was asked of the nets round it only)
        let mut trial = standing.clone();
        trial.get_mut(&pl.p).unwrap().0 = np.clone();
        trial.get_mut(&pl.n).unwrap().0 = nn.clone();
        let shut: Vec<String> = if rest.is_empty() {
            Vec::new()
        } else if let (Some(ws), Some(fs), Some(fgs)) = (wall_state.as_mut(), fields_s.as_mut(), fast_s.as_mut()) {
            // Recompute exact local bboxes around every bumped stretch so `fs` matches `field::build(&it_trial)`
            // bit-for-bit (removing the straight base stretches replaced by `np`/`nn`), then validate via WallState!
            let it_trial = pair_items(&trial);
            let mut per_ri: HashMap<usize, (usize, usize, usize, usize)> = HashMap::new();
            for s_ in stood.0.iter().chain(&stood.1) {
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
            let mut after_bb: Vec<(i32, i32, i32, i32)> = accepted_bboxes.clone();
            for (ri, bb) in per_ri {
                fs.patch_layer_bbox(&g, &m, &sp, &it_trial, &label, dmax, ri, bb);
                let ibb = (bb.0 as i32, bb.1 as i32, bb.2 as i32, bb.3 as i32);
                let _ = fgs.patch_bbox(&g, fs, nl, ibb);
                after_bb.push(ibb);
            }
            let after = walled_in(ws, &env, &sp, &pr, &fields, fs, Some(fgs), &rest, Some((base_epoch, &after_bb)), true).0;
            rest_names.iter().zip(before.iter().zip(&after)).filter(|&(_, (&b, &a_))| a_ == 1 && b != 1).map(|(q, _)| q.clone()).collect()
        } else {
            let fs_t = field::build(&g, &m, &sp, &pair_items(&trial), &label, dmax);
            let after = walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, &fs_t, None, &rest, None, true).0;
            rest_names.iter().zip(before.iter().zip(&after)).filter(|&(_, (&b, &a_))| a_ == 1 && b != 1).map(|(q, _)| q.clone()).collect()
        };
        if shut.is_empty() {
            pair_copper.get_mut(&pl.p).unwrap().0 = np;
            pair_copper.get_mut(&pl.n).unwrap().0 = nn;
            log(&format!("pair length {} (before phase 1): {:.3} mm of pair bumps, of {:.3} mm asked ({} {u} over the longest of {:?}, {:.3} {u}){}",
                         pl.name, got, want, pl.by, pl.over, reff, asks));
        } else {
            log(&format!("pair length {} (before phase 1): {:.3} mm of pair bumps taken back - they wall in {:?}; tried again at the end of the run{}",
                         pl.name, got, shut, asks));
        }
    }
    // how far each pair member runs apart from its mate - the rule tools/lencheck.py judges the routed board by
    // (`coupling`): the member's copper with no copper of the mate on the same layer within the layer's width + gap +
    // BESIDE_TOL, centre to centre. The fixed copper of both counts (escapes); the breakouts at the ends are apart, and
    // so is a skew bump higher than the tolerance. The limit is the pair's max_uncoupled (routes.yaml class), without
    // one 5 mm or 10 % of the pair's longer member. (This asked whether a segment's middle lies on a cell of the
    // plan's line - the router's own straightening moves a member off those cells: ten members that ran beside their
    // mates all the way were listed on board G n27b11o, and the gate would have stopped on them.)
    {
        let fixed = |net: &str| -> Vec<Seg> { m.tracks.iter().filter(|t| t.0 == net).map(|t| (t.1, t.2, t.3, t.4, t.5, t.6)).collect() };
        let mut off: Vec<String> = Vec::new();
        // (a pair planned in legs is judged once, on its members' whole copper)
        for (p, _) in pairs_ok.iter().filter(|(p, _)| p.leg.0 == 0) {
            let (Some((sgp, _)), Some((sgn, _))) = (pair_copper.get(&p.spec.p), pair_copper.get(&p.spec.n)) else { continue };
            let pitch_max = p.spec.w.iter().zip(&p.spec.gap).filter(|(w, _)| **w > 0.0).map(|(w, gp)| w + gp).fold(0.0, f64::max);
            let lim = |l: usize| -> f64 {
                sp.route_layers.iter().position(|&x| x == l).filter(|&ri| p.spec.w[ri] > 0.0).map(|ri| p.spec.w[ri] + p.spec.gap[ri]).unwrap_or(pitch_max) + BESIDE_TOL
            };
            let (mut cp, mut cn) = (fixed(&p.spec.p), fixed(&p.spec.n));
            cp.extend(sgp.iter().copied());
            cn.extend(sgn.iter().copied());
            let ((tp, ap), (tn, an)) = (apart_len(&cp, &cn, &lim), apart_len(&cn, &cp, &lim));
            coupled.insert(p.spec.p.clone(), tp - ap);
            let max_off = p.spec.max_uncoupled.unwrap_or(5.0_f64.max(0.10 * tp.max(tn)));
            for (net, tot, apart) in [(&p.spec.p, tp, ap), (&p.spec.n, tn, an)] {
                if apart > max_off {
                    off.push(format!("{net} {apart:.1} of {tot:.1} mm (limit {max_off:.1})"));
                }
            }
        }
        log(&format!("phase 0b: {} pair members apart from their mate for more than their limit (max_uncoupled, or 5 mm / 10 % of the pair; beside = the mate within width + gap + {BESIDE_TOL} mm on the same layer; escapes and skew bumps count) {:?}",
                     off.len(), off));
        // a pair changes layer as a pair: every via a member was routed with has a via of its mate (routed or fixed)
        // within one and a half via pitches - the planned spots are one pitch apart, each member takes its via as
        // near to its own as a via is legal (NetR.via_plan). Listed: a pair that changed layer with one member alone
        // or with its vias apart - its spots were taken, or it lost its plan (routed again without it); a pair whose
        // sides swap is not asked
        let mut vfar: Vec<String> = Vec::new();
        for (p, _) in pairs_ok.iter().filter(|(p, _)| !p.crossed && p.leg.0 == 0) {
            let (Some((_, vp)), Some((_, vn))) = (pair_copper.get(&p.spec.p), pair_copper.get(&p.spec.n)) else { continue };
            let all = |net: &str, own: &[(f64, f64)]| -> Vec<(f64, f64)> { own.iter().copied().chain(m.vias.iter().filter(|v| v.0 == net).map(|v| (v.1, v.2))).collect() };
            let (ap, an) = (all(&p.spec.p, vp), all(&p.spec.n, vn));
            let far = |own: &[(f64, f64)], mate: &[(f64, f64)]| own.iter().map(|v| mate.iter().map(|q| (v.0 - q.0).hypot(v.1 - q.1)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max);
            let d = far(vp, &an).max(far(vn, &ap));
            if d > 1.5 * p.spec.via_pitch + 0.05 {
                vfar.push(if d.is_finite() { format!("{}/{} {:.2} mm", p.spec.p, p.spec.n, d) } else { format!("{}/{} one member alone", p.spec.p, p.spec.n) });
            }
        }
        log(&format!("phase 0b: {} pairs change layer with a via farther than 1.5 x the via pitch from the mate's {:?}", vfar.len(), vfar));
        if !off.is_empty() && stop_no_way() {
            log(&format!("PCBR_OFF_PLAN {} pair members run apart from their mate for more than their limit {:?}: stopped, no solution written (PCBR_STOP_NO_WAY=1 / PCBR_STOP_AFTER=gate). tools/lencheck.py fails the routed board on the same rule, and the pairs are fixed copper from here on. Such a member lost its plan (\"pair plans end on another plan's cells\"), or it carries more skew bumps than the limit has room for (the \"skew:\" lines: its fixed copper is that much shorter than its mate's)",
                         off.len(), off));
            std::process::exit(3);
        }
    }
    pair_copper.retain(|k, _| !walled_names.contains(k));
    if std::env::var("PCBR_STOP_AFTER").as_deref() == Ok("0b") {
        // This stop's solution is a product: a flow that routes its supply links as early nets takes them from here
        // and places them as fixed copper. So the early nets are finished as the end of a full run finishes them: a
        // stretch the search drew at its neck gets the widest width that fits where it lies (widen_segs), and a slot
        // between two tracks of one net under the fab's same-net spacing is filled (same_net_fill) - against the
        // fixed copper and the pairs as they stand here. Before, such links kept the neck along their whole neck zone
        // and their slots (a U-turn 0.2 mm across in a 2 A link), and no later step made either good
        let pair_names: std::collections::HashSet<&str> = sp.pairs.iter().flat_map(|q| [q.p.as_str(), q.n.as_str()]).collect();
        let early_w: Vec<(String, f64, f64)> = pair_copper.keys().filter(|k| !pair_names.contains(k.as_str()))
            .filter_map(|k| sp.nets.iter().find(|n| &n.name == k).map(|ns| (k.clone(), ns.width, wn_of(ns)))).filter(|x| x.1 - x.2 >= 0.1 - 1e-9).collect();
        if std::env::var("PCBR_NO_WIDEN").is_err() && !early_w.is_empty() {
            let fields_w = field::build(&g, &m, &sp, &pair_items(&pair_copper), &label, dmax);
            let mut rep = widen_segs(&env, &sp, &fields_w, &label, &early_w, &mut pair_copper);
            let (d, wd_, lf): (f64, f64, f64) = rep.iter().fold((0.0, 0.0, 0.0), |a, r| (a.0 + r.1, a.1 + r.2, a.2 + r.3));
            rep.sort_by(|a, b| b.3.total_cmp(&a.3));
            log(&format!("widened: {:.1} mm were drawn at a neck in {} nets, {:.1} mm of it widened to what fits, {:.1} mm stay at the neck; most left: {:?}",
                         d, rep.len(), wd_, lf, rep.iter().take(8).map(|r| format!("{} {:.1} of {:.1} mm", r.0, r.3, r.1)).collect::<Vec<_>>()));
        }
        let mut per: std::collections::BTreeMap<String, Acc> = pair_copper.iter().map(|(name, (sg, vs))| (name.clone(),
            Acc { segs: sg.clone(), vias: vs.clone(), tvias: Vec::new(), routed: true, islands: 0, conf: Vec::new() })).collect();
        let same_net = same_net_fill(&env, &m, &sp, &label, dmax, &mut per, &log);
        let out: Vec<_> = per.iter().map(|(name, e)| json!({"name": name, "routed": true,
            "segments": e.segs.iter().map(|s| json!([s.0, s.1, s.2, s.3, s.4, s.5])).collect::<Vec<_>>(),
            "vias": e.vias.iter().map(|v| json!([v.0, v.1])).collect::<Vec<_>>(), "conf": []})).collect();
        std::fs::write(&a[3], serde_json::to_vec(&json!({"nets": out, "same_net": same_net, "via": {"d": sp.via_d, "drill": sp.via_drill}})).unwrap()).unwrap();
        return;
    }
    // phase 1: everything else on the fixed copper + the pairs (their stubs and tracks as the members' copper); the
    // members' breakouts that were not reserved are routed here with the rest
    let mut items2 = pair_items(&pair_copper);
    // phase 0c: escape fan-outs. The listed BGA pads' escapes end side by side (0.25 mm pitch): a via at every end
    // needs a staggered pattern, which the main negotiation (through-traffic on the inner layers competing for the
    // same spots) does not find. Each escape end gets a via of its own first, the fan-outs negotiated among
    // themselves on the fixed copper + pairs; the through-traffic then goes round them.
    let mut fan_nets: Vec<NetR> = Vec::new();
    if !sp.fanout.is_empty() {
        let fields_f = field::build(&g, &m, &sp, &items2, &label, dmax);
        let zero_h = std::sync::Arc::new(vec![0u16; g.n()]);
        // no fan-out via within `keep` mm of any escape end (a via next to the ends walls in the neighbours' exits)
        let keep = std::env::var("PCBR_FAN_KEEP").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(sp.fanout_keep);
        let mut goal_bits = vec![u64::MAX; g.n().div_ceil(64)];
        for fo in &sp.fanout {
            let Some(ns) = sp.nets.iter().find(|n| n.name == fo.net) else { continue };
            let Some((rf, pn)) = fo.pad.split_once('.') else { continue };
            let Some(pad) = m.pads.iter().find(|p| p.refdes == rf && p.num == pn) else { continue };
            let pc = (((pad.pos[1] - g.y0) / res).round() as usize * g.w + ((pad.pos[0] - g.x0) / res).round() as usize) as u32;
            let isl = field::islands(&g, &items2, &fo.net, &sp.route_layers);
            let Some(is) = isl.into_iter().find(|is| is.iter().any(|&(_, c)| c == pc)) else { continue };
            // an island on more than one layer has its way out already
            let lays: std::collections::HashSet<u8> = is.iter().map(|&(l, _)| l).collect();
            if lays.len() > 1 {
                continue;
            }
            // the escape's end: the island's cells within 0.3 mm of its point farthest from the pad
            let xy = |c: u32| ((c as usize % g.w) as f64, (c as usize / g.w) as f64);
            let (px, py) = xy(pc);
            let far = is.iter().map(|&(_, c)| { let (x, y) = xy(c); (x - px).hypot(y - py) }).fold(0.0, f64::max);
            if far * res < 0.6 {
                continue; // no escape to speak of (a bare pad)
            }
            let (ex, ey) = is.iter().map(|&(_, c)| xy(c)).max_by(|a, b| (a.0 - px).hypot(a.1 - py).partial_cmp(&(b.0 - px).hypot(b.1 - py)).unwrap()).unwrap();
            let end: Vec<(u8, u32)> = is.iter().copied().filter(|&(_, c)| { let (x, y) = xy(c); (x - ex).hypot(y - ey) * res <= 0.3 }).collect();
            if keep > 0.0 {
                let k = (keep / res).ceil() as i32;
                let (cx, cy) = (ex as i32, ey as i32);
                for dy in -k..=k {
                    for dx in -k..=k {
                        let (x, y) = (cx + dx, cy + dy);
                        if x >= 0 && y >= 0 && (x as usize) < g.w && (y as usize) < g.h && ((dx * dx + dy * dy) as f64) <= (k * k) as f64 {
                            let c = y as usize * g.w + x as usize;
                            goal_bits[c >> 6] &= !(1u64 << (c & 63));
                        }
                    }
                }
            }
            // an escape is one via per ball (a via group is for the net's routed layer changes)
            let n_ = make_net(&env, &fo.net, label(&fo.net), ns.width, wn_of(ns), lmask_of(&ns.layers), vec![end], 0.0, 1.0,
                              Some((env.via_hw, env.vh_units)), (1.5 / res) as i32);
            fan_nets.push(n_);
        }
        let goal = std::sync::Arc::new(goal_bits);
        for n_ in fan_nets.iter_mut() {
            n_.via_goal = Some(goal.clone());
            n_.goal_h = Some(zero_h.clone());
        }
        // a small problem (short searches): many cheap rounds with a slowly rising price let the escapes spread
        let mut prf = pr.clone();
        let envf = |k: &str, d: f64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        prf.max_iters = envf("PCBR_FAN_ITERS", 300.0) as usize;
        prf.pres_mult = envf("PCBR_FAN_PMULT", 1.1);
        prf.hist = envf("PCBR_FAN_HIST", 0.3);
        prf.stall_iters = 0; // cheap rounds with a slowly rising price: all of them (seconds; run 28: 30 of 30)
        // a few restarts with another order (seed) while some stay conflicting: the small problem is cheap
        let mut out = run_phase(&env, &fields_f, &mut fan_nets, &sp, &prf, 0, t0, &log);
        for seed in 2..=5u64 {
            if out.unrouted == 0 {
                break;
            }
            let mut try_nets: Vec<NetR> = fan_nets.iter().map(|n| { let mut c = route::fresh(n); c.route = None; c }).collect();
            let mut prs = prf.clone();
            prs.seed = seed;
            let o2 = run_phase(&env, &fields_f, &mut try_nets, &sp, &prs, 0, t0, &log);
            log(&format!("phase 0c restart (seed {seed}): {} open (was {})", o2.unrouted, out.unrouted));
            if o2.unrouted < out.unrouted {
                fan_nets = try_nets;
                out = o2;
            }
        }
        // a fan-out that failed must not be walled in by its neighbours' vias: those within 0.8 mm of its escape end
        // are not committed (phase 1 routes them all)
        let near_c = (0.8 / res) as i32;
        let failed_ends: Vec<(i32, i32)> = fan_nets.iter().filter(|n| n.route.is_none())
            .flat_map(|n| n.islands[0].iter().map(|&(_, c)| ((c as usize % g.w) as i32, (c as usize / g.w) as i32)).collect::<Vec<_>>()).collect();
        let mut dropped = 0;
        for n_ in fan_nets.iter_mut() {
            let Some(r) = &n_.route else { continue };
            if r.paths.iter().flatten().any(|nd| failed_ends.iter().any(|&(x, y)| (nd.x - x).abs() <= near_c && (nd.y - y).abs() <= near_c)) {
                n_.route = None;
                dropped += 1;
            }
        }
        if dropped > 0 {
            log(&format!("phase 0c: {dropped} fan-outs next to a failed one not committed"));
        }
        let mut nf = 0;
        for n_ in &fan_nets {
            if let (Some(r), 0) = (&n_.route, n_.conflicts) {
                route_items(&env, &mut items2, n_, r);
                nf += 1;
            }
        }
        log(&format!("phase 0c: {} of {} escape fan-outs ({} of {} listed pads had an escape without a via)", nf, fan_nets.len(),
                     fan_nets.len(), sp.fanout.len()));
        if std::env::var("PCBR_STOP_AFTER").as_deref() == Ok("0c") {
            let mut out = Vec::new();
            for n in &fan_nets {
                let (mut sg, mut vs) = (Vec::new(), Vec::new());
                if let Some(r) = &n.route {
                    route_segs(&env, n, r, &mut sg, &mut vs, &mut Vec::new());
                }
                let conf: Vec<_> = n.conf_cells.iter().map(|&(l, x, y)| { let (a, b) = g.mm(x, y); json!([sp.route_layers[l as usize], a, b]) }).collect();
                out.push(json!({"name": n.name, "routed": n.route.is_some(), "segments": sg.iter().map(|s| json!([s.0, s.1, s.2, s.3, s.4, s.5])).collect::<Vec<_>>(),
                                "vias": vs.iter().map(|v| json!([v.0, v.1])).collect::<Vec<_>>(), "conf": conf}));
            }
            std::fs::write(&a[3], serde_json::to_vec(&json!({"nets": out, "via": {"d": sp.via_d, "drill": sp.via_drill}})).unwrap()).unwrap();
            return;
        }
        let _ = out;
    }
    let fields1 = field::build(&g, &m, &sp, &items2, &label, dmax);
    if !walled0.is_empty() {
        // the members are pulled onto their plans, not bound to them: said here when one of the nets is walled in after all
        let (v, _) = walled_in(wall_state.as_mut().unwrap(), &env, &sp, &pr, &fields, &fields1, None, &walled0, None, true);
        let still: Vec<&str> = walled0.iter().zip(&v).filter(|&(_, &q)| q == 1).map(|(n, _)| n.name.as_str()).collect();
        log(&format!("phase 1: of the {} nets that were walled in, {} have no path past the routed pairs and early nets {:?}", walled0.len(), still.len(), still));
        // PCBR_STOP_NO_WAY=1: the pairs and early nets are fixed from here on, so these nets stay open whatever phase 1
        // does (board G n27b9k: R1_1V0 at neck 1.0 beside R1_1V8 and an LVDS pair, known at 420 s)
        if !still.is_empty() && stop_no_way() {
            log(&format!("PCBR_NO_WAY {} nets have no path past the routed pairs and early nets {:?}: stopped, no solution written (PCBR_STOP_NO_WAY=1)", still.len(), still));
            std::process::exit(3);
        }
    }
    // Release WallState's cached empty State & witnesses before phase 1 negotiation so peak memory stays low.
    drop(wall_state);
    // PCBR_STOP_AFTER=gate: the check of a model + spec before a long run - phases 0 to 0c ran and no net is known to
    // stay open whatever phase 1 does (one that is ends the run above, exit code 3). Minutes instead of the run
    if std::env::var("PCBR_STOP_AFTER").as_deref() == Ok("gate") {
        log("PCBR_GATE_OK no net without a path on the fixed copper or past the routed pairs and early nets (PCBR_STOP_AFTER=gate: stopped before phase 1, no solution written)");
        return;
    }
    if let Some(view) = &mut live { view.stage("negotiation"); }
    let mut nets: Vec<NetR> = {
        use rayon::prelude::*;
        sp.nets.par_iter().map(|ns| {
            let isl = field::islands(&g, &items2, &ns.name, &sp.route_layers);
            let mut n_ = make_net(&env, &ns.name, label(&ns.name), ns.width, wn_of(ns), lmask_of(&ns.layers), isl, ns.priority,
                                  ns.length_cost, None, env.margin);
            if sp.ref_nets.contains(&ns.name) {
                n_.noref = noref.clone();
            }
            n_
        }).collect()
    };
    let nfat0 = nets.len();
    // plane stitches: every island of a plane net's fixed copper (pads, fixed stubs and vias, the build's stitching
    // vias) that has no hole inside the net's own plane fill (non-routing layers) gets a track to a via there,
    // negotiated with everything else; plus explicitly listed pads (spec `stitches`)
    let mut stitch_pads: Vec<String> = Vec::new();
    let mut stitch_fail: Vec<String> = Vec::new();
    let mut masks: HashMap<String, Mask> = HashMap::new();
    let (todo, fails0) = stitch_todo(&g, &m, &sp, &items2, &mut masks, &log);
    stitch_fail.extend(fails0);
    for (net, isl, what, sw) in todo {
        let mask = masks.entry(net.clone()).or_insert_with(|| plane_mask(&g, &sp, &items2, &net)).clone();
        nets.push(stitch_net(&env, &net, label(&net), sw, isl, &mask, all_mask));
        stitch_pads.push(what);
    }
    let done = nets[..nfat0].iter().filter(|n| n.islands.len() < 2).count();
    let dead: Vec<String> = nets.iter().filter(|n| n.islands.iter().any(|i| i.is_empty())).map(|n| n.name.clone()).collect();
    log(&format!("phase 1: {} nets + {} plane stitches: {} already joined, {} with an island off the routing layers {:?}", nfat0,
                 nets.len() - nfat0, done, dead.len(), dead));
    // phase 1 as `candidates` negotiations side by side - other orders (seeds) and prices - on the cores one negotiation
    // leaves idle (its rounds mostly go one corridor after another: 1.1 of 12 cores on board-a); the best is kept
    // (only for a real negotiation: a stitch-only pass or a re-route of a few nets runs once)
    let to_route = nets.iter().filter(|n| n.islands.iter().filter(|i| !i.is_empty()).count() >= 2 || n.via_goal.is_some()).count();
    // (a repair: candidates whatever its count - repair.rs)
    let cands = if pr.candidates > 0 {
        pr.candidates
    } else if to_route < 60 && !repair.as_ref().is_some_and(|r| !r.probe) {
        1
    } else {
        (rayon::current_num_threads() / 3).clamp(1, 4)
    };
    let out1 = if cands <= 1 {
        run_phase(&env, &fields1, &mut nets, &sp, &pr, pr.gr_iters, t0, &log)
    } else {
        let logs: &(dyn Fn(&str) + Sync) = &log;
        let race = std::sync::Arc::new(model::Race { done: Default::default(), conf: std::sync::Mutex::new(vec![Vec::new(); cands]) });
        let variants: Vec<model::Params> = (0..cands).map(|c| {
            let mut q = pr.clone();
            q.seed = pr.seed + 1000 * c as u64;
            q.race = Some(race.clone());
            q.race_id = c;
            match c % 4 {
                2 => q.pres_mult *= 1.15,
                3 => q.hist *= 0.6,
                _ => {}
            }
            q
        }).collect();
        log(&format!("phase 1: {cands} candidates side by side (seeds {:?})", variants.iter().map(|q| q.seed).collect::<Vec<_>>()));
        // Run each candidate's outer coordinator on its own OS thread rather than on the Rayon worker pool:
        // queue_round/dag_stage wait on channels inside rayon::scope, so running candidates inside Rayon can
        // occupy every worker thread when candidates >= threads and starve their own spawned searches.
        let runs: Vec<(Vec<NetR>, route::Outcome, (usize, usize, f64))> = std::thread::scope(|s| {
            let handles: Vec<_> = variants.iter().enumerate().map(|(c, q)| {
                let nets_ref = &nets;
                let env_ref = &env;
                let fields_ref = &fields1;
                let sp_ref = &sp;
                let race_ref = &race;
                s.spawn(move || {
                    let mut ns: Vec<NetR> = nets_ref.iter().map(route::fresh).collect();
                    let lg = |s_: &str| logs(&format!("[candidate {}] {s_}", c + 1));
                    let o = run_phase(env_ref, fields_ref, &mut ns, sp_ref, q, pr.gr_iters, t0, &lg);
                    if o.unrouted == usize::MAX {
                        return (ns, o, (usize::MAX, usize::MAX, f64::INFINITY)); // stopped (another ended clean, or far behind)
                    }
                    let open_nets = ns[..nfat0].iter().filter(|n| n.route.is_none() && n.islands.iter().filter(|i| !i.is_empty()).count() >= 2).count();
                    let open_stitches = ns[nfat0..].iter().filter(|n| n.route.is_none()).count();
                    if open_nets == 0 && open_stitches == 0 {
                        race_ref.done.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    let mut cost = 0.0;
                    for n in &ns {
                        if let Some(r) = &n.route {
                            for p_ in &r.paths {
                                let (rs, vs) = route::runs(p_);
                                cost += rs.iter().map(|&(_, a, b, _)| ((a.0 - b.0) as f64).hypot((a.1 - b.1) as f64) * res).sum::<f64>();
                                cost += vs.len() as f64 * pr.via_cost;
                            }
                        }
                    }
                    (ns, o, (open_nets, open_stitches, cost))
                })
            }).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let best = (0..runs.len()).min_by(|&a, &b| {
            let (x, y) = (runs[a].2, runs[b].2);
            (x.0, x.1).cmp(&(y.0, y.1)).then(x.2.partial_cmp(&y.2).unwrap())
        }).unwrap();
        for (c, r) in runs.iter().enumerate() {
            if r.1.unrouted == usize::MAX {
                log(&format!("candidate {}: stopped after round {}", c + 1, r.1.iters));
            } else {
                log(&format!("candidate {}: {} nets open, {} plane stitches open, {:.1} mm + vias{}", c + 1, r.2 .0, r.2 .1, r.2 .2,
                             if c == best { "  <- kept" } else { "" }));
            }
        }
        let (bn, bo, _) = runs.into_iter().nth(best).unwrap();
        nets = bn;
        bo
    };
    log(&format!("phase 1 done: {} unrouted, peak memory {:.2} GB", out1.unrouted, peak_gb()));
    if let Some(rep) = repair.as_ref().filter(|r| r.probe) {
        // the probe of a repair (repair.rs): the problem nets' ways, routed with only the pairs' and the planes' copper in
        // place - written as a solution of those nets, nothing after phase 1
        let js = |segs: &[Seg], vias: &[(f64, f64)], tvias: &[(f64, f64, u8)]| (
            segs.iter().map(|s| json!([s.0, s.1, s.2, s.3, s.4, s.5])).collect::<Vec<_>>(),
            vias.iter().map(|v| json!([v.0, v.1])).collect::<Vec<_>>(),
            tvias.iter().map(|v| json!([v.0, v.1, v.2])).collect::<Vec<_>>());
        let mut out = Vec::new();
        for n in nets[..nfat0].iter().filter(|n| rep.problems.contains(&n.name)) {
            let (mut segs, mut vias, mut tvias) = (Vec::new(), Vec::new(), Vec::new());
            if let Some(r) = &n.route {
                route_segs(&env, n, r, &mut segs, &mut vias, &mut tvias);
            }
            let (s, v, t) = js(&segs, &vias, &tvias);
            out.push(json!({"name": n.name, "routed": n.route.is_some() && n.conflicts == 0, "segments": s, "vias": v, "tvias": t}));
        }
        for (net, (segs, vias)) in pair_copper.iter().filter(|(k, _)| rep.problems.contains(*k)) {
            let (s, v, t) = js(segs, vias, &[]);
            out.push(json!({"name": net, "routed": true, "segments": s, "vias": v, "tvias": t}));
        }
        std::fs::write(&a[3], serde_json::to_vec(&json!({"nets": out, "via": {"d": sp.via_d, "drill": sp.via_drill},
            "via_types": env.vts.iter().map(|t| json!({"d": t.d, "drill": t.drill, "top": t.top, "bottom": t.bottom})).collect::<Vec<_>>()})).unwrap())
            .expect("write the probe's ways");
        log(&format!("PCBR_REPAIR_PROBE_DONE {} problem nets, {} with a way", out.len(), out.iter().filter(|o| o["routed"] == true).count()));
        return;
    }
    if std::env::var("PCBR_STOP_AFTER").as_deref() == Ok("1") {
        // timing runs of the negotiation (with max_iters / legalize=false): no solution written
        log(&format!("PCBR_STOP_AFTER 1: {} nets routed", nets.iter().filter(|n| n.route.is_some()).count()));
        return;
    }
    let nets2: Vec<NetR> = Vec::new();
    if let Some(view) = &mut live {
        view.routes(&env, &nets, &pair_copper, out1.iters, out1.unrouted);
    }
    let out2 = route::Outcome { iters: 0, conflicts: 0, unrouted: 0 };
    let _ = &nets2;
    // the tracks drawn narrow get the widest width that fits where they lie (widen), against everything as routed
    // The early nets first (they are kept as segments: widen_segs) - supply links are routed early, and the nets of
    // phase 1 then keep clear of the widths they got
    let pair_names: std::collections::HashSet<&str> = sp.pairs.iter().flat_map(|q| [q.p.as_str(), q.n.as_str()]).collect();
    let early_w: Vec<(String, f64, f64)> = pair_copper.keys().filter(|k| !pair_names.contains(k.as_str()))
        .filter_map(|k| sp.nets.iter().find(|n| &n.name == k).map(|ns| (k.clone(), ns.width, wn_of(ns)))).filter(|x| x.1 - x.2 >= 0.1 - 1e-9).collect();
    let any1 = nets[..nfat0].iter().any(|n| n.route.is_some() && n.conflicts == 0 && n.w - n.wn >= 0.1 - 1e-9);
    if std::env::var("PCBR_NO_WIDEN").is_err() && (any1 || !early_w.is_empty()) {
        let mut it_w = items2.clone();
        for n in &nets {
            if let Some(r) = &n.route {
                if n.via_goal.is_none() || n.conflicts == 0 {
                    route_items(&env, &mut it_w, n, r);
                }
            }
        }
        let mut fields_w = field::build(&g, &m, &sp, &it_w, &label, dmax);
        let mut rep: Vec<(String, f64, f64, f64)> = Vec::new();
        if !early_w.is_empty() {
            let before: HashMap<String, Vec<Seg>> = early_w.iter().filter_map(|(k, _, _)| pair_copper.get(k).map(|c| (k.clone(), c.0.clone()))).collect();
            rep = widen_segs(&env, &sp, &fields_w, &label, &early_w, &mut pair_copper);
            if rep.iter().any(|r| r.2 > 0.0) {
                // their copper as it is drawn now, in the board's items and in the fields the others are widened against
                for it in [&mut items2, &mut it_w] {
                    for (name, old) in &before {
                        let new = &pair_copper[name].0;
                        if new == old {
                            continue;
                        }
                        let gone: std::collections::HashSet<(usize, u64, u64, u64, u64, u64)> = old.iter()
                            .map(|s| (s.0, s.1.to_bits(), s.2.to_bits(), s.3.to_bits(), s.4.to_bits(), (s.5 / 2.0).to_bits())).collect();
                        for l in 0..it.by_layer.len() {
                            it.by_layer[l].retain(|(sh, n)| !(n == name && matches!(sh, Shape::Seg { a, b, hw }
                                if gone.contains(&(l, a[0].to_bits(), a[1].to_bits(), b[0].to_bits(), b[1].to_bits(), hw.to_bits())))));
                        }
                        for s_ in new {
                            it.by_layer[s_.0].push((Shape::Seg { a: [s_.1, s_.2], b: [s_.3, s_.4], hw: s_.5 / 2.0 }, name.clone()));
                        }
                    }
                }
                fields_w = field::build(&g, &m, &sp, &it_w, &label, dmax);
            }
        }
        drop(it_w);
        if any1 {
            rep.extend(widen(&env, &fields_w, &mut nets[..nfat0]));
        }
        let (d, wd_, lf): (f64, f64, f64) = rep.iter().fold((0.0, 0.0, 0.0), |a, r| (a.0 + r.1, a.1 + r.2, a.2 + r.3));
        rep.sort_by(|a, b| b.3.total_cmp(&a.3));
        log(&format!("widened: {:.1} mm were drawn at a neck in {} nets, {:.1} mm of it widened to what fits, {:.1} mm stay at the neck; most left: {:?}",
                     d, rep.len(), wd_, lf, rep.iter().take(8).map(|r| format!("{} {:.1} of {:.1} mm", r.0, r.3, r.1)).collect::<Vec<_>>()));
    }
    // everything routed, as fixed copper (the skew bumps check their room against it)
    let mut items3 = items2;
    for n in &nets {
        if let Some(r) = &n.route {
            if n.via_goal.is_none() || n.conflicts == 0 {
                route_items(&env, &mut items3, n, r);
            }
        }
    }
    let mut nst = 0;
    for (n, pad) in nets[nfat0..].iter().zip(&stitch_pads) {
        if n.route.is_some() && n.conflicts == 0 {
            nst += 1;
        } else {
            stitch_fail.push(pad.clone());
        }
    }
    log(&format!("plane stitches: {} of {}{}", nst, nets.len() - nfat0,
                 if stitch_fail.is_empty() { String::new() } else { format!(", failed: {:?}", stitch_fail) }));
    // the refill, predicted (fill.rs): pieces of pours and planes that the routing cut off from their net are joined
    // again here - a plane island without a hole in its plane gets a stitch, a routed net whose pours fell apart a
    // track - in rounds (a reconnection cuts the pours again), instead of KiCad round trips after the flow
    // what still falls apart after the refill: (reconnection nets, what each joins)
    // nets phase 1 left open: their pieces are open because the net is, not because of the refill (board-c regression:
    // 3 rounds of 95 s spent on 26 such nets)
    let open1: std::collections::HashSet<String> = nets.iter()
        .filter(|n| n.route.is_none() && n.via_goal.is_none() && n.islands.iter().filter(|i| !i.is_empty()).count() >= 2)
        .map(|n| n.name.clone()).collect();
    // PCBR_REFILL_POURS=0: the rounds join plane pads only and leave pours in pieces as they are. A flow that shapes
    // its supply areas after the routing has no use for the router's tracks between their pieces, but a plane pad whose
    // stitch failed in phase 1 still needs its second try against the finished copper (board G n27b9l ran with
    // PCBR_REFILL_ROUNDS=0 for the areas' sake and kept C368.1 without its via)
    let rejoin_pours = std::env::var("PCBR_REFILL_POURS").map_or(true, |v| v != "0");
    let unjoined_from = |ap: &Apart| -> (Vec<NetR>, Vec<String>) {
        let mut what = ap.what();
        let mut rnets = Vec::new();
        if !rejoin_pours {
            what.drain(..ap.pours.len()); // the names: pours first, then the plane islands
        }
        for (zn, isl) in &ap.pours {
            if !rejoin_pours {
                break;
            }
            let ns = sp.nets.iter().find(|n| &n.name == zn).unwrap();
            rnets.push(make_net(&env, zn, label(zn), ns.width, wn_of(ns), lmask_of(&ns.layers), isl.clone(), 0.0, ns.length_cost, None, env.margin));
        }
        for (net, isl, _, sw) in &ap.todo {
            let mask = ap.masks[net].clone();
            rnets.push(stitch_net(&env, net, label(net), *sw, isl.clone(), &mask, all_mask));
        }
        (rnets, what)
    };
    let mut recon: Vec<NetR> = Vec::new();
    let rounds_r = std::env::var("PCBR_REFILL_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(3usize);
    let mut final_sim = fill::simulate(&g, &m, &items3, &label);
    let mut cur_ap = apart(&g, &m, &sp, &items3, &final_sim, &open1);
    let mut plane_bridges: Vec<(usize, u16, Vec<u32>, f64)> = Vec::new();
    let do_heal = rounds_r > 0 && std::env::var("PCBR_PLANE_HEAL").map_or(true, |v| v != "0");
    if do_heal {
        plane_heal(&env, &m, &sp, &label, dmax, &pr, t0, &fan_nets, nfat0, &open1, &mut pair_copper, &mut nets, &recon, &mut items3, &mut final_sim, &mut cur_ap, &mut plane_bridges, &log);
    }
    let mut last_n = usize::MAX;
    for round in 1..=rounds_r {
        let (mut rnets, what) = unjoined_from(&cur_ap);
        if rnets.is_empty() {
            log(&format!("refill predicted (round {round}): every {} joined", if rejoin_pours { "pour and plane piece" } else { "plane piece (pours are not joined by tracks: PCBR_REFILL_POURS=0)" }));
            break;
        }
        if rnets.len() >= last_n {
            log(&format!("refill predicted (round {round}): {} pieces to join again, no fewer than the round before: stop", rnets.len()));
            break;
        }
        last_n = rnets.len();
        log(&format!("refill predicted (round {round}): {} pieces to join again {:?}", rnets.len(), &what[..what.len().min(16)]));
        let fields_r = field::build_kept(&g, &m, &sp, &items3, &label, dmax, &plane_bridges);
        let mut pr_r = pr.clone();
        // a clean-up, not the main routing: a short negotiation (KiCad's refill and the flow's stitch-only passes
        // have the last word) - board-a p11: a full-effort round took 330 s
        pr_r.max_iters = pr.max_iters.min(15);
        pr_r.trials = 0;
        pr_r.rrr_s = pr.rrr_s.min(30.0);
        pr_r.rrr_short = true;
        run_phase(&env, &fields_r, &mut rnets, &sp, &pr_r, 0, t0, &log);
        for n in &rnets {
            if let (Some(r), 0) = (&n.route, n.conflicts) {
                route_items(&env, &mut items3, n, r);
            }
        }
        recon.extend(rnets);
        final_sim = fill::simulate(&g, &m, &items3, &label);
        cur_ap = apart(&g, &m, &sp, &items3, &final_sim, &open1);
    }
    // The last resort for a plane piece that found no via site of its own, in phase 1 and in the rounds above: a
    // track to copper of its own net beside it that has its via in the plane (a neighbour pad's stitch). Stitches are
    // negotiated like nets of their own, so two pads of one net side by side fight for one via site, and the loser
    // stayed off its plane with its own net's via beside it (board G n27t40: "GND BLOCKED by GND" 0.23 mm from
    // the pad, "3V3 BLOCKED by 3V3"). What is joined this way is named in the log and in the solution
    // (joined_by_neighbour): its way into the plane is the neighbour's via. PCBR_JOIN_NEIGHBOUR=0: off
    let mut joined_by: Vec<String> = Vec::new();
    if rounds_r > 0 && std::env::var("PCBR_JOIN_NEIGHBOUR").map_or(true, |v| v != "0") {
        let mut jnets: Vec<NetR> = Vec::new();
        let mut jwhat: Vec<String> = Vec::new();
        if !cur_ap.todo.is_empty() {
            let mut masks_j = cur_ap.masks.clone();
            let all = plane_islands(&g, &sp, &cur_ap.it, &mut masks_j, &|_: &str| {});
            let reach = (JOIN_REACH / res).ceil() as i32;
            for (net, isl, what, sw) in &cur_ap.todo {
                let (x0, y0, x1, y1) = bbox(&g, std::slice::from_ref(isl));
                let near: Vec<(u8, u32)> = all.iter().filter(|(n, _, joined)| *joined && n == net).flat_map(|(_, is, _)| is.iter().copied())
                    .filter(|&(_, c)| {
                        let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                        x >= x0 - reach && x <= x1 + reach && y >= y0 - reach && y <= y1 + reach
                    }).collect();
                if near.is_empty() {
                    continue;
                }
                jnets.push(make_net(&env, net, label(net), *sw, env.stitch_neck.min(*sw), all_mask, vec![isl.clone(), near], 0.0, 1.0,
                                    Some((env.via_hw, env.vh_units)), (1.0 / env.res) as i32));
                jwhat.push(what.clone());
            }
        }
        if !jnets.is_empty() {
            let fields_j = field::build_kept(&g, &m, &sp, &items3, &label, dmax, &plane_bridges);
            let mut pr_j = pr.clone();
            pr_j.max_iters = pr.max_iters.min(15);
            pr_j.trials = 0;
            pr_j.rrr_s = pr.rrr_s.min(30.0);
            pr_j.rrr_short = true;
            run_phase(&env, &fields_j, &mut jnets, &sp, &pr_j, 0, t0, &log);
            for (n, w) in jnets.iter().zip(&jwhat) {
                if let (Some(r), 0) = (&n.route, n.conflicts) {
                    route_items(&env, &mut items3, n, r);
                    joined_by.push(w.clone());
                }
            }
            log(&format!("refill predicted: {} of {} plane pieces without a via site of their own joined to their own net's copper beside them that has its via (within {JOIN_REACH} mm) {:?}",
                         joined_by.len(), jnets.len(), joined_by));
            recon.extend(jnets);
            final_sim = fill::simulate(&g, &m, &items3, &label);
            cur_ap = apart(&g, &m, &sp, &items3, &final_sim, &open1);
        }
    }
    let left = cur_ap;
    let left_what = left.what();
    if !left_what.is_empty() {
        log(&format!("refill predicted: {} pieces still not joined {:?}", left_what.len(), left_what));
        refill_why(&g, &m, &sp, &left, &log);
    }
    // solution: per net name, all its new copper
    let mut per: std::collections::BTreeMap<String, Acc> = Default::default();
    for n in &nets[..nfat0] {
        let e = per.entry(n.name.clone()).or_insert(Acc { segs: vec![], vias: vec![], tvias: vec![], routed: n.route.is_some() && n.conflicts == 0,
                                                            islands: n.islands.len(), conf: vec![] });
        if let Some(r) = &n.route {
            route_segs(&env, n, r, &mut e.segs, &mut e.vias, &mut e.tvias);
        }
        e.conf.extend(n.conf_cells.iter().copied());
    }
    for (net, (segs, vias)) in &pair_copper {
        let e = per.entry(net.clone()).or_insert(Acc { segs: vec![], vias: vec![], tvias: vec![], routed: true, islands: 2, conf: vec![] });
        e.segs.extend(segs.iter().copied());
        e.vias.extend(vias.iter().copied());
        if let Some(st) = stub_segs.get(net) {
            e.segs.extend(st.iter().copied());
        }
    }
    for n in &nets2 {
        let e = per.entry(n.name.clone()).or_insert(Acc { segs: vec![], vias: vec![], tvias: vec![], routed: true, islands: n.islands.len(), conf: vec![] });
        if let Some(r) = &n.route {
            route_segs(&env, n, r, &mut e.segs, &mut e.vias, &mut e.tvias);
            e.routed = n.conflicts == 0;
        } else {
            e.routed = false;
        }
    }
    // escape fan-outs: their vias (a net that did not use its via loses it in pcbr_apply --trim)
    for n in &fan_nets {
        if let (Some(r), 0) = (&n.route, n.conflicts) {
            let e = per.entry(n.name.clone()).or_insert(Acc { segs: vec![], vias: vec![], tvias: vec![], routed: false, islands: 1, conf: vec![] });
            route_segs(&env, n, r, &mut e.segs, &mut e.vias, &mut e.tvias);
        }
    }
    // plane stitches: each clean one adds its copper (a failed one is listed in stitch_fail, the net stays routed)
    for n in &nets[nfat0..] {
        let e = per.entry(n.name.clone()).or_insert(Acc { segs: vec![], vias: vec![], tvias: vec![], routed: true, islands: 1, conf: vec![] });
        if let (Some(r), 0) = (&n.route, n.conflicts) {
            route_segs(&env, n, r, &mut e.segs, &mut e.vias, &mut e.tvias);
        }
    }
    // reconnections after the predicted refill
    for n in &recon {
        let e = per.entry(n.name.clone()).or_insert(Acc { segs: vec![], vias: vec![], tvias: vec![], routed: true, islands: 1, conf: vec![] });
        if let (Some(r), 0) = (&n.route, n.conflicts) {
            route_segs(&env, n, r, &mut e.segs, &mut e.vias, &mut e.tvias);
        }
    }
    // every plane net stands in `per`; any plane piece still apart after the refill rounds counts as open so
    // PCBR_DONE names it among the unrouted and never reports 0 unrouted while a plane is cut off
    for pn in &sp.planes {
        per.entry(pn.clone()).or_insert(Acc { segs: vec![], vias: vec![], tvias: vec![], routed: true, islands: 1, conf: vec![] });
    }
    for (pn, _, _, _) in &left.todo {
        if let Some(e) = per.get_mut(pn) {
            e.routed = false;
        }
    }
    // pruning with the predicted fills (prune.rs): vias joining fewer than two layers, track ends touching nothing;
    // the fixed copper of plane nets too (pcbr_apply drops it)
    let (mut pv, mut ps) = (0usize, 0usize);
    let mut drop_tracks: Vec<serde_json::Value> = Vec::new();
    let mut drop_vias: Vec<serde_json::Value> = Vec::new();
    let ncu = m.layers.len();
    let mut to_prune: Vec<String> = per.iter().filter(|(_, e)| e.routed).map(|(k, _)| k.clone()).collect();
    for pn in &sp.planes {
        if !to_prune.contains(pn) {
            to_prune.push(pn.clone());
        }
    }
    for net in to_prune {
        let mut fills: Vec<Vec<&[u32]>> = vec![Vec::new(); ncu];
        for (zi, l, cells) in &final_sim {
            if m.zones[*zi].net == net {
                fills[*l].push(&cells[..]);
            }
        }
        let (nv, ns) = prune_net(&env, &m, &sp, &net, fills, &mut per, &mut drop_tracks, &mut drop_vias);
        pv += nv;
        ps += ns;
    }
    log(&format!("pruned: {pv} new vias joining fewer than two layers, {ps} new track ends; fixed copper dropped: {} tracks of plane nets, {} vias (plane nets', and unused ones of routed nets without a zone)",
                 drop_tracks.len(), drop_vias.len()));
    // length groups (a bus): the shorter nets of a group get bumps on their new copper up to the middle of the group's
    // tolerance below its longest, where there is room (all copper as it now is + the bumps placed before)
    let per_pre = per.clone();
    let (mut group_report, mut pairlen_report, mut post_fields) = lengths_with_fields(&env, &m, &sp, &label, dmax, &net_len, &mut per, &log);
    // a net of a group still too short for want of room: the ordinary nets beside its runs give way and are routed again
    let mut length_room_report = serde_json::Value::Null;
    if let Some((g2, p2, room)) = length_room(&env, &m, &sp, &label, dmax, &net_len, &per_pre, &mut per, &group_report, &pairlen_report, &mut drop_tracks, &mut drop_vias, &pr, t0, &plane_bridges, &log) {
        group_report = g2;
        pairlen_report = p2;
        length_room_report = room;
        post_fields = None;
    }
    let same_net = same_net_fill_with_fields(&env, &m, &sp, &label, dmax, &mut per, post_fields.as_ref(), &log);
    // the report: every channel's lengths as the gate will measure them
    let mut pair_report = Vec::new();
    let empty: (Vec<Seg>, Vec<(f64, f64)>) = (Vec::new(), Vec::new());
    for chain in &chans {
        let side = |ci: usize, want_p: bool| -> String {
            let (pi, sw) = chain[ci];
            if want_p != sw { sp.pairs[pi].p.clone() } else { sp.pairs[pi].n.clone() }
        };
        let chan_len = |want_p: bool| -> f64 {
            (0..chain.len()).map(|ci| {
                let nm = side(ci, want_p);
                let (sg, vs) = per.get(&nm).map_or((&empty.0, &empty.1), |e| (&e.segs, &e.vias));
                net_len(&nm, sg, vs)
            }).sum()
        };
        let (lp, ln) = (chan_len(true), chan_len(false));
        let max_skew = sp.pairs[chain[0].0].max_skew;
        let names_c: Vec<String> = chain.iter().map(|&(pi, _)| format!("{}/{}", sp.pairs[pi].p, sp.pairs[pi].n)).collect();
        log(&format!("channel {}: P {:.3} mm, N {:.3} mm, skew {:.3} mm (max {max_skew}){}", names_c.join(" + "), lp, ln, (lp - ln).abs(),
                     if (lp - ln).abs() > max_skew { "  OVER" } else { "" }));
        pair_report.push(json!({"channel": names_c, "len_p": lp, "len_n": ln, "skew": (lp - ln).abs(), "max_skew": max_skew,
                                "coupled": chain.iter().map(|&(pi, _)| coupled.get(&sp.pairs[pi].p).copied().unwrap_or(0.0)).sum::<f64>()}));
    }
    let mut sol_nets = Vec::new();
    let (mut total_len, mut total_vias) = (0.0, 0);
    let mut unrouted = Vec::new();
    for (name, e) in &per {
        total_len += e.segs.iter().map(seg_len).sum::<f64>();
        total_vias += e.vias.len();
        if !e.routed {
            unrouted.push(name.clone());
        }
        let conf: Vec<_> = e.conf.iter().map(|&(l, x, y)| { let (a, b) = g.mm(x, y); json!([sp.route_layers[l as usize], a, b]) }).collect();
        total_vias += e.tvias.len();
        sol_nets.push(json!({"name": name, "routed": e.routed,
                             "segments": e.segs.iter().map(|s| json!([s.0, s.1, s.2, s.3, s.4, s.5])).collect::<Vec<_>>(),
                             "vias": e.vias.iter().map(|v| json!([v.0, v.1])).collect::<Vec<_>>(),
                             "tvias": e.tvias.iter().map(|v| json!([v.0, v.1, v.2])).collect::<Vec<_>>(), "islands": e.islands, "conf": conf}));
    }
    // routes that start where their track does not fit, for want of a cell of their copper where it does (route.rs)
    let mut rim: Vec<String> = fan_nets.iter().chain(nets.iter()).chain(nets2.iter()).chain(recon.iter())
        .filter(|n| n.conflicts == 0 && n.route.as_ref().is_some_and(|r| r.rim_starts > 0)).map(|n| n.name.clone()).collect();
    rim.sort();
    rim.dedup();
    // nets with a via price factor: what they placed all the same, and those the run left open - each with its line
    let mut vm_report = serde_json::Value::Null;
    if !env.via_mult.is_empty() {
        let mut open: Vec<&String> = unrouted.iter().filter(|n| env.via_mult.contains_key(*n)).collect();
        open.sort();
        for n in &open {
            let f = env.via_mult[*n];
            log(&format!("WHY {n} open with via_cost_mult {}: {}", mult_s(f), if f.is_finite() {
                "a new via costs it that many times via_cost, yet it may place one - the factor prices its ways, it closes none"
            } else {
                "it places no new via and changes layer only at vias it already has (fixed copper), so a way that needs a layer change anywhere else does not exist for it; a number instead of inf lets it trade one"
            }));
        }
        let with: Vec<(&String, usize)> = per.iter().filter(|(n, _)| env.via_mult.contains_key(*n)).map(|(n, e)| (n, e.vias.len() + e.tvias.len())).collect();
        let nv: usize = with.iter().map(|w| w.1).sum();
        let nv_inf: usize = with.iter().filter(|w| !env.via_mult[w.0].is_finite()).map(|w| w.1).sum();
        let n_inf = env.via_mult.values().filter(|f| !f.is_finite()).count();
        log(&format!("PCBR_VIA_MULT {} nets have a via price factor ({} of them inf = no new via): {} new vias on them ({} on the inf nets), {} of them open {:?}",
                     env.via_mult.len(), n_inf, nv, nv_inf, open.len(), open));
        vm_report = json!({"nets": env.via_mult.len(), "inf": n_inf, "new_vias": nv, "new_vias_inf": nv_inf, "open": open});
    }
    let mut sol = json!({"nets": sol_nets, "iters": out1.iters + out2.iters, "stitch_fail": stitch_fail, "unrouted": unrouted.len(), "unrouted_nets": unrouted,
                     "rim_starts": rim,
                     "drop_tracks": drop_tracks, "drop_vias": drop_vias, "predicted_unjoined": left_what, "joined_by_neighbour": joined_by, "length_room": length_room_report, "groups": group_report, "pair_lengths": pairlen_report,
                     "same_net": same_net,
                     "length_mm": total_len, "vias": total_vias, "seconds": t0.elapsed().as_secs_f64(), "pairs": pair_report,
                     "time_limit_cuts": route::TIME_CUTS.load(std::sync::atomic::Ordering::Relaxed),
                     "rrr_cuts": route::RRR_CUTS.load(std::sync::atomic::Ordering::Relaxed),
                     "budget_ends": route::BUDGET_ENDS.load(std::sync::atomic::Ordering::Relaxed),
                     "via": {"d": sp.via_d, "drill": sp.via_drill},
                     "via_types": env.vts.iter().map(|t| json!({"d": t.d, "drill": t.drill, "top": t.top, "bottom": t.bottom})).collect::<Vec<_>>()});
    if !vm_report.is_null() {
        sol["via_cost_mult"] = vm_report;
    }
    // a repair: the whole board's solution (the kept nets' copper with this run's)
    let board = repair.as_ref().map(|rep| repair::merge(rep, &mut sol, &log));
    if a[3] == "-" {
        serde_json::to_writer(std::io::stdout().lock(), &sol).expect("write placement solution");
    } else {
        std::fs::write(&a[3], serde_json::to_vec(&sol).unwrap()).expect("write solution");
    }
    if let Some(view) = live { view.finish(&sol); }
    if let Some(wp) = why_json_path.as_deref() {
        let per_snap: std::collections::BTreeMap<String, (bool, usize, Vec<(usize, f64, f64, f64, f64, f64)>, Vec<(f64, f64)>, Vec<(u8, i32, i32)>)> =
            per.iter().map(|(k, e)| {
                let mut vs = e.vias.clone();
                vs.extend(e.tvias.iter().map(|t| (t.0, t.1)));
                (k.clone(), (e.routed, e.islands, e.segs.clone(), vs, e.conf.clone()))
            }).collect();
        let why_v = why_export::build(&g, &m, &sp, &per_snap, 2.0);
        std::fs::write(wp, serde_json::to_string_pretty(&why_v).unwrap()).unwrap_or_else(|e| panic!("write {wp}: {e}"));
        log(&format!(
            "PCBR_WHY_JSON unrouted={} hot_boxes={} blocking_components={} blocking_pins={} -> {wp}",
            why_v["unrouted_count"].as_u64().unwrap_or(0),
            why_v["hot_boxes"].as_array().map_or(0, Vec::len),
            why_v["blocking_components"].as_array().map_or(0, Vec::len),
            why_v["blocking_pins"].as_array().map_or(0, Vec::len),
        ));
    }
    if !rim.is_empty() {
        log(&format!("PCBR_RIM_STARTS {} nets have a track that starts where it does not fit (clearance or a keep-out for tracks: no cell of the copper it starts from fits it): {:?}",
                     rim.len(), &rim[..rim.len().min(20)]));
    }
    let ends = route::BUDGET_ENDS.load(std::sync::atomic::Ordering::Relaxed);
    if ends > 0 {
        log(&format!("PCBR_BUDGET_ENDS {ends} searches ended on the expansion budget (params max_expand), not on an empty queue: a 'no path' from those is not proven"));
    }
    let cuts = route::TIME_CUTS.load(std::sync::atomic::Ordering::Relaxed);
    if cuts > 0 {
        log(&format!("PCBR_TIME_LIMIT_CUT {cuts} negotiation(s) were ended by time_limit_s = {} s, not by the router: the result below is not what it could reach", pr.time_limit_s));
    }
    let rcuts = route::RRR_CUTS.load(std::sync::atomic::Ordering::Relaxed);
    if rcuts > 0 {
        log(&format!("PCBR_RRR_CUT {rcuts} rip-up/reroute step(s) were ended by rrr_s = {} s before every open net had its try (the RRR BUDGET lines name them): \
                      nets may be open for want of time, not of a way", pr.rrr_s));
    }
    if let Some((nn, open, len, nv)) = board {
        // further passes while nets stay open (repair.rs passes): the line names the result that was written
        let (nn, open, len, nv, k) = repair::passes(&a, open.len(), &log).unwrap_or((nn, open, len, nv, 0));
        let which = if k > 0 { format!("repair pass {k}'s result, the best of the passes") } else { "the repair".to_string() };
        log(&format!("PCBR_DONE {} of {} nets routed, {} unrouted {:?}, {:.1} mm, {} vias, peak memory {:.2} GB (the whole board after {which}; this run routed {} nets)",
                     nn - open.len(), nn, open.len(), open, len, nv, peak_gb(), per.len()));
        return;
    }
    log(&format!("PCBR_DONE {} of {} nets routed, {} unrouted {:?}, {:.1} mm, {} vias, peak memory {:.2} GB", per.len() - unrouted.len(), per.len(),
                 unrouted.len(), unrouted, total_len, total_vias, peak_gb()));
}


#[cfg(test)]
mod tests {
    use super::*;
    use pcbr::env::deep_cells;

    #[test]
    fn the_router_s_skew_bumps_leave_both_members_beside_each_other() {
        // 1 mm of skew on a 20 mm run (width 0.15, gap 0.15): with the router's cap the bumped member and its mate run
        // beside each other all the way by lencheck's rule; bumps of 0.3 mm (the cap until n27b11p) set both apart
        let lim = |_: usize| 0.3 + BESIDE_TOL;
        let (p, n): (Vec<Seg>, Vec<Seg>) = (vec![(1, 0.0, 0.0, 20.0, 0.0, 0.15)], vec![(1, 0.0, 0.3, 20.0, 0.3, 0.15)]);
        let len = |c: &[Seg]| c.iter().map(seg_len).sum::<f64>();
        let (low, got) = skew::bump(&p, &n, 1.0, SKEW_BUMP_H, &|_, _| true);
        assert!((got - 1.0).abs() < 1e-6 && (len(&low) - 21.0).abs() < 1e-6, "{got} {}", len(&low));
        assert!(low.iter().all(|s| s.2.min(s.4) >= -SKEW_BUMP_H - 1e-9 && s.2.max(s.4) <= 1e-9), "away from the mate, no higher than the cap: {low:?}");
        assert_eq!((apart_len(&low, &n, &lim).1, apart_len(&n, &low, &lim).1), (0.0, 0.0));
        let (high, got) = skew::bump(&p, &n, 1.0, 0.3, &|_, _| true);
        assert!((got - 1.0).abs() < 1e-6);
        assert!(apart_len(&high, &n, &lim).1 > 1.0 && apart_len(&n, &high, &lim).1 > 0.0, "{} {}", apart_len(&high, &n, &lim).1, apart_len(&n, &high, &lim).1);
    }

    #[test]
    fn a_row_of_skew_bumps_stands_at_the_run_s_end_and_leaves_the_rest_to_the_pair_s_length_bumps() {
        // 1 mm of skew on a 10 mm pair (width 0.11, gap 0.17): 13 low bumps take 5.5 mm of the run. Packed at an end
        // they leave 4.4 mm straight - room for the pair's length bumps (a slot of 1.1 mm); in the run's middle they
        // left 2.2 mm on each side and less after the ends' trim (board G n27b11p: the DDR clock got none)
        let (p, n): (Vec<Seg>, Vec<Seg>) = (vec![(1, 0.0, 0.0, 10.0, 0.0, 0.11)], vec![(1, 0.0, 0.28, 10.0, 0.28, 0.11)]);
        let (pb, got) = skew::bump(&p, &n, 1.0, SKEW_BUMP_H, &|_, _| true);
        assert!((got - 1.0).abs() < 1e-6, "{got}");
        let longest = pb.iter().filter(|s| s.2.abs() < 1e-9 && s.4.abs() < 1e-9).map(seg_len).fold(0.0, f64::max);
        assert!(longest > 4.3, "the straight rest of the run: {longest} mm of {pb:?}");
        let bumps_x: Vec<f64> = pb.iter().filter(|s| s.2 < -1e-9 || s.4 < -1e-9).flat_map(|s| [s.1, s.3]).collect();
        let (lo, hi) = (bumps_x.iter().copied().fold(f64::INFINITY, f64::min), bumps_x.iter().copied().fold(0.0, f64::max));
        assert!(lo < 0.2 && hi < 5.7, "the row starts at the run's end: bumps from {lo} to {hi}");
        // and the pair's length bumps find their room on what is left
        let (_, _, gained) = skew::pair_meander(&pb, &n, 3.0, 2.0, 0.09, 0.0, &|_, _, _| true, &mut |_, _, _| true);
        assert!(gained > 2.9, "{gained} mm of 3 mm of pair bumps beside the row");
        // a second ask goes on from the row (the rest's end at the row is its end nearer to the path's end)
        let (pb2, got2) = skew::bump(&pb, &n, 0.3, SKEW_BUMP_H, &|_, _| true);
        assert!((got2 - 0.3).abs() < 1e-6);
        let longest2 = pb2.iter().filter(|s| s.2.abs() < 1e-9 && s.4.abs() < 1e-9).map(seg_len).fold(0.0, f64::max);
        assert!(longest2 > longest - 2.0 && longest2 > 2.5, "one straight rest still: {longest2} mm after {longest}");
    }

    #[test]
    fn a_pair_member_is_apart_where_its_mate_has_no_copper_beside_it_on_the_same_layer() {
        // width 0.15, gap 0.15: beside = within 0.3 + BESIDE_TOL, centre to centre
        let lim = |_: usize| 0.3 + BESIDE_TOL;
        let n: Vec<Seg> = vec![(1, 0.0, 0.3, 20.0, 0.3, 0.15)];
        // side by side at the pitch all the way
        let (tot, apart) = apart_len(&[(1, 0.0, 0.0, 20.0, 0.0, 0.15)], &n, &lim);
        assert!((tot - 20.0).abs() < 1e-9 && apart == 0.0, "{tot} {apart}");
        // a skew bump inside the tolerance (0.12 mm high) is beside; one of 0.3 mm is apart over its top (0.7 mm) and
        // about the outer half of its two flanks (0.42 mm each)
        let bump = |h: f64| -> Vec<Seg> {
            vec![(1, 0.0, 0.0, 5.0, 0.0, 0.15), (1, 5.0, 0.0, 5.0 + h, -h, 0.15), (1, 5.0 + h, -h, 5.7 + h, -h, 0.15),
                 (1, 5.7 + h, -h, 5.7 + 2.0 * h, 0.0, 0.15), (1, 5.7 + 2.0 * h, 0.0, 20.0, 0.0, 0.15)]
        };
        assert_eq!(apart_len(&bump(0.12), &n, &lim).1, 0.0);
        let a = apart_len(&bump(0.3), &n, &lim).1;
        assert!(a > 0.7 - 1e-9 && a < 1.3, "a 0.3 mm bump: {a}");
        // a member that leaves its mate for 10 mm (1 mm away) is apart for that stretch and most of its way out and back
        let gone: Vec<Seg> = vec![(1, 0.0, 0.0, 4.0, 0.0, 0.15), (1, 4.0, 0.0, 5.0, -1.0, 0.15), (1, 5.0, -1.0, 15.0, -1.0, 0.15),
                                  (1, 15.0, -1.0, 16.0, 0.0, 0.15), (1, 16.0, 0.0, 20.0, 0.0, 0.15)];
        let a = apart_len(&gone, &n, &lim).1;
        assert!(a > 12.0 && a < 10.0 + 2.0 * 2f64.sqrt() + 1e-9, "10 mm away + the ways out and back: {a}");
        // copper of the mate on another layer is not beside
        let (tot, apart) = apart_len(&[(2, 0.0, 0.0, 20.0, 0.0, 0.15)], &n, &lim);
        assert!((tot - 20.0).abs() < 1e-9 && (apart - 20.0).abs() < 1e-9, "{tot} {apart}");
    }

    #[test]
    fn a_via_group_has_as_many_vias_as_asked_none_nearer_than_the_pitch_round_its_middle() {
        let p = 0.41;
        for n in 2..=9 {
            let o = group_offsets(n, p);
            assert_eq!(o.len(), n);
            for i in 0..n {
                for j in 0..i {
                    assert!((o[i].0 - o[j].0).hypot(o[i].1 - o[j].1) >= p - 1e-9, "{n} vias: {:?} and {:?} nearer than the pitch", o[i], o[j]);
                }
            }
            // no farther out than the grid it is cut from, and balanced: the path's point lies inside the group
            let reach = o.iter().map(|q| q.0.hypot(q.1)).fold(0.0, f64::max);
            let side = (n as f64).sqrt().ceil() - 1.0;
            assert!(reach <= side * p * 0.5 * 2f64.sqrt() + 1e-9, "{n} vias reach {reach}");
            let (mx, my) = (o.iter().map(|q| q.0).sum::<f64>() / n as f64, o.iter().map(|q| q.1).sum::<f64>() / n as f64);
            assert!(mx.abs() <= p / 2.0 && my.abs() <= p / 2.0, "{n} vias: middle ({mx}, {my})");
        }
        // the shapes: two side by side, a square of four, a full 3 x 3 with a via on the point
        assert_eq!(group_offsets(2, p), vec![(-p / 2.0, 0.0), (p / 2.0, 0.0)]);
        assert!(group_offsets(4, p).iter().all(|q| (q.0.abs() - p / 2.0).abs() < 1e-12 && (q.1.abs() - p / 2.0).abs() < 1e-12));
        assert_eq!(group_offsets(9, p)[0], (0.0, 0.0));
    }

    /// the definition: every cell of the disk is own copper on that layer (the earlier implementation)
    fn deep_cells_ref(g: &Grid, isl: &[Vec<(u8, u32)>], _win: (i32, i32, i32, i32), r: f64) -> route::FxSet<u64> {
        let n = g.n() as u64;
        let own: route::FxSet<u64> = isl.iter().flatten().map(|&(l, c)| l as u64 * n + c as u64).collect();
        let k = r.ceil() as i32;
        let mut disk = Vec::new();
        for dy in -k..=k {
            for dx in -k..=k {
                if ((dx * dx + dy * dy) as f64) <= r * r {
                    disk.push((dx, dy));
                }
            }
        }
        let mut out = route::FxSet::default();
        for &key in &own {
            let (l, c) = (key / n, (key % n) as usize);
            let (x, y) = ((c % g.w) as i32, (c / g.w) as i32);
            if disk.iter().all(|&(dx, dy)| {
                let (xx, yy) = (x + dx, y + dy);
                xx >= 0 && yy >= 0 && (xx as usize) < g.w && (yy as usize) < g.h && own.contains(&(l * n + (yy as usize * g.w + xx as usize) as u64))
            }) {
                out.insert(key);
            }
        }
        out
    }

    #[test]
    fn deep_cells_are_the_cells_whose_whole_disk_is_own() {
        let g = Grid { w: 57, h: 41, res: 0.025, x0: 0.0, y0: 0.0 };
        let mut x: u64 = 0x9e3779b97f4a7c15;
        let mut rnd = |m: u64| -> u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % m
        };
        for case in 0..60 {
            // a few rectangles and discs per layer, some against the grid's edge, some with holes punched in
            let mut isl: Vec<Vec<(u8, u32)>> = Vec::new();
            for l in 0..2u8 {
                let mut own = vec![false; g.n()];
                for _ in 0..(1 + rnd(4)) {
                    let (cx, cy, a, b) = (rnd(57) as i32, rnd(41) as i32, 1 + rnd(16) as i32, 1 + rnd(12) as i32);
                    let disc = rnd(2) == 0;
                    for y in (cy - b).max(0)..=(cy + b).min(40) {
                        for xx in (cx - a).max(0)..=(cx + a).min(56) {
                            if !disc || (xx - cx).pow(2) * b * b + (y - cy).pow(2) * a * a <= a * a * b * b {
                                own[y as usize * g.w + xx as usize] = true;
                            }
                        }
                    }
                }
                for _ in 0..rnd(6) {
                    own[rnd(g.n() as u64) as usize] = false;
                }
                let cells: Vec<(u8, u32)> = (0..g.n()).filter(|&c| own[c]).map(|c| (l, c as u32)).collect();
                // split into two islands now and then: the result must not depend on the grouping
                if case % 3 == 0 && cells.len() > 4 {
                    let (a, b) = cells.split_at(cells.len() / 2);
                    isl.push(a.to_vec());
                    isl.push(b.to_vec());
                } else {
                    isl.push(cells);
                }
            }
            for r in [1.0, 2.0, 2.5, 3.0, 4.2, 7.0, 9.0] {
                assert_eq!(deep_cells(&g, &isl, (0, 0, 56, 40), r), deep_cells_ref(&g, &isl, (0, 0, 56, 40), r), "case {case} r {r}");
            }
        }
    }
}
