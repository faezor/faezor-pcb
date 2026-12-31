//! The pcbr binary end to end on small synthetic boards (no KiCad): crossing nets, a length group, a via type.

use serde_json::{Value, json};
use std::path::PathBuf;

fn sq(x: f64, y: f64, h: f64) -> Value {
    json!([[x - h, y - h], [x + h, y - h], [x + h, y + h], [x - h, y + h]])
}

/// two-pad nets (SMD pads on F.Cu), `ends`: net, (x1, y1), (x2, y2)
fn model(ends: &[(&str, (f64, f64), (f64, f64))]) -> Value {
    let (mut pads, mut fps) = (Vec::new(), Vec::new());
    for (i, (net, a, b)) in ends.iter().enumerate() {
        for (k, p) in [a, b].iter().enumerate() {
            let r = format!("U{}{}", i, k);
            pads.push(json!({"ref": r, "num": "1", "net": net, "pos": [p.0, p.1], "layers": [0],
                             "polys": [[[0], [sq(p.0, p.1, 0.3)]]], "drill": null}));
            fps.push(json!({"ref": r, "pos": [p.0, p.1], "side": "F"}));
        }
    }
    json!({"layers": ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"],
           "rules": {"clearance": 0.1, "edge_clearance": 0.2, "hole_to_hole": 0.25, "hole_clearance": 0.2},
           "outline": [[[0.0, 0.0], [14.0, 0.0], [14.0, 12.0], [0.0, 12.0]]],
           "pads": pads, "tracks": [], "vias": [], "zones": [], "fps": fps})
}

fn spec(nets: &[&str], route_layers: &[usize], extra: Value) -> Value {
    let mut s = json!({"res": 0.05, "route_layers": route_layers, "layer_cost": vec![1.0; route_layers.len()],
        "clearance": 0.1, "quant": 0.008, "neck_len": 0.5, "via_d": 0.45, "via_drill": 0.25,
        "nets": nets.iter().map(|n| json!({"name": n, "width": 0.15})).collect::<Vec<_>>(),
        "params": {"max_iters": 30, "time_limit_s": 60, "via_cost": 1.0, "bend45": 0.1, "bend90": 0.4, "pres0": 0.5,
                   "pres_mult": 1.3, "hist": 1.0, "astar_w": 1.2, "threads": 2, "margin": 3.0, "seed": 1,
                   "gr_iters": 20}});
    for (k, v) in extra.as_object().unwrap() {
        s[k] = v.clone();
    }
    s
}

fn run(name: &str, m: &Value, s: &Value) -> Value {
    let (sol, log) = run_raw(name, m, s);
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    sol
}

/// the solution and the log, whatever got routed
fn run_raw(name: &str, m: &Value, s: &Value) -> (Value, String) {
    run_env(name, m, s, &[])
}

fn run_env(name: &str, m: &Value, s: &Value, env: &[(&str, &str)]) -> (Value, String) {
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_{}_{}", name, std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).envs(env.iter().copied()).output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "pcbr failed:\n{log}");
    let sol: Value = serde_json::from_slice(&std::fs::read(&op).unwrap()).unwrap();
    if std::env::var("PCBR_TINY_KEEP").is_err() {
        std::fs::remove_dir_all(&dir).ok();
    }
    (sol, log.to_string())
}

fn net<'a>(sol: &'a Value, name: &str) -> &'a Value {
    sol["nets"].as_array().unwrap().iter().find(|n| n["name"] == name).unwrap()
}

#[test]
fn crossing_nets_and_a_length_group() {
    let ends = [("A", (2.0, 2.0), (12.0, 6.0)), ("B", (2.0, 6.0), (12.0, 2.0)), ("C", (2.0, 4.0), (12.0, 4.0)),
                ("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let names: Vec<&str> = ends.iter().map(|e| e.0).collect();
    let sol = run("cross", &model(&ends), &spec(&names, &[0, 3],
        json!({"length_groups": [{"name": "bus", "nets": ["D", "E"], "max_delta": 1.0}]})));
    let vias: usize = sol["nets"].as_array().unwrap().iter().map(|n| n["vias"].as_array().unwrap().len()).sum();
    assert!(vias >= 2, "three mutually crossing nets on two layers need a layer change");
    let g = &sol["groups"][0];
    assert!(g["spread"].as_f64().unwrap() <= 1.0, "length group spread {g}");
    assert!(g["min"].as_f64().unwrap() > 6.0 + 2.0, "E lengthened by bumps: {g}");
}

#[test]
fn a_cheaper_via_type_is_used() {
    // routing on F.Cu and In1.Cu only: the crossing goes through a F.Cu-In1.Cu microvia, not a through via
    let ends = [("A", (2.0, 2.0), (12.0, 10.0)), ("B", (2.0, 10.0), (12.0, 2.0))];
    let sol = run("vt", &model(&ends), &spec(&["A", "B"], &[0, 1],
        json!({"via_types": [{"name": "micro", "d": 0.3, "drill": 0.1, "top": 0, "bottom": 1, "cost": 0.3}]})));
    let tv: usize = ["A", "B"].iter().map(|n| net(&sol, n)["tvias"].as_array().unwrap().len()).sum();
    let thru: usize = ["A", "B"].iter().map(|n| net(&sol, n)["vias"].as_array().unwrap().len()).sum();
    assert!(tv >= 2 && thru == 0, "typed vias {tv}, through vias {thru}");
    assert_eq!(sol["via_types"][1]["bottom"], 1); // [0]: the through via
}

#[test]
fn without_via_in_pad_vias_keep_off_smd_pads() {
    let ends = [("A", (2.0, 2.0), (12.0, 6.0)), ("B", (2.0, 6.0), (12.0, 2.0)), ("C", (2.0, 4.0), (12.0, 4.0))];
    let m = model(&ends);
    let sol = run("vip", &m, &spec(&["A", "B", "C"], &[0, 3], json!({"via_in_pad": false})));
    let mut n = 0;
    for net in sol["nets"].as_array().unwrap() {
        for v in net["vias"].as_array().unwrap() {
            let (x, y) = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
            for p in m["pads"].as_array().unwrap() {
                // square pads, 0.3 mm half size: distance from the via centre to the pad's edge
                let (px, py) = (p["pos"][0].as_f64().unwrap(), p["pos"][1].as_f64().unwrap());
                let (dx, dy) = (((x - px).abs() - 0.3).max(0.0), ((y - py).abs() - 0.3).max(0.0));
                assert!(dx.hypot(dy) >= 0.225 + 0.1 - 0.03, "via ({x}, {y}) of {} at pad {}", net["name"], p["ref"]);
            }
            n += 1;
        }
    }
    assert!(n >= 2);
}

#[test]
fn no_time_limit_by_default_and_a_cut_is_reported() {
    // three mutually crossing nets: the first round ends with conflicts, so a limit no round can keep cuts it there
    let ends = [("A", (2.0, 2.0), (12.0, 6.0)), ("B", (2.0, 6.0), (12.0, 2.0)), ("C", (2.0, 4.0), (12.0, 4.0))];
    let names: Vec<&str> = ends.iter().map(|e| e.0).collect();
    let mut s = spec(&names, &[0, 3], json!({}));
    s["params"].as_object_mut().unwrap().remove("time_limit_s");
    let (sol, log) = run_raw("nolimit", &model(&ends), &s);
    assert_eq!(sol["time_limit_cuts"], 0, "{log}");
    assert!(!log.contains("TIME LIMIT"), "{log}");
    assert!(sol["nets"].as_array().unwrap().iter().all(|n| n["routed"].as_bool().unwrap()), "{log}");

    s["params"]["time_limit_s"] = json!(1e-9);
    let (sol, log) = run_raw("cut", &model(&ends), &s);
    assert!(sol["time_limit_cuts"].as_u64().unwrap() >= 1, "{log}");
    assert!(log.contains("TIME LIMIT: this negotiation was cut after round 1"), "{log}");
    assert!(log.contains("PCBR_TIME_LIMIT_CUT"), "{log}");
}

#[test]
fn a_net_without_a_path_says_which_neck_gets_it_through() {
    // one routing layer; a wall of foreign pads across the board at x = 7 with a 0.8 mm gap at y = 6, 4.7 mm from the
    // edge of either pad of P: a 1.0 mm track (1.216 with its clearance) does not fit, nor does a 0.8 mm neck (1.016),
    // a 0.4 mm neck (0.616) does - and the gap lies far beyond the board's 0.5 mm neck zone
    let mut m = model(&[("P", (2.0, 6.0), (12.0, 6.0))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for k in 0..13 {
        for y in [0.4 + 0.4 * k as f64, 11.6 - 0.4 * k as f64] {
            pads.push(json!({"ref": format!("W{}{}", k, (y * 10.0) as i64), "num": "1", "net": "W", "pos": [7.0, y], "layers": [0],
                             "polys": [[[0], [sq(7.0, y, 0.4)]]], "drill": null}));
        }
    }
    let mut s = spec(&["P"], &[0], json!({}));
    s["nets"] = json!([{"name": "P", "width": 1.0}]);
    s["params"]["why"] = json!(true);
    let (sol, log) = run_raw("why", &m, &s);
    assert!(!net(&sol, "P")["routed"].as_bool().unwrap(), "the wide net must not fit:\n{log}");
    // named in the round it shows, not only at the end
    assert!(log.contains("no path in round 1: [\"P\"]"), "{log}");
    // the report: no way at 0.8 mm, a way at 0.4 mm with a neck that reaches the gap
    assert!(log.contains("WHY P NEED group") && log.contains("neck 0.80 mm: no way at this neck width"), "{log}");
    let line = log.lines().find(|l| l.starts_with("WHY P NEED group") && l.contains("neck 0.40 mm: neck_len >= ")).unwrap_or_else(|| panic!("{log}"));
    let need: f64 = line.split("neck_len >= ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(need > 4.0 && need < 5.5, "the gap is 4.7 mm from P's pads: {line}");
    // with that neck the net routes
    s["nets"] = json!([{"name": "P", "width": 1.0, "neck": 0.4, "neck_len": need + 0.1}]);
    let (sol, log) = run_raw("why2", &m, &s);
    assert!(net(&sol, "P")["routed"].as_bool().unwrap(), "{log}");
    assert!(!log.contains("WHY P NEED"), "{log}");
}

#[test]
fn a_net_the_clean_up_leaves_open_names_the_route_in_its_way() {
    // one routing layer: A runs from edge to edge, B from edge to edge across it (no way round either's pads). Each
    // has a path on the fixed copper, so the negotiation ends with the two in conflict and the clean-up (routes as
    // walls) can keep only one
    let m = model(&[("A", (0.6, 6.0), (13.4, 6.0)), ("B", (7.0, 0.6), (7.0, 11.4))]);
    let mut s = spec(&["A", "B"], &[0], json!({}));
    s["params"]["why"] = json!(true);
    let (sol, log) = run_raw("walls", &m, &s);
    let open: Vec<&str> = sol["nets"].as_array().unwrap().iter().filter(|n| !n["routed"].as_bool().unwrap())
        .map(|n| n["name"].as_str().unwrap()).collect();
    assert_eq!(open.len(), 1, "one of the two stays open:\n{log}");
    let (lost, won) = (open[0], if open[0] == "A" { "B" } else { "A" });
    assert!(log.contains(&format!("WHY {lost} CONTESTED with [\"{won}\"]")), "{log}");
    assert!(log.contains(&format!("WHY {lost} search: with walls")), "{log}");
    // no neck is proposed for a net that joins on the fixed copper alone; the route in its way is named
    assert!(log.contains(&format!("WHY {lost} ALONE group")), "{log}");
    assert!(!log.contains(&format!("WHY {lost} NEED")), "{log}");
    assert!(log.contains(&format!("WHY {lost} BLOCKED by {won}: ")), "{log}");
    // and the place where the two fight is named: the tile round the crossing at (7, 6), both nets in it
    let hot = log.lines().find(|l| l.contains("WHY HOT (")).unwrap_or_else(|| panic!("no WHY HOT line:\n{log}"));
    let v: Vec<f64> = hot.split("WHY HOT ").nth(1).unwrap().split(" mm").next().unwrap()
        .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).filter(|s| !s.is_empty() && *s != "-").map(|s| s.parse().unwrap()).collect();
    assert!(v[0] <= 7.0 && 7.0 <= v[2] && v[1] <= 6.0 && 6.0 <= v[3], "the hottest tile holds the crossing: {hot}");
    assert!(hot.contains("2 nets [\"A\", \"B\"]"), "{hot}");
}

#[test]
fn the_rip_up_says_what_it_tried_and_a_cut_of_its_budget_is_reported() {
    // the crossing of the test above: the clean-up leaves one of the two open, the rip-up tries it at its three
    // prices - and says for each why the try did not hold (the other net finds no way back)
    let m = model(&[("A", (0.6, 6.0), (13.4, 6.0)), ("B", (7.0, 0.6), (7.0, 11.4))]);
    let mut s = spec(&["A", "B"], &[0], json!({}));
    let lost_won = |sol: &Value, log: &str| -> (String, String) {
        let open: Vec<&str> = sol["nets"].as_array().unwrap().iter().filter(|n| !n["routed"].as_bool().unwrap())
            .map(|n| n["name"].as_str().unwrap()).collect();
        assert_eq!(open.len(), 1, "one of the two stays open:\n{log}");
        (open[0].to_string(), if open[0] == "A" { "B" } else { "A" }.to_string())
    };
    let (sol, log) = run_raw("rrr_says", &m, &s);
    let (lost, won) = lost_won(&sol, &log);
    let line = log.lines().find(|l| l.contains(&format!("rip-up/reroute {lost}: stays open"))).unwrap_or_else(|| panic!("no line for {lost}:\n{log}"));
    assert!(line.contains("price 3:") && line.contains("price 30:") && line.contains("price 300:"), "{line}");
    assert!(line.contains(&format!("{won} finds no way back")), "the net in its way and what became of it: {line}");
    assert_eq!(sol["rrr_cuts"], 0, "{log}");
    assert!(!log.contains("RRR BUDGET") && !log.contains("PCBR_RRR_CUT"), "{log}");
    // a budget no try fits in: the run's own repair still gives every open net its try in the first round (an open
    // net that nothing tried is no finding - board G n27t33: four of them), and a step that ends by itself is no cut
    s["params"]["rrr_s"] = json!(1e-9);
    let (sol, log) = run_raw("rrr_first", &m, &s);
    let (lost, _) = lost_won(&sol, &log);
    let line = log.lines().find(|l| l.contains(&format!("rip-up/reroute {lost}: stays open"))).unwrap_or_else(|| panic!("no try for {lost}:\n{log}"));
    assert!(line.contains("price 3:") && line.contains("price 30:") && line.contains("price 300:"), "{line}");
    assert_eq!(sol["rrr_cuts"], 0, "{log}");
    assert!(!log.contains("RRR BUDGET") && !log.contains("PCBR_RRR_CUT"), "{log}");
}

#[test]
fn a_local_repair_says_in_one_line_how_it_went_and_leaves_no_why_report_of_its_trial() {
    // the crossing above with the end game on: one of the two stays open, the local step negotiates it again with
    // the net its way collides with, gains nothing and puts both routes back. The step says in one line how it went
    // (its rounds, its clean-up, the time), and the trial inside it writes no why report: the net that won is routed
    // in the result, a report on it from a trial that left it open for a moment would read as a finding
    let m = model(&[("A", (0.6, 6.0), (13.4, 6.0)), ("B", (7.0, 0.6), (7.0, 11.4))]);
    let mut s = spec(&["A", "B"], &[0], json!({}));
    s["params"]["why"] = json!(true);
    s["params"]["local_rounds"] = json!(1);
    let (sol, log) = run_raw("local_line", &m, &s);
    let open: Vec<&str> = sol["nets"].as_array().unwrap().iter().filter(|n| !n["routed"].as_bool().unwrap())
        .map(|n| n["name"].as_str().unwrap()).collect();
    assert_eq!(open.len(), 1, "one of the two stays open:\n{log}");
    let (lost, won) = (open[0], if open[0] == "A" { "B" } else { "A" });
    assert!(log.contains(&format!("local re-negotiation round 1: {lost} with the 1 nets nearest to where its path through the others collides")), "{log}");
    let line = log.lines().find(|l| l.contains(&format!("local re-negotiation round 1: {lost} + 1 nets round it")))
        .unwrap_or_else(|| panic!("no line on how the step went:\n{log}"));
    assert!(line.contains("no gain - every route put back as it was"), "{line}");
    assert!(line.contains("rounds ") && line.contains(" s in all"), "its rounds and the whole time: {line}");
    assert!(log.contains("local re-negotiation round 1: +0 (open 1 -> 1)"), "{log}");
    assert!(net(&sol, won)["routed"].as_bool().unwrap(), "{log}");
    // the reports of the run's own clean-up and rip-up stand before the step (the rip-up's on the other net too);
    // between the step's two lines there is none
    let (a, b) = (log.find("local re-negotiation round 1: ").unwrap(), log.find(" nets round it").unwrap());
    assert!(a < b && !log[a..b].contains("WHY "), "no why report from the trial inside the step:\n{}", &log[a..b]);
    assert_eq!(log.matches(&format!("WHY {lost} search: with walls")).count(), 1, "{log}");
}

#[test]
fn the_rip_up_budget_ends_the_later_rounds_and_names_the_nets_without_a_further_try() {
    // A and C cross from edge to edge: one of the two stays open, as above. B crosses A between B's two pads and D
    // crosses C: each has its way once the long net steps round one of its pads. One round of negotiation leaves all of
    // that in conflict; the clean-up keeps one long net and opens what crosses it. Round 1 of the rip-up tries every
    // open net: the short one routes (the long net goes round its pad), the other long net stays open. Round 2 would
    // try that one again on the changed board - with the budget over the run says so, with its name
    let m = model(&[("A", (0.6, 6.0), (13.4, 6.0)), ("C", (10.0, 0.6), (10.0, 11.4)),
                    ("B", (4.0, 4.5), (4.0, 7.5)), ("D", (8.5, 9.0), (11.5, 9.0))]);
    let mut s = spec(&["A", "C", "B", "D"], &[0], json!({}));
    s["params"]["max_iters"] = json!(1);
    s["params"]["rrr_s"] = json!(1e-9);
    let (sol, log) = run_raw("rrr_cut", &m, &s);
    let open: Vec<&str> = sol["nets"].as_array().unwrap().iter().filter(|n| !n["routed"].as_bool().unwrap())
        .map(|n| n["name"].as_str().unwrap()).collect();
    assert_eq!(open.len(), 1, "one long net stays open:\n{log}");
    let lost = open[0];
    assert!(lost == "A" || lost == "C", "{lost}:\n{log}");
    // round 1: every open net had its try although the budget was over at once
    assert!(log.contains("rip-up/reroute round 1: +1 (open 2 -> 1)"), "{log}");
    assert!(log.contains(&format!("rip-up/reroute {lost}: stays open")), "{log}");
    // round 2: cut, and said
    let line = log.lines().find(|l| l.contains("RRR BUDGET")).unwrap_or_else(|| panic!("no RRR BUDGET line:\n{log}"));
    assert!(line.contains("in round 2 after 0 of 1 open nets") && line.contains(&format!("[\"{lost}\"]")), "{line}");
    assert!(sol["rrr_cuts"].as_u64().unwrap() >= 1, "{log}");
    assert!(log.contains("PCBR_RRR_CUT"), "{log}");
}

#[test]
fn a_kept_fill_is_not_cut_by_another_net_s_via() {
    // In1.Cu is not routed on and carries P's fill from x = 3 to 9. S has a pad on the front at (8, 5.5) and one on the
    // back at (8, 6.5), both over the fill, 1 mm from its edge: its via is free to stand right there, in the fill - a
    // fill on a layer without routing gives way to every via. P's own net has a pad on each side too, at x = 5.
    let pad = |r: &str, net: &str, x: f64, y: f64, l: usize| json!({"ref": r, "num": "1", "net": net, "pos": [x, y], "layers": [l],
                                                                   "polys": [[[l], [sq(x, y, 0.3)]]], "drill": null});
    let mut m = model(&[]);
    m["pads"] = json!([pad("S0", "S", 8.0, 5.5, 0), pad("S1", "S", 8.0, 6.5, 3), pad("P0", "P", 5.0, 5.5, 0), pad("P1", "P", 5.0, 6.5, 3)]);
    m["fps"] = json!([{"ref": "S0", "pos": [8.0, 5.5], "side": "F"}, {"ref": "S1", "pos": [8.0, 6.5], "side": "B"},
                      {"ref": "P0", "pos": [5.0, 5.5], "side": "F"}, {"ref": "P1", "pos": [5.0, 6.5], "side": "B"}]);
    let fill = (3.0, 3.0, 9.0, 9.0);
    let area = rect(fill.0, fill.1, fill.2, fill.3);
    m["zones"] = json!([{"net": "P", "layers": [1], "keepout": null, "outline": [area], "filled": {"1": [area]}, "min_width": 0.15, "pad_conn": "solid"}]);
    // how far a via's centre is outside the fill (negative: inside)
    let out_of = |v: &Value| -> f64 {
        let (x, y) = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
        let (dx, dy) = ((fill.0 - x).max(x - fill.2), (fill.1 - y).max(y - fill.3));
        if dx <= 0.0 && dy <= 0.0 { dx.max(dy) } else { dx.max(0.0).hypot(dy.max(0.0)) }
    };
    let mut s = spec(&["S", "P"], &[0, 3], json!({}));
    let (sol, log) = run_raw("kept_off", &m, &s);
    let vs = net(&sol, "S")["vias"].as_array().unwrap().clone();
    assert!(net(&sol, "S")["routed"].as_bool().unwrap() && vs.len() == 1, "{log}");
    assert!(out_of(&vs[0]) < 0.0, "without keep_fills S's via stands in P's fill: {:?}", vs[0]);
    // kept: the via keeps its copper radius (0.225) and the clearance (0.1) from the fill; P's own via stays in it
    s["keep_fills"] = json!(["P"]);
    let (sol, log) = run_raw("kept_on", &m, &s);
    assert!(log.contains("kept fills (keep_fills): 1 nets, their fills on [\"In1.Cu\"]"), "{log}");
    let vs = net(&sol, "S")["vias"].as_array().unwrap().clone();
    assert!(net(&sol, "S")["routed"].as_bool().unwrap() && vs.len() == 1, "S goes round to a via beside the fill:\n{log}");
    assert!(out_of(&vs[0]) >= 0.325 - 0.03, "S's via {:?} is {:.3} mm out of P's fill, 0.325 asked", vs[0], out_of(&vs[0]));
    let vp = net(&sol, "P")["vias"].as_array().unwrap().clone();
    assert!(net(&sol, "P")["routed"].as_bool().unwrap() && vp.len() == 1 && out_of(&vp[0]) < 0.0, "P's own via may stand in its fill: {:?}\n{log}", vp);
}

#[test]
fn a_kept_fill_with_an_edge_width_lets_a_via_in_at_its_middle_only() {
    // the board of a_kept_fill_is_not_cut_by_another_net_s_via: P's kept fill on In1.Cu, S's two pads over it at
    // x = 8, one on each side of the board. keep_fill_edge {P: 0.5}: S's via may stand in the fill where 0.5 mm of
    // P's copper stays between the via's keep-out (0.225 copper + 0.1 clearance) and the fill's edge. The fill from
    // x = 3 to 9 has that room at S's pads (1 mm from its edge): the via stands in it, 0.5 mm of copper to the edge.
    // A fill 1.6 mm wide (7.2 to 8.8) has not - 2 x 0.83 mm do not fit - and an edge width of 2.8 mm closes the wide
    // fill too: the via goes beside the fill, as without an edge width (kept from every via the supply areas of a
    // ten-layer board left 8 nets without any path, b12b)
    let pad = |r: &str, net: &str, x: f64, y: f64, l: usize| json!({"ref": r, "num": "1", "net": net, "pos": [x, y], "layers": [l],
                                                                   "polys": [[[l], [sq(x, y, 0.3)]]], "drill": null});
    let mk = |fill: (f64, f64, f64, f64)| {
        let mut m = model(&[]);
        m["pads"] = json!([pad("S0", "S", 8.0, 5.5, 0), pad("S1", "S", 8.0, 6.5, 3), pad("P0", "P", 5.0, 5.5, 0), pad("P1", "P", 5.0, 6.5, 3)]);
        m["fps"] = json!([{"ref": "S0", "pos": [8.0, 5.5], "side": "F"}, {"ref": "S1", "pos": [8.0, 6.5], "side": "B"},
                          {"ref": "P0", "pos": [5.0, 5.5], "side": "F"}, {"ref": "P1", "pos": [5.0, 6.5], "side": "B"}]);
        let area = rect(fill.0, fill.1, fill.2, fill.3);
        m["zones"] = json!([{"net": "P", "layers": [1], "keepout": null, "outline": [area], "filled": {"1": [area]}, "min_width": 0.15, "pad_conn": "solid"}]);
        m
    };
    // how far S's one via's centre is inside the fill (negative: outside)
    let inside = |name: &str, fill: (f64, f64, f64, f64), edge: f64| -> (f64, String) {
        let s = spec(&["S", "P"], &[0, 3], json!({"keep_fills": ["P"], "keep_fill_edge": {"P": edge}}));
        let (sol, log) = run_raw(name, &mk(fill), &s);
        let vs = net(&sol, "S")["vias"].as_array().unwrap().clone();
        assert!(net(&sol, "S")["routed"].as_bool().unwrap() && vs.len() == 1, "S is routed with one via: {vs:?}\n{log}");
        let (x, y) = (vs[0][0].as_f64().unwrap(), vs[0][1].as_f64().unwrap());
        let (dx, dy) = ((fill.0 - x).max(x - fill.2), (fill.1 - y).max(y - fill.3));
        (if dx <= 0.0 && dy <= 0.0 { -dx.max(dy) } else { -dx.max(0.0).hypot(dy.max(0.0)) }, log)
    };
    let wide = (3.0, 3.0, 9.0, 9.0);
    let (d, log) = inside("kept_edge_wide", wide, 0.5);
    assert!(d >= 0.225 + 0.1 + 0.5 - 0.03, "S's via stands in the wide fill with 0.5 mm of P's copper to its edge: {d:.3} mm inside\n{log}");
    assert!(log.contains("1 of them let a via in where 0.5 mm of their own copper stays between it and their edge (keep_fill_edge)"), "{log}");
    let (d, log) = inside("kept_edge_narrow", (7.2, 3.0, 8.8, 9.0), 0.5);
    assert!(d <= -(0.325 - 0.03), "a fill 1.6 mm wide has no room for a via with 0.5 mm to each edge: S's via is {:.3} mm outside, 0.325 asked\n{log}", -d);
    let (d, log) = inside("kept_edge_big", wide, 2.8);
    assert!(d <= -(0.325 - 0.03), "an edge width of 2.8 mm closes the 6 mm fill: S's via is {:.3} mm outside, 0.325 asked\n{log}", -d);
}

#[test]
fn the_why_report_names_the_kept_fill_that_refuses_a_net_s_vias() {
    // the same pads, P's kept fill over the whole board: S's pads lie on the two sides and no via may stand anywhere -
    // S has no path. The why report says what refuses its vias (a kept fill, whose, how many places), and that an
    // edge width would not be met where the fill has none; with keep_fill_edge 0.5 S routes through the fill.
    let pad = |r: &str, net: &str, x: f64, y: f64, l: usize| json!({"ref": r, "num": "1", "net": net, "pos": [x, y], "layers": [l],
                                                                   "polys": [[[l], [sq(x, y, 0.3)]]], "drill": null});
    let mut m = model(&[]);
    m["pads"] = json!([pad("S0", "S", 8.0, 5.5, 0), pad("S1", "S", 8.0, 6.5, 3), pad("P0", "P", 5.0, 5.5, 0), pad("P1", "P", 5.0, 6.5, 3)]);
    m["fps"] = json!([{"ref": "S0", "pos": [8.0, 5.5], "side": "F"}, {"ref": "S1", "pos": [8.0, 6.5], "side": "B"},
                      {"ref": "P0", "pos": [5.0, 5.5], "side": "F"}, {"ref": "P1", "pos": [5.0, 6.5], "side": "B"}]);
    let area = rect(0.0, 0.0, 14.0, 12.0);
    m["zones"] = json!([{"net": "P", "layers": [1], "keepout": null, "outline": [area], "filled": {"1": [area]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let mut s = spec(&["S", "P"], &[0, 3], json!({"keep_fills": ["P"]}));
    s["params"]["why"] = json!(true);
    let (sol, log) = run_raw("kept_why", &m, &s);
    assert!(!net(&sol, "S")["routed"].as_bool().unwrap(), "no via place outside P's fill: S stays open\n{log}");
    let line = log.lines().find(|l| l.starts_with("WHY S vias: ")).unwrap_or_else(|| panic!("no WHY S vias line:\n{log}"));
    assert!(line.contains(" mm) may stand on 0;"), "{line}");
    let n: usize = line.split("a kept fill (keep_fills) ").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    assert!(n > 1000, "the kept fill is what refuses S's vias: {line}");
    let fill = log.lines().find(|l| l.starts_with("WHY S   kept fill of P on copper layer 1: refuses a via on ")).unwrap_or_else(|| panic!("no line for P's fill:\n{log}"));
    assert!(fill.contains("none of them lies inside it beyond an edge width"), "{fill}");
    assert!(log.lines().any(|l| l.starts_with("WHY S   group ") && l.contains("nearest place a kept fill refuses a via: ") && l.contains("fill of P on copper layer 1, inside it")), "{log}");
    s["keep_fill_edge"] = json!({"P": 0.5});
    let (sol, log) = run_raw("kept_why_edge", &m, &s);
    assert!(net(&sol, "S")["routed"].as_bool().unwrap(), "with an edge width S's via stands in the fill:\n{log}");
    assert!(!log.contains("WHY S vias: "), "{log}");
}

#[test]
fn a_plane_stitch_the_clean_up_leaves_open_says_how_far_the_route_in_its_way_is() {
    // the GND pad G0 lies at the left edge (no way round it); B.Cu is closed by copper up to x = 12, so its via to the plane fits only in a
    // pocket at the right edge (walled on F.Cu above, below and up to the edge), and its track has to cross the
    // board on F.Cu. The net A (kept on F.Cu) runs from edge to edge across that way and cannot pass behind the
    // pocket: the clean-up can keep only one of the two. The one left open names the other's route and how far it
    // is - for a stitch from the island it starts at (it has no open group; its line used to end
    // "335195...312.00 mm from open group 0", every blocker at the same spot)
    let mut m = model(&[("A", (7.0, 0.6), (7.0, 11.4))]);
    let pads = m["pads"].as_array_mut().unwrap();
    pads.push(json!({"ref": "G0", "num": "1", "net": "GND", "pos": [0.6, 6.0], "layers": [0], "polys": [[[0], [sq(0.6, 6.0, 0.3)]]], "drill": null}));
    for (k, (l, x0, y0, x1, y1)) in [(3, 0.3, 0.3, 12.0, 11.7), (0, 11.5, 6.6, 13.8, 6.9), (0, 11.5, 5.1, 13.8, 5.4)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0], "layers": [l],
                         "polys": [[[l], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    let plane = rect(1.0, 1.0, 13.0, 11.0);
    m["zones"] = json!([{"net": "GND", "layers": [1], "keepout": null, "outline": [plane], "filled": {"1": [plane]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let mut s = spec(&["A"], &[0, 3], json!({"planes": ["GND"]}));
    s["nets"][0]["layers"] = json!([0]);
    s["params"]["why"] = json!(true);
    let (sol, log) = run_raw("stitch_why", &m, &s);
    let a_open = !net(&sol, "A")["routed"].as_bool().unwrap();
    let g_open = sol["stitch_fail"] == json!(["G0.1"]);
    assert!(a_open != g_open, "one of the two stays open (A open {a_open}, G0 open {g_open}):\n{log}");
    let (lost, won) = if g_open { ("GND", "A") } else { ("A", "GND") };
    let line = log.lines().find(|l| l.contains(&format!("WHY {lost} BLOCKED by {won}: "))).unwrap_or_else(|| panic!("no WHY {lost} BLOCKED by {won} line:\n{log}"));
    let mm: f64 = line.rsplit(", ").next().unwrap().split(" mm").next().unwrap().parse().unwrap_or_else(|_| panic!("{line}"));
    assert!(mm < 15.0, "a distance on the board: {line}");
    assert!(g_open, "the case this test is for - the stitch is the one left open: {line}\n{log}");
    assert!(line.ends_with("mm from the island it starts at") && mm > 3.0, "A's route stands some 6 mm from G0: {line}");
}

#[test]
fn a_plane_pad_without_a_via_site_joins_its_own_net_s_stitched_pad_beside_it() {
    // P's plane lies on In1.Cu under the right half (x from 8). B.Cu is closed by W's copper but for a pocket 1 mm
    // square round (9, 6): one via fits there and no second one (two holes' centres 0.5 mm apart asked, the pocket
    // leaves a via's centre 0.35 mm). P0 at the pocket has that via (fixed, in the plane). P1, 2.5 mm to its left,
    // finds no via site of its own: phase 1 and the refill rounds leave it off the plane. The last pass joins it to
    // P0's copper by a track on F.Cu and names it; without the pass it stays in predicted_unjoined
    let pad = |r: &str, x: f64| json!({"ref": r, "num": "1", "net": "P", "pos": [x, 6.0], "layers": [0], "polys": [[[0], [sq(x, 6.0, 0.3)]]], "drill": null});
    let mut m = model(&[]);
    let mut pads = vec![pad("P0", 9.0), pad("P1", 6.5)];
    for (k, (x0, y0, x1, y1)) in [(0.3, 0.3, 13.7, 5.5), (0.3, 6.5, 13.7, 11.7), (0.3, 5.5, 8.5, 6.5), (9.5, 5.5, 13.7, 6.5)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0], "layers": [3],
                         "polys": [[[3], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    m["pads"] = json!(pads);
    m["fps"] = json!([{"ref": "P0", "pos": [9.0, 6.0], "side": "F"}, {"ref": "P1", "pos": [6.5, 6.0], "side": "F"}]);
    m["vias"] = json!([["P", 9.0, 6.0, 0.45, 0.25, 0, 3]]);
    let plane = rect(8.0, 1.0, 13.0, 11.0);
    m["zones"] = json!([{"net": "P", "layers": [1], "keepout": null, "outline": [plane], "filled": {"1": [plane]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let s = spec(&[], &[0, 3], json!({"planes": ["P"]}));
    let (sol, log) = run_env("join_off", &m, &s, &[("PCBR_JOIN_NEIGHBOUR", "0")]);
    assert_eq!(sol["predicted_unjoined"], json!(["P1.1"]), "the case this test is for - P1 has no via site of its own:\n{log}");
    assert_eq!(sol["joined_by_neighbour"], json!([]), "{log}");
    let (sol, log) = run_raw("join_on", &m, &s);
    assert_eq!(sol["predicted_unjoined"], json!([]), "{log}");
    assert_eq!(sol["joined_by_neighbour"], json!(["P1.1"]), "{log}");
    assert!(log.contains("1 of 1 plane pieces without a via site of their own joined to their own net's copper beside them"), "{log}");
    // its track: on F.Cu, from P1's pad (x to 6.8) to P0's (x from 8.7), and no new via
    let p = net(&sol, "P");
    let segs: Vec<Vec<f64>> = p["segments"].as_array().unwrap().iter().map(|sg| sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect()).collect();
    assert!(!segs.is_empty() && segs.iter().all(|v| v[0] == 0.0), "a track on F.Cu: {segs:?}");
    let (lo, hi) = segs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| (a.0.min(v[1]).min(v[3]), a.1.max(v[1]).max(v[3])));
    assert!(lo <= 6.8 + 1e-6 && hi >= 8.7 - 1e-6, "from P1's pad to P0's: x {lo:.2} .. {hi:.2}");
    assert!(p["vias"].as_array().unwrap().is_empty(), "no via of its own: {}", p["vias"]);
}

#[test]
fn the_queue_schedule_routes_the_crossing_nets() {
    // schedule "queue": a net starts once every earlier net whose footprint meets its own is committed (no batch
    // waits for its slowest search) - with and without the piece re-route; not deterministic, so: every net routed
    let ends = [("A", (2.0, 2.0), (12.0, 6.0)), ("B", (2.0, 6.0), (12.0, 2.0)), ("C", (2.0, 4.0), (12.0, 4.0)),
                ("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let names: Vec<&str> = ends.iter().map(|e| e.0).collect();
    for (k, o) in [json!({}), json!({"patch_from": 2, "patch_margin": 0.5})].iter().enumerate() {
        let mut s = spec(&names, &[0, 3], json!({}));
        for (key, v) in o.as_object().unwrap() {
            s["params"][key] = v.clone();
        }
        s["params"]["schedule"] = json!("queue");
        s["params"]["threads"] = json!(4);
        let (sol, log) = run_raw(&format!("queue_{k}"), &model(&ends), &s);
        assert_eq!(sol["unrouted_nets"], json!([]), "every net routed ({o}):\n{log}");
        for n in &names {
            assert!(!net(&sol, n)["segments"].as_array().unwrap().is_empty(), "{n} has copper ({o})");
        }
    }
}

#[test]
fn the_piece_reroute_routes_the_crossing_nets_and_repeats_itself() {
    // params patch_from (a net in conflict routed again in boxes round its conflicts only), with and without
    // patch_skip_groups: every net routed, the same way when run twice
    let ends = [("A", (2.0, 2.0), (12.0, 6.0)), ("B", (2.0, 6.0), (12.0, 2.0)), ("C", (2.0, 4.0), (12.0, 4.0)),
                ("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let names: Vec<&str> = ends.iter().map(|e| e.0).collect();
    let opts = [json!({"patch_from": 2, "patch_margin": 0.5}), json!({"patch_from": 2, "patch_margin": 0.5, "patch_skip_groups": true})];
    for (k, o) in opts.iter().enumerate() {
        let mut s = spec(&names, &[0, 3], json!({}));
        for (key, v) in o.as_object().unwrap() {
            s["params"][key] = v.clone();
        }
        s["params"]["threads"] = json!(4);
        s["params"]["schedule"] = json!("batches"); // the schedule that repeats itself (the default "queue" does not)
        let a = run(&format!("speed_a{k}"), &model(&ends), &s);
        let b = run(&format!("speed_b{k}"), &model(&ends), &s);
        assert_eq!(a["nets"], b["nets"], "the same routes when run twice ({o})");
    }
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Value {
    json!([[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
}

#[test]
fn a_net_the_pair_plan_walls_in_is_planned_with_the_pair() {
    // two routing layers. X's pad A lies in a closed room on F.Cu (1.0 mm high inside, x 5..9), its pad B outside: X
    // needs a via inside the room, and one fits only along the room's middle line (y 5.85..6.15). The pair runs on
    // B.Cu only, from its pads at x = 1 to those at x = 13 - straight under the room's middle line, where its copper
    // takes every spot for that via. With the pair a little to the side all three route
    let mut m = model(&[("X", (5.6, 6.0), (7.0, 9.5))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (net, x, y)) in [("DP", 1.0, 5.6), ("DN", 1.0, 6.4), ("DP", 13.0, 5.6), ("DN", 13.0, 6.4)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("J{k}"), "num": "1", "net": net, "pos": [x, y], "layers": [3], "polys": [[[3], [sq(x, y, 0.3)]]], "drill": null}));
    }
    for (k, r) in [rect(4.6, 6.5, 9.4, 6.9), rect(4.6, 5.1, 9.4, 5.5), rect(4.6, 5.5, 5.0, 6.5), rect(9.0, 5.5, 9.4, 6.5)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    let s = spec(&["DP", "DN", "X"], &[0, 3], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.0, 0.15], "gap": [0.0, 0.15], "via_pitch": 0.8,
        "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    let (sol, log) = run_raw("walled", &m, &s);
    assert!(log.contains("walled in by them [\"X\"]"), "the first plan runs under the room and walls X in:\n{log}");
    assert!(log.contains("phase 0 again (pass 2)"), "{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    assert!(log.contains("0 have no path past the routed pairs"), "{log}");
}

#[test]
fn the_step_budget_is_one_search_s_not_the_net_s() {
    // one net with 12 pads in a zigzag: 11 joins, about 49 000 steps together, none of them 40 000 alone. With the
    // budget on the sum the net was called "no path" (board G: BUCK33_PGOOD, 15 pads across the board, every round)
    let ends: Vec<(&str, (f64, f64), (f64, f64))> = (0..6).map(|k| ("M", (1.0 + 2.0 * k as f64, 3.0), (2.0 + 2.0 * k as f64, 7.0))).collect();
    let m = model(&ends);
    let mut s = spec(&["M"], &[0, 3], json!({}));
    s["params"]["max_expand"] = json!(40000);
    // counted with the estimate of that time (the bounding box alone); with the way inside the outline the eleven
    // joins take a fraction of it and the test would pass with the budget on the sum too
    let (sol, log) = run_env("manyjoin", &m, &s, &[("PCBR_NO_GEO", "1")]);
    assert!(sol["nets"][0]["routed"].as_bool().unwrap(), "{log}");
    assert!(!log.contains("PCBR_BUDGET_ENDS"), "no search of this net ends on the budget:\n{log}");
}

#[test]
fn a_net_with_pads_all_around_is_not_searched_like_a_flood() {
    // four pads in the board's corners: the bounding box of the pads still to join is the whole board, so the distance
    // to it is 0 everywhere and each join was a flood (30 000 steps for the three; board G: BUCK33_PGOOD, 15 pads,
    // every search ended on the budget in the FPGA block). With the way to the nearest pad: 2 200 steps
    let pts = [(1.0, 1.0), (13.0, 1.0), (13.0, 11.0), (1.0, 11.0)];
    let mut m = model(&[]);
    for (k, p) in pts.iter().enumerate() {
        m["pads"].as_array_mut().unwrap().push(json!({"ref": format!("U{k}"), "num": "1", "net": "N", "pos": [p.0, p.1], "layers": [0],
            "polys": [[[0], [sq(p.0, p.1, 0.3)]]], "drill": null}));
    }
    let mut s = spec(&["N"], &[0, 3], json!({}));
    s["params"]["max_expand"] = json!(6000);
    let (sol, log) = run_raw("corners", &m, &s);
    assert!(sol["nets"][0]["routed"].as_bool().unwrap(), "{log}");
    assert!(!log.contains("PCBR_BUDGET_ENDS"), "no search of this net ends on the budget:\n{log}");
    let (sol, _) = run_env("corners_box", &m, &s, &[("PCBR_NO_GEO", "1")]);
    assert!(!sol["nets"][0]["routed"].as_bool().unwrap(), "the test's budget does not tell the two estimates apart any more");
}

#[test]
fn a_window_across_a_cut_out_of_the_board_is_not_searched() {
    // a U-shaped board, the net's two pads on the two arms, 4 mm apart across the cut-out: the way is 18 mm around it.
    // The first windows (around the pads) hold no way at all; the map of the board's inside says so and their searches
    // are not run (they were floods of the whole window, 50 000 steps before the search that finds the way)
    let mut m = model(&[("N", (5.0, 1.5), (9.0, 1.5))]);
    m["outline"] = json!([[[0.0, 0.0], [6.0, 0.0], [6.0, 9.0], [8.0, 9.0], [8.0, 0.0], [14.0, 0.0], [14.0, 12.0], [0.0, 12.0]]]);
    let s = spec(&["N"], &[0, 3], json!({}));
    let (sol, log) = run_env("notch", &m, &s, &[("PCBR_TRACE", "1")]);
    assert!(sol["nets"][0]["routed"].as_bool().unwrap(), "{log}");
    assert!(log.contains("-> false (0 expansions)"), "a window with no way inside the outline costs no step:\n{log}");
    assert!(!log.lines().any(|l| l.contains("trace N") && l.contains("-> false") && !l.contains("(0 expansions)")), "{log}");
    let len = sol["length_mm"].as_f64().unwrap();
    assert!((17.0..19.5).contains(&len), "around the cut-out: {len} mm");
}

#[test]
fn a_via_keep_out_area_keeps_the_whole_via_out_not_its_middle() {
    // A starts on F.Cu and ends on B.Cu, so it needs a via (0.45 mm); two areas "no vias" cover the board but for a strip
    // around x = 7. KiCad's DRC: no copper of the via inside an area. In a 0.3 mm strip only the via's middle has room:
    // no via, A stays open. In a 0.6 mm strip the whole via has room: it goes there
    let mut m = model(&[("A", (3.0, 6.0), (11.0, 6.0))]);
    m["pads"][1]["layers"] = json!([3]);
    m["pads"][1]["polys"] = json!([[[3], [sq(11.0, 6.0, 0.3)]]]);
    for (strip, fits) in [(0.3, false), (0.6, true)] {
        let (x0, x1) = (7.0 - strip / 2.0, 7.0 + strip / 2.0);
        let area = |a: f64, b: f64| json!({"net": "", "layers": [0], "keepout": {"tracks": false, "vias": true, "pours": false},
            "outline": [[[a, 0.0], [b, 0.0], [b, 12.0], [a, 12.0]]], "filled": {}});
        m["zones"] = json!([area(0.0, x0), area(x1, 14.0)]);
        let (sol, log) = run_raw("via_area", &m, &spec(&["A"], &[0, 3], json!({})));
        let a = net(&sol, "A");
        assert_eq!(a["routed"].as_bool().unwrap(), fits, "strip {strip} mm:\n{log}");
        for v in a["vias"].as_array().unwrap() {
            let x = v[0].as_f64().unwrap();
            assert!(x - 0.225 > x0 - 1e-6 && x + 0.225 < x1 + 1e-6, "strip {strip} mm: via at x {x} reaches into an area");
        }
    }
}

#[test]
fn a_keep_out_for_tracks_alone_lets_vias_through() {
    // X's pad A sits in a closed room on F.Cu (the test rooms above), so its way out is a via inside the room. A rule
    // area "no tracks, vias allowed" on In1.Cu covers the room and 1 mm round it; In1 and B are routing layers. The
    // via inside the room has to stay possible (the area was stamped like copper and kept every via out: X open), and
    // no track of X may lie on In1 inside the area - the route leaves on B
    let mut m = model(&[("X", (5.6, 6.0), (7.0, 9.5))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, r) in [rect(4.6, 6.5, 9.4, 6.9), rect(4.6, 5.1, 9.4, 5.5), rect(4.6, 5.5, 5.0, 6.5), rect(9.0, 5.5, 9.4, 6.5)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    let area = rect(3.6, 4.1, 10.4, 7.9);
    m["zones"] = json!([{"net": "", "layers": [1], "keepout": {"tracks": true, "vias": false, "pours": false}, "outline": [area], "filled": {}}]);
    let s = spec(&["X"], &[0, 1, 3], json!({}));
    let (sol, log) = run_raw("keep_tracks", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "the via in the room is possible:\n{log}");
    let vias = x["vias"].as_array().unwrap();
    assert!(vias.iter().any(|v| { let (vx, vy) = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap()); vx > 5.0 && vx < 9.0 && vy > 5.5 && vy < 6.5 }), "a via inside the room: {vias:?}");
    for sg in x["segments"].as_array().unwrap() {
        if sg[0].as_u64() == Some(1) {
            for (px, py) in [(sg[1].as_f64().unwrap(), sg[2].as_f64().unwrap()), (sg[3].as_f64().unwrap(), sg[4].as_f64().unwrap())] {
                assert!(!(px > 3.6 && px < 10.4 && py > 4.1 && py < 7.9), "a track on In1 inside the keep-out: {sg}");
            }
        }
    }
    // the same area with vias kept out too: X has no way (the room's only exit is a via)
    m["zones"][0]["keepout"]["vias"] = json!(true);
    let (sol, _) = run_raw("keep_both", &m, &s);
    assert!(!net(&sol, "X")["routed"].as_bool().unwrap(), "with vias kept out the room has no exit");
}

#[test]
fn a_net_kept_off_a_layer_does_not_start_on_it_from_its_own_via() {
    // X may use F.Cu and B.Cu only (nets[].layers). Its pad A has a fixed via beside it, so X's copper is on In1 too;
    // a wall on F lies between its pads and In1 is the cheap layer. The search started on the via's In1 copper and
    // walked the whole way there (the list was checked on via steps and targets only): no track of X may be on In1
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["vias"] = json!([["X", 3.8, 6.0, 0.45, 0.25, 0, 3]]);
    m["tracks"] = json!([["X", 0, 3.0, 6.0, 3.8, 6.0, 0.15]]);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "W0", "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0],
                                                  "polys": [[[0], [rect(6.8, 0.6, 7.2, 11.4)]]], "drill": null}));
    let mut s = spec(&["X"], &[0, 1, 3], json!({"layer_cost": [1.0, 0.2, 1.0]}));
    s["nets"][0]["layers"] = json!([0, 3]);
    let (sol, log) = run_raw("layer_list", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "X has a way on B.Cu:\n{log}");
    let on = |l: u64| x["segments"].as_array().unwrap().iter().filter(|sg| sg[0].as_u64() == Some(l)).count();
    assert_eq!(on(1), 0, "no track on In1.Cu, which X's list leaves out: {}", x["segments"]);
    assert!(on(3) > 0, "the way round the wall is on B.Cu: {}", x["segments"]);
    // without the list the cheap layer is taken (the test would pass on a board where In1 is no way at all)
    s["nets"][0]["layers"] = json!([]);
    let (sol, _) = run_raw("layer_list_free", &m, &s);
    let x = net(&sol, "X");
    assert!(x["segments"].as_array().unwrap().iter().any(|sg| sg[0].as_u64() == Some(1)), "with every layer allowed X takes In1: {}", x["segments"]);
}

#[test]
fn a_pad_on_a_layer_off_its_net_s_list_gets_its_way_to_a_via_and_no_more() {
    // X may use In1.Cu only (nets[].layers). Each of its pads on F.Cu has a small via in it; F.Cu is the cheap layer.
    // A pad's rim round its via is copper on F.Cu alone, so the search starts there too (a pad's way to a via) - and
    // walked all the way to the other pad on F.Cu: the list was looked at on via steps, targets and starts only
    // (board G: R1_LVDS_D1_N, In7 only, 65 mm on F.Cu from the FPGA's ball to the radar chip's, its mate on In7,
    // and the pair counted as routed - in the gates and on the routed build 10 board). On a layer off its list a net
    // stays within its neck's length (0.5 mm here) of its own copper
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["vias"] = json!([["X", 3.0, 6.0, 0.25, 0.15, 0, 3], ["X", 11.0, 6.0, 0.25, 0.15, 0, 3]]);
    let mut s = spec(&["X"], &[0, 1], json!({"layer_cost": [0.2, 1.0]}));
    s["nets"][0]["layers"] = json!([1]);
    let on = |x: &Value, l: u64| -> f64 {
        x["segments"].as_array().unwrap().iter().filter(|sg| sg[0].as_u64() == Some(l)).map(|sg| {
            let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
            (v[3] - v[1]).hypot(v[4] - v[2])
        }).sum()
    };
    let (sol, log) = run_raw("off_list", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "X has a way on In1.Cu from via to via:\n{log}");
    assert!(on(x, 0) <= 1.2, "{:.2} mm of X on F.Cu, which its list leaves out: {}", on(x, 0), x["segments"]);
    assert!(on(x, 1) >= 6.0, "X runs on In1.Cu: {}", x["segments"]);
    // without the list the cheap layer is taken (the test would pass on a board where F.Cu is no way at all)
    s["nets"][0]["layers"] = json!([]);
    let (sol, _) = run_raw("off_list_free", &m, &s);
    assert!(on(net(&sol, "X"), 0) >= 6.0, "with every layer allowed X takes F.Cu: {}", net(&sol, "X")["segments"]);
}

/// the smallest gap (mm) between a net's new tracks and a point's disk of radius r (copper edge to disk edge)
fn gap_to_disk(x: &Value, c: (f64, f64), r: f64) -> f64 {
    let mut best = f64::INFINITY;
    for sg in x["segments"].as_array().unwrap() {
        let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
        for i in 0..=200 {
            let t = i as f64 / 200.0;
            let (px, py) = (v[1] + t * (v[3] - v[1]), v[2] + t * (v[4] - v[2]));
            best = best.min((px - c.0).hypot(py - c.1) - v[5] / 2.0 - r);
        }
    }
    best
}

/// the smallest gap (mm) between a net's new tracks and a rectangle of copper (copper edge to copper edge)
fn gap_to_rect(x: &Value, r: (f64, f64, f64, f64)) -> f64 {
    let mut best = f64::INFINITY;
    for sg in x["segments"].as_array().unwrap() {
        let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
        for i in 0..=200 {
            let t = i as f64 / 200.0;
            let (px, py) = (v[1] + t * (v[3] - v[1]), v[2] + t * (v[4] - v[2]));
            let (dx, dy) = ((r.0 - px).max(px - r.2).max(0.0), (r.1 - py).max(py - r.3).max(0.0));
            best = best.min(dx.hypot(dy) - v[5] / 2.0);
        }
    }
    best
}

#[test]
fn a_route_starts_where_its_track_fits_not_at_the_rim_of_its_pad() {
    // X's pad A is a strip 0.08 mm wide (x 2.96..3.04, y 5.7..6.3), its other pad lies to the right and lower. W's
    // copper stands 0.1 mm left of the strip's lower part (up to y 6.05). The cheapest start is the strip's lowest
    // cell - where the 0.15 mm track's end stands 0.035 mm out of the strip on W's side, 0.065 mm from W (clearance
    // 0.1). No step leads to a start cell, so no check saw it. The route starts at the strip's top, where it fits.
    // (The search starts from the net's largest piece of copper: the other pad is one cell small, so that is the strip)
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 5.0))]);
    m["pads"][0]["polys"] = json!([[[0], [rect(2.96, 5.7, 3.04, 6.3)]]]);
    m["pads"][1]["polys"] = json!([[[0], [sq(11.0, 5.0, 0.03)]]]);
    let w = (2.4, 5.5, 2.86, 6.05);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "W0", "num": "1", "net": "W", "pos": [2.63, 5.775], "layers": [0],
                                                  "polys": [[[0], [rect(w.0, w.1, w.2, w.3)]]], "drill": null}));
    let s = spec(&["X"], &[0], json!({}));
    let (sol, log) = run_raw("rim_start", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "X has a way:\n{log}");
    let gap = gap_to_rect(x, w);
    assert!(gap >= 0.1 - 1e-9, "X's track is {gap:.4} mm from W's copper, the clearance is 0.1: {}", x["segments"]);
    assert!(!log.contains("PCBR_RIM_STARTS"), "the strip has cells where the track fits:\n{log}");
    // with W along the whole strip no cell of it fits the track: the route is made as before, and the log says that
    // its start does not fit (a track wider than its pad beside other copper: the board's to solve)
    let w = (2.4, 5.5, 2.86, 6.5);
    let n = m["pads"].as_array().unwrap().len();
    m["pads"][n - 1]["polys"] = json!([[[0], [rect(w.0, w.1, w.2, w.3)]]]);
    let (sol, log) = run_raw("rim_start_none", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "X is routed as before:\n{log}");
    assert!(log.contains("PCBR_RIM_STARTS 1 nets") && sol["rim_starts"] == json!(["X"]), "the start that does not fit is named:\n{log}");
}

#[test]
fn a_track_keeps_the_hole_clearance_from_a_via_with_a_small_ring() {
    // W's via beside X's straight way: pad 0.3, hole 0.25 (ring 0.025). Clearance 0.1 from the pad leaves 0.125 mm to
    // the hole; the board's hole clearance is 0.2. The way passed 0.125 mm from the pad = 0.15 from the hole
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["vias"] = json!([["W", 7.0, 6.35, 0.3, 0.25, 0, 3]]);
    let s = spec(&["X"], &[0], json!({}));
    let (sol, log) = run_raw("hole_clr", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "X has a way:\n{log}");
    let gap = gap_to_disk(x, (7.0, 6.35), 0.125);
    assert!(gap >= 0.2 - 1e-9, "X's track is {gap:.4} mm from the hole of W's via, the hole clearance is 0.2: {}", x["segments"]);
    // the net's own via is no obstacle: with the same via on X, on the way, the track runs into it
    m["vias"] = json!([["X", 7.0, 6.0, 0.3, 0.25, 0, 3]]);
    let (sol, log) = run_raw("hole_clr_own", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "X runs through its own via:\n{log}");
    assert!(gap_to_disk(x, (7.0, 6.0), 0.125) < 0.0, "X's track meets its own via's hole: {}", x["segments"]);
}

#[test]
fn the_hole_clearance_is_exact_a_pair_s_width_still_passes_between_two_escape_vias() {
    // two vias 0.25 / 0.15 of other nets 0.8 mm apart (a BGA's escape vias), clearance 0.09, hole clearance 0.15: a
    // 0.34 mm track - the envelope of an LVDS pair - passes between them 0.105 mm from each ring = 0.155 from each
    // hole. With the raster margin (quant 0.008) on top of the hole clearance it had no way (board G n27b9j)
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["rules"]["clearance"] = json!(0.09);
    m["rules"]["hole_clearance"] = json!(0.15);
    m["vias"] = json!([["W", 7.0, 5.6, 0.25, 0.15, 0, 3], ["V", 7.0, 6.4, 0.25, 0.15, 0, 3]]);
    // walls of other copper above and below: the only way is between the two vias
    for (k, r) in [rect(6.9, 0.3, 7.1, 5.5), rect(6.9, 6.5, 7.1, 11.7)].into_iter().enumerate() {
        m["pads"].as_array_mut().unwrap().push(json!({"ref": format!("W{k}"), "num": "1", "net": if k == 0 { "W" } else { "V" }, "pos": [7.0, 6.0], "layers": [0],
                                                      "polys": [[[0], [r]]], "drill": null}));
    }
    let mut s = spec(&["X"], &[0], json!({"clearance": 0.09}));
    s["nets"][0]["width"] = json!(0.34);
    let (sol, log) = run_raw("hole_exact", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "0.34 mm passes between the two vias:\n{log}");
    let gap = gap_to_disk(x, (7.0, 5.6), 0.075).min(gap_to_disk(x, (7.0, 6.4), 0.075));
    assert!(gap >= 0.15 - 1e-9, "and keeps the hole clearance: {gap:.4} mm for 0.15: {}", x["segments"]);
}

#[test]
fn a_track_keeps_the_edge_clearance_from_an_unplated_slot() {
    // an unplated slot is milled like the board's outline: KiCad's DRC asks the edge clearance of it (here 0.5), a
    // drilled hole asks the hole clearance (0.2). The slot 0.8 x 0.6 lies above X's straight way, its rim 0.375 mm from
    // the track: enough for a hole, not for an edge
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["rules"]["edge_clearance"] = json!(0.5);
    let hole = |d: [f64; 2]| json!({"ref": "H1", "num": "", "net": "", "pos": [7.0, 6.75], "layers": [0, 1, 2, 3], "polys": [], "drill": d, "plated": false});
    m["pads"].as_array_mut().unwrap().push(hole([0.8, 0.6]));
    let s = spec(&["X"], &[0], json!({}));
    let (sol, log) = run_raw("slot_edge", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "X has a way round the slot:\n{log}");
    // the slot is the track of a 0.6 mm cutter from (6.9, 6.75) to (7.1, 6.75)
    let gap = gap_to_disk(x, (6.9, 6.75), 0.3).min(gap_to_disk(x, (7.0, 6.75), 0.3)).min(gap_to_disk(x, (7.1, 6.75), 0.3));
    assert!(gap >= 0.5 - 1e-9, "X's track is {gap:.4} mm from the slot, the edge clearance is 0.5: {}", x["segments"]);
    // a round unplated hole of the slot's length is drilled: the hole clearance is all it asks, and the way passes
    // nearer than an edge would let it
    let n = m["pads"].as_array().unwrap().len();
    m["pads"][n - 1] = hole([0.8, 0.8]);
    let (sol, log) = run_raw("slot_round", &m, &s);
    let x = net(&sol, "X");
    assert!(x["routed"].as_bool().unwrap(), "X passes the round hole:\n{log}");
    let gap = gap_to_disk(x, (7.0, 6.75), 0.4);
    assert!(gap >= 0.2 - 1e-9 && gap < 0.5, "X's track passes the drilled hole at {gap:.4} mm (hole clearance 0.2, edge clearance 0.5): {}", x["segments"]);
}

#[test]
fn an_escape_via_the_route_did_not_take_is_dropped() {
    // the build put a via into X's pad A; the route runs on F.Cu alone. The via joins nothing (KiCad's DRC: "via is not
    // connected or connected on only one layer") and is a hole in every plane it passes: listed in drop_vias
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["vias"] = json!([["X", 3.0, 6.0, 0.45, 0.25, 0, 3]]);
    let s = spec(&["X"], &[0, 3], json!({}));
    let (sol, log) = run_raw("unused_via", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "X has a way:\n{log}");
    assert_eq!(sol["drop_vias"], json!([["X", 3.0, 6.0]]), "the unused via in pad A is dropped:\n{log}");
    // with a wall on F.Cu the way is on B.Cu, through that via: it stays
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "W0", "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0],
                                                  "polys": [[[0], [rect(6.8, 0.6, 7.2, 11.4)]]], "drill": null}));
    let (sol, log) = run_raw("used_via", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "X has a way on B.Cu:\n{log}");
    assert_eq!(sol["drop_vias"], json!([]), "the via the route takes stays:\n{log}");
    // a net with a zone keeps a via that misses it: the zone has to reach it (the report says where it does not)
    let n = m["pads"].as_array().unwrap().len();
    m["pads"].as_array_mut().unwrap().remove(n - 1);
    m["zones"] = json!([{"net": "X", "layers": [3], "keepout": null, "outline": [rect(8.0, 2.0, 12.0, 10.0)], "filled": {}, "min_width": 0.2, "pad_conn": "solid"}]);
    let (sol, log) = run_raw("zoned_via", &m, &s);
    assert_eq!(sol["drop_vias"], json!([]), "a net with a zone keeps its vias:\n{log}");
}

#[test]
fn with_refill_pours_off_a_pour_in_pieces_gets_no_track() {
    // P's pour on F.Cu holds its two pads and gives way to tracks (yield_nets). X runs straight across it, top to
    // bottom: the refill leaves the pour in two pieces. The refill rounds join them with a track round X over B.Cu;
    // with PCBR_REFILL_POURS=0 they leave them (the flow shapes its areas itself) and the solution says so
    let mut m = model(&[("X", (7.0, 2.0), (7.0, 10.0)), ("P", (2.5, 6.0), (11.5, 6.0))]);
    let pour = rect(1.0, 4.0, 13.0, 8.0);
    m["zones"] = json!([{"net": "P", "layers": [0], "keepout": null, "outline": [pour], "filled": {"0": [pour]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let s = spec(&["X", "P"], &[0, 3], json!({"yield_nets": ["P"]}));
    let (sol, log) = run_raw("pour_rejoin", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "X crosses the pour:\n{log}");
    assert!(log.contains("P (pour pieces)"), "the refill leaves P's pour in pieces:\n{log}");
    assert!(!net(&sol, "P")["segments"].as_array().unwrap().is_empty(), "the rounds join the pieces with a track:\n{log}");
    assert_eq!(sol["predicted_unjoined"], json!([]), "{log}");
    let (sol, log) = run_env("pour_left", &m, &s, &[("PCBR_REFILL_POURS", "0")]);
    assert!(sol["nets"].as_array().unwrap().iter().all(|n| n["name"] != "P" || n["segments"].as_array().unwrap().is_empty()), "no track for P:\n{log}");
    assert_eq!(sol["predicted_unjoined"], json!(["P (pour pieces)"]), "and the pieces are reported:\n{log}");
}

/// PCBR_REFILL_CHECK: the log of the refill predicted for a finished solution (nothing is routed or written)
fn refill_check(name: &str, m: &Value, s: &Value, sol: &Value) -> String {
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_{}_{}", name, std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, cp) = (dir.join("model.json"), dir.join("spec.json"), dir.join("checked.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    std::fs::write(&cp, sol.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &dir.join("unused.json")])
        .env("PCBR_REFILL_CHECK", &cp).output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "pcbr failed:\n{log}");
    assert!(!dir.join("unused.json").exists(), "the check writes no solution");
    std::fs::remove_dir_all(&dir).ok();
    log
}

/// a GND pad at (6, 6) with a via in it, a GND plane on In1.Cu, and other nets' vias at `others` (the solution checked)
fn plane_pad_case(others: &[(f64, f64)]) -> (Value, Value, Value) {
    // a second GND pad with its via far off keeps the plane itself (a fill no copper of its net touches is removed)
    let mut m = model(&[]);
    m["pads"] = json!([{"ref": "G0", "num": "1", "net": "GND", "pos": [6.0, 6.0], "layers": [0], "polys": [[[0], [sq(6.0, 6.0, 0.2)]]], "drill": null},
                       {"ref": "G1", "num": "1", "net": "GND", "pos": [10.0, 9.0], "layers": [0], "polys": [[[0], [sq(10.0, 9.0, 0.2)]]], "drill": null}]);
    m["fps"] = json!([{"ref": "G0", "pos": [6.0, 6.0], "side": "F"}, {"ref": "G1", "pos": [10.0, 9.0], "side": "F"}]);
    let plane = rect(1.0, 1.0, 13.0, 11.0);
    m["zones"] = json!([{"net": "GND", "layers": [1], "keepout": null, "outline": [plane], "filled": {"1": [plane]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let s = spec(&[], &[0, 3], json!({"planes": ["GND"]}));
    let mut nets = vec![json!({"name": "GND", "routed": true, "segments": [], "vias": [[6.0, 6.0], [10.0, 9.0]], "tvias": []})];
    for (k, (x, y)) in others.iter().enumerate() {
        nets.push(json!({"name": format!("N{k}"), "routed": true, "segments": [], "vias": [[x, y]], "tvias": []}));
    }
    let sol = json!({"nets": nets, "via_types": [{"d": 0.45, "drill": 0.25, "top": 0, "bottom": 3}], "drop_tracks": [], "drop_vias": []});
    (m, s, sol)
}

#[test]
fn the_refill_check_says_which_plane_pad_other_vias_cut_off_and_by_what() {
    // six vias of other nets stand 0.6 mm round the GND pad's via: their clearance holes in the plane (0.325 mm) join
    // into a ring, the copper inside is cut off from the plane. The check names the pad, where its via's centre lies
    // and the nets whose holes stand beside it
    let ring: Vec<(f64, f64)> = (0..6).map(|k| { let a = k as f64 * std::f64::consts::FRAC_PI_3; (6.0 + 0.6 * a.cos(), 6.0 + 0.6 * a.sin()) }).collect();
    let (m, s, sol) = plane_pad_case(&ring);
    let log = refill_check("refill_cut", &m, &s, &sol);
    assert!(log.contains("refill predicted: 1 pieces still not joined [\"G0.1\"]"), "the pad is named:\n{log}");
    let why = log.lines().find(|l| l.contains("WHY not joined G0.1 (GND)")).unwrap_or_else(|| panic!("a WHY line for the pad:\n{log}"));
    assert!(why.contains("via (6.000, 6.000)") && !why.contains("its centre in the plane's largest part"), "where the via's centre lies: {why}");
    assert!((0..6).all(|k| why.contains(&format!("N{k} 0.60 mm"))), "the six nets beside it: {why}");
    assert!(log.contains("PCBR_REFILL_CHECK 1 pieces not joined"), "{log}");
}

#[test]
fn a_plane_via_with_copper_on_four_sides_only_is_joined() {
    // four vias of other nets 0.6 mm north, south, east and west of the pad's via: of the 8 points round it only the
    // 4 diagonal ones are in the plane (the old test wanted 5 and called the pad not joined), but 0.2 mm webs lead out
    // between the holes and the via's centre lies in the plane's largest part - joined, as KiCad's refill has it
    let (m, s, sol) = plane_pad_case(&[(6.6, 6.0), (5.4, 6.0), (6.0, 6.6), (6.0, 5.4)]);
    let log = refill_check("refill_four", &m, &s, &sol);
    assert!(log.contains("refill predicted: every pour and plane piece joined") && log.contains("PCBR_REFILL_CHECK 0 pieces not joined"), "{log}");
}

#[test]
fn a_track_drawn_at_its_neck_is_widened_to_what_fits() {
    // X (width 1.0, neck 0.3, neck_len 5: its whole way lies in its neck zone) goes through a corridor 0.9 mm wide and
    // 6 mm long between two walls across the board (on both layers): its only way. The full width does not fit there,
    // so the search draws the neck: 0.3 mm over 6 mm. A 0.6 mm track fits (0.45 mm to each wall): the end of the run
    // widens the stretch
    let mut m = model(&[("X", (2.5, 6.0), (11.5, 6.0))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, r) in [rect(4.0, 0.6, 10.0, 5.55), rect(4.0, 6.45, 10.0, 11.4)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0, 3], "polys": [[[0, 3], [r]]], "drill": null}));
    }
    let mut s = spec(&["X"], &[0, 3], json!({}));
    s["nets"][0] = json!({"name": "X", "width": 1.0, "neck": 0.3, "neck_len": 5.0});
    // mm of X's track inside the corridor (x 4.5 .. 9.5) by width: (at the neck, at 0.5 mm or more)
    let in_corridor = |sol: &Value| -> (f64, f64) {
        let (mut neck, mut wide) = (0.0, 0.0);
        for sg in net(sol, "X")["segments"].as_array().unwrap() {
            let v: Vec<f64> = (1..6).map(|k| sg[k].as_f64().unwrap()).collect();
            let (x0, x1) = (v[0].min(v[2]).max(4.5), v[0].max(v[2]).min(9.5));
            if x1 > x0 && (v[1] - 6.0).abs() < 0.4 && (v[3] - 6.0).abs() < 0.4 {
                if v[4] < 0.35 { neck += x1 - x0 } else if v[4] >= 0.5 - 1e-9 { wide += x1 - x0 }
            }
        }
        (neck, wide)
    };
    let (sol, log) = run_raw("widen", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "{log}");
    let (neck, wide) = in_corridor(&sol);
    assert!(neck < 0.3 && wide > 4.5, "the corridor is drawn at what fits, not at the neck: {neck:.2} mm at the neck, {wide:.2} mm at 0.5 or more\n{}\n{log}", net(&sol, "X")["segments"]);
    assert!(log.contains("widened: "), "the log says what was widened:\n{log}");
    // the search's own result, without the widening: the neck all along
    let (sol, _) = run_env("widen_off", &m, &s, &[("PCBR_NO_WIDEN", "1")]);
    let (neck, wide) = in_corridor(&sol);
    assert!(neck > 4.5 && wide < 0.3, "without the widening the corridor is at the neck: {neck:.2} / {wide:.2}: {}", net(&sol, "X")["segments"]);
    // X as an early net (spec `early`: routed before the others, kept as segments): widened all the same. The widening
    // saw the nets of phase 1 only - and a board's supply links are its early nets (board G n27b9l: R2_1V0 at
    // 0.30 mm over 9.8 mm beside room for 0.5 to 3.0)
    s["early"] = json!(["X"]);
    let (sol, log) = run_raw("widen_early", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "{log}");
    let (neck, wide) = in_corridor(&sol);
    assert!(neck < 0.3 && wide > 4.5, "an early net's corridor is drawn at what fits too: {neck:.2} mm at the neck, {wide:.2} mm at 0.5 or more\n{}\n{log}", net(&sol, "X")["segments"]);
    let (sol, _) = run_env("widen_early_off", &m, &s, &[("PCBR_NO_WIDEN", "1")]);
    let (neck, wide) = in_corridor(&sol);
    assert!(neck > 4.5 && wide < 0.3, "and at the neck without the widening: {neck:.2} / {wide:.2}: {}", net(&sol, "X")["segments"]);
    // the stop after phase 0b (PCBR_STOP_AFTER=0b): a flow takes its supply links from this solution and places them
    // as fixed copper, so the early nets are written finished here as well - widened, and the same-net pass run on
    // them (a board's link router: every link kept its neck along the whole neck zone, and a U-turn's slot 0.2 mm
    // across stayed, because both steps came only at the end of a full run)
    s["same_net_spacing"] = json!(0.25);
    let (sol, log) = run_env("widen_early_0b", &m, &s, &[("PCBR_STOP_AFTER", "0b")]);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "{log}");
    let (neck, wide) = in_corridor(&sol);
    assert!(neck < 0.3 && wide > 4.5, "the stop after 0b writes an early net at what fits: {neck:.2} mm at the neck, {wide:.2} mm at 0.5 or more\n{}\n{log}", net(&sol, "X")["segments"]);
    assert!(log.contains("widened: "), "{log}");
    assert!(log.contains("same-net spacing 0.25 mm (same_net_spacing): 0 slots"), "the same-net pass ran on the early nets:\n{log}");
    assert!(sol["same_net"]["filled"].as_array().unwrap().is_empty() && sol["same_net"]["left"].as_array().unwrap().is_empty(), "{}", sol["same_net"]);
    let (sol, _) = run_env("widen_early_0b_off", &m, &s, &[("PCBR_STOP_AFTER", "0b"), ("PCBR_NO_WIDEN", "1")]);
    let (neck, wide) = in_corridor(&sol);
    assert!(neck > 4.5 && wide < 0.3, "and at the neck with PCBR_NO_WIDEN: {neck:.2} / {wide:.2}: {}", net(&sol, "X")["segments"]);
}

#[test]
fn a_current_carrying_track_keeps_its_width_rather_than_hug_a_wall_at_its_neck() {
    // X (width 1.0, neck 0.3, neck_len 5) has a wall between its pads with a 0.9 mm gap in it and free board round it.
    // A step at the neck cost what a step at the width cost, so X went along the wall 0.3 mm from it at its neck (6 mm
    // of 0.3 mm track) where 0.3 mm farther out its full width fits. With the neck priced by its resistance (3.3 x)
    // the way keeps its width: next to nothing of it is at the neck
    let mut m = model(&[("X", (2.5, 6.0), (11.5, 6.0))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, r) in [rect(4.0, 4.6, 10.0, 5.55), rect(4.0, 6.45, 10.0, 7.4)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0, 3], "polys": [[[0, 3], [r]]], "drill": null}));
    }
    let mut s = spec(&["X"], &[0, 3], json!({}));
    s["nets"][0] = json!({"name": "X", "width": 1.0, "neck": 0.3, "neck_len": 5.0});
    let at_neck = |sol: &Value| -> f64 {
        net(sol, "X")["segments"].as_array().unwrap().iter().filter(|sg| sg[5].as_f64().unwrap() < 0.95)
            .map(|sg| (sg[3].as_f64().unwrap() - sg[1].as_f64().unwrap()).hypot(sg[4].as_f64().unwrap() - sg[2].as_f64().unwrap())).sum()
    };
    let (sol, log) = run_raw("neck_cost", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "{log}");
    assert!(at_neck(&sol) < 1.0, "X keeps its width round the wall: {:.2} mm under it: {}", at_neck(&sol), net(&sol, "X")["segments"]);
    // as it was (the neck for free, no widening): mm at the neck along the wall or through the gap
    let (sol, _) = run_env("neck_free", &m, &s, &[("PCBR_NECK_COST", "0"), ("PCBR_NO_WIDEN", "1")]);
    assert!(at_neck(&sol) > 4.0, "with the neck for free X runs narrow: {:.2} mm: {}", at_neck(&sol), net(&sol, "X")["segments"]);
}

#[test]
fn a_net_an_early_net_walls_in_is_routed_with_it() {
    // the room of the test above, no pair: the early net E runs on B.Cu from x = 1 to x = 13 straight under the room's
    // middle line and takes every spot for X's via. E is fixed before X is routed, so X stays open unless it goes
    // along while E is routed
    let mut m = model(&[("X", (5.6, 6.0), (7.0, 9.5))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, x) in [1.0, 13.0].into_iter().enumerate() {
        pads.push(json!({"ref": format!("J{k}"), "num": "1", "net": "E", "pos": [x, 6.0], "layers": [3], "polys": [[[3], [sq(x, 6.0, 0.3)]]], "drill": null}));
    }
    for (k, r) in [rect(4.6, 6.5, 9.4, 6.9), rect(4.6, 5.1, 9.4, 5.5), rect(4.6, 5.5, 5.0, 6.5), rect(9.0, 5.5, 9.4, 6.5)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    let s = spec(&["E", "X"], &[0, 3], json!({"early": ["E"]}));
    let (sol, log) = run_raw("early_wall", &m, &s);
    assert!(log.contains("against the routed members and early nets"), "{log}");
    assert!(log.contains("1 walled in by them [\"X\"]"), "E's first route runs under the room and walls X in:\n{log}");
    assert!(log.contains("phase 0b round 1 again (pass 2)"), "{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    assert!(log.contains("0 have no path past the routed pairs and early nets"), "{log}");
    // E kept on B.Cu (nets[].layers) and its way there narrowed to a corridor 0.8 mm high under the room: E fits, X's
    // via fits, the two side by side do not. X stays walled in; with PCBR_STOP_NO_WAY=1 the run ends there (exit code
    // 3) and writes no solution
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, r) in [rect(0.3, 0.3, 13.7, 5.6), rect(0.3, 6.4, 13.7, 11.7)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("B{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [3], "polys": [[[3], [r]]], "drill": null}));
    }
    let mut s = s;
    s["nets"][0]["layers"] = json!([3]);
    let (sol, log) = run_raw("early_wall_tight", &m, &s);
    assert!(log.contains("1 have no path past the routed pairs and early nets [\"X\"]"), "{log}");
    assert!(!net(&sol, "X")["routed"].as_bool().unwrap() && net(&sol, "E")["routed"].as_bool().unwrap(), "E is routed, X is open:\n{log}");
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_early_wall_stop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env("PCBR_STOP_NO_WAY", "1").output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(3), "the run stops:\n{log}");
    assert!(log.contains("PCBR_NO_WAY 1 nets have no path past the routed pairs and early nets [\"X\"]"), "{log}");
    assert!(!op.exists(), "no solution is written");
    // PCBR_STOP_AFTER=gate, the check before a long run: the same stop for this spec ...
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env("PCBR_STOP_AFTER", "gate").output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(3), "the gate refuses the spec:\n{log}");
    assert!(log.contains("PCBR_NO_WAY 1 nets") && !log.contains("PCBR_GATE_OK") && !op.exists(), "{log}");
    // ... and with E free to change layers again (the first half's spec) it passes, before phase 1 and without a solution
    s["nets"][0]["layers"] = json!([]);
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env("PCBR_STOP_AFTER", "gate").output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(0), "the gate passes:\n{log}");
    assert!(log.contains("PCBR_GATE_OK") && !log.contains("PCBR_DONE") && !op.exists(), "{log}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_net_with_no_path_on_the_bare_board_is_named_in_the_log() {
    // Y's pad A lies in a closed room on F.Cu with a plate of another net under the whole room on B.Cu: no track out
    // and no spot for a via, with or without the pair. The check against the pair plans has to say so by name
    // (a count alone sends the reader looking through 400 nets)
    let mut m = model(&[("Y", (5.6, 2.5), (7.0, 9.5))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (net, x, y)) in [("DP", 1.0, 5.6), ("DN", 1.0, 6.4), ("DP", 13.0, 5.6), ("DN", 13.0, 6.4)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("J{k}"), "num": "1", "net": net, "pos": [x, y], "layers": [3], "polys": [[[3], [sq(x, y, 0.3)]]], "drill": null}));
    }
    for (k, r) in [rect(4.6, 3.0, 9.4, 3.4), rect(4.6, 1.6, 9.4, 2.0), rect(4.6, 2.0, 5.0, 3.0), rect(9.0, 2.0, 9.4, 3.0)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 2.5], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    pads.push(json!({"ref": "W9", "num": "1", "net": "W", "pos": [7.0, 2.5], "layers": [3], "polys": [[[3], [rect(4.6, 1.6, 9.4, 3.4)]]], "drill": null}));
    let s = spec(&["DP", "DN", "Y"], &[0, 3], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.0, 0.15], "gap": [0.0, 0.15], "via_pitch": 0.8,
        "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    let (sol, log) = run_raw("pathless", &m, &s);
    // said before the plans are made (they can take a quarter of an hour on a real board), and again after them
    assert!(log.contains("phase 0: 1 nets tried alone on the fixed copper") && log.contains("1 with an island that has no path [\"Y\"]"), "{log}");
    assert!(log.contains("0 walled in by them [], 1 with an island that has no path on the fixed copper either [\"Y\"]"), "{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert_eq!(n["routed"].as_bool().unwrap(), n["name"] != "Y", "{}:\n{log}", n["name"]);
    }
    // PCBR_STOP_NO_WAY=1: the run ends there (exit code 3), names the net and writes no solution
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_pathless_stop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env("PCBR_STOP_NO_WAY", "1").output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(3), "the run stops:\n{log}");
    assert!(log.contains("PCBR_NO_WAY 1 nets have an island with no path on the fixed copper [\"Y\"]"), "{log}");
    assert!(!log.contains("groute iter") && !log.contains("tried alone against the pair plans"), "the run stops before the plans are made:\n{log}");
    assert!(!op.exists(), "no solution is written");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_neck_reaches_as_far_as_it_is_long_beyond_the_net_s_window() {
    // one routing layer; P's pads 3 mm apart at y = 9, between them a wall of another net from the top edge down to
    // y = 2.0 and from y = 1.2 to the bottom edge: the only way is the 0.8 mm gap at y = 1.6, 7 mm below the pads and
    // 4 mm outside the net's window (its pads' box + the 3 mm margin). A 0.4 mm neck fits the gap (0.616 with its
    // clearance), the 1.0 mm width does not (1.216). The neck is 9 mm long: the gap lies inside its zone. The zone
    // was a bitset over the search window, so a neck longer than the margin ended at the window (board G build 10:
    // R2_1V0, neck_len 6.05 mm, its narrow spot 4.8 mm from the pads and 0.3 mm outside the window - no path)
    let mut m = model(&[("P", (5.5, 9.0), (8.5, 9.0))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, r) in [rect(6.6, 2.0, 7.4, 11.9), rect(6.6, 0.1, 7.4, 1.2)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    let mut s = spec(&["P"], &[0], json!({}));
    s["nets"] = json!([{"name": "P", "width": 1.0, "neck": 0.4, "neck_len": 9.0}]);
    let (sol, log) = run_raw("neck_far", &m, &s);
    assert!(net(&sol, "P")["routed"].as_bool().unwrap(), "the gap is within the neck's length:\n{log}");
    let low = net(&sol, "P")["segments"].as_array().unwrap().iter().map(|g| g[2].as_f64().unwrap().min(g[4].as_f64().unwrap())).fold(f64::MAX, f64::min);
    assert!(low > 1.2 && low < 2.0, "the way goes through the gap: lowest point y = {low}\n{log}");
    // a neck that ends short of the gap: still no path
    s["nets"] = json!([{"name": "P", "width": 1.0, "neck": 0.4, "neck_len": 5.0}]);
    let (sol, log) = run_raw("neck_far_short", &m, &s);
    assert!(!net(&sol, "P")["routed"].as_bool().unwrap(), "5 mm of neck do not reach the gap:\n{log}");
}

#[test]
fn a_group_of_islands_an_early_net_cuts_off_together_goes_along_with_it() {
    // the room of the tests above with two pads of X inside (a way to each other on F.Cu) and two outside (the same):
    // every island reaches another one, the net as a whole needs a via in the room - and the early net E runs on B.Cu
    // straight under it. The check asked island by island and called X free; E was fixed and X had no path in phase 1
    // (board G build 10: R1_1V0 and R3_1V0, the chip's balls on one side, the regulator on the other)
    let mut m = model(&[("X", (5.6, 6.0), (7.0, 9.5))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (x, y)) in [(8.4, 6.0), (9.0, 9.5)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("X{k}"), "num": "1", "net": "X", "pos": [x, y], "layers": [0], "polys": [[[0], [sq(x, y, 0.3)]]], "drill": null}));
    }
    for (k, x) in [1.0, 13.0].into_iter().enumerate() {
        pads.push(json!({"ref": format!("J{k}"), "num": "1", "net": "E", "pos": [x, 6.0], "layers": [3], "polys": [[[3], [sq(x, 6.0, 0.3)]]], "drill": null}));
    }
    for (k, r) in [rect(4.6, 6.5, 9.4, 6.9), rect(4.6, 5.1, 9.4, 5.5), rect(4.6, 5.5, 5.0, 6.5), rect(9.0, 5.5, 9.4, 6.5)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    let s = spec(&["E", "X"], &[0, 3], json!({"early": ["E"]}));
    let (sol, log) = run_raw("early_wall_group", &m, &s);
    assert!(log.contains("1 walled in by them [\"X\"]"), "X's two groups of pads are cut off from each other by E:\n{log}");
    assert!(log.contains("phase 0b round 1 again (pass 2)"), "{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
}

#[test]
fn an_early_net_with_no_path_on_the_bare_board_is_named_and_stops_the_gate() {
    // Y, an early net: its pad A lies in a closed room on F.Cu with a plate of another net under the whole room on
    // B.Cu. The checks for a net without a way asked the nets of phase 1 only: the gate said GATE_OK and the run went
    // on (board G build 10: R2_1V0)
    let mut m = model(&[("Y", (5.6, 2.5), (7.0, 9.5)), ("Z", (2.0, 10.8), (12.0, 10.8))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, r) in [rect(4.6, 3.0, 9.4, 3.4), rect(4.6, 1.6, 9.4, 2.0), rect(4.6, 2.0, 5.0, 3.0), rect(9.0, 2.0, 9.4, 3.0)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [7.0, 2.5], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    pads.push(json!({"ref": "W9", "num": "1", "net": "W", "pos": [7.0, 2.5], "layers": [3], "polys": [[[3], [rect(4.6, 1.6, 9.4, 3.4)]]], "drill": null}));
    let s = spec(&["Y", "Z"], &[0, 3], json!({"early": ["Y"]}));
    let (sol, log) = run_raw("early_pathless", &m, &s);
    assert!(log.contains("phase 0: 1 early nets tried alone on the fixed copper") && log.contains("1 with no path [\"Y\"]"), "{log}");
    assert!(log.contains("phase 0b round 1 done: 1 members open [\"Y\"]"), "{log}");
    assert!(!net(&sol, "Y")["routed"].as_bool().unwrap() && net(&sol, "Z")["routed"].as_bool().unwrap(), "Y is open, Z is routed:\n{log}");
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_early_pathless_gate_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env("PCBR_STOP_AFTER", "gate").output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(3), "the gate refuses the spec:\n{log}");
    assert!(log.contains("PCBR_NO_WAY 1 early nets have no path on the fixed copper [\"Y\"]") && !log.contains("PCBR_GATE_OK") && !op.exists(), "{log}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_length_group_s_meander_stays_out_of_an_area_closed_to_tracks() {
    // D 10 mm at y = 4, E 6 mm at y = 8 and nothing else on the layer: E needs 3.5 mm more and has free board on both
    // sides - but both sides are rule areas "no tracks" from 0.4 mm off its run. The meander check read the copper and
    // not those areas (the search always did): E was bent 1.5 mm into one. Now it stays straight and the group is OVER
    let ends = [("D", (2.0, 4.0), (12.0, 4.0)), ("E", (4.0, 8.0), (10.0, 8.0))];
    let mut m = model(&ends);
    let area = |r: Value| json!({"net": "", "layers": [0], "keepout": {"tracks": true, "vias": false, "pours": false}, "outline": [r], "filled": {}});
    m["zones"] = json!([area(rect(3.0, 5.5, 11.0, 7.6)), area(rect(3.0, 8.4, 11.0, 10.5))]);
    let (sol, log) = run_raw("lg_keep", &m, &spec(&["D", "E"], &[0], json!({"length_groups": [{"name": "bus", "nets": ["D", "E"], "max_delta": 1.0}]})));
    assert!(net(&sol, "E")["routed"].as_bool().unwrap(), "{log}");
    for sg in net(&sol, "E")["segments"].as_array().unwrap() {
        for py in [sg[2].as_f64().unwrap(), sg[4].as_f64().unwrap()] {
            assert!(py > 7.6 && py < 8.4, "E's track inside an area closed to tracks: {sg}\n{log}");
        }
    }
    assert!(log.lines().any(|l| l.contains("length group bus") && l.contains("OVER")), "no room for the length, and the log says so:\n{log}");
}

#[test]
fn a_pair_that_has_to_be_longer_than_another_net_is_bent_as_one() {
    // a pair across the board (12 mm) and a single net R of 10 mm. The pair has to be 6 mm longer than R (DDR3: the
    // clock has to reach the memory after the strobes). Both members are bent together where they run side by side:
    // each gains the same, the skew stays what it was without the rule
    let m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4)), ("R", (2.0, 10.0), (12.0, 10.0))]);
    let pair = json!({"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let mut s = spec(&["DP", "DN", "R"], &[0], json!({"pairs": [pair]}));
    let (sol0, log0) = run_raw("pairlen0", &m, &s);
    s["pair_lengths"] = json!([{"name": "ck", "p": "DP", "n": "DN", "over": ["R"], "by": 6.0}]);
    let (sol, log) = run_raw("pairlen", &m, &s);
    let r = &sol["pair_lengths"][0];
    assert!(r["longer"].as_f64().unwrap() >= 6.0 - 1e-6 && r["added"].as_f64().unwrap() > 1.0, "{r}\n{log}");
    assert!(log.lines().any(|l| l.contains("pair length ck:") && !l.contains("SHORT")), "{log}");
    let (k0, k1) = (sol0["pairs"][0]["skew"].as_f64().unwrap(), sol["pairs"][0]["skew"].as_f64().unwrap());
    assert!((k0 - k1).abs() < 1e-6, "skew {k0} -> {k1}\n{log0}\n{log}");
    let (l0, l1) = (sol0["pairs"][0]["len_p"].as_f64().unwrap(), sol["pairs"][0]["len_p"].as_f64().unwrap());
    assert!((l1 - l0 - r["added"].as_f64().unwrap()).abs() < 1e-6, "P {l0} -> {l1}, added {}", r["added"]);
    // a margin the board has no room for is said: SHORT
    s["pair_lengths"][0]["by"] = json!(500.0);
    let (_, log) = run_raw("pairlen_short", &m, &s);
    assert!(log.lines().any(|l| l.contains("pair length ck:") && l.contains("SHORT")), "{log}");
}

#[test]
fn the_lengths_are_made_on_a_finished_solution_as_at_the_end_of_its_run() {
    // the pair and the net of the test above, routed without the rule; then PCBR_LENGTHS with the rule on that solution:
    // nothing is routed again, the pair gets the margin the run with the rule from the start gives it, the channel's
    // lengths follow, the other net's tracks are the same
    let m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4)), ("R", (2.0, 10.0), (12.0, 10.0))]);
    let pair = json!({"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let mut s = spec(&["DP", "DN", "R"], &[0], json!({"pairs": [pair]}));
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_lenpass_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op0, op1) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution0.json"), dir.join("solution1.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op0]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    s["pair_lengths"] = json!([{"name": "ck", "p": "DP", "n": "DN", "over": ["R"], "by": 6.0}]);
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op1]).env("PCBR_LENGTHS", &op0).output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success() && log.contains("PCBR_LENGTHS_DONE") && !log.contains("phase 0") && !log.contains("iter "), "{log}");
    let rd = |p: &PathBuf| -> Value { serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap() };
    let (sol0, sol1) = (rd(&op0), rd(&op1));
    let direct = run_raw("lenpass_direct", &m, &s).0;
    let longer = |v: &Value| v["pair_lengths"][0]["longer"].as_f64().unwrap();
    assert!(longer(&sol1) >= 6.0 - 1e-6 && (longer(&sol1) - longer(&direct)).abs() < 1e-6, "pass {} direct {}\n{log}", longer(&sol1), longer(&direct));
    for k in ["len_p", "len_n", "skew"] {
        assert!((sol1["pairs"][0][k].as_f64().unwrap() - direct["pairs"][0][k].as_f64().unwrap()).abs() < 1e-6, "{k}: {} / {}", sol1["pairs"][0][k], direct["pairs"][0][k]);
    }
    assert_eq!(net(&sol1, "R")["segments"], net(&sol0, "R")["segments"]);
    assert_eq!(net(&sol1, "DP")["segments"], net(&direct, "DP")["segments"]);
    assert!(sol1["lengths_pass"].is_string() && sol0.get("lengths_pass").is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_pair_takes_its_extra_length_before_the_rest_is_routed_when_it_is_measured_against_pairs() {
    // two pairs and a net: the pair D has to be 8 mm longer than the pair E (the clock after the strobes). Both are
    // routed before phase 1, so D gets its bumps there - while the room is still free - and the net S, routed after,
    // goes round whatever they take. At the end of the run the margin stands and nothing is SHORT
    let m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4)), ("EP", (3.0, 9.6), (11.0, 9.6)), ("EN", (3.0, 10.4), (11.0, 10.4)),
                    ("S", (2.0, 4.6), (12.0, 4.6))]);
    let pair = |p: &str, n: &str| json!({"p": p, "n": n, "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let s = spec(&["DP", "DN", "EP", "EN", "S"], &[0], json!({"pairs": [pair("DP", "DN"), pair("EP", "EN")],
        "pair_lengths": [{"name": "ck", "p": "DP", "n": "DN", "over": ["EP", "EN"], "by": 8.0}]}));
    let (sol, log) = run_raw("pairlen_0b", &m, &s);
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let line = log.lines().find(|l| l.contains("pair length ck (before phase 1):")).unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("mm of pair bumps, of"), "{line}");
    let r = &sol["pair_lengths"][0];
    assert!(r["longer"].as_f64().unwrap() >= 8.0 - 1e-6, "{r}\n{log}");
    assert!(r["added"].as_f64().unwrap() < 1e-9, "the margin was there before the end of the run: {r}");
    assert!(sol["pairs"].as_array().unwrap().iter().all(|c| c["skew"].as_f64().unwrap() <= 1.0), "{}", sol["pairs"]);
}

#[test]
fn a_pair_length_in_time_counts_pad_to_pad_and_each_net_s_offset() {
    // the two pairs of the test above, the rule in time (ps: 10 ps per mm on every layer), pad to pad (between) and
    // with what each net carries besides its copper (offsets: a package trace - E's 30 ps longer than D's). D is 12 mm
    // = 120 ps + 5, E 8 mm = 80 ps + 35: D is 10 ps later than E. It has to be 60 ps later: 50 ps = 5 mm of bumps
    // (board G: the DDR3 clock after the strobes at the memory, each line with its FPGA package delay - in mm
    // and without the packages the rule gave +85 ps where +150 was asked). Without the offsets D lacks 20 ps = 2 mm
    let m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4)), ("EP", (3.0, 9.6), (11.0, 9.6)), ("EN", (3.0, 10.4), (11.0, 10.4)),
                    ("S", (2.0, 4.6), (12.0, 4.6))]);
    let pair = |p: &str, n: &str| json!({"p": p, "n": n, "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let mk = |offsets: Value| {
        // by_ps: as tools/pcbr.py writes the margin of a rule in time (a router older than the rule stops on a missing `by`)
        let mut rule = json!({"name": "ck", "p": "DP", "n": "DN", "over": ["EP", "EN"], "by_ps": 60.0, "ps": true,
                              "between": [["U00", "U10", "U20", "U30"], ["U01", "U11", "U21", "U31"]]});
        if !offsets.is_null() {
            rule["offsets"] = offsets;
        }
        spec(&["DP", "DN", "EP", "EN", "S"], &[0], json!({"pairs": [pair("DP", "DN"), pair("EP", "EN")], "pair_lengths": [rule],
            "delay": {"layer_ps_mm": [10.0, 10.0, 10.0, 10.0], "layer_z": [0.0, 0.5, 1.0, 1.5], "via_ps_mm": 7.0}}))
    };
    let (plain, log0) = run_raw("pairlen_ps_plain", &m, &mk(Value::Null));
    let (sol, log) = run_raw("pairlen_ps", &m, &mk(json!({"DP": 5.0, "DN": 5.0, "EP": 35.0, "EN": 35.0})));
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let line = log.lines().find(|l| l.contains("pair length ck (before phase 1):")).unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("(60 ps over the longest of"), "{line}");
    let (r0, r) = (&plain["pair_lengths"][0], &sol["pair_lengths"][0]);
    for (q, l) in [(r0, &log0), (r, &log)] {
        let longer = q["longer"].as_f64().unwrap();
        assert!(q["unit"] == "ps" && longer >= 60.0 - 1e-6 && longer < 61.0, "at least 60 ps later, and no more than asked: {q}\n{l}");
    }
    assert!(r["offsets"]["EP"].as_f64() == Some(35.0) && r["between"][0][0] == "U00", "{r}");
    // the reference is E's way pad to pad (7.5 mm of the 8 between its pads' centres = 75 ps) + 35, the pair's
    // members 60 ps over it with their 5
    let (rf, least) = (r["ref"].as_f64().unwrap(), r["len_p"].as_f64().unwrap().min(r["len_n"].as_f64().unwrap()));
    assert!((rf - 110.0).abs() < 1.0 && (least - rf - 60.0).abs() < 1.0, "{r}");
    // E's longer package costs D 3 mm more copper than the rule without offsets asks
    let lp = |v: &Value| v["pairs"][0]["len_p"].as_f64().unwrap();
    assert!((lp(&sol) - lp(&plain) - 3.0).abs() < 0.2, "D's P member {} mm with the offsets, {} without\n{log}", lp(&sol), lp(&plain));
    assert!(log.lines().any(|l| l.contains("pair length ck:") && l.contains("ps longer") && l.contains("pad to pad") && l.contains("each net with its offset (4 nets")
                            && !l.contains("SHORT")), "{log}");
}

#[test]
fn a_pair_bump_that_would_wall_a_net_in_is_turned_down_and_the_others_stand() {
    // one layer. The pair D runs along y = 6 from x = 1 to x = 13 and has to be far longer than the pair E. Above it a
    // wall: no bump fits there. Below it X's pad A in a room that is open only towards the pair (x 6.5..7.5 at
    // y = 4.9); X's way out leads between the room's walls and the pair. A row of bumps on that side closes it. Each
    // bump is asked of the walled-in check before it stands: the ones that close X's way are turned down, the others
    // stand, and X is routed. (All bumps used to be taken back for one net walled in.)
    let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4)), ("EP", (3.0, 9.6), (11.0, 9.6)), ("EN", (3.0, 10.4), (11.0, 10.4)),
                        ("X", (7.0, 3.6), (7.0, 1.0))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (x0, y0, x1, y1)) in [(2.6, 6.6, 11.4, 6.9), (5.9, 2.6, 6.5, 4.9), (7.5, 2.6, 8.1, 4.9), (5.9, 2.6, 8.1, 2.9)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0], "layers": [0],
                         "polys": [[[0], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    let pair = |p: &str, n: &str| json!({"p": p, "n": n, "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let s = spec(&["DP", "DN", "EP", "EN", "X"], &[0], json!({"pairs": [pair("DP", "DN"), pair("EP", "EN")],
        "pair_lengths": [{"name": "ck", "p": "DP", "n": "DN", "over": ["EP", "EN"], "by": 24.0}]}));
    let (sol, log) = run_raw("pairlen_turned", &m, &s);
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let line = log.lines().find(|l| l.contains("pair length ck (before phase 1):")).unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("mm of pair bumps, of") && !line.contains("taken back"), "{line}");
    assert!(line.contains("turned down (they wall in [\"X\"])") && !line.contains(" 0 turned down"), "{line}");
    let len = |name: &str| -> f64 {
        net(&sol, name)["segments"].as_array().unwrap().iter().map(|g| (g[3].as_f64().unwrap() - g[1].as_f64().unwrap()).hypot(g[4].as_f64().unwrap() - g[2].as_f64().unwrap())).sum()
    };
    assert!(len("DP") > 15.0 && len("DN") > 15.0, "the bumps that wall nothing in stand: DP {} mm, DN {} mm\n{log}", len("DP"), len("DN"));
}

#[test]
fn pair_bumps_that_wall_in_a_net_far_from_them_are_taken_back() {
    // one layer. X's pads lie at the bottom edge with a wall between them from the edge up to y = 5: X's only way
    // leads over the wall's top, under the pair D (beside D's pads the board's ends are closed, above D a wall keeps
    // the bumps on X's side). X's search window (margin 1 mm) ends far below the bumps, so no bump is asked about X;
    // the check of all nets against the bumps as placed finds X walled in, and the bumps are taken back. X is routed
    // under the straight pair; what D still gets, it gets at the end of the run round X's track
    let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4)), ("EP", (3.0, 9.6), (11.0, 9.6)), ("EN", (3.0, 10.4), (11.0, 10.4)),
                        ("X", (6.2, 0.6), (7.8, 0.6))]);
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (x0, y0, x1, y1)) in [(2.6, 6.6, 11.4, 6.9), (6.9, 0.2, 7.1, 5.0), (0.2, 4.6, 0.5, 7.4), (13.5, 4.6, 13.8, 7.4)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0], "layers": [0],
                         "polys": [[[0], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    let pair = |p: &str, n: &str| json!({"p": p, "n": n, "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let mut s = spec(&["DP", "DN", "EP", "EN", "X"], &[0], json!({"pairs": [pair("DP", "DN"), pair("EP", "EN")],
        "pair_lengths": [{"name": "ck", "p": "DP", "n": "DN", "over": ["EP", "EN"], "by": 24.0}]}));
    s["params"]["margin"] = json!(1.0);
    let (sol, log) = run_raw("pairlen_back", &m, &s);
    let line = log.lines().find(|l| l.contains("pair length ck (before phase 1):")).unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("mm of pair bumps taken back - they wall in [\"X\"]") && !line.contains("asked of the walled-in check"), "{line}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
}

#[test]
fn a_pair_bump_on_a_plane_pad_s_only_via_sites_is_turned_down() {
    // two routing layers, a GND plane between them. The GND pad G0 lies in a closed room on F.Cu (x 5..9, y 5.5..6.5):
    // its via to the plane has to stand inside the room. The pair D runs on B.Cu past the room (y 7.4) and has to be
    // far longer than the pair E; its bumps towards the room cross every spot for that via. The plane stitches are
    // asked like nets before a bump stands: the bumps that take G0's last via site go to the other side, G0 gets its
    // via. (Only the nets were asked: board G n27b10p, a GND pad under the memory was left off its plane.)
    let mut m = model(&[]);
    let mut pads = vec![json!({"ref": "G0", "num": "1", "net": "GND", "pos": [7.0, 6.0], "layers": [0], "polys": [[[0], [sq(7.0, 6.0, 0.2)]]], "drill": null}),
                        json!({"ref": "G1", "num": "1", "net": "GND", "pos": [12.0, 2.0], "layers": [0], "polys": [[[0], [sq(12.0, 2.0, 0.2)]]], "drill": null})];
    for (k, (net, x, y)) in [("DP", 1.0, 7.0), ("DN", 1.0, 7.8), ("DP", 13.0, 7.0), ("DN", 13.0, 7.8),
                             ("EP", 3.0, 9.6), ("EN", 3.0, 10.4), ("EP", 11.0, 9.6), ("EN", 11.0, 10.4)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("J{k}"), "num": "1", "net": net, "pos": [x, y], "layers": [3], "polys": [[[3], [sq(x, y, 0.3)]]], "drill": null}));
    }
    for (k, (x0, y0, x1, y1)) in [(4.6, 6.5, 9.4, 6.9), (4.6, 5.1, 9.4, 5.5), (4.6, 5.5, 5.0, 6.5), (9.0, 5.5, 9.4, 6.5)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0], "layers": [0],
                         "polys": [[[0], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    m["pads"] = json!(pads);
    m["fps"] = json!([{"ref": "G0", "pos": [7.0, 6.0], "side": "F"}, {"ref": "G1", "pos": [12.0, 2.0], "side": "F"}]);
    let plane = rect(0.5, 0.5, 13.5, 11.5);
    m["zones"] = json!([{"net": "GND", "layers": [1], "keepout": null, "outline": [plane], "filled": {"1": [plane]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let pair = |p: &str, n: &str| json!({"p": p, "n": n, "w": [0.0, 0.15], "gap": [0.0, 0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let s = spec(&["DP", "DN", "EP", "EN"], &[0, 3], json!({"planes": ["GND"], "pairs": [pair("DP", "DN"), pair("EP", "EN")],
        "pair_lengths": [{"name": "ck", "p": "DP", "n": "DN", "over": ["EP", "EN"], "by": 24.0}]}));
    let (sol, log) = run_raw("pairlen_stitch", &m, &s);
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let line = log.lines().find(|l| l.contains("pair length ck (before phase 1):")).unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("mm of pair bumps, of") && line.contains("they wall in [\"GND stitch G0.1\"]"), "{line}\n{log}");
    assert_eq!(sol["stitch_fail"], json!([]), "G0 has its via:\n{log}");
    assert!(net(&sol, "GND")["vias"].as_array().unwrap().iter().any(|v| (5.0..=9.0).contains(&v[0].as_f64().unwrap()) && (5.5..=6.5).contains(&v[1].as_f64().unwrap())),
            "a GND via inside the room: {}\n{log}", net(&sol, "GND")["vias"]);
}

#[test]
fn a_net_with_a_via_group_changes_layer_through_all_its_vias() {
    // P has to cross A, and A is kept on F.Cu (two routing layers): P goes down and comes up again. With via_n 4 each of
    // its two layer changes is four vias at the hole-to-hole pitch, each joined to the path's point on both layers, clear
    // of A and off the pads; with nothing asked it is one via each
    let ends = [("A", (2.0, 6.0), (12.0, 6.0)), ("P", (7.0, 2.0), (7.0, 10.0))];
    let m = model(&ends);
    let mut s = spec(&["A", "P"], &[0, 3], json!({"via_in_pad": false}));
    s["nets"][0]["layers"] = json!([0]);
    s["nets"][1]["width"] = json!(0.4);
    let (sol1, log1) = run_raw("vgroup_one", &m, &s);
    assert_eq!(net(&sol1, "P")["vias"].as_array().unwrap().len(), 2, "one via per layer change without via_n:\n{log1}");
    s["nets"][1]["via_n"] = json!(4);
    let (sol, log) = run_raw("vgroup", &m, &s);
    let p = net(&sol, "P");
    assert!(p["routed"].as_bool().unwrap() && net(&sol, "A")["routed"].as_bool().unwrap(), "{log}");
    let vs: Vec<(f64, f64)> = p["vias"].as_array().unwrap().iter().map(|v| (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())).collect();
    assert_eq!(vs.len(), 8, "two layer changes of four vias: {:?}\n{log}", vs);
    // the pitch: drill 0.25 + hole-to-hole 0.25 + the spec's quant 0.008. No two vias nearer, each has two at the pitch
    let pitch = 0.25 + 0.25 + 0.008;
    for (i, a) in vs.iter().enumerate() {
        let d: Vec<f64> = vs.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, b)| (a.0 - b.0).hypot(a.1 - b.1)).collect();
        assert!(d.iter().all(|&x| x >= pitch - 1e-6), "two vias of P under the hole-to-hole pitch: {:?}", vs);
        assert_eq!(d.iter().filter(|&&x| (x - pitch).abs() < 1e-6).count(), 2, "squares of four at the pitch: {:?}", vs);
    }
    // every via is joined on F.Cu and on B.Cu by a track that ends on it
    let segs = p["segments"].as_array().unwrap();
    let f = |v: &Value| v.as_f64().unwrap();
    for v in &vs {
        for l in [0u64, 3] {
            assert!(segs.iter().any(|sg| sg[0].as_u64() == Some(l)
                                    && ((f(&sg[1]) - v.0).hypot(f(&sg[2]) - v.1) < 1e-6 || (f(&sg[3]) - v.0).hypot(f(&sg[4]) - v.1) < 1e-6)),
                    "via {:?} has no track of P ending on it on layer {l}: {}", v, p["segments"]);
        }
    }
    for v in &vs {
        // through vias: clear of A's track on F.Cu (via copper 0.225 + clearance 0.1)
        assert!(gap_to_disk(net(&sol, "A"), *v, 0.225) >= 0.1 - 1e-6, "via {:?} of P at A's track:\n{log}", v);
        // and off every pad, as a single via is (without_via_in_pad_vias_keep_off_smd_pads)
        for pad in m["pads"].as_array().unwrap() {
            let (px, py) = (pad["pos"][0].as_f64().unwrap(), pad["pos"][1].as_f64().unwrap());
            let (dx, dy) = (((v.0 - px).abs() - 0.3).max(0.0), ((v.1 - py).abs() - 0.3).max(0.0));
            assert!(dx.hypot(dy) >= 0.225 + 0.1 - 0.03, "via {:?} of P at pad {}", v, pad["ref"]);
        }
    }
}

#[test]
fn a_via_group_is_made_on_the_current_s_way_only() {
    // P's current flows between its pads U10 and U11 (via_between), which A - kept on F.Cu - lies between: two layer
    // changes, each a group of four. P's third pad U12 (a sense divider, say) stands behind a wall on F.Cu: it is joined
    // after, with one via per layer change. Without via_between its changes are groups of four too
    let ends = [("A", (2.0, 6.0), (12.0, 6.0)), ("P", (5.0, 2.0), (5.0, 10.0))];
    let mut m = model(&ends);
    let pads = m["pads"].as_array_mut().unwrap();
    pads.push(json!({"ref": "U12", "num": "1", "net": "P", "pos": [9.0, 10.0], "layers": [0], "polys": [[[0], [sq(9.0, 10.0, 0.3)]]], "drill": null}));
    pads.push(json!({"ref": "W0", "num": "1", "net": "W", "pos": [7.0, 9.0], "layers": [0], "polys": [[[0], [rect(6.8, 6.45, 7.2, 11.45)]]], "drill": null}));
    let mut s = spec(&["A", "P"], &[0, 3], json!({"via_in_pad": false}));
    s["nets"][0]["layers"] = json!([0]);
    s["nets"][1]["width"] = json!(0.4);
    s["nets"][1]["via_n"] = json!(4);
    let pitch = 0.25 + 0.25 + 0.008;
    let vias_of = |sol: &Value| -> Vec<(f64, f64)> {
        net(sol, "P")["vias"].as_array().unwrap().iter().map(|v| (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())).collect()
    };
    // a via of a group has two others at the pitch (a square)
    let in_group = |vs: &[(f64, f64)], i: usize| vs.iter().enumerate().filter(|(j, b)| *j != i && ((vs[i].0 - b.0).hypot(vs[i].1 - b.1) - pitch).abs() < 1e-6).count() == 2;
    let (sol, log) = run_raw("vgroup_all", &m, &s);
    assert!(net(&sol, "P")["routed"].as_bool().unwrap(), "{log}");
    let vs = vias_of(&sol);
    assert!(vs.len() >= 12 && vs.len() % 4 == 0 && (0..vs.len()).all(|i| in_group(&vs, i)), "without via_between every layer change is a group: {:?}\n{log}", vs);
    s["nets"][1]["via_between"] = json!(["U10.1", "U11.1"]);
    let (sol, log) = run_raw("vgroup_between", &m, &s);
    assert!(net(&sol, "P")["routed"].as_bool().unwrap() && net(&sol, "A")["routed"].as_bool().unwrap(), "{log}");
    let vs = vias_of(&sol);
    let grouped = (0..vs.len()).filter(|&i| in_group(&vs, i)).count();
    assert_eq!(grouped, 8, "the two layer changes between U10 and U11 are groups of four: {:?}\n{log}", vs);
    let single: Vec<usize> = (0..vs.len()).filter(|&i| !in_group(&vs, i)).collect();
    assert!((1..=2).contains(&single.len()), "U12 is joined with one via per layer change: {:?}\n{log}", vs);
    for &i in &single {
        // hole to hole (drill 0.25 + 0.25) from every other via of P, a group's too
        assert!(vs.iter().enumerate().all(|(j, b)| j == i || (vs[i].0 - b.0).hypot(vs[i].1 - b.1) >= 0.5 - 1e-6), "single via {:?} too near another: {:?}", vs[i], vs);
    }
    // all of P is one piece: U12's pad has a track end on it
    let f = |v: &Value| v.as_f64().unwrap();
    assert!(net(&sol, "P")["segments"].as_array().unwrap().iter().any(|sg| ((f(&sg[1]) - 9.0).abs() <= 0.3 && (f(&sg[2]) - 10.0).abs() <= 0.3) || ((f(&sg[3]) - 9.0).abs() <= 0.3 && (f(&sg[4]) - 10.0).abs() <= 0.3)),
            "a track of P ends on U12: {}", net(&sol, "P")["segments"]);
}

#[test]
fn a_length_group_says_which_of_its_nets_have_a_branch() {
    // D and E are equalised as whole nets. E has a third pad: its length counts the branch, so the group's spread says
    // nothing certain about the way between two of E's pads - the report names E
    let ends = [("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let mut m = model(&ends);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "U12", "num": "1", "net": "E", "pos": [7.0, 6.0], "layers": [0], "polys": [[[0], [sq(7.0, 6.0, 0.3)]]], "drill": null}));
    let (sol, log) = run_raw("lg_branch", &m, &spec(&["D", "E"], &[0, 3], json!({"length_groups": [{"name": "bus", "nets": ["D", "E"], "max_delta": 1.0}]})));
    assert_eq!(sol["groups"][0]["branched"], json!(["E"]), "{log}");
    assert!(log.contains("WHOLE NETS, not pad to pad: 1 of them have more than two pads [\"E\"]"), "{log}");
    // two-pad nets only: nothing to say
    let sol = run("lg_plain", &model(&ends), &spec(&["D", "E"], &[0, 3], json!({"length_groups": [{"name": "bus", "nets": ["D", "E"], "max_delta": 1.0}]})));
    assert_eq!(sol["groups"][0]["branched"], json!([]));
}

#[test]
fn a_via_keeps_the_pad_hole_distance_from_a_pad_s_hole() {
    // P has to cross A (kept on F.Cu) along a lane between two columns of drilled pad holes, 1 mm left and right of its
    // way. A via anywhere in the lane is at most 0.65 mm from a hole's rim: fine for the board's hole-to-hole 0.25.
    // With pad_hole_to_hole 1.0 there is no via site in the lane: P's vias stand beyond its pads, a millimetre and
    // more from every pad hole
    let ends = [("A", (2.0, 6.0), (12.0, 6.0)), ("P", (7.0, 2.0), (7.0, 10.0))];
    let mut m = model(&ends);
    let holes: Vec<(f64, f64)> = [6.0, 8.0].iter().flat_map(|&x| [2.9, 3.7, 4.5, 5.3, 6.7, 7.5, 8.3, 9.1].iter().map(move |&y| (x, y))).collect();
    for (i, h) in holes.iter().enumerate() {
        m["pads"].as_array_mut().unwrap().push(json!({"ref": format!("H{i}"), "num": "", "net": "", "pos": [h.0, h.1], "layers": [0, 1, 2, 3], "polys": [],
                                                      "drill": [0.6, 0.6], "plated": false}));
    }
    let mut s = spec(&["A", "P"], &[0, 3], json!({"via_in_pad": false}));
    s["nets"][0]["layers"] = json!([0]);
    // the smallest rim-to-rim distance between a via of P (drill 0.25) and a pad hole (drill 0.6)
    let gap = |sol: &Value, log: &str| -> f64 {
        let vs = net(sol, "P")["vias"].as_array().unwrap();
        assert!(net(sol, "P")["routed"].as_bool().unwrap() && vs.len() >= 2, "P is routed and changes layer twice: {vs:?} {}\n{log}", net(sol, "P")["segments"]);
        vs.iter().flat_map(|v| holes.iter().map(move |h| (v[0].as_f64().unwrap() - h.0).hypot(v[1].as_f64().unwrap() - h.1) - 0.3 - 0.125)).fold(f64::INFINITY, f64::min)
    };
    let (sol, log) = run_raw("padhole_plain", &m, &s);
    let g0 = gap(&sol, &log);
    assert!((0.25 - 1e-6..0.8).contains(&g0), "without the rule a via of P stands in the lane, {g0:.3} mm from a rim: {}", net(&sol, "P")["vias"]);
    s["pad_hole_to_hole"] = json!(1.0);
    let (sol, log) = run_raw("padhole", &m, &s);
    let g1 = gap(&sol, &log);
    assert!(g1 >= 1.0 - 1e-6, "a via of P is {g1:.3} mm from a pad hole's rim, pad_hole_to_hole is 1.0: {}", net(&sol, "P")["vias"]);
}

#[test]
fn a_new_via_s_hole_keeps_the_pad_hole_clearance_from_a_plated_pad_s_copper() {
    // the lane of a_new_via_keeps_the_hole_clearance_from_other_nets_copper, its walls now two plated pads of another
    // net (as a mounting hole's pad: much copper, the plated hole in its middle far from every route). The board's
    // hole clearance is 0.1: a via of P (0.3 / 0.25) stands in the lane, its hole 0.165 mm from the pads' copper.
    // With pad_hole_clearance 0.3 P's holes keep 0.3 mm from the plated pads' copper: KiCad's rule for the holes of
    // plated pads asks that of a via's hole too (board G n27b11q: 12 new vias with their holes 0.20 to 0.275 mm
    // from the pads of four mounting holes and a pin header, 0.28 / 0.3 asked)
    let ends = [("A", (0.6, 6.0), (13.4, 6.0)), ("P", (7.0, 0.6), (7.0, 11.4))];
    let walls = [(4.0, 1.1, 6.71, 5.5), (7.29, 1.1, 10.0, 5.5)];
    let mut m = model(&ends);
    m["rules"]["hole_clearance"] = json!(0.1);
    for (k, w) in walls.iter().enumerate() {
        m["pads"].as_array_mut().unwrap().push(json!({"ref": format!("H{k}"), "num": "1", "net": "W", "pos": [(w.0 + w.2) / 2.0, (w.1 + w.3) / 2.0], "layers": [0, 1, 2, 3],
                                                      "polys": [[[0], [rect(w.0, w.1, w.2, w.3)]]], "drill": [0.6, 0.6], "plated": true}));
    }
    let mut s = spec(&["A", "P"], &[0, 3], json!({"via_in_pad": false, "via_d": 0.3, "via_drill": 0.25}));
    s["nets"][0]["layers"] = json!([0]);
    // the smallest distance from a hole of P's vias to the plated pads' copper
    let gap = |sol: &Value, log: &str| -> f64 {
        let vs = net(sol, "P")["vias"].as_array().unwrap();
        assert!(net(sol, "P")["routed"].as_bool().unwrap() && net(sol, "A")["routed"].as_bool().unwrap() && vs.len() >= 2,
                "A and P are routed, P changes layer twice: {vs:?}\n{log}");
        vs.iter().map(|v| {
            let (x, y) = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
            walls.iter().map(|r| ((r.0 - x).max(x - r.2).max(0.0)).hypot((r.1 - y).max(y - r.3).max(0.0)) - 0.125).fold(f64::INFINITY, f64::min)
        }).fold(f64::INFINITY, f64::min)
    };
    let (sol, log) = run_raw("pthvia_plain", &m, &s);
    let g0 = gap(&sol, &log);
    assert!((0.1 - 1e-6..0.3).contains(&g0), "without the rule a via of P stands in the lane, its hole {g0:.3} mm from a plated pad's copper: {}", net(&sol, "P")["vias"]);
    assert!(!log.contains("pad_hole_clearance"), "the rule is off and the log does not name it:\n{log}");
    s["pad_hole_clearance"] = json!([0.3, 0.3]);
    let (sol, log) = run_raw("pthvia", &m, &s);
    let g1 = gap(&sol, &log);
    assert!(g1 >= 0.3 - 1e-6, "a hole of P's vias is {g1:.3} mm from a plated pad's copper, pad_hole_clearance is 0.3: {}\n{log}", net(&sol, "P")["vias"]);
    assert!(log.contains("plated pad holes (pad_hole_clearance): other nets' copper keeps 0.3 mm (outer layers) / 0.3 mm (inner layers) from the hole of 2 plated pads, a new via's hole 0.3 mm from their copper"),
            "the log says what holds:\n{log}");
}

#[test]
fn a_track_keeps_the_pad_hole_clearance_from_a_plated_pad_s_hole() {
    // W's plated pad beside X's straight way: copper a 0.3 mm square, hole 0.25 (a ring of 0.025 at its sides). The
    // board's hole clearance 0.2 holds for its hole as for a via's. With pad_hole_clearance 0.4 for the outer layers
    // X's track keeps 0.4 mm from the hole's rim; given for the inner layers alone it changes nothing on F.Cu
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "J1", "num": "1", "net": "W", "pos": [7.0, 6.35], "layers": [0, 1, 2, 3],
                                                  "polys": [[[0, 1, 2, 3], [sq(7.0, 6.35, 0.15)]]], "drill": [0.25, 0.25], "plated": true}));
    let mut s = spec(&["X"], &[0], json!({}));
    let gap = |name: &str, s: &Value| -> f64 {
        let (sol, log) = run_raw(name, &m, s);
        let x = net(&sol, "X");
        assert!(x["routed"].as_bool().unwrap(), "X has a way:\n{log}");
        gap_to_disk(x, (7.0, 6.35), 0.125)
    };
    let g0 = gap("padclr_plain", &s);
    assert!((0.2 - 1e-9..0.4).contains(&g0), "without the rule X's track is {g0:.4} mm from the pad's hole (the board's hole clearance is 0.2)");
    s["pad_hole_clearance"] = json!([0.0, 0.4]);
    let g_in = gap("padclr_inner", &s);
    assert!((0.2 - 1e-9..0.4).contains(&g_in), "the inner layers' figure does not hold on F.Cu: {g_in:.4} mm");
    s["pad_hole_clearance"] = json!([0.4, 0.0]);
    let g1 = gap("padclr", &s);
    assert!(g1 >= 0.4 - 1e-9, "X's track is {g1:.4} mm from the hole of W's plated pad, pad_hole_clearance is 0.4 on the outer layers");
}

#[test]
fn a_track_keeps_the_pad_clearance_from_a_pad_but_not_from_a_part_left_out() {
    // W's SMD pad (a 0.3 mm square of C7) beside X's straight way: its edge 0.125 mm from the track's. The clearance
    // 0.1 lets the straight way stand. With pad_clearance 0.15 X's track keeps 0.15 mm from the pad (a fab's "pad to
    // track clearance" beside a smaller track spacing); with C7 among the parts left out (a ball part) it is the
    // clearance again. X's own pads are no matter: the net still ends on them
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "C7", "num": "1", "net": "W", "pos": [7.0, 6.35], "layers": [0],
                                                  "polys": [[[0], [sq(7.0, 6.35, 0.15)]]], "drill": null}));
    let mut s = spec(&["X"], &[0], json!({}));
    let gap = |name: &str, s: &Value| -> (f64, String) {
        let (sol, log) = run_raw(name, &m, s);
        let x = net(&sol, "X");
        assert!(x["routed"].as_bool().unwrap(), "X has a way:\n{log}");
        (gap_to_rect(x, (6.85, 6.2, 7.15, 6.5)), log)
    };
    let (g0, log0) = gap("padgap_plain", &s);
    assert!((0.1 - 1e-9..0.15).contains(&g0), "without the rule X's track is {g0:.4} mm from W's pad (the clearance is 0.1)");
    assert!(!log0.contains("pad_clearance"), "the rule is off and the log does not name it:\n{log0}");
    s["pad_clearance"] = json!(0.15);
    let (g1, log1) = gap("padgap", &s);
    assert!(g1 >= 0.15 - 1e-9, "X's track is {g1:.4} mm from W's pad, pad_clearance is 0.15");
    assert!(log1.contains("pads (pad_clearance): other nets' tracks and new vias keep 0.15 mm from the pads of 3 parts"), "{log1}");
    s["pad_clearance_skip"] = json!(["C7"]);
    let (g2, log2) = gap("padgap_skip", &s);
    assert!((0.1 - 1e-9..0.15).contains(&g2), "C7 is left out: X's track is {g2:.4} mm from its pad, the clearance 0.1 holds there");
    assert!(log2.contains("from the pads of 2 parts; the clearance 0.1 mm holds at the pads of 1 parts left out"), "{log2}");
    // not more than the clearance: nothing changes and nothing is said
    s["pad_clearance"] = json!(0.08);
    let (g3, log3) = gap("padgap_under", &s);
    assert!((0.1 - 1e-9..0.15).contains(&g3) && !log3.contains("pad_clearance"), "pad_clearance under the clearance is no rule: {g3:.4} mm\n{log3}");
}

#[test]
fn a_same_net_slot_of_a_finished_solution_is_filled_and_made_lengths_are_left_alone() {
    // X's solution has two tracks side by side, 0.3 mm apart (0.15 between their edges) for 2.7 mm from its pad: a
    // fab's same-net track spacing of 0.25 is not kept (KiCad's DRC has no such rule). With spec same_net_spacing the
    // end of a run - here the pass over a finished solution - makes one piece of copper of them
    let m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    let sol0 = json!({"nets": [{"name": "X", "routed": true, "vias": [], "tvias": [],
                               "segments": [[0, 3.0, 6.0, 11.0, 6.0, 0.15], [0, 3.0, 6.3, 6.0, 6.3, 0.15]]}]});
    let sp_ = std::env::temp_dir().join(format!("pcbr_tiny_samenet_sol_{}.json", std::process::id()));
    std::fs::write(&sp_, sol0.to_string()).unwrap();
    let pass = |name: &str, s: &Value| -> (Value, String) { run_env(name, &m, s, &[("PCBR_LENGTHS", sp_.to_str().unwrap())]) };
    let mut s = spec(&["X"], &[0], json!({}));
    let (sol, log) = pass("samenet_off", &s);
    assert!(net(&sol, "X")["segments"].as_array().unwrap().len() == 2 && sol["same_net"].is_null() && !log.contains("same-net"), "no rule, nothing done:\n{log}");
    s["same_net_spacing"] = json!(0.25);
    let (sol, log) = pass("samenet", &s);
    let segs = net(&sol, "X")["segments"].as_array().unwrap();
    let nt = sol["same_net"]["ties"].as_array().unwrap().len();
    assert!(nt >= 1 && segs.len() == 3 + nt, "one filler, and a tie for each end of it that lies in the gap ({nt}):\n{log}");
    let f: Vec<f64> = segs[2].as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
    assert!((f[2] - 6.15).abs() < 0.02 && (f[4] - 6.15).abs() < 0.02 && f[1].min(f[3]) < 3.6 && f[1].max(f[3]) > 5.7 && f[5] >= 0.15 && f[5] <= 0.25,
            "the filler lies in the slot, as long as it and as wide as it with an overlap: {f:?}");
    assert_eq!(sol["same_net"]["filled"].as_array().unwrap().len(), 1);
    assert!(sol["same_net"]["left"].as_array().unwrap().is_empty());
    // KiCad joins two tracks where an end point of one lies in the other: every end of the filler and of its ties
    // lies in another track of the net or in its pad (board G t25: a filler with both ends in the gap was an
    // island to the connectivity, "track end on none of its net's copper")
    let sv: Vec<Vec<f64>> = segs.iter().map(|q| q.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()).collect();
    let in_pad = |x: f64, y: f64| (x - 3.0).abs() <= 0.3 && (y - 6.0).abs() <= 0.3;
    let d = |x: f64, y: f64, o: &Vec<f64>| -> f64 {
        let (dx, dy) = (o[3] - o[1], o[4] - o[2]);
        let l2 = dx * dx + dy * dy;
        let u = if l2 > 0.0 { (((x - o[1]) * dx + (y - o[2]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        (x - o[1] - u * dx).hypot(y - o[2] - u * dy)
    };
    for (k, t) in sv.iter().enumerate().skip(2) {
        for (x, y) in [(t[1], t[2]), (t[3], t[4])] {
            assert!(in_pad(x, y) || sv.iter().enumerate().any(|(q, o)| q != k && d(x, y, o) <= o[5] / 2.0 - 1e-6),
                    "the end ({x}, {y}) of an added track lies in none of the net's copper: {sv:?}\n{log}");
        }
    }
    assert!(log.contains("same-net spacing 0.25 mm (same_net_spacing): 1 slots between tracks of one net (tools/samenet.py's gaps) filled with its copper [\"X\"]"), "{log}");
    // a net named in same_net_no_fill, or one whose length is made (a length group's), keeps its copper as it is
    for extra in [json!({"same_net_no_fill": ["X"]}), json!({"length_groups": [{"name": "g", "nets": ["X"], "max_delta": 50.0}]})] {
        let mut s2 = s.clone();
        for (k, v) in extra.as_object().unwrap() {
            s2[k] = v.clone();
        }
        let (sol, log) = pass("samenet_keep", &s2);
        assert!(net(&sol, "X")["segments"].as_array().unwrap().len() == 2 && sol["same_net"]["filled"].as_array().unwrap().is_empty(), "left alone ({extra}):\n{log}");
    }
    // another net's track at the slot's open end: the filler keeps its clearance or does not stand - never nearer
    let mut m2 = m.clone();
    m2["tracks"] = json!([["W", 0, 6.2, 6.15, 6.2, 7.5, 0.1]]);
    m2["pads"].as_array_mut().unwrap().push(json!({"ref": "R9", "num": "1", "net": "W", "pos": [6.2, 7.5], "layers": [0], "polys": [[[0], [sq(6.2, 7.5, 0.1)]]], "drill": null}));
    let (sol, log) = run_env("samenet_wall", &m2, &s, &[("PCBR_LENGTHS", sp_.to_str().unwrap())]);
    for sg in net(&sol, "X")["segments"].as_array().unwrap().iter().skip(2) {
        let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
        let gap = (0..=200).map(|i| { let t = i as f64 / 200.0; let (x, y) = (v[1] + t * (v[3] - v[1]), v[2] + t * (v[4] - v[2])); (x - 6.2).hypot((y - 6.15).max(0.0)) - v[5] / 2.0 - 0.05 }).fold(f64::INFINITY, f64::min);
        assert!(gap >= 0.1 - 1e-9, "a filler {gap:.4} mm from W's track (clearance 0.1): {v:?}\n{log}");
    }
    std::fs::remove_file(&sp_).ok();
}

#[test]
fn a_length_group_s_reserve_brings_short_nets_just_inside_the_tolerance() {
    // D is the long net, E about 4 mm shorter, the tolerance 3 mm. By default E gets bumps to the tolerance's middle
    // (1.5 mm under D). With a reserve of 0.5 mm it is brought to 3 - 0.5 = 2.5 mm under D and no farther: a bus
    // against its clock pair
    let ends = [("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let lg = |extra: Value| {
        let mut g = json!({"name": "bus", "nets": ["D", "E"], "max_delta": 3.0});
        for (k, v) in extra.as_object().unwrap() {
            g[k] = v.clone();
        }
        json!({"length_groups": [g]})
    };
    // how far the shortest stays under the longest
    let under = |sol: &Value| sol["groups"][0]["max"].as_f64().unwrap() - sol["groups"][0]["min"].as_f64().unwrap();
    let sol = run("lg_mid", &model(&ends), &spec(&["D", "E"], &[0, 3], lg(json!({}))));
    assert!((1.0..=1.5 + 1e-3).contains(&under(&sol)), "by default E comes to the middle of the tolerance, 1.5 mm under D: {}", sol["groups"][0]);
    let sol = run("lg_reserve", &model(&ends), &spec(&["D", "E"], &[0, 3], lg(json!({"reserve": 0.5}))));
    assert!((2.0..=2.5 + 1e-3).contains(&under(&sol)), "with a reserve of 0.5 E comes to 2.5 mm under D: {}", sol["groups"][0]);
    // a net inside the tolerance but under the reserve line gets bumps too: E, 2.85 mm under D, comes to the line of
    // a reserve of 1.5 (a deficit under the smallest bump - 0.35 mm for a reserve of 0.5 here - stays: the reserve is
    // an aim, the tolerance the limit)
    let ends2 = [("D", (2.0, 8.5), (12.0, 8.5)), ("E", (3.4, 10.5), (10.6, 10.5))];
    let sol = run("lg_reserve_in", &model(&ends2), &spec(&["D", "E"], &[0, 3], lg(json!({"reserve": 1.5}))));
    assert!((1.0..=1.5 + 1e-3).contains(&under(&sol)), "E was inside the tolerance but under the reserve line: {}", sol["groups"][0]);
    // and without a reserve that net is left as it is
    let sol = run("lg_plain_in", &model(&ends2), &spec(&["D", "E"], &[0, 3], lg(json!({}))));
    assert!(under(&sol) > 2.8 && under(&sol) < 3.0, "inside the tolerance and no reserve asked: no bumps: {}", sol["groups"][0]);
}

#[test]
fn a_length_group_s_offsets_count_with_each_net_s_copper() {
    // D is 10 mm, E 6 mm, the tolerance 3 mm: as copper alone E is 4 mm short and gets bumps. With what each net carries
    // besides its copper (a part's package trace: E's 3 mm longer than D's) E is 1 mm short in all - no bumps; the
    // report's spread is the total's, `each` stays the copper's
    let ends = [("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let lg = |extra: Value| {
        let mut g = json!({"name": "bus", "nets": ["D", "E"], "max_delta": 3.0});
        for (k, v) in extra.as_object().unwrap() {
            g[k] = v.clone();
        }
        json!({"length_groups": [g]})
    };
    let each = |sol: &Value, n: &str| sol["groups"][0]["each"][n].as_f64().unwrap();
    let plain = run("lg_off_plain", &model(&ends), &spec(&["D", "E"], &[0, 3], lg(json!({}))));
    let (sol, log) = run_raw("lg_off", &model(&ends), &spec(&["D", "E"], &[0, 3], lg(json!({"offsets": {"D": 1.0, "E": 4.0}}))));
    assert!(each(&plain, "E") > each(&sol, "E") + 1.5, "without offsets E is bent, with them it is left: {} against {}\n{log}", each(&plain, "E"), each(&sol, "E"));
    let g = &sol["groups"][0];
    let spread = g["spread"].as_f64().unwrap();
    assert!(((each(&sol, "D") + 1.0) - (each(&sol, "E") + 4.0) - spread).abs() < 2e-3, "the spread is of copper + offset: {g}");
    assert!(spread <= 3.0 && g["offsets"]["E"].as_f64() == Some(4.0), "{g}");
    assert!(log.lines().any(|l| l.contains("length group bus") && l.contains("each net with its offset (2 nets, 1.000..4.000 mm") && !l.contains("OVER")), "{log}");
    // the other way round: E, 2.85 mm under D as copper, is inside the tolerance and left alone - with D's package
    // trace 1 mm longer it is 3.85 under and gets bumps
    let ends2 = [("D", (2.0, 8.5), (12.0, 8.5)), ("E", (3.4, 10.5), (10.6, 10.5))];
    let plain = run("lg_off2_plain", &model(&ends2), &spec(&["D", "E"], &[0, 3], lg(json!({}))));
    let sol = run("lg_off2", &model(&ends2), &spec(&["D", "E"], &[0, 3], lg(json!({"offsets": {"D": 1.0, "E": 0.0}}))));
    assert!(each(&sol, "E") > each(&plain, "E") + 0.8, "E is bent for D's longer package: {} against {}", each(&sol, "E"), each(&plain, "E"));
    assert!(sol["groups"][0]["spread"].as_f64().unwrap() <= 3.0 + 1e-6, "{}", sol["groups"][0]);
}

#[test]
fn a_new_via_keeps_the_hole_clearance_from_other_nets_copper() {
    // P runs down a lane 0.58 mm wide between two walls of other copper and has to dive under A (kept on F.Cu) at the
    // lane's end. Via 0.3 / 0.25: the clearance 0.1 round its ring leaves 0.125 mm between its hole and the walls or
    // A's track. With a hole clearance of 0.1 that is enough and the via stands in the lane; with 0.2 every via of P
    // keeps 0.2 mm with its hole - from the walls (fixed copper) and from A's track (routed in the same run). Fixed
    // holes kept the hole clearance already (a_track_keeps_the_hole_clearance_from_a_via_with_a_small_ring); a new via
    // kept the copper clearance only (board G n27b10k: 1783 of 2961 vias 0.15 to 0.2 mm from other copper)
    // (all four pads stand at the board's edge: neither net has a way round the other's end on F.Cu)
    let ends = [("A", (0.6, 6.0), (13.4, 6.0)), ("P", (7.0, 0.6), (7.0, 11.4))];
    let walls = [(4.0, 1.1, 6.71, 5.5), (7.29, 1.1, 10.0, 5.5)];
    let mk = |hc: f64| {
        let mut m = model(&ends);
        m["rules"]["hole_clearance"] = json!(hc);
        for (k, w) in walls.iter().enumerate() {
            m["pads"].as_array_mut().unwrap().push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [w.0, w.1], "layers": [0],
                                                          "polys": [[[0], [rect(w.0, w.1, w.2, w.3)]]], "drill": null}));
        }
        m
    };
    let mut s = spec(&["A", "P"], &[0, 3], json!({"via_in_pad": false, "via_d": 0.3, "via_drill": 0.25}));
    s["nets"][0]["layers"] = json!([0]);
    // the smallest distance from a hole of P's vias to other copper: the walls, A's new track
    let gap = |sol: &Value, log: &str| -> f64 {
        let vs = net(sol, "P")["vias"].as_array().unwrap();
        assert!(net(sol, "P")["routed"].as_bool().unwrap() && net(sol, "A")["routed"].as_bool().unwrap() && vs.len() >= 2,
                "A and P are routed, P changes layer twice: {vs:?}\n{log}");
        vs.iter().map(|v| {
            let (x, y) = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
            let w = walls.iter().map(|r| ((r.0 - x).max(x - r.2).max(0.0)).hypot((r.1 - y).max(y - r.3).max(0.0)) - 0.125).fold(f64::INFINITY, f64::min);
            w.min(gap_to_disk(net(sol, "A"), (x, y), 0.125))
        }).fold(f64::INFINITY, f64::min)
    };
    let (sol, log) = run_raw("viahole_plain", &mk(0.1), &s);
    let g0 = gap(&sol, &log);
    assert!((0.125 - 1e-6..0.2).contains(&g0), "with a hole clearance of 0.1 a via of P stands in the lane, its hole {g0:.3} mm from other copper: {}", net(&sol, "P")["vias"]);
    let (sol, log) = run_raw("viahole", &mk(0.2), &s);
    let g1 = gap(&sol, &log);
    assert!(g1 >= 0.2 - 1e-6, "a hole of P's vias is {g1:.3} mm from other copper, the hole clearance is 0.2: {}\n{log}", net(&sol, "P")["vias"]);
}

#[test]
fn a_length_group_in_ps_counts_each_layer_s_speed_and_the_vias() {
    // A stays on F.Cu, P has to dive under it: two vias and a run on B.Cu. The group is measured in time: F.Cu 6 ps
    // per mm, B.Cu 8, a via's barrel 7 ps per mm of the 1.5 mm between the two. The group's report gives each net's
    // delay: its tracks by layer + 10.5 ps per via - not its length (board G n27b10r: of two address lines the
    // 13.4 mm one with three vias passed the board's delay check, the 14.4 mm one with two failed)
    let ends = [("A", (0.6, 6.0), (13.4, 6.0)), ("P", (7.0, 0.6), (7.0, 11.4))];
    let mut s = spec(&["A", "P"], &[0, 3], json!({
        "delay": {"layer_ps_mm": [6.0, 7.0, 7.0, 8.0], "layer_z": [0.0, 0.5, 1.0, 1.5], "via_ps_mm": 7.0},
        "length_groups": [{"name": "bus", "nets": ["A", "P"], "max_delta": 1000.0, "ps": true}]}));
    s["nets"][0]["layers"] = json!([0]);
    let (sol, log) = run_raw("lg_ps", &model(&ends), &s);
    let delay = |name: &str| -> f64 {
        let n = net(&sol, name);
        assert!(n["routed"].as_bool().unwrap(), "{name} is routed:\n{log}");
        let tr: f64 = n["segments"].as_array().unwrap().iter().map(|sg| {
            let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
            (v[3] - v[1]).hypot(v[4] - v[2]) * if v[0] == 0.0 { 6.0 } else { 8.0 }
        }).sum();
        tr + n["vias"].as_array().unwrap().len() as f64 * 10.5
    };
    assert_eq!(net(&sol, "P")["vias"].as_array().unwrap().len(), 2, "P dives under A through two vias:\n{log}");
    let (da, dp) = (delay("A"), delay("P"));
    let g = &sol["groups"][0];
    assert_eq!(g["unit"], "ps", "{g}");
    // and each net's own figure is in the report
    assert!((g["each"]["A"].as_f64().unwrap() - da).abs() < 0.5 && (g["each"]["P"].as_f64().unwrap() - dp).abs() < 0.5, "{g}");
    let (mn, mx) = (g["min"].as_f64().unwrap(), g["max"].as_f64().unwrap());
    assert!((mn - da.min(dp)).abs() < 0.5 && (mx - da.max(dp)).abs() < 0.5, "the group's {mn:.2} .. {mx:.2} ps against A {da:.2}, P {dp:.2} from the solution's copper\n{log}");
    assert!(log.lines().any(|l| l.contains("length group bus") && l.contains(" ps, spread")), "the log names the unit:\n{log}");
}

#[test]
fn a_length_group_in_ps_bends_a_net_by_what_its_layer_is_worth() {
    // the reserve test's two nets, measured in time at 10 ps per mm: D about 95 ps, E about 55. A tolerance of 30 ps
    // brings E to its middle, 15 ps under D - 1.5 mm of track, as the same group in mm with a tolerance of 3 mm
    let ends = [("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let s = spec(&["D", "E"], &[0, 3], json!({
        "delay": {"layer_ps_mm": [10.0, 10.0, 10.0, 10.0], "layer_z": [0.0, 0.5, 1.0, 1.5], "via_ps_mm": 7.0},
        "length_groups": [{"name": "bus", "nets": ["D", "E"], "max_delta": 30.0, "ps": true}]}));
    let sol = run("lg_ps_bend", &model(&ends), &s);
    let g = &sol["groups"][0];
    let under = g["max"].as_f64().unwrap() - g["min"].as_f64().unwrap();
    assert!((10.0..=15.0 + 1e-2).contains(&under), "E comes to the middle of the 30 ps, 15 ps under D: {g}");
    let len = |name: &str| -> f64 { net(&sol, name)["segments"].as_array().unwrap().iter().map(|sg| (sg[3].as_f64().unwrap() - sg[1].as_f64().unwrap()).hypot(sg[4].as_f64().unwrap() - sg[2].as_f64().unwrap())).sum() };
    assert!((len("D") - len("E") - under / 10.0).abs() < 0.05, "and that is {under:.2} ps = {:.3} mm of track", len("D") - len("E"));
}

#[test]
fn a_length_group_between_two_parts_measures_the_way_not_the_branch() {
    // D runs 10 mm from U00 to U01 and has a third pad beside its way (a termination); E is 6 mm. As whole nets D
    // counts its branch; measured between the parts ("between") it is the way from U00 to U01, the log says so, and
    // E's bumps bring it to that way's tolerance, not the whole net's
    let ends = [("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let mut m = model(&ends);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "T0", "num": "1", "net": "D", "pos": [7.0, 6.0], "layers": [0],
                                                  "polys": [[[0], [sq(7.0, 6.0, 0.3)]]], "drill": null}));
    m["fps"].as_array_mut().unwrap().push(json!({"ref": "T0", "pos": [7.0, 6.0], "side": "F"}));
    let lg = |extra: Value| {
        let mut g = json!({"name": "bus", "nets": ["D", "E"], "max_delta": 100.0});
        for (k, v) in extra.as_object().unwrap() {
            g[k] = v.clone();
        }
        json!({"length_groups": [g]})
    };
    let (whole, _) = run_raw("lg_whole", &m, &spec(&["D", "E"], &[0, 3], lg(json!({}))));
    let (sol, log) = run_raw("lg_between", &m, &spec(&["D", "E"], &[0, 3], lg(json!({"between": [["U00", "U10"], ["U01", "U11"]]}))));
    let d = |s: &Value| s["groups"][0]["each"]["D"].as_f64().unwrap();
    assert!(net(&sol, "D")["routed"].as_bool().unwrap(), "{log}");
    // (the router joins the three pads as a tree: the way between the two parts is a little over the 10 mm, the rest
    // of the tree is the branch)
    assert!(d(&whole) > d(&sol) + 0.3, "as a whole net D counts its branch: {} against {} between the parts", d(&whole), d(&sol));
    assert!((9.0..=11.0).contains(&d(&sol)), "D's way from U00 to U01 is about its 10 mm: {}", d(&sol));
    assert!(log.lines().any(|l| l.contains("length group bus") && l.contains("pad to pad [\"U00\", \"U10\"] -> [\"U01\", \"U11\"]") && !l.contains("WHOLE NETS")), "{log}");
    assert!(whole["groups"][0]["branched"].as_array().unwrap().len() == 1 && sol["groups"][0]["branched"].as_array().unwrap().is_empty());
    // the tolerance is the way's: E (6 mm) is bent to within 3 mm of D's way, to its middle
    let (sol, log) = run_raw("lg_between_bend", &m, &spec(&["D", "E"], &[0, 3], {
        let mut s = lg(json!({"between": [["U00", "U10"], ["U01", "U11"]]}));
        s["length_groups"][0]["max_delta"] = json!(3.0);
        s
    }));
    let g = &sol["groups"][0];
    let under = g["each"]["D"].as_f64().unwrap() - g["each"]["E"].as_f64().unwrap();
    assert!((1.0..=1.5 + 1e-3).contains(&under), "E comes to 1.5 mm under D's way: {g}\n{log}");
}

#[test]
fn a_pair_s_port_is_not_taken_in_a_pocket_the_pair_cannot_leave() {
    // a pair's two balls one behind the other in the two edge rows of a ball field (0.8 mm pitch, a via 0.25 / 0.15 in
    // each ball), the next column's two vias beside them. Under a hole clearance of 0.2 the pair's neck (2 x 0.09 + 0.1)
    // fits in the middle of the four vias and passes between no two of them: 0.25 mm of room for 0.28. The port was
    // taken there - the first place the neck fits - and the pair had no plan (board G b11i: the four LVDS pairs
    // of chip 1). It is taken past the pocket, outside the edge row, and each member comes to it alone: the edge-row
    // ball straight out, the second-row ball as one track between the two edge-row vias, 0.2 mm from both holes
    let build = |xw: f64| {
        let mut m = model(&[("DP", (5.0, 4.0), (8.0, 10.0)), ("DN", (5.0, 4.8), (8.8, 10.0))]);
        m["rules"]["clearance"] = json!(0.09);
        m["rules"]["hole_clearance"] = json!(0.2);
        m["vias"] = json!([["DP", 5.0, 4.0, 0.25, 0.15, 0, 3], ["DN", 5.0, 4.8, 0.25, 0.15, 0, 3], ["DP", 8.0, 10.0, 0.25, 0.15, 0, 3],
                           ["DN", 8.8, 10.0, 0.25, 0.15, 0, 3], ["W", xw, 4.0, 0.25, 0.15, 0, 3], ["V", xw, 4.8, 0.25, 0.15, 0, 3]]);
        let mut s = spec(&["DP", "DN"], &[1], json!({"res": 0.025, "clearance": 0.09, "pairs": [{"p": "DP", "n": "DN", "w": [0.095], "gap": [0.2],
            "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.09, "neck_gap": 0.1, "neck_len": 1.5}]}));
        for n in s["nets"].as_array_mut().unwrap() {
            n["width"] = json!(0.09);
        }
        (m, s)
    };
    let (m, s) = build(5.8);
    let (sol, log) = run_raw("pocket_port", &m, &s);
    assert!(log.contains("port taken past a pocket"), "the port in the pocket is refused and said so:\n{log}");
    assert!(log.contains("phase 0 done: 1 of 1 pairs planned (0 middles open)"), "the pair has a plan:\n{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let (dp, dn) = (net(&sol, "DP"), net(&sol, "DN"));
    for (who, x, holes) in [("DP", dp, [(5.0, 4.8), (5.8, 4.0), (5.8, 4.8)]), ("DN", dn, [(5.0, 4.0), (5.8, 4.0), (5.8, 4.8)])] {
        for h in holes {
            let gap = gap_to_disk(x, h, 0.075);
            assert!(gap >= 0.2 - 1e-9, "{who}'s track is {gap:.4} mm from the hole at {h:?}, the hole clearance is 0.2: {}", x["segments"]);
        }
    }
    // the second-row member leaves between the two edge-row vias (x 5.0 and 5.8 at y 4.8), alone
    let crosses = |x: &Value| x["segments"].as_array().unwrap().iter().any(|sg| {
        let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
        (0..=200).any(|i| {
            let t = i as f64 / 200.0;
            let (px, py) = (v[1] + t * (v[3] - v[1]), v[2] + t * (v[4] - v[2]));
            (py - 4.8).abs() < 0.01 && px > 5.0 && px < 5.8
        })
    });
    assert!(crosses(dp), "DP passes between the edge-row vias: {}", dp["segments"]);
    assert!(!crosses(dn), "DN does not: the gap holds one track: {}", dn["segments"]);
    // the next column 1.0 mm away: the neck passes between the two edge-row vias (0.45 mm of room), the place between
    // the four vias is no pocket and the port stays there, as before
    let (m, s) = build(6.0);
    let (sol, log) = run_raw("pocket_port_wide", &m, &s);
    assert!(!log.contains("pocket"), "no pocket with the next column 1.0 mm away:\n{log}");
    assert!(log.contains("phase 0 done: 1 of 1 pairs planned (0 middles open)"), "{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
}

#[test]
fn a_pair_s_plan_runs_at_its_neck_as_far_as_the_pair_s_own_neck_is_long() {
    // a pair leaves its pads through a corridor 2 mm long that only its neck fits in (0.7 mm between two walls: the neck
    // with its clearances is 0.56 mm wide, the pair 0.86 mm). The plan's neck zone was measured with the board's
    // neck_len from the tip its search starts at, the drawn pair's neck with the pair's own from its port. With the
    // pair's own neck the longer one the port was taken past the corridor as past a pocket (each member through it
    // alone) though the pair's neck is long enough for it; with the board's the longer one the plan ran through at
    // neck width and the pair was drawn there at its full width and gap
    let build = |board_len: f64, pair_len: f64| {
        let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
        m["tracks"] = json!([["W", 0, 2.5, 0.3, 2.5, 5.55, 0.2], ["W", 0, 2.5, 5.55, 4.5, 5.55, 0.2],
                             ["W", 0, 2.5, 6.45, 4.5, 6.45, 0.2], ["W", 0, 2.5, 6.45, 2.5, 11.7, 0.2]]);
        let mut s = spec(&["DP", "DN"], &[0], json!({"neck_len": board_len, "pairs": [{"p": "DP", "n": "DN", "w": [0.2], "gap": [0.2],
            "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.1, "neck_gap": 0.1, "neck_len": pair_len}]}));
        for n in s["nets"].as_array_mut().unwrap() {
            n["width"] = json!(0.1);
        }
        (m, s)
    };
    // where the pair leaves its neck, coming from the pads at x 1.0: the least x of a piece at the pair's width
    let wide_from = |sol: &Value| -> f64 {
        ["DP", "DN"].iter().flat_map(|n| net(sol, n)["segments"].as_array().unwrap().iter()).filter_map(|sg| {
            let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
            (v[5] > 0.2 - 1e-9).then(|| v[1].min(v[3]))
        }).fold(f64::INFINITY, f64::min)
    };
    // the pair's own neck (4 mm) reaches through the corridor, the board's (0.5 mm) does not: planned as a pair from
    // its pads (port between them, x 1.0), at its neck for 4 mm from there
    let (m, s) = build(0.5, 4.0);
    let (sol, log) = run_raw("pair_neck_own", &m, &s);
    assert!(log.contains("phase 0 done: 1 of 1 pairs planned (0 middles open)"), "the pair has a plan:\n{log}");
    assert!(!log.contains("pocket"), "the corridor is no pocket for a neck 4 mm long:\n{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let x = wide_from(&sol);
    assert!((4.9..=5.3).contains(&x), "the pair's width begins at x {x:.3}, its neck ends 4 mm from its port at x 1.0:\n{}\n{log}", sol["nets"]);
    // the other way round: the board's neck 4 mm, the pair's own 0.5 mm - this pair's neck does not reach through the
    // corridor, so it has no plan through it (it was planned through at neck width, with the board's length, and drawn
    // there at its full width and gap); its members are routed without one
    let (m, s) = build(4.0, 0.5);
    let (sol, log) = run_raw("pair_neck_own_short", &m, &s);
    assert!(log.contains("phase 0 done: 0 of 1 pairs planned (1 middles open)"), "a neck 0.5 mm long does not reach through the corridor:\n{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
}

#[test]
fn a_pair_s_neck_can_be_longer_at_the_end_the_spec_names() {
    // the corridor of the test above (2 mm long, only the neck fits in it) stands before the pads of U00; the pair's own
    // neck is 0.5 mm long. With one neck length for both ends the choice was no plan through the corridor (0.5) or 4 mm
    // at the neck's width and gap at the far end too, where nothing asks for it. A pair with a ball field at one end
    // has that shape: a board's 16 LVDS pairs with FPGA balls up to 5.9 mm deep and a class neck of 1.5 mm left 8
    // plans in conflict after 60 rounds - at its full width a pair does not pass a ball gap, so each deep pair left
    // sideways. neck_at names the part whose end gets the long neck
    let build = |pair_len: f64, at: Value| {
        let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
        m["tracks"] = json!([["W", 0, 2.5, 0.3, 2.5, 5.55, 0.2], ["W", 0, 2.5, 5.55, 4.5, 5.55, 0.2],
                             ["W", 0, 2.5, 6.45, 4.5, 6.45, 0.2], ["W", 0, 2.5, 6.45, 2.5, 11.7, 0.2]]);
        let mut s = spec(&["DP", "DN"], &[0], json!({"neck_len": 0.5, "pairs": [{"p": "DP", "n": "DN", "w": [0.2], "gap": [0.2],
            "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.1, "neck_gap": 0.1, "neck_len": pair_len, "neck_at": at}]}));
        for n in s["nets"].as_array_mut().unwrap() {
            n["width"] = json!(0.1);
        }
        (m, s)
    };
    // from where to where the pair runs at its own width: the least and the greatest x of a piece that wide
    let wide = |sol: &Value| -> (f64, f64) {
        ["DP", "DN"].iter().flat_map(|n| net(sol, n)["segments"].as_array().unwrap().iter()).filter_map(|sg| {
            let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
            (v[5] > 0.2 - 1e-9).then(|| (v[1].min(v[3]), v[1].max(v[3])))
        }).fold((f64::INFINITY, f64::NEG_INFINITY), |a, b| (a.0.min(b.0), a.1.max(b.1)))
    };
    // 4 mm at U00 (DP's pad at x 1.0), the pair's own 0.5 mm at the other end
    let (m, s) = build(0.5, json!({"U00": 4.0}));
    let (sol, log) = run_raw("pair_neck_at", &m, &s);
    assert!(log.contains("phase 0 done: 1 of 1 pairs planned (0 middles open)"), "the pair has a plan through the corridor:\n{log}");
    assert!(!log.contains("pocket"), "the corridor is no pocket for a neck 4 mm long at that end:\n{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let (x0, x1) = wide(&sol);
    assert!((4.9..=5.3).contains(&x0), "the pair's width begins at x {x0:.3}: the neck at U00 ends 4 mm from its port at x 1.0:\n{}\n{log}", sol["nets"]);
    assert!(x1 >= 11.5, "the pair keeps its width up to x {x1:.3}: at the other end (pads at x 13.0) the neck is the pair's own:\n{}\n{log}", sol["nets"]);
    // the same 4 mm for both ends, as the one length had it: the far end is drawn at the neck for 4 mm too
    let (m, s) = build(4.0, json!({}));
    let (sol, log) = run_raw("pair_neck_at_both", &m, &s);
    let (_, x1b) = wide(&sol);
    assert!(x1b <= 9.5, "one length for both ends: the pair's width ends at x {x1b:.3}, 4 mm before the far pads:\n{}\n{log}", sol["nets"]);
    // a part the pair has no pad at: the run stops and names it (a neck asked for at the wrong part is missed late)
    let (m, s) = build(0.5, json!({"U77": 4.0}));
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_pair_neck_at_gone_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(out.status.code(), Some(2), "a part the pair has no pad at stops the run:\n{log}");
    assert!(log.contains("neck_at names U77, and DP has no pad at that part"), "{log}");
}

#[test]
fn pair_plans_that_cross_on_their_only_layer_are_named_and_stop_the_gate() {
    // two pairs between the board's left and right edge, each tied to F.Cu, their ends in opposite order: one has to
    // cross the other and cannot on one layer. The plans ended their negotiation on each other's cells and were
    // counted as planned ("2 of 2 pairs planned (0 middles open)"); the members then sorted it out as they could
    // (board G b11i: nine such crossings, members 40 - 70 mm on a layer off their list or far from their mate)
    let build = |layers: &[usize]| {
        let m = model(&[("DP", (0.5, 3.0), (13.5, 9.0)), ("DN", (0.5, 3.8), (13.5, 9.8)), ("EP", (0.5, 9.0), (13.5, 3.0)), ("EN", (0.5, 9.8), (13.5, 3.8))]);
        let n = layers.len();
        let pair = |p: &str, q: &str| json!({"p": p, "n": q, "w": vec![0.15; n], "gap": vec![0.15; n], "via_pitch": 0.8, "max_skew": 1.0,
                                             "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
        let s = spec(&["DP", "DN", "EP", "EN"], layers, json!({"pairs": [pair("DP", "DN"), pair("EP", "EN")]}));
        (m, s)
    };
    let (m, s) = build(&[0]);
    let (_, log) = run_raw("plans_cross", &m, &s);
    assert!(log.contains("phase 0: 2 pair plans end on another plan's cells"), "the crossing is said:\n{log}");
    assert!(log.contains("DP~DN at (") && log.contains("EP~EN at (") && log.contains(") on F.Cu"), "with the place and the layer:\n{log}");
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_plans_cross_gate_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env("PCBR_STOP_AFTER", "gate").output().unwrap();
    let glog = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(3), "the gate refuses plans that cross:\n{glog}");
    assert!(glog.contains("PCBR_PLAN_CROSSING 2 pair plans") && !glog.contains("PCBR_GATE_OK") && !glog.contains("phase 0b round") && !op.exists(), "{glog}");
    std::fs::remove_dir_all(&dir).ok();
    // with a second layer one pair changes layer under the other: no crossing, all four members routed
    let (m, s) = build(&[0, 1]);
    let (sol, log) = run_raw("plans_cross_two_layers", &m, &s);
    assert!(!log.contains("end on another plan's cells"), "two layers: the plans do not cross:\n{log}");
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
}

#[test]
fn a_pair_s_plan_keeps_off_the_board_s_edge_when_the_spec_asks_for_it() {
    // a pair whose pads lie 1 - 2 mm inside the lower edge of a 14 x 12 mm board: by default it runs straight along
    // that edge; with params plan_edge 2 its plan - and so its members - leave the edge's 2 mm between the ends.
    // Round an end the band is open to the plan (plan_edge_reach, by default twice plan_edge: 4 mm from its port and
    // tip, which reaches x 6.0 from the left and 8.1 from the right), so the middle of the way is looked at: x 6.5 -
    // 7.5, past the members' own bends
    let lowest_mid = |name: &str, extra: Value| -> (f64, String) {
        let m = model(&[("DP", (1.0, 1.0), (13.0, 1.0)), ("DN", (1.0, 1.8), (13.0, 1.8))]);
        let mut s = spec(&["DP", "DN"], &[0], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8,
            "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
        for (k, v) in extra.as_object().unwrap() {
            s["params"][k] = v.clone();
        }
        let (sol, log) = run_raw(name, &m, &s);
        assert!(net(&sol, "DP")["routed"].as_bool().unwrap() && net(&sol, "DN")["routed"].as_bool().unwrap(), "{log}");
        assert_eq!(log.contains("pair plans (plan_edge)"), !extra.as_object().unwrap().is_empty(), "{log}");
        // the lowest copper of either member in the middle of the way: each segment cut to x 6.5 - 7.5
        (["DP", "DN"].iter().flat_map(|n| net(&sol, n)["segments"].as_array().unwrap().clone()).filter_map(|sg| {
            let v: Vec<f64> = sg.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            let ((xa, ya), (xb, yb)) = if v[1] <= v[3] { ((v[1], v[2]), (v[3], v[4])) } else { ((v[3], v[4]), (v[1], v[2])) };
            let (x0, x1) = (xa.max(6.5), xb.min(7.5));
            let y_at = |x: f64| if xb - xa < 1e-9 { ya.min(yb) } else { ya + (yb - ya) * (x - xa) / (xb - xa) };
            (x0 <= x1).then(|| y_at(x0).min(y_at(x1)))
        }).fold(f64::INFINITY, f64::min), log)
    };
    let (plain, _) = lowest_mid("planedge0", json!({}));
    let (kept, log) = lowest_mid("planedge1", json!({"plan_edge": 2.0}));
    assert!(plain < 1.5, "without the rule the pair runs straight along the edge: lowest copper at y {plain}");
    assert!(kept.is_finite() && kept >= 1.8, "with it the pair's middle keeps off the edge's 2 mm: lowest copper at y {kept}\n{log}");
    assert!(!log.contains("found no way that keeps"), "{log}");
}

#[test]
fn a_pair_s_plan_with_no_way_off_the_edge_band_is_made_without_the_rule() {
    // the board 3 mm high: with plan_edge 2 every cell lies in the band of one of its long edges, and beyond the
    // reach round its ends (4 mm) the pair's plan has no cell to step on - the rule is dropped for that plan and the
    // log says so; the pair keeps its plan and is routed
    let mut m = model(&[("DP", (1.0, 1.1), (13.0, 1.1)), ("DN", (1.0, 1.9), (13.0, 1.9))]);
    m["outline"] = json!([[[0.0, 0.0], [14.0, 0.0], [14.0, 3.0], [0.0, 3.0]]]);
    let mut s = spec(&["DP", "DN"], &[0], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8,
        "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    s["params"]["plan_edge"] = json!(2.0);
    let (sol, log) = run_raw("planedge2", &m, &s);
    assert!(log.contains("1 plans found no way that keeps 2 mm off the board's edge"), "{log}");
    assert!(net(&sol, "DP")["routed"].as_bool().unwrap() && net(&sol, "DN")["routed"].as_bool().unwrap(), "{log}");
}

#[test]
fn a_pair_is_planned_from_the_same_end_whatever_the_order_of_its_pads() {
    // the same pair twice, the second time with each member's pads listed the other way round: the plan runs between
    // the same ports in the same direction (it used to start at the pad the board file listed first)
    let ports = |name: &str, swap: bool| -> String {
        let (a, b) = if swap { (13.0, 1.0) } else { (1.0, 13.0) };
        let m = model(&[("DP", (a, 5.6), (b, 5.6)), ("DN", (a, 6.4), (b, 6.4))]);
        let s = spec(&["DP", "DN"], &[0], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8,
            "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
        let (sol, log) = run_raw(name, &m, &s);
        assert!(net(&sol, "DP")["routed"].as_bool().unwrap() && net(&sol, "DN")["routed"].as_bool().unwrap(), "{log}");
        let line = log.lines().find(|l| l.contains("pair DP/DN: ports")).unwrap_or_else(|| panic!("{log}"));
        line.split("ports").nth(1).unwrap().to_string()
    };
    let (p1, p2) = (ports("pairdir1", false), ports("pairdir2", true));
    assert!(p1.contains("->"), "{p1}");
    assert_eq!(p1, p2);
}

#[test]
fn a_pair_member_apart_from_its_mate_for_more_than_max_uncoupled_is_listed_and_stops_the_gate() {
    // the rule tools/lencheck.py judges the routed board by, asked after phase 0b: per member the copper with no copper
    // of its mate within width + gap + 0.15 mm on the same layer. A straight pair is apart only in its breakouts (the
    // pads stand 1.4 mm apart, the pair's pitch is 0.3: each member comes in over half a millimetre at both ends):
    // under the default limit (5 mm) no member is listed; with the class's max_uncoupled at 0.1 mm both are, and
    // PCBR_STOP_NO_WAY=1 / the gate end the run there (exit code 3, no solution)
    let m = model(&[("DP", (1.0, 5.0), (13.0, 5.0)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
    let pair = |mu: Option<f64>| {
        let mut p = json!({"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
        if let Some(v) = mu {
            p["max_uncoupled"] = json!(v);
        }
        p
    };
    let (sol, log) = run_raw("apart_default", &m, &spec(&["DP", "DN"], &[0], json!({"pairs": [pair(None)]})));
    assert!(log.contains("phase 0b: 0 pair members apart from their mate"), "{log}");
    // the pair's report: the length P runs beside N - its 12 mm but the two breakouts
    let c = sol["pairs"][0]["coupled"].as_f64().unwrap();
    assert!(c > 9.0 && c < 12.0, "coupled {c}: {}", sol["pairs"]);
    let s = spec(&["DP", "DN"], &[0], json!({"pairs": [pair(Some(0.1))]}));
    let (_, log) = run_raw("apart_listed", &m, &s);
    let line = log.lines().find(|l| l.contains("pair members apart from their mate")).unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("phase 0b: 2 pair members") && line.contains("\"DP ") && line.contains("\"DN ") && line.contains("(limit 0.1)"), "{line}");
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_apart_stop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    for (k, v) in [("PCBR_STOP_NO_WAY", "1"), ("PCBR_STOP_AFTER", "gate")] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env(k, v).output().unwrap();
        let log = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(3), "{k}={v}: the run stops:\n{log}");
        assert!(log.contains("PCBR_OFF_PLAN 2 pair members run apart from their mate") && !log.contains("PCBR_GATE_OK") && !op.exists(), "{k}={v}:\n{log}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_plan_s_skew_bumps_come_off_the_member_that_turns_out_the_longer_one() {
    // The plan's skew is the ideal lines': here it expects N 0.6 mm shorter and puts that much on N's line as bumps.
    // Routed, the members differ at their ends, and N with its bumps is the longer one by 0.38 mm. The final pass then
    // gave P a row of bumps as well - both members bumped, side by side, the pair 0.37 mm longer than needed and its
    // centre distance off over both rows (board G n27t33: SS_RX plan "N +0.379", final "P +0.932"). Now the longer
    // member first gives bumps back (largest first, the last one made lower by the rest): one member with bumps, P
    // with none
    let m = model(&[("DP", (0.6, 5.0), (10.4, 10.2)), ("DN", (0.2, 6.4), (9.0, 10.2))]);
    let s = spec(&["DP", "DN"], &[0], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8,
        "max_skew": 0.1, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    let (sol, log) = run_raw("unbump", &m, &s);
    assert!(log.contains("plan skew: DN +0.600 mm of bumps on its ideal line"), "the plan bumps N:\n{log}");
    assert!(log.contains("skew: DN -") && log.contains("bumps taken off the longer side"), "N gives bumps back:\n{log}");
    assert!(!log.contains("skew: DP +"), "no bumps on P:\n{log}");
    // a bump's legs: 45-degree pieces shorter than 0.5 mm. P keeps the two of its bend
    let legs = |name: &str| net(&sol, name)["segments"].as_array().unwrap().iter().filter(|q| {
        let (dx, dy) = ((q[3].as_f64().unwrap() - q[1].as_f64().unwrap()).abs(), (q[4].as_f64().unwrap() - q[2].as_f64().unwrap()).abs());
        dx > 1e-6 && dy > 1e-6 && (dx - dy).abs() < 0.02 && dx.hypot(dy) < 0.5
    }).count();
    assert!(legs("DP") <= 3 && legs("DN") >= 4, "P {} N {} short 45-degree legs", legs("DP"), legs("DN"));
    let p = &sol["pairs"][0];
    assert!(p["skew"].as_f64().unwrap() <= 0.1, "{p}");
    assert!(p["len_p"].as_f64().unwrap() < 12.0, "the pair is not lengthened on both members (12.15 mm before): {p}");
}

#[test]
fn skew_bumps_go_onto_a_member_as_it_is_where_they_fit() {
    // Routed, N is 0.51 mm the shorter one. The bump pass pulled a member's staircases straight before it set the
    // bumps - bumps need straight runs - and what the straightening took off, the bumps had to make up as well: 0.812 mm
    // of bumps for 0.514 mm of skew here (board G n27t40: R1_LVDS_D0_P +1.329 mm for a member a few hundredths
    // short). Now the bumps go onto the member as it is, and it is straightened only where they do not all fit
    let m = model(&[("DP", (0.2, 5.0), (10.4, 11.0)), ("DN", (1.0, 6.4), (9.0, 10.6))]);
    let s = spec(&["DP", "DN"], &[0], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8,
        "max_skew": 0.1, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    let (sol, log) = run_raw("bump_as_it_is", &m, &s);
    let added: f64 = log.lines().filter(|l| !l.contains("plan skew")).filter_map(|l| l.split("skew: DN +").nth(1))
        .map(|t| t.split(' ').next().unwrap().parse::<f64>().unwrap()).sum();
    assert!(added > 0.3 && added < 0.6, "N's bumps make up its skew and no more (0.812 mm before): {added}\n{log}");
    assert!(!log.contains("skew: DP +"), "no bumps on P:\n{log}");
    let p = &sol["pairs"][0];
    assert!(p["skew"].as_f64().unwrap() <= 0.02, "{p}");
}

#[test]
fn a_pair_member_changes_layer_at_its_planned_via_spot() {
    // A wall on F.Cu between the pair's ends: the plan goes down to B.Cu and comes up again, two via pairs with their
    // vias one via_pitch (0.8 mm) apart. While the members are routed their plans stand in the field as copper, and a
    // planned via stood there with its hole: the distance to a hole is asked of every net alike, so each member took
    // its via anywhere but on its own spot - 0.51 mm away at least (hole radius + hole-to-hole + hole radius), up to
    // 1.02 mm here, the pair's two vias up to 1.2 mm apart. (Radar board n27t33: SS_RX's vias 2.6 mm apart, 7 mm of
    // F.Cu run uncoupled behind them.) Now a planned via is its pad without the hole, and every cell a member's via
    // stands off its spot costs: the vias stand on their spots where nothing is in the way
    let mut m = model(&[("DP", (1.0, 5.0), (13.4, 5.0)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "W", "num": "1", "net": "W", "pos": [6.15, 6.0], "layers": [0],
        "polys": [[[0], [[[6.0, 0.3], [6.3, 0.3], [6.3, 11.7], [6.0, 11.7]]]]], "drill": null}));
    m["fps"].as_array_mut().unwrap().push(json!({"ref": "W", "pos": [6.15, 6.0], "side": "F"}));
    let s = spec(&["DP", "DN"], &[0, 3], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15, 0.15], "gap": [0.15, 0.15], "via_pitch": 0.8,
        "max_skew": 0.1, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    let (sol, log) = run_env("via_spot", &m, &s, &[("PCBR_DUMP_PAIRS", "1")]);
    // the planned spots: "DP via pair at (x, y): uin (..) uout (..) P (x, y) N (x, y)"
    let pt = |l: &str, key: &str| -> (f64, f64) {
        let t = &l[l.rfind(key).unwrap() + key.len()..];
        let mut it = t[..t.find(')').unwrap()].split(',').map(|q| q.trim().parse::<f64>().unwrap());
        (it.next().unwrap(), it.next().unwrap())
    };
    let spots: Vec<[(f64, f64); 2]> = log.lines().filter(|l| l.contains(" via pair at ")).map(|l| [pt(l, " P ("), pt(l, " N (")]).collect();
    assert!(spots.len() >= 2, "the plan changes layer twice:\n{log}");
    let vias = |name: &str| -> Vec<(f64, f64)> {
        net(&sol, name)["vias"].as_array().unwrap().iter().map(|v| (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())).collect()
    };
    let (vp, vn) = (vias("DP"), vias("DN"));
    assert!(vp.len() == 2 && vn.len() == 2, "two vias a member: P {vp:?} N {vn:?}");
    for (k, vs) in [&vp, &vn].iter().enumerate() {
        for v in vs.iter() {
            let d = spots.iter().map(|q| (v.0 - q[k].0).hypot(v.1 - q[k].1)).fold(f64::INFINITY, f64::min);
            assert!(d <= 0.8 / 4.0 + 0.05, "{} via at {v:?} is {d:.3} mm from its planned spot {spots:?}", ["DP", "DN"][k]);
        }
    }
    for v in &vp {
        let d = vn.iter().map(|q| (v.0 - q.0).hypot(v.1 - q.1)).fold(f64::INFINITY, f64::min);
        assert!(d <= 1.5 * 0.8, "P's via at {v:?} has N's {d:.3} mm away: {vn:?}");
    }
    assert!(log.contains("phase 0b: 0 pairs change layer with a via farther than 1.5 x the via pitch"), "{log}");
    assert!(sol["pairs"][0]["skew"].as_f64().unwrap() <= 0.1, "{}", sol["pairs"]);
    // as before, to compare: the vias keep off their spots
    let (sol0, _) = run_env("via_spot_off", &m, &s, &[("PCBR_DUMP_PAIRS", "1"), ("PCBR_VIA_PLAN", "0")]);
    let far = net(&sol0, "DP")["vias"].as_array().unwrap().iter().map(|v| {
        let v = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
        spots.iter().map(|q| (v.0 - q[0].0).hypot(v.1 - q[0].1)).fold(f64::INFINITY, f64::min)
    }).fold(0.0, f64::max);
    assert!(far > 0.45, "PCBR_VIA_PLAN=0: P's vias up to {far:.3} mm from their spots");
}

#[test]
fn a_pair_s_plan_runs_straight_through_its_via_pair() {
    // The pair ends 3 mm lower than it starts, a wall on F.Cu between: the plan goes down to B.Cu and comes up again.
    // Its search asks for the two vias' room across the direction it comes in. Free to turn at the layer change it
    // did (here at the second via pair, 45 degrees), and the members' spots were then drawn across the mean of the two
    // directions - two places the search had not asked about. (Radar board n27t40: SS_RX's plan turned by 90 degrees
    // at its vias beside a row of pads; N's spot came out 0.26 mm from the pads, no via stands there, and N took its
    // via on the far side of P and wound round P's via - 1.7 mm of skew bumps on P for it.) Now the plan runs straight
    // for half a via pitch before and after its via pair: the spots are the places asked about
    let mut m = model(&[("DP", (1.0, 5.0), (13.0, 8.0)), ("DN", (1.0, 6.4), (13.0, 9.4))]);
    m["pads"].as_array_mut().unwrap().push(json!({"ref": "W", "num": "1", "net": "W", "pos": [6.15, 6.0], "layers": [0],
        "polys": [[[0], [[[6.0, 0.3], [6.3, 0.3], [6.3, 11.7], [6.0, 11.7]]]]], "drill": null}));
    m["fps"].as_array_mut().unwrap().push(json!({"ref": "W", "pos": [6.15, 6.0], "side": "F"}));
    let s = spec(&["DP", "DN"], &[0, 3], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15, 0.15], "gap": [0.15, 0.15], "via_pitch": 0.8,
        "max_skew": 0.1, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    // "DP via pair at (x, y): uin (ux, uy) uout (ux, uy) P (x, y) N (x, y)"
    let pt = |l: &str, key: &str| -> (f64, f64) {
        let t = &l[l.rfind(key).unwrap() + key.len()..];
        let mut it = t[..t.find(')').unwrap()].split(',').map(|q| q.trim().parse::<f64>().unwrap());
        (it.next().unwrap(), it.next().unwrap())
    };
    let turns = |log: &str| -> Vec<f64> {
        log.lines().filter(|l| l.contains(" via pair at ")).map(|l| {
            let (a, b) = (pt(l, " uin ("), pt(l, " uout ("));
            (a.0 - b.0).hypot(a.1 - b.1)
        }).collect()
    };
    let (sol, log) = run_env("plan_straight", &m, &s, &[("PCBR_DUMP_PAIRS", "1")]);
    let t = turns(&log);
    assert!(t.len() >= 2 && t.iter().all(|d| *d < 1e-6), "the plan changes layer twice and turns at neither place: {t:?}\n{log}");
    let spots: Vec<[(f64, f64); 2]> = log.lines().filter(|l| l.contains(" via pair at ")).map(|l| [pt(l, " P ("), pt(l, " N (")]).collect();
    for (k, name) in ["DP", "DN"].iter().enumerate() {
        let vs = net(&sol, name)["vias"].as_array().unwrap();
        assert!(vs.len() == 2, "{name}: two vias, {vs:?}");
        for v in vs {
            let v = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
            let d = spots.iter().map(|q| (v.0 - q[k].0).hypot(v.1 - q[k].1)).fold(f64::INFINITY, f64::min);
            assert!(d <= 0.06, "{name}'s via at {v:?} is {d:.3} mm from its planned spot {spots:?}");
        }
    }
    assert!(sol["pairs"][0]["skew"].as_f64().unwrap() <= 0.1, "{}", sol["pairs"]);
    // as before, to compare: the plan turns at a via pair
    let (_, log0) = run_env("plan_straight_off", &m, &s, &[("PCBR_DUMP_PAIRS", "1"), ("PCBR_PLAN_STRAIGHT", "0")]);
    let t0 = turns(&log0);
    assert!(t0.iter().any(|d| *d > 0.5), "PCBR_PLAN_STRAIGHT=0: the plan turns at a layer change: {t0:?}\n{log0}");
}

#[test]
fn a_pair_s_fixed_vias_are_its_layer_change_and_the_plan_goes_leg_by_leg() {
    // DP / DN start on F.Cu at x 1 and end on B.Cu at x 13, and each member has a via at x 7 that the board's script put
    // there (0.8 apart, a via pair, no pad on it); via_cost_mult inf: no new via anywhere, the fixed ones are the pair's
    // layer change. A pair plan runs between two ends and takes exactly two islands of each member - the vias made three
    // each: "NOT set up as a pair (3 / 3 islands (need 2 / 2))", the members routed as ordinary nets, no pair spacing and
    // no skew control (board G SS_TX: the USB 3 transmit pair's In2 -> B.Cu vias at fixed spots were only usable
    // with 2.8 mm stubs and a copper run to the capacitors laid beside them, to make two islands). Now the chain end -
    // via pair - end is two legs, each a plan of its own between two islands, meeting at the vias on the layer both
    // legs come to
    let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
    for p in m["pads"].as_array_mut().unwrap().iter_mut().filter(|p| p["pos"][0].as_f64().unwrap() > 10.0) {
        p["layers"] = json!([3]);
        p["polys"][0][0] = json!([3]);
    }
    for f in m["fps"].as_array_mut().unwrap().iter_mut().filter(|f| f["pos"][0].as_f64().unwrap() > 10.0) {
        f["side"] = json!("B");
    }
    m["vias"] = json!([["DP", 7.0, 5.6, 0.45, 0.25, 0, 3], ["DN", 7.0, 6.4, 0.45, 0.25, 0, 3]]);
    let mut s = spec(&["DP", "DN"], &[0, 3], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15, 0.15], "gap": [0.15, 0.15], "via_pitch": 0.8,
        "max_skew": 0.1, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    for n in s["nets"].as_array_mut().unwrap() {
        n["via_cost_mult"] = json!("inf");
    }
    let (sol, log) = run_env("fixed_via_legs", &m, &s, &[("PCBR_STOP_AFTER", "0")]);
    assert!(!log.contains("NOT set up as a pair"), "the pair is planned:\n{log}");
    assert!(log.contains("pair DP/DN: 1 fixed via pair(s) between its ends: planned in 2 legs"), "{log}");
    let ports: Vec<&str> = log.lines().filter(|l| l.contains("pair DP/DN: leg ") && l.contains("ports")).collect();
    assert_eq!(ports.len(), 2, "one port line a leg:\n{log}");
    assert!(ports[0].contains("leg 1 of 2: ports") && ports[1].contains("leg 2 of 2: ports"), "{ports:?}");
    assert!(log.contains("PCBR_STOP_AFTER 0: 0 of 2 plans open"), "two plans, none open:\n{log}");
    // the plans: leg 1 on F.Cu up to the vias, leg 2 on B.Cu from them (the fat nets are named DP~DN and DP~DN#2)
    let f = |v: &Value| v.as_f64().unwrap();
    let span = |name: &str, layer: u64| -> (f64, f64) {
        let xs: Vec<f64> = net(&sol, name)["segments"].as_array().unwrap().iter().filter(|sg| sg[0].as_u64() == Some(layer))
            .flat_map(|sg| [f(&sg[1]), f(&sg[3])]).collect();
        (xs.iter().cloned().fold(f64::INFINITY, f64::min), xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max))
    };
    let (a, b) = (span("DP~DN", 0), span("DP~DN#2", 3));
    // (a plan runs from tip to tip, the tips 0.3 mm inside the ports, the ports clear of the pads and the vias)
    assert!(a.0 < 3.0 && a.1 > 5.5 && a.1 < 7.0, "leg 1 runs on F.Cu from the pads to the vias at x 7: {a:?}");
    assert!(b.0 > 7.0 && b.0 < 8.5 && b.1 > 11.0 && b.1 < 13.0, "leg 2 runs on B.Cu from the vias to the pads at x 13: {b:?}");
    assert!(net(&sol, "DP~DN")["segments"].as_array().unwrap().iter().all(|sg| sg[0].as_u64() == Some(0)), "leg 1 stays on F.Cu");
    assert!(net(&sol, "DP~DN#2")["segments"].as_array().unwrap().iter().all(|sg| sg[0].as_u64() == Some(3)), "leg 2 stays on B.Cu");
    // the whole run: both members routed on the fixed vias, no new via, coupled at the class's spacing on both layers
    let (sol, log) = run_env("fixed_via_legs_run", &m, &s, &[]);
    for n in ["DP", "DN"] {
        assert!(net(&sol, n)["routed"].as_bool().unwrap(), "{n}:\n{log}");
        assert_eq!(net(&sol, n)["vias"].as_array().unwrap().len(), 0, "{n} has no new via: it changes layer at the fixed one");
    }
    let level = |name: &str, layer: u64, x0: f64, x1: f64, want: f64| -> f64 {
        net(&sol, name)["segments"].as_array().unwrap().iter().filter(|sg| sg[0].as_u64() == Some(layer))
            .filter(|sg| (f(&sg[2]) - want).abs() < 1e-6 && (f(&sg[4]) - want).abs() < 1e-6)
            .map(|sg| (f(&sg[1]).max(f(&sg[3])).min(x1) - f(&sg[1]).min(f(&sg[3])).max(x0)).max(0.0)).sum()
    };
    for (layer, x0, x1) in [(0, 2.5, 6.0), (3, 8.0, 12.0)] {
        for (name, want) in [("DP", 5.85), ("DN", 6.15)] {
            let on = level(name, layer, x0, x1, want);
            assert!(on > 0.8 * (x1 - x0), "{name} on layer {layer}: {on:.2} of the {:.1} mm between x {x0} and {x1} on its line y {want}", x1 - x0);
        }
    }
    assert!(sol["pairs"][0]["skew"].as_f64().unwrap() <= 0.1, "{}", sol["pairs"]);
    assert!(log.contains("phase 0 done: 2 of 2 pairs planned"), "{log}");
}

#[test]
fn a_pad_off_the_current_s_way_is_tried_alone_with_one_via_as_it_is_routed() {
    // P: its current flows between U10 and U11 (via_between), a layer change there is a group of four vias. Its third
    // pad U12 (a sense divider, say) stands in a closed room on F.Cu that has room for one via and not for a group
    // (inner height 1.2 mm; a group's circle needs 1.37). Phase 1 joins such a pad with one via per layer change; the
    // check that tries each net alone on the fixed copper has to ask the same. It asked for a group: the island's
    // task kept the net's flags of which islands the current flows through, by the net's island numbers, for its
    // own two islands (board G n27b11p: R4_1V0's R247.1 "an island that has no path" while "the whole net
    // alone: joins" - the gate would have stopped on a net the router routes)
    let mut m = model(&[("E", (2.0, 1.0), (12.0, 1.0)), ("P", (5.0, 2.0), (5.0, 10.0))]);
    let pads = m["pads"].as_array_mut().unwrap();
    pads.push(json!({"ref": "U12", "num": "1", "net": "P", "pos": [9.0, 10.0], "layers": [0], "polys": [[[0], [sq(9.0, 10.0, 0.3)]]], "drill": null}));
    for (k, r) in [rect(7.9, 9.0, 11.0, 9.4), rect(7.9, 10.6, 11.0, 11.0), rect(7.9, 9.4, 8.3, 10.6), rect(10.6, 9.4, 11.0, 10.6)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [9.45, 10.0], "layers": [0], "polys": [[[0], [r]]], "drill": null}));
    }
    let mut s = spec(&["E", "P"], &[0, 3], json!({"early": ["E"]}));
    s["nets"][1]["width"] = json!(0.4);
    s["nets"][1]["via_n"] = json!(4);
    s["nets"][1]["via_between"] = json!(["U10.1", "U11.1"]);
    let (sol, log) = run_raw("alone_single_via", &m, &s);
    let line = log.lines().find(|l| l.contains("nets tried alone on the fixed copper") && !l.contains("early nets")).unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("phase 0: 1 nets tried alone") && line.contains(": 0 with an island that has no path []"), "{line}\n{log}");
    // and it is routed that way: U12's way out of its room is one via, not a group
    assert!(net(&sol, "P")["routed"].as_bool().unwrap(), "{log}");
    let vs: Vec<(f64, f64)> = net(&sol, "P")["vias"].as_array().unwrap().iter().map(|v| (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())).collect();
    let in_room: Vec<&(f64, f64)> = vs.iter().filter(|v| v.0 > 8.3 && v.0 < 10.6 && v.1 > 9.4 && v.1 < 10.6).collect();
    assert_eq!(in_room.len(), 1, "one via in U12's room: {vs:?}\n{log}");
}

#[test]
fn pair_members_run_at_their_class_s_spacing_not_anywhere_in_a_band_round_it() {
    // each member is pulled onto its ideal line - the planned centreline offset by half the pitch. The pull was the same
    // for a band of three cells across that line, so a member ran on any of its rows and the pair's centre distance
    // came out between pitch - 2 and pitch + 2 cells: on board G n27b11p (pitch 0.295, grid 0.025) the 16 LVDS
    // pairs ran at 0.25 to 0.35 mm, 95 to 102 ohm for a 100 ohm class by the field solver, and no check asks. The
    // line's own cells pull harder now. Here the pads let either member start on any row of its band (pad rows 5.3 -
    // 5.9 / 6.1 - 6.7, bands 5.8 - 5.9 / 6.1 - 6.2, res 0.05): both runs lie on their line, 0.30 apart
    let m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
    let s = spec(&["DP", "DN"], &[0], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0,
        "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    let sol = run("pair_pitch", &m, &s);
    for (name, want) in [("DP", 5.85), ("DN", 6.15)] {
        let v = level_copper(&sol, name, 3.0, 11.0);
        let on: f64 = v.iter().filter(|q| (q.0 - want).abs() < 1e-6).map(|q| q.1).sum();
        assert!(on > 7.5, "{name}: {on:.2} of the 8 mm between x 3 and 11 on y {want}: {v:?}");
    }
}

/// a net's level copper between x0 and x1: (y, mm of it inside that span) per segment
fn level_copper(sol: &Value, name: &str, x0: f64, x1: f64) -> Vec<(f64, f64)> {
    let f = |v: &Value| v.as_f64().unwrap();
    net(sol, name)["segments"].as_array().unwrap().iter().filter(|sg| (f(&sg[2]) - f(&sg[4])).abs() < 1e-9)
        .map(|sg| (f(&sg[2]), (f(&sg[1]).max(f(&sg[3])).min(x1) - f(&sg[1]).min(f(&sg[3])).max(x0)).max(0.0))).filter(|q| q.1 > 0.0).collect()
}

#[test]
fn a_pair_member_that_starts_a_cell_beside_its_line_steps_onto_it() {
    // the search keeps one state per cell, whatever the direction the cell was reached in. A bend on a member's ideal
    // line cost a quarter of a bend - 4 steps' worth on a 0.025 mm grid - so a cell of the line was always reached
    // cheaper by a fresh step from the row beside it than along the line, and a member that started one row beside
    // its line stayed there to its end (board G n27b11p: R1_LVDS_CLK 0.250 mm from its mate for 42 mm, class
    // pitch 0.295). A bend on the line's own cells is free now. The board's numbers: grid 0.025, class 0.095 / 0.2,
    // neck 0.09 / 0.1 for 1.5 mm. The pads end on y 5.9 / 6.1; their last row of cells (5.875 / 6.125) is one beside
    // the necks' lines (5.90 / 6.10) and one beside the class's (5.85 / 6.15). Before: both dead straight on that row
    let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
    m["rules"]["clearance"] = json!(0.09);
    let mut s = spec(&["DP", "DN"], &[0], json!({"res": 0.025, "clearance": 0.09, "pairs": [{"p": "DP", "n": "DN", "w": [0.095], "gap": [0.2],
        "via_pitch": 0.8, "max_skew": 0.1, "neck_w": 0.09, "neck_gap": 0.1, "neck_len": 1.5}]}));
    for n in s["nets"].as_array_mut().unwrap() {
        n["width"] = json!(0.09);
    }
    let sol = run("pair_pitch_fine", &m, &s);
    for (name, want) in [("DP", 5.85), ("DN", 6.15)] {
        let v = level_copper(&sol, name, 3.5, 10.5);
        let on: f64 = v.iter().filter(|q| (q.0 - want).abs() < 1e-6).map(|q| q.1).sum();
        assert!(on > 6.5, "{name}: {on:.2} of the 7 mm between x 3.5 and 10.5 on y {want}: {v:?}");
    }
}

#[test]
fn a_class_whose_pitch_is_an_odd_number_of_cells_is_routed_that_many_cells_apart() {
    // each member lies on the cells nearest to its line, and the planned centreline runs through cell centres: without
    // more the two are an even number of cells apart. USB 3 on imaging-board-d's outer layers: 0.121 / 0.150 on a 0.025
    // grid, a pitch of 10.84 cells, came out as 10 (0.250 mm, the gap 14 % short). Both lines are moved half a cell to
    // one side now (pairs::grid_shift): 11 cells, 0.275
    let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
    m["rules"]["clearance"] = json!(0.09);
    let mut s = spec(&["DP", "DN"], &[0], json!({"res": 0.025, "clearance": 0.09, "pairs": [{"p": "DP", "n": "DN", "w": [0.121], "gap": [0.15],
        "via_pitch": 0.8, "max_skew": 0.1, "neck_w": 0.09, "neck_gap": 0.1, "neck_len": 1.5}]}));
    for n in s["nets"].as_array_mut().unwrap() {
        n["width"] = json!(0.09);
    }
    let sol = run("pair_pitch_odd", &m, &s);
    // each member's row: where most of its level copper between x 3.5 and 10.5 lies
    let row = |name: &str| -> f64 {
        let mut by: Vec<(f64, f64)> = Vec::new();
        for (y, l) in level_copper(&sol, name, 3.5, 10.5) {
            match by.iter_mut().find(|q| (q.0 - y).abs() < 1e-6) {
                Some(q) => q.1 += l,
                None => by.push((y, l)),
            }
        }
        let best = by.iter().cloned().fold((0.0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
        assert!(best.1 > 6.0, "{name}: {best:?} of 7 mm on one row: {by:?}");
        best.0
    };
    let d = row("DN") - row("DP");
    assert!((d - 0.275).abs() < 1e-6, "centre distance {d:.4} mm, 11 cells are 0.275");
}

#[test]
fn plans_that_end_a_negotiation_on_each_other_s_cells_are_planned_again_among_themselves() {
    // two corridors that hold one pair each, U (y 4.0) and W (y 5.0), join a left and a right room; pair B's pads lie
    // above pair A's at both ends, so the clean answer is B through U and A through W. A negotiation of the plans can
    // end with two of them on each other's cells and then neither pair has a plan (board G t28: R2's and R3's
    // D0 / FRCLK plans on In7 - swapped ways, each one's best answer to the other kept the swap for 45 rounds at the
    // price cap). Those plans are planned again among themselves from fresh routes, each of them first once, and the
    // first clean result is kept. Here the plans' own rounds are cut to one (PCBR_PLAN_ITERS), which leaves the two
    // on each other's cells where their guides meet
    let mut m = model(&[("AP", (0.7, 3.8), (13.3, 3.8)), ("AN", (0.7, 4.6), (13.3, 4.6)), ("BP", (0.7, 2.2), (13.3, 2.2)), ("BN", (0.7, 3.0), (13.3, 3.0))]);
    let mut walls = Vec::new();
    for x in [4.0, 10.0] {
        walls.push(json!(["W", 0, x, 0.3, x, 3.5, 0.2]));
        walls.push(json!(["W", 0, x, 5.5, x, 11.7, 0.2]));
    }
    for y in [3.5, 4.5, 5.5] {
        walls.push(json!(["W", 0, 4.0, y, 10.0, y, 0.2]));
    }
    m["tracks"] = json!(walls);
    let pair = |p: &str, n: &str| json!({"p": p, "n": n, "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.1, "neck_gap": 0.1, "neck_len": 0.5});
    let mut s = spec(&["AP", "AN", "BP", "BN"], &[0], json!({"pairs": [pair("AP", "AN"), pair("BP", "BN")]}));
    s["params"]["pres0"] = json!(2.0);
    for n in s["nets"].as_array_mut().unwrap() {
        n["width"] = json!(0.1);
    }
    // where each member passes x = 7: B in U (y 3.6 .. 4.4), A in W (y 4.6 .. 5.4)
    let y_at = |x: &Value| -> Vec<f64> {
        x["segments"].as_array().unwrap().iter().filter_map(|sg| {
            let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
            ((v[1] - 7.0) * (v[3] - 7.0) <= 0.0 && (v[1] - v[3]).abs() > 1e-9).then(|| v[2] + (7.0 - v[1]) / (v[3] - v[1]) * (v[4] - v[2]))
        }).collect()
    };
    let check = |sol: &Value, log: &str| {
        assert!(!log.contains("pair plans end on another plan's cells"), "{log}");
        assert!(log.contains("phase 0 done: 2 of 2 pairs planned (0 middles open)"), "{log}");
        for n in sol["nets"].as_array().unwrap() {
            assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
        }
        for (who, lo, hi) in [("BP", 3.6, 4.4), ("BN", 3.6, 4.4), ("AP", 4.6, 5.4), ("AN", 4.6, 5.4)] {
            let ys = y_at(net(sol, who));
            assert!(!ys.is_empty() && ys.iter().all(|&y| y > lo && y < hi), "{who} passes x 7 at y {ys:?}, its corridor is {lo} .. {hi}:\n{}", net(sol, who)["segments"]);
        }
    };
    let (sol, log) = run_env("plans_again", &m, &s, &[("PCBR_PLAN_ITERS", "1")]);
    assert!(log.contains("negotiation end: conflicting [\"AP~AN\", \"BP~BN\"]"), "one round leaves the two plans on each other's cells:\n{log}");
    assert!(log.contains("plans: [\"AP~AN\", \"BP~BN\"] ended on each other's cells - negotiated again among themselves from fresh routes, ") && log.contains(" first: clean after "),
            "the two are planned again among themselves and come clean:\n{log}");
    check(&sol, &log);
    // the negotiation's own rounds end clean here: the step does not run
    let (sol, log) = run_raw("plans_again_not", &m, &s);
    assert!(!log.contains("negotiated again among themselves"), "{log}");
    check(&sol, &log);
}

#[test]
fn a_via_price_factor_prices_a_net_s_new_vias_and_inf_leaves_it_the_vias_it_has() {
    // X's pads on F.Cu lie either side of a wall on F.Cu with a gap at the top of the board (y 10.5 .. 12). Through
    // B.Cu the way is 8 mm and two vias, round the wall's end about 13 mm on F.Cu: at via_cost 1 (a via = 1 mm) the
    // route takes the vias. nets[].via_cost_mult prices X's new vias: at 20 the two cost 40 mm and the route goes
    // round; "inf" takes the layer change out of X's search altogether. For a bus between two ball parts, whose layer
    // changes belong at its balls (board G n27t33: 47 routed DDR3 nets with 157 new vias, none at a ball, 61 of
    // them in the 6 mm lane between the FPGA and the memory - one net stayed open there)
    let mut m = model(&[("X", (3.0, 6.0), (11.0, 6.0))]);
    let wall = |y1: f64| json!({"ref": "W0", "num": "1", "net": "W", "pos": [7.0, 6.0], "layers": [0],
                                 "polys": [[[0], [rect(6.8, 0.0, 7.2, y1)]]], "drill": null});
    m["pads"].as_array_mut().unwrap().push(wall(10.5));
    let mut s = spec(&["X"], &[0, 3], json!({}));
    s["params"]["margin"] = json!(8.0); // the search window is the board: the way round the wall is in it
    let vias = |sol: &Value| net(sol, "X")["vias"].as_array().unwrap().len();
    let on = |sol: &Value, l: u64| -> f64 {
        net(sol, "X")["segments"].as_array().unwrap().iter().filter(|sg| sg[0].as_u64() == Some(l)).map(|sg| {
            let v: Vec<f64> = sg.as_array().unwrap().iter().map(|q| q.as_f64().unwrap()).collect();
            (v[3] - v[1]).hypot(v[4] - v[2])
        }).sum()
    };
    let (sol, log) = run_raw("vmult_plain", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "{log}");
    assert_eq!(vias(&sol), 2, "without a factor the short way through B.Cu is taken: {}", net(&sol, "X"));
    assert!(sol.get("via_cost_mult").is_none() && !log.contains("PCBR_VIA_MULT"), "no factor, no report:\n{log}");
    for (k, f) in [json!(20), json!("inf")].iter().enumerate() {
        s["nets"][0]["via_cost_mult"] = f.clone();
        let (sol, log) = run_raw(&format!("vmult_round{k}"), &m, &s);
        assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "factor {f}: X has its way round the wall:\n{log}");
        assert_eq!(vias(&sol), 0, "factor {f}: no new via: {}", net(&sol, "X"));
        assert!(on(&sol, 3) == 0.0 && on(&sol, 0) > 12.0, "factor {f}: X goes round the wall on F.Cu: {}", net(&sol, "X")["segments"]);
        assert!(log.contains("via price factors (via_cost_mult): 1 nets"), "{log}");
        assert!(log.contains("PCBR_VIA_MULT 1 nets have a via price factor") && log.contains("0 new vias on them (0 on the inf nets), 0 of them open"), "{log}");
    }
    // the wall closed: F.Cu has no way. A number prices the vias and closes no way - X pays for the two it needs
    let n = m["pads"].as_array().unwrap().len();
    m["pads"][n - 1] = wall(12.0);
    s["nets"][0]["via_cost_mult"] = json!(20);
    let (sol, log) = run_raw("vmult_pays", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "at a factor of 20 X still has its way through B.Cu:\n{log}");
    assert_eq!(vias(&sol), 2, "{}", net(&sol, "X"));
    assert!(log.contains("PCBR_VIA_MULT 1 nets have a via price factor (0 of them inf = no new via): 2 new vias on them (0 on the inf nets), 0 of them open"), "{log}");
    assert_eq!(sol["via_cost_mult"], json!({"nets": 1, "inf": 0, "new_vias": 2, "new_vias_inf": 0, "open": []}));
    // inf: X has no layer change, so no way - it stays open, with its line and in the run's count
    s["nets"][0]["via_cost_mult"] = json!("inf");
    let (sol, log) = run_raw("vmult_open", &m, &s);
    assert!(!net(&sol, "X")["routed"].as_bool().unwrap(), "without a layer change X has no way:\n{log}");
    assert!(log.contains("WHY X open with via_cost_mult inf: it places no new via"), "{log}");
    assert!(log.contains("PCBR_VIA_MULT 1 nets have a via price factor (1 of them inf = no new via): 0 new vias on them (0 on the inf nets), 1 of them open [\"X\"]"), "{log}");
    assert_eq!(sol["via_cost_mult"]["open"], json!(["X"]));
    // the vias the net already has stay its layer changes: one in each pad (the board's script put them there), and X
    // runs on B.Cu from one to the other without a new via
    m["vias"] = json!([["X", 3.0, 6.0, 0.25, 0.15, 0, 3], ["X", 11.0, 6.0, 0.25, 0.15, 0, 3]]);
    let (sol, log) = run_raw("vmult_own", &m, &s);
    assert!(net(&sol, "X")["routed"].as_bool().unwrap(), "X has a way on B.Cu from the via in one pad to the via in the other:\n{log}");
    assert_eq!(vias(&sol), 0, "no new via: {}", net(&sol, "X"));
    assert!(on(&sol, 3) >= 7.5, "X runs on B.Cu: {}", net(&sol, "X")["segments"]);
    assert_eq!(sol["drop_vias"], json!([]), "both of its own vias carry the route:\n{log}");
}

#[test]
fn a_short_net_of_a_length_group_gets_room_from_the_ordinary_net_beside_it() {
    // E 12 mm at y = 2 and D 6 mm at y = 6, in a group of 1 mm: D needs 5.5 mm of bumps. X and Y run 0.5 mm beside D on
    // either side, past its pads - no bump fits (the lowest needs 0.57 mm), and the board behind them is free.
    // (board G n27t40: R4_CLK40 in the middle of a five-track bus got 6 of the 159 ps it lacked.) One of the two
    // gives way: its track is taken up, D gets its bumps, and it is routed again round them
    let ends = [("E", (1.0, 2.0), (13.0, 2.0)), ("D", (4.0, 6.0), (10.0, 6.0)), ("X", (2.5, 6.5), (11.5, 6.5)), ("Y", (2.5, 5.5), (11.5, 5.5))];
    let s = spec(&["E", "D", "X", "Y"], &[0], json!({"length_groups": [{"name": "bus", "nets": ["D", "E"], "max_delta": 1.0}]}));
    let (sol0, log0) = run_env("lg_room_off", &model(&ends), &s, &[("PCBR_LENGTH_ROOM", "0")]);
    assert!(log0.lines().any(|l| l.contains("length group bus") && l.contains("OVER")), "without the pass D stays short:\n{log0}");
    assert!(sol0["length_room"].is_null(), "{}", sol0["length_room"]);
    let (sol, log) = run_raw("lg_room", &model(&ends), &s);
    for n in sol["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "{} not routed:\n{log}", n["name"]);
    }
    let g = &sol["groups"][0];
    assert!(g["spread"].as_f64().unwrap() <= 1.0 + 1e-6, "the group is inside its tolerance: {g}\n{log}");
    let gave: Vec<&str> = sol["length_room"]["gave_way"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(gave == ["X"] || gave == ["Y"], "one neighbour gave way, not both: {gave:?}\n{log}");
    assert!(log.lines().any(|l| l.contains("length room: 1 nets gave way")), "{log}");
    // the net that gave way goes round the bumps (more than its 9 mm), D has its bumps
    let len = |name: &str| -> f64 {
        net(&sol, name)["segments"].as_array().unwrap().iter().map(|sg| (sg[3].as_f64().unwrap() - sg[1].as_f64().unwrap()).hypot(sg[4].as_f64().unwrap() - sg[2].as_f64().unwrap())).sum()
    };
    assert!(len(gave[0]) > 9.05, "{} went round the bumps: {:.2} mm\n{log}", gave[0], len(gave[0]));
    assert!(len("D") > 6.0 + 4.9, "D has its bumps: {:.2} mm\n{log}", len("D"));
}

#[test]
fn a_via_keeps_off_another_net_s_track_on_a_layer_without_routing() {
    // In1.Cu is not routed on here and carries a track of T, 1 mm wide, along y = 6 (a pass that routes on fewer layers
    // than the run before it: the board G's stitch pass routes on F / In2 / In7 / B, its main run on In5 too, and a
    // stitch via went through a signal track on In5 - a short). S has a pad on the front at (8, 5.5) and one on the back
    // at (8, 6.5), both over that track: its via has to stand clear of the track, 0.5 + the via's copper radius 0.225 +
    // the clearance 0.1 from its middle line, although no routing layer's field holds the track.
    let pad = |r: &str, net: &str, x: f64, y: f64, l: usize| json!({"ref": r, "num": "1", "net": net, "pos": [x, y], "layers": [l],
                                                                   "polys": [[[l], [sq(x, y, 0.3)]]], "drill": null});
    let mut m = model(&[]);
    m["pads"] = json!([pad("S0", "S", 8.0, 5.5, 0), pad("S1", "S", 8.0, 6.5, 3)]);
    m["fps"] = json!([{"ref": "S0", "pos": [8.0, 5.5], "side": "F"}, {"ref": "S1", "pos": [8.0, 6.5], "side": "B"}]);
    m["tracks"] = json!([["T", 1, 3.0, 6.0, 11.0, 6.0, 1.0]]);
    let s = spec(&["S"], &[0, 3], json!({}));
    let (sol, log) = run_raw("off_route_track", &m, &s);
    let vs = net(&sol, "S")["vias"].as_array().unwrap().clone();
    assert!(net(&sol, "S")["routed"].as_bool().unwrap() && vs.len() == 1, "S is routed with one via:\n{log}");
    let (x, y) = (vs[0][0].as_f64().unwrap(), vs[0][1].as_f64().unwrap());
    let d = (y - 6.0).abs().max(0.0).hypot((3.0 - x).max(x - 11.0).max(0.0));
    assert!(d >= 0.825 - 0.03, "S's via ({x}, {y}) is {d:.3} mm from the middle of T's track on In1.Cu, 0.825 asked:\n{log}");
}

#[test]
fn a_repair_routes_the_open_net_again_and_every_other_net_keeps_its_copper() {
    // PCBR_REPAIR_FROM (repair.rs): from a finished route with C taken out (open), C is routed again - alone with
    // PCBR_REPAIR_RING 0, with the nets in its way after a probe by default - and every net not routed again keeps
    // its copper exactly; a named net is routed again on a whole route; a route with nothing open and nothing named
    // is written as it was
    let ends = [("A", (2.0, 2.0), (12.0, 6.0)), ("B", (2.0, 6.0), (12.0, 2.0)), ("C", (2.0, 4.0), (12.0, 4.0)),
                ("D", (2.0, 8.5), (12.0, 8.5)), ("E", (4.0, 10.5), (10.0, 10.5))];
    let names: Vec<&str> = ends.iter().map(|e| e.0).collect();
    let mut s = spec(&names, &[0, 3], json!({}));
    s["params"]["threads"] = json!(4);
    let m = model(&ends);
    let whole = run("repair_whole", &m, &s);
    let mut cut = whole.clone();
    for n in cut["nets"].as_array_mut().unwrap() {
        if n["name"] == "C" {
            n["routed"] = json!(false);
            n["segments"] = json!([]);
            n["vias"] = json!([]);
            n["tvias"] = json!([]);
        }
    }
    let dir = std::env::temp_dir().join(format!("pcbr_tiny_repair_from_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (fc, fw) = (dir.join("cut.json"), dir.join("whole.json"));
    std::fs::write(&fc, cut.to_string()).unwrap();
    std::fs::write(&fw, whole.to_string()).unwrap();
    let (fc, fw) = (fc.to_str().unwrap(), fw.to_str().unwrap());
    let kept_same = |sol: &Value, redo: &[String], what: &str| {
        for n in &names {
            if !redo.iter().any(|r| r == n) {
                assert_eq!(net(sol, n)["segments"], net(&whole, n)["segments"], "{n} keeps its copper ({what})");
                assert_eq!(net(sol, n)["vias"], net(&whole, n)["vias"], "{n} keeps its vias ({what})");
            }
        }
    };
    let redo_of = |sol: &Value| -> Vec<String> {
        sol["repair"]["redo"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
    };
    // C alone
    let (sol, log) = run_env("repair_alone", &m, &s, &[("PCBR_REPAIR_FROM", fc), ("PCBR_REPAIR_RING", "0")]);
    assert_eq!(sol["unrouted_nets"], json!([]), "C routed again:\n{log}");
    assert!(!net(&sol, "C")["segments"].as_array().unwrap().is_empty(), "C has copper:\n{log}");
    assert_eq!(redo_of(&sol), vec!["C".to_string()], "only C routed again:\n{log}");
    kept_same(&sol, &["C".to_string()], "ring 0");
    assert!(log.contains("1 problem nets, 1 routed again in all: open before 1 [\"C\"], after 0 []"), "{log}");
    assert!(log.contains("PCBR_DONE 5 of 5 nets routed, 0 unrouted [], "), "{log}");
    // with the probe: C's way crosses A and B, which go with it
    let (sol, log) = run_env("repair_probe", &m, &s, &[("PCBR_REPAIR_FROM", fc)]);
    assert_eq!(sol["unrouted_nets"], json!([]), "C routed again:\n{log}");
    let redo = redo_of(&sol);
    assert!(redo.contains(&"C".to_string()) && redo.len() > 1, "nets in C's way go with it: {redo:?}\n{log}");
    assert!(!redo.contains(&"E".to_string()), "E is off C's way: {redo:?}\n{log}");
    kept_same(&sol, &redo, "probe");
    assert!(log.contains("repair: the probe ("), "{log}");
    // a named net on a whole route
    let (sol, log) = run_env("repair_named", &m, &s, &[("PCBR_REPAIR_FROM", fw), ("PCBR_REPAIR_NETS", "D"), ("PCBR_REPAIR_RING", "0")]);
    assert_eq!(sol["unrouted_nets"], json!([]), "{log}");
    kept_same(&sol, &["D".to_string()], "named D");
    // nothing to repair
    let (sol, log) = run_env("repair_nothing", &m, &s, &[("PCBR_REPAIR_FROM", fw)]);
    assert!(log.contains("PCBR_REPAIR_NOTHING"), "{log}");
    assert_eq!(sol["nets"], whole["nets"]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_repair_restores_and_recomputes_dropped_fixed_vias_of_redone_nets() {
    // Regression: when the old run routed a net on F.Cu and dropped its unused fixed pad via, a later repair that
    // re-routes that net onto B.Cu must restore the board's fixed via before routing and drop only the kept nets'
    // old drop_vias plus this run's fresh drops (not carry over the stale drop_vias entry of a redone net).
    let mut m = model(&[("A", (3.0, 4.0), (11.0, 4.0)), ("B", (3.0, 8.0), (11.0, 8.0))]);
    m["vias"] = json!([["A", 3.0, 4.0, 0.45, 0.25, 0, 3], ["B", 3.0, 8.0, 0.45, 0.25, 0, 3]]);
    let s = spec(&["A", "B"], &[0, 3], json!({}));
    let whole = run("repair_drop_whole", &m, &s);
    assert_eq!(whole["unrouted_nets"], json!([]));
    let old_dv: Vec<String> = whole["drop_vias"].as_array().unwrap().iter()
        .map(|d| d[0].as_str().unwrap().to_string()).collect();
    assert!(old_dv.contains(&"A".to_string()) && old_dv.contains(&"B".to_string()),
            "both unused fixed vias dropped on F.Cu run: {:?}", whole["drop_vias"]);
    let dir = std::env::temp_dir().join(format!("pcbr_tiny_repair_drop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fw = dir.join("whole.json");
    std::fs::write(&fw, whole.to_string()).unwrap();
    // Block F.Cu along A's path only, forcing A onto B.Cu through its restored fixed via at (3.0, 4.0)
    let mut m2 = m.clone();
    m2["pads"].as_array_mut().unwrap().push(json!({
        "ref": "W0", "num": "1", "net": "W", "pos": [7.0, 4.0], "layers": [0],
        "polys": [[[0], [rect(6.8, 0.6, 7.2, 6.2)]]], "drill": null
    }));
    let (sol, log) = run_env("repair_drop_redo", &m2, &s, &[
        ("PCBR_REPAIR_FROM", fw.to_str().unwrap()),
        ("PCBR_REPAIR_NETS", "A"),
        ("PCBR_REPAIR_RING", "0"),
    ]);
    assert_eq!(sol["unrouted_nets"], json!([]), "A routed on B.Cu:\n{log}");
    let new_dv = sol["drop_vias"].as_array().unwrap();
    assert!(!new_dv.iter().any(|d| d[0] == "A"),
            "A's restored fixed via is now used and must not stay in drop_vias: {new_dv:?}\n{log}");
    assert!(new_dv.iter().any(|d| d[0] == "B"),
            "kept net B must keep its old drop_vias entry: {new_dv:?}\n{log}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_search_that_dies_ends_the_run_with_its_panic() {
    // where panics unwind (debug builds) a spawned search that panicked sent its scheduler no result; rayon keeps a
    // job's panic until the scope ends, and the scope ended only with every result in - the run waited for ever with
    // no CPU and nothing in the log. The scheduler gets the panic now: the run ends with it and names the net
    use std::io::Read;
    for sched in ["queue"] {
        let m = model(&[("A", (0.5, 3.0), (13.5, 3.0)), ("B", (0.5, 6.0), (13.5, 6.0)), ("C", (0.5, 9.0), (13.5, 9.0))]);
        let mut s = spec(&["A", "B", "C"], &[0], json!({}));
        s["params"]["schedule"] = json!(sched);
        let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_search_dies_{}_{}", sched, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
        std::fs::write(&mp, m.to_string()).unwrap();
        std::fs::write(&sp, s.to_string()).unwrap();
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).env("PCBR_TEST_SEARCH_PANIC", "B")
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let mut err = child.stderr.take().unwrap();
        let reader = std::thread::spawn(move || { let mut t = String::new(); err.read_to_string(&mut t).ok(); t });
        let t0 = std::time::Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break Some(st);
            }
            if t0.elapsed().as_secs() >= 45 {
                child.kill().ok();
                child.wait().ok();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let log = reader.join().unwrap();
        let status = status.unwrap_or_else(|| panic!("{sched}: the run waits for a search that died:\n{log}"));
        assert!(!status.success(), "{sched}: a dead search is not a finished run:\n{log}");
        assert!(log.contains("PCBR_TEST_SEARCH_PANIC: the search of B dies"), "{sched}: the panic is in the log:\n{log}");
        // a release build aborts at the panic (profile: panic = "abort"); where panics unwind the scheduler hands it on
        assert!(!cfg!(debug_assertions) || log.contains("the search of B died - the run ends with its panic"), "{sched}: the net is named:\n{log}");
        assert!(!op.exists(), "{sched}: no solution of a run that died");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn a_via_that_cuts_a_plane_apart_is_moved_and_an_unhealed_cut_counts_as_open() {
    // An hourglass plane P on In1.Cu: left half (x 1..6.0, y 1..11) and right half (x 8.0..11, y 2..10) joined by a
    // 0.70 mm-tall, 2.0 mm-long neck (x 6.0..8.0, y 5.65..6.35). P0 (3, 6) and P1 (9.5, 6) have fixed vias into their
    // halves, and P1 is boxed in on both routing layers so P cannot bridge the cut with a track of its own. Net A runs
    // from F.Cu (5.5, 6) to B.Cu (7.0, 6); a wall on B.Cu covers x 4.0..6.6, y 5.0..7.0 so A's shortest phase-1 route
    // puts its via squarely in the middle of the neck at (7.0, 6.0), splitting P into two pieces.
    // - Without healing (PCBR_PLANE_HEAL=0): P stays cut apart and PCBR_DONE names P among the unrouted.
    // - With healing (default): the router moves A's via off the neck so P stays one piece, refill check reports 0
    //   pieces not joined, and both A and P are routed.
    let mut m = model(&[]);
    let mut pads = vec![
        json!({"ref": "A0", "num": "1", "net": "A", "pos": [5.5, 6.0], "layers": [0], "polys": [[[0], [sq(5.5, 6.0, 0.2)]]], "drill": null}),
        json!({"ref": "A1", "num": "1", "net": "A", "pos": [7.0, 6.0], "layers": [3], "polys": [[[3], [sq(7.0, 6.0, 0.15)]]], "drill": null}),
        json!({"ref": "P0", "num": "1", "net": "P", "pos": [3.0, 6.0], "layers": [0], "polys": [[[0], [sq(3.0, 6.0, 0.25)]]], "drill": null}),
        json!({"ref": "P1", "num": "1", "net": "P", "pos": [9.5, 6.0], "layers": [0], "polys": [[[0], [sq(9.5, 6.0, 0.25)]]], "drill": null}),
        // wall on B.Cu blocking a via at A0 so A's shortest path drops its via in the neck at A1
        json!({"ref": "WB", "num": "1", "net": "W", "pos": [5.3, 6.0], "layers": [3], "polys": [[[3], [rect(4.0, 5.0, 6.6, 7.0)]]], "drill": null}),
    ];
    // box P1 in on both routing layers so P cannot bridge the cut with a track of its own
    for (k, r) in [rect(8.5, 5.0, 10.5, 5.3), rect(8.5, 6.7, 10.5, 7.0), rect(8.5, 5.0, 8.8, 7.0), rect(10.2, 5.0, 10.5, 7.0)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("WF{k}"), "num": "1", "net": "W", "pos": [9.5, 6.0], "layers": [0, 3],
                         "polys": [[[0, 3], [r]]], "drill": null}));
    }
    m["pads"] = json!(pads);
    m["fps"] = json!([{"ref": "A0", "pos": [5.5, 6.0], "side": "F"}, {"ref": "A1", "pos": [7.0, 6.0], "side": "B"},
                      {"ref": "P0", "pos": [3.0, 6.0], "side": "F"}, {"ref": "P1", "pos": [9.5, 6.0], "side": "F"}]);
    m["vias"] = json!([["P", 3.0, 6.0, 0.45, 0.25, 0, 3], ["P", 9.5, 6.0, 0.45, 0.25, 0, 3]]);
    let plane = json!([[1.0, 1.0], [6.0, 1.0], [6.0, 5.65], [8.0, 5.65], [8.0, 2.0], [11.0, 2.0],
                       [11.0, 10.0], [8.0, 10.0], [8.0, 6.35], [6.0, 6.35], [6.0, 11.0], [1.0, 11.0]]);
    m["zones"] = json!([{"net": "P", "layers": [1], "keepout": null, "outline": [plane], "filled": {"1": [plane]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let s = spec(&["A"], &[0, 3], json!({"planes": ["P"]}));

    // Without plane healing: A's via cuts P, and PCBR_DONE must report P as unrouted (never 0 unrouted)
    let (sol0, log0) = run_env("planecut_off", &m, &s, &[("PCBR_PLANE_HEAL", "0")]);
    assert_eq!(sol0["predicted_unjoined"], json!(["P1.1"]), "phase 1 puts A's via in the neck and cuts P:\n{log0}");
    assert_eq!(sol0["unrouted"], json!(1), "a cut-off plane counts as open:\n{log0}");
    assert_eq!(sol0["unrouted_nets"], json!(["P"]), "PCBR_DONE names P among the unrouted:\n{log0}");
    assert_eq!(net(&sol0, "P")["routed"], json!(false), "{log0}");
    assert!(log0.contains("PCBR_DONE 1 of 2 nets routed, 1 unrouted [\"P\"]"), "PCBR_DONE line:\n{log0}");
    let chk0 = refill_check("planecut_off_chk", &m, &s, &sol0);
    assert!(chk0.contains("PCBR_REFILL_CHECK 1 pieces not joined"), "{chk0}");

    // With plane healing (default): A's via moves off the neck, P stays one piece, 0 unrouted
    let (sol1, log1) = run_raw("planecut_on", &m, &s);
    assert!(log1.contains("plane heal (round 1):"), "plane heal ran:\n{log1}");
    assert_eq!(sol1["predicted_unjoined"], json!([]), "P stays in one piece:\n{log1}");
    assert_eq!(sol1["unrouted"], json!(0), "every net routed:\n{log1}");
    assert_eq!(sol1["unrouted_nets"], json!([]), "{log1}");
    assert!(net(&sol1, "A")["routed"].as_bool().unwrap(), "A stays routed:\n{log1}");
    assert!(net(&sol1, "P")["routed"].as_bool().unwrap(), "P is joined:\n{log1}");
    assert!(log1.contains("PCBR_DONE 2 of 2 nets routed, 0 unrouted []"), "PCBR_DONE line:\n{log1}");
    let chk1 = refill_check("planecut_on_chk", &m, &s, &sol1);
    assert!(chk1.contains("PCBR_REFILL_CHECK 0 pieces not joined"), "{chk1}");
}

#[test]
fn a_plane_cut_by_two_nets_vias_in_a_wide_neck_is_healed() {
    // Two nets A and B drop vias side by side across a 1.45 mm-tall, 2.0 mm-long neck (x 6.0..8.0, y 5.275..6.725) of
    // plane P on In1.Cu. Neither via alone would close the 1.45 mm neck, but together (at y ~5.65 and y ~6.35) their
    // clearance holes seal it completely. Healing moves a culprit off a bridge across the neck so P stays in one piece
    // and A and B both stay routed.
    let mut m = model(&[]);
    let mut pads = vec![
        json!({"ref": "A0", "num": "1", "net": "A", "pos": [5.5, 5.65], "layers": [0], "polys": [[[0], [sq(5.5, 5.65, 0.2)]]], "drill": null}),
        json!({"ref": "A1", "num": "1", "net": "A", "pos": [7.0, 5.65], "layers": [3], "polys": [[[3], [sq(7.0, 5.65, 0.2)]]], "drill": null}),
        json!({"ref": "B0", "num": "1", "net": "B", "pos": [5.5, 6.35], "layers": [0], "polys": [[[0], [sq(5.5, 6.35, 0.2)]]], "drill": null}),
        json!({"ref": "B1", "num": "1", "net": "B", "pos": [7.0, 6.35], "layers": [3], "polys": [[[3], [sq(7.0, 6.35, 0.2)]]], "drill": null}),
        json!({"ref": "P0", "num": "1", "net": "P", "pos": [3.0, 6.0], "layers": [0], "polys": [[[0], [sq(3.0, 6.0, 0.25)]]], "drill": null}),
        json!({"ref": "P1", "num": "1", "net": "P", "pos": [9.5, 6.0], "layers": [0], "polys": [[[0], [sq(9.5, 6.0, 0.25)]]], "drill": null}),
        json!({"ref": "WB", "num": "1", "net": "W", "pos": [5.3, 6.0], "layers": [3], "polys": [[[3], [rect(4.0, 4.8, 6.6, 7.2)]]], "drill": null}),
    ];
    for (k, r) in [rect(8.5, 5.0, 10.5, 5.3), rect(8.5, 6.7, 10.5, 7.0), rect(8.5, 5.0, 8.8, 7.0), rect(10.2, 5.0, 10.5, 7.0)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("WF{k}"), "num": "1", "net": "W", "pos": [9.5, 6.0], "layers": [0, 3],
                         "polys": [[[0, 3], [r]]], "drill": null}));
    }
    m["pads"] = json!(pads);
    m["fps"] = json!([{"ref": "A0", "pos": [5.5, 5.65], "side": "F"}, {"ref": "A1", "pos": [7.0, 5.65], "side": "B"},
                      {"ref": "B0", "pos": [5.5, 6.35], "side": "F"}, {"ref": "B1", "pos": [7.0, 6.35], "side": "B"},
                      {"ref": "P0", "pos": [3.0, 6.0], "side": "F"}, {"ref": "P1", "pos": [9.5, 6.0], "side": "F"}]);
    m["vias"] = json!([["P", 3.0, 6.0, 0.45, 0.25, 0, 3], ["P", 9.5, 6.0, 0.45, 0.25, 0, 3]]);
    let plane = json!([[1.0, 1.0], [6.0, 1.0], [6.0, 5.275], [8.0, 5.275], [8.0, 2.0], [11.0, 2.0],
                       [11.0, 10.0], [8.0, 10.0], [8.0, 6.725], [6.0, 6.725], [6.0, 11.0], [1.0, 11.0]]);
    m["zones"] = json!([{"net": "P", "layers": [1], "keepout": null, "outline": [plane], "filled": {"1": [plane]}, "min_width": 0.15, "pad_conn": "solid"}]);
    let s = spec(&["A", "B"], &[0, 3], json!({"planes": ["P"]}));

    let (sol0, log0) = run_env("planecut2_off", &m, &s, &[("PCBR_PLANE_HEAL", "0")]);
    assert_eq!(sol0["predicted_unjoined"], json!(["P1.1"]), "A and B together cut P:\n{log0}");
    assert_eq!(sol0["unrouted_nets"], json!(["P"]), "{log0}");

    let (sol1, log1) = run_raw("planecut2_on", &m, &s);
    assert!(log1.contains("plane heal (round 1):"), "plane heal ran:\n{log1}");
    assert_eq!(sol1["predicted_unjoined"], json!([]), "P stays in one piece:\n{log1}");
    assert_eq!(sol1["unrouted_nets"], json!([]), "{log1}");
    assert!(log1.contains("PCBR_DONE 3 of 3 nets routed, 0 unrouted []"), "{log1}");
    let chk1 = refill_check("planecut2_on_chk", &m, &s, &sol1);
    assert!(chk1.contains("PCBR_REFILL_CHECK 0 pieces not joined"), "{chk1}");
}

#[test]
fn a_plane_cut_keeps_a_pinned_via_and_moves_another_via_instead() {
    // Plane P on In1.Cu has two parallel 0.70 mm necks (y 4.65..5.35 and y 6.65..7.35, separated by a pour keep-out
    // bar). Net A drops its via in the top neck at (7.0, 5.0) inside a closed B.Cu pocket (so A's ONLY legal via site
    // is there); net B (in a length group, so Dijkstra prefers moving A first, weight 100 vs 300) drops its via in
    // the bottom neck at (7.0, 7.0) and can move its via elsewhere. Together A and B seal both necks and cut P apart.
    // Healing tries A first, sees A cannot move off the bridge, keeps A's via (`stay`), finds the second neck's bridge
    // through B, moves B, and leaves P in one piece with both A and B routed.
    let mut m = model(&[]);
    let mut pads = vec![
        json!({"ref": "A0", "num": "1", "net": "A", "pos": [5.5, 5.0], "layers": [0], "polys": [[[0], [sq(5.5, 5.0, 0.2)]]], "drill": null}),
        json!({"ref": "A1", "num": "1", "net": "A", "pos": [7.0, 5.0], "layers": [3], "polys": [[[3], [sq(7.0, 5.0, 0.15)]]], "drill": null}),
        json!({"ref": "B0", "num": "1", "net": "B", "pos": [5.5, 7.0], "layers": [0], "polys": [[[0], [sq(5.5, 7.0, 0.2)]]], "drill": null}),
        json!({"ref": "B1", "num": "1", "net": "B", "pos": [7.0, 7.0], "layers": [3], "polys": [[[3], [sq(7.0, 7.0, 0.15)]]], "drill": null}),
        json!({"ref": "P0", "num": "1", "net": "P", "pos": [3.0, 6.0], "layers": [0], "polys": [[[0], [sq(3.0, 6.0, 0.25)]]], "drill": null}),
        json!({"ref": "P1", "num": "1", "net": "P", "pos": [9.5, 6.0], "layers": [0], "polys": [[[0], [sq(9.5, 6.0, 0.25)]]], "drill": null}),
        // wall on B.Cu blocking vias west of the necks, plus pocket walls closing A1 on B.Cu on all 4 sides
        json!({"ref": "WB", "num": "1", "net": "W", "pos": [5.3, 6.0], "layers": [3], "polys": [[[3], [rect(4.0, 4.0, 6.6, 8.0)]]], "drill": null}),
        json!({"ref": "WA0", "num": "1", "net": "W", "pos": [7.0, 4.5], "layers": [3], "polys": [[[3], [rect(6.5, 4.4, 7.5, 4.6)]]], "drill": null}),
        json!({"ref": "WA1", "num": "1", "net": "W", "pos": [7.5, 5.0], "layers": [3], "polys": [[[3], [rect(7.4, 4.4, 7.6, 5.6)]]], "drill": null}),
        json!({"ref": "WA2", "num": "1", "net": "W", "pos": [7.0, 5.5], "layers": [3], "polys": [[[3], [rect(6.5, 5.4, 7.6, 5.6)]]], "drill": null}),
    ];
    for (k, r) in [rect(8.5, 5.0, 10.5, 5.3), rect(8.5, 6.7, 10.5, 7.0), rect(8.5, 5.0, 8.8, 7.0), rect(10.2, 5.0, 10.5, 7.0)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("WF{k}"), "num": "1", "net": "W", "pos": [9.5, 6.0], "layers": [0, 3],
                         "polys": [[[0, 3], [r]]], "drill": null}));
    }
    m["pads"] = json!(pads);
    m["fps"] = json!([{"ref": "A0", "pos": [5.5, 5.0], "side": "F"}, {"ref": "A1", "pos": [7.0, 5.0], "side": "B"},
                      {"ref": "B0", "pos": [5.5, 7.0], "side": "F"}, {"ref": "B1", "pos": [7.0, 7.0], "side": "B"},
                      {"ref": "P0", "pos": [3.0, 6.0], "side": "F"}, {"ref": "P1", "pos": [9.5, 6.0], "side": "F"}]);
    m["vias"] = json!([["P", 3.0, 6.0, 0.45, 0.25, 0, 3], ["P", 9.5, 6.0, 0.45, 0.25, 0, 3]]);
    let plane = json!([[1.0, 1.0], [6.0, 1.0], [6.0, 4.65], [8.0, 4.65], [8.0, 2.0], [11.0, 2.0],
                       [11.0, 10.0], [8.0, 10.0], [8.0, 7.35], [6.0, 7.35], [6.0, 11.0], [1.0, 11.0]]);
    let bar = rect(6.1, 5.45, 7.9, 6.55);
    m["zones"] = json!([
        {"net": "P", "layers": [1], "keepout": null, "outline": [plane], "filled": {"1": [plane]}, "min_width": 0.15, "pad_conn": "solid"},
        {"net": "", "layers": [1], "keepout": {"tracks": false, "vias": false, "pads": false, "pours": true, "fps": false}, "outline": [bar], "filled": {}}
    ]);
    let s = spec(&["A", "B"], &[0, 3], json!({"planes": ["P"], "length_groups": [{"name": "g", "nets": ["B"], "max_delta": 5.0}]}));

    let (sol0, log0) = run_env("planecut_pin_off", &m, &s, &[("PCBR_PLANE_HEAL", "0")]);
    assert_eq!(sol0["predicted_unjoined"], json!(["P1.1"]), "A and B together seal both necks:\n{log0}");
    assert_eq!(sol0["unrouted_nets"], json!(["P"]), "{log0}");

    let (sol1, log1) = run_raw("planecut_pin_on", &m, &s);
    assert!(log1.contains("keeping their vias and looking for another bridge"), "A stayed pinned and B moved instead:\n{log1}");
    assert_eq!(sol1["predicted_unjoined"], json!([]), "P stays in one piece:\n{log1}");
    assert_eq!(sol1["unrouted_nets"], json!([]), "both A and B stay routed:\n{log1}");
    assert!(log1.contains("PCBR_DONE 3 of 3 nets routed, 0 unrouted []"), "{log1}");
    let chk1 = refill_check("planecut_pin_on_chk", &m, &s, &sol1);
    assert!(chk1.contains("PCBR_REFILL_CHECK 0 pieces not joined"), "{chk1}");
}

/// DP / DN from J1 (x 1) to J2 (x 13), as the legs test above, plus what a real line has on its way: an ESD clamp E
/// whose pads E.1 (DP) and E.2 (DN) lie 3 mm below the line at x 7, and a second DN pad J1.3 (a twin pin of the
/// connector) 1.0 mm below J1's. Three P islands, four N islands.
fn pair_with_clamp_and_twin_pad() -> (Value, Value) {
    let mut m = model(&[("DP", (1.0, 5.6), (13.0, 5.6)), ("DN", (1.0, 6.4), (13.0, 6.4))]);
    for p in m["pads"].as_array_mut().unwrap() {
        let x = p["pos"][0].as_f64().unwrap();
        p["ref"] = json!(if x < 5.0 { "J1" } else { "J2" });
    }
    for f in m["fps"].as_array_mut().unwrap() {
        let x = f["pos"][0].as_f64().unwrap();
        f["ref"] = json!(if x < 5.0 { "J1" } else { "J2" });
    }
    for (r, num, net, x, y) in [("E", "1", "DP", 7.0, 9.4), ("E", "2", "DN", 7.8, 9.4), ("J1", "3", "DN", 1.0, 7.4)] {
        m["pads"].as_array_mut().unwrap().push(json!({"ref": r, "num": num, "net": net, "pos": [x, y], "layers": [0],
                                                       "polys": [[[0], [sq(x, y, 0.3)]]], "drill": null}));
        m["fps"].as_array_mut().unwrap().push(json!({"ref": r, "pos": [x, y], "side": "F"}));
    }
    let s = spec(&["DP", "DN"], &[0, 3], json!({"pairs": [{"p": "DP", "n": "DN", "w": [0.15, 0.15], "gap": [0.15, 0.15], "via_pitch": 0.8,
        "max_skew": 3.0, "max_uncoupled": 12.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5}]}));
    // (the stubs to the clamp and the twin pad are copper of the members that is not beside the mate and counts in the
    // length: the limits of a pair with such stubs are the board's to set, here wide enough for these)
    (m, s)
}

#[test]
fn a_pair_whose_members_pass_a_clamp_and_a_twin_pad_is_planned_by_its_stations() {
    // A pair plan runs between two ends and takes exactly two islands of each member. The clamp and the twin pad made
    // three and four: "NOT set up as a pair (3 / 4 islands (need 2 / 2))", the members routed as ordinary nets, no pair
    // spacing, no plan (board G: USB D+ / D- with a USB-C receptacle's mirrored pins and an ESD part, 100BASE-T1
    // with a TVS and two bias resistors on the way: 26 % and 38 % of their length beside their mate). With the parts the
    // line runs between named (stations) the pair is one leg J1 - J2; the clamp's pads and the twin pad stay islands of
    // their members, joined by the members' own routes
    let (m, mut s) = pair_with_clamp_and_twin_pad();
    let (_, log) = run_raw("stations_off", &m, &s);
    assert!(log.contains("pair DP/DN: NOT set up as a pair (3 / 4 islands (need 2 / 2))"), "without stations:\n{log}");
    s["pairs"][0]["stations"] = json!(["J1", "J2"]);
    let (sol, log) = run_env("stations_plan", &m, &s, &[("PCBR_STOP_AFTER", "0")]);
    assert!(!log.contains("NOT set up as a pair"), "the pair is planned:\n{log}");
    assert!(log.contains("pair DP/DN: stations [\"J1\", \"J2\"]: planned in 1 leg(s); 3 P / 4 N islands in all, 1 / 2 of them not at a leg's end"), "{log}");
    assert!(log.contains("PCBR_STOP_AFTER 0: 0 of 1 plans open"), "one plan, not open:\n{log}");
    let f = |v: &Value| v.as_f64().unwrap();
    // the plan runs from J1 to J2: both ends of its fat net are at the stations' pads
    let xs: Vec<f64> = net(&sol, "DP~DN")["segments"].as_array().unwrap().iter().flat_map(|sg| [f(&sg[1]), f(&sg[3])]).collect();
    let (lo, hi) = (xs.iter().cloned().fold(f64::INFINITY, f64::min), xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    assert!(lo < 3.0 && hi > 11.0, "the plan spans J1 - J2: {lo} .. {hi}");
    // the whole run: every member routed, the middle of the line beside its mate at the class's spacing (0.3 mm centre
    // to centre), the clamp's pads and the twin pad joined
    let (sol, log) = run_env("stations_run", &m, &s, &[]);
    for n in ["DP", "DN"] {
        assert!(net(&sol, n)["routed"].as_bool().unwrap(), "{n}:\n{log}");
    }
    // over x 3 .. 5 DP runs straight at y 5.85 (its half of the pair, 0.3 mm centre to centre from DN's line at y 6.15), DN
    // beside it: the skew control bends DN a little there (bumps up to 0.1 mm high): the stubs to the clamp and the twin
    // pad are copper of the members like any other and P's is the longer
    let ys = |name: &str| -> Vec<f64> {
        let mut out = Vec::new();
        for sg in net(&sol, name)["segments"].as_array().unwrap() {
            let (x0, y0, x1, y1) = (f(&sg[1]), f(&sg[2]), f(&sg[3]), f(&sg[4]));
            for x in [3.0, 3.5, 4.0, 4.5, 5.0] {
                if x >= x0.min(x1) && x <= x0.max(x1) && (x1 - x0).abs() > 1e-9 {
                    out.push(y0 + (y1 - y0) * (x - x0) / (x1 - x0));
                }
            }
        }
        out
    };
    let (yp, yn) = (ys("DP"), ys("DN"));
    assert!(yp.len() >= 5 && yn.len() >= 5, "both members run over x 3 .. 5: {yp:?} {yn:?}\n{log}");
    assert!(yp.iter().all(|y| (y - 5.85).abs() < 0.01), "DP straight at y 5.85: {yp:?}");
    assert!(yn.iter().all(|y| *y > 6.14 && *y < 6.26) && yn.iter().any(|y| (y - 6.15).abs() < 0.01), "DN beside it at 0.3 mm (bumps up to 0.1 mm): {yn:?}");
}

#[test]
fn a_station_the_board_does_not_have_stops_the_run() {
    let (m, mut s) = pair_with_clamp_and_twin_pad();
    s["pairs"][0]["stations"] = json!(["J1", "J9"]);
    let dir: PathBuf = std::env::temp_dir().join(format!("pcbr_tiny_station_missing_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op) = (dir.join("model.json"), dir.join("spec.json"), dir.join("solution.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr")).args([&mp, &sp, &op]).output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "a station the board has no pad at stops the run:\n{log}");
    assert!(log.contains("pair DP/DN: stations [\"J1\", \"J9\"]: station J9 has no pad of DP") && !op.exists(), "{log}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn coarse_to_fine_routes_around_obstacle_and_cuts_expansions() {
    // 20 x 12 mm board at 0.025 mm resolution with an obstacle wall across x=10 (y=3..9) forcing a detour around y<3 or y>9.
    let mut m = model(&[("SIG", (2.0, 6.0), (18.0, 6.0))]);
    m["outline"] = json!([[[0.0, 0.0], [20.0, 0.0], [20.0, 12.0], [0.0, 12.0]]]);
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "OBS", "num": "1", "net": "BLK", "pos": [10.0, 6.0], "layers": [0],
        "polys": [[[0], [[[9.5, 2.8], [10.5, 2.8], [10.5, 9.2], [9.5, 9.2]]]]], "drill": null
    }));
    let mut s = spec(&["SIG"], &[0], json!({"res": 0.025, "clearance": 0.09}));
    s["nets"][0]["width"] = json!(0.10);
    s["params"]["gr_iters"] = json!(0);
    s["params"]["margin"] = json!(5.0);
    let (sol_c, log_c) = run_env("coarse_obs_on", &m, &s, &[]);
    let (sol_f, log_f) = run_env("coarse_obs_off", &m, &s, &[("PCBR_NO_COARSE", "1")]);
    assert!(sol_c["nets"][0]["routed"].as_bool().unwrap(), "coarse failed:\n{log_c}");
    assert!(sol_f["nets"][0]["routed"].as_bool().unwrap(), "fine failed:\n{log_f}");
    // Verify clearance from obstacle rect [9.5..10.5, 2.8..9.2]: every segment stays >= 0.14 mm outside it
    for seg in sol_c["nets"][0]["segments"].as_array().unwrap() {
        let (x1, y1, x2, y2) = (seg[1].as_f64().unwrap(), seg[2].as_f64().unwrap(), seg[3].as_f64().unwrap(), seg[4].as_f64().unwrap());
        for t in 0..=8 {
            let u = t as f64 / 8.0;
            let (px, py) = (x1 + u * (x2 - x1), y1 + u * (y2 - y1));
            let dx = (9.5 - px).max(0.0).max(px - 10.5);
            let dy = (2.8 - py).max(0.0).max(py - 9.2);
            let d = dx.hypot(dy);
            assert!(d >= 0.135, "coarse segment too close to obstacle ({px:.3},{py:.3}) d={d:.4}:\n{log_c}");
        }
    }
    let parse_exp = |log: &str| -> f64 {
        for ln in log.lines() {
            if let Some(i) = ln.find(" M expansions") {
                let s_ = ln[..i].rsplit(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or("0");
                if let Ok(v) = s_.parse::<f64>() {
                    return v;
                }
            }
        }
        panic!("no expansions line in log:\n{log}");
    };
    let (ec, ef) = (parse_exp(&log_c), parse_exp(&log_f));
    assert!(ec * 2.0 < ef, "expected coarse expansions ({ec} M) < half of fine ({ef} M)\ncoarse:\n{log_c}\nfine:\n{log_f}");
}

#[test]
fn coarse_to_fine_squeezes_through_off_lattice_narrow_gap() {
    // Two obstacle walls across x=7 leave a single tight 0.34 mm slot centered at y=6.025 (off the 0.10 mm coarse
    // lattice: track 0.10 + 2*0.09 clearance = 0.28 mm needed, only fine 0.025 mm steps fit cleanly through it).
    let mut m = model(&[("SIG", (2.0, 6.0), (12.0, 6.0))]);
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "OBS1", "num": "1", "net": "BLK", "pos": [7.0, 3.0], "layers": [0],
        "polys": [[[0], [[[6.5, 0.2], [7.5, 0.2], [7.5, 5.855], [6.5, 5.855]]]]], "drill": null
    }));
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "OBS2", "num": "1", "net": "BLK", "pos": [7.0, 9.0], "layers": [0],
        "polys": [[[0], [[[6.5, 6.195], [7.5, 6.195], [7.5, 11.8], [6.5, 11.8]]]]], "drill": null
    }));
    let mut s = spec(&["SIG"], &[0], json!({"res": 0.025, "clearance": 0.09}));
    s["nets"][0]["width"] = json!(0.10);
    s["params"]["gr_iters"] = json!(0);
    let (sol, log) = run_env("coarse_narrow_gap", &m, &s, &[]);
    assert!(sol["nets"][0]["routed"].as_bool().unwrap(), "failed to squeeze through narrow gap:\n{log}");
    let mut crossed = false;
    for seg in sol["nets"][0]["segments"].as_array().unwrap() {
        let (x1, y1, x2, y2) = (seg[1].as_f64().unwrap(), seg[2].as_f64().unwrap(), seg[3].as_f64().unwrap(), seg[4].as_f64().unwrap());
        if x1.min(x2) <= 7.0 && x1.max(x2) >= 7.0 {
            let y_at_7 = if (x2 - x1).abs() > 1e-9 { y1 + (7.0 - x1) * (y2 - y1) / (x2 - x1) } else { y1 };
            assert!(y_at_7 > 5.855 + 0.135 && y_at_7 < 6.195 - 0.135, "bad gap y={y_at_7:.4}:\n{log}");
            crossed = true;
        }
    }
    assert!(crossed, "SIG did not cross x=7 through the slot:\n{log}");
}

#[test]
fn reverse_pocket_prunes_walled_in_target_with_tiny_expansions() {
    // 20 x 12 mm 2-layer board at 0.025 mm resolution (~768k states):
    // SIG's larger start pad (0.8 x 0.8 mm) sits in open space at (2.0, 6.0); its smaller target pad (0.4 x 0.4 mm)
    // at (17.0, 6.0) on F.Cu is walled inside a small 1.2 x 1.2 mm copper box on F.Cu with a keep-out pad on B.Cu
    // preventing any via escape. Forward search without reverse-pocket floods the whole 2-layer board (~0.7 M cells);
    // reverse-pocket proves unreachability from the small trapped pocket in < 5k expansions.
    let mut m = model(&[]);
    m["outline"] = json!([[[0.0, 0.0], [20.0, 0.0], [20.0, 12.0], [0.0, 12.0]]]);
    m["pads"] = json!([
        {"ref": "S0", "num": "1", "net": "SIG", "pos": [2.0, 6.0], "layers": [0], "polys": [[[0], [rect(1.6, 5.6, 2.4, 6.4)]]], "drill": null},
        {"ref": "S1", "num": "1", "net": "SIG", "pos": [17.0, 6.0], "layers": [0], "polys": [[[0], [rect(16.8, 5.8, 17.2, 6.2)]]], "drill": null},
        // Closed copper ring around (17.0, 6.0) on layer 0: interior [16.4..17.6, 5.4..6.6]
        {"ref": "W1", "num": "1", "net": "BLK", "pos": [16.2, 6.0], "layers": [0], "polys": [[[0], [rect(16.0, 5.0, 16.4, 7.0)]]], "drill": null},
        {"ref": "W2", "num": "1", "net": "BLK", "pos": [17.8, 6.0], "layers": [0], "polys": [[[0], [rect(17.6, 5.0, 18.0, 7.0)]]], "drill": null},
        {"ref": "W3", "num": "1", "net": "BLK", "pos": [17.0, 5.2], "layers": [0], "polys": [[[0], [rect(16.0, 5.0, 18.0, 5.4)]]], "drill": null},
        {"ref": "W4", "num": "1", "net": "BLK", "pos": [17.0, 6.8], "layers": [0], "polys": [[[0], [rect(16.0, 6.6, 18.0, 7.0)]]], "drill": null},
        // Copper block on layer 3 covering the pocket so no via can escape
        {"ref": "W5", "num": "1", "net": "BLK", "pos": [17.0, 6.0], "layers": [3], "polys": [[[3], [rect(15.5, 4.5, 18.5, 7.5)]]], "drill": null}
    ]);
    m["fps"] = json!([
        {"ref": "S0", "pos": [2.0, 6.0], "side": "F"},
        {"ref": "S1", "pos": [17.0, 6.0], "side": "F"}
    ]);
    let mut s = spec(&["SIG"], &[0, 3], json!({"res": 0.025, "clearance": 0.09}));
    s["nets"][0]["width"] = json!(0.10);
    s["params"]["gr_iters"] = json!(0);
    s["params"]["max_iters"] = json!(1);
    s["params"]["margin"] = json!(5.0);
    // Use PCBR_NO_COARSE=1 to isolate reverse-pocket vs whole-board fine flood directly
    let (sol_p, log_p) = run_env("pocket_on", &m, &s, &[("PCBR_NO_COARSE", "1")]);
    let (sol_n, log_n) = run_env("pocket_off", &m, &s, &[("PCBR_NO_COARSE", "1"), ("PCBR_NO_POCKET", "1")]);
    assert!(!net(&sol_p, "SIG")["routed"].as_bool().unwrap(), "walled-in target must stay unrouted:\n{log_p}");
    assert!(!net(&sol_n, "SIG")["routed"].as_bool().unwrap(), "walled-in target must stay unrouted:\n{log_n}");
    let parse_exp = |log: &str| -> f64 {
        for ln in log.lines() {
            if let Some(i) = ln.find(" M expansions") {
                let s_ = ln[..i].rsplit(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or("0");
                if let Ok(v) = s_.parse::<f64>() {
                    return v;
                }
            }
        }
        panic!("no expansions line in log:\n{log}");
    };
    let (ep, en) = (parse_exp(&log_p), parse_exp(&log_n));
    assert!(ep <= 0.05 && en >= 0.3 && ep * 10.0 < en,
            "expected reverse-pocket expansions ({ep} M) << no-pocket ({en} M)\non:\n{log_p}\noff:\n{log_n}");
}

#[test]
fn reverse_pocket_never_prunes_tight_neck_or_via_reachable_target() {
    // Same walled target pad at (17.0, 6.0) as above, in two reachable variants that MUST NOT be falsely pruned:
    // (a) tight neck-only slot on layer 0 (width 0.30 mm, neck 0.10 mm, 0.36 mm slot inside neck_len) with B.Cu blocked
    let mut m_neck = model(&[]);
    m_neck["outline"] = json!([[[0.0, 0.0], [20.0, 0.0], [20.0, 12.0], [0.0, 12.0]]]);
    m_neck["pads"] = json!([
        {"ref": "S0", "num": "1", "net": "SIG", "pos": [2.0, 6.0], "layers": [0], "polys": [[[0], [rect(1.6, 5.6, 2.4, 6.4)]]], "drill": null},
        {"ref": "S1", "num": "1", "net": "SIG", "pos": [17.0, 6.0], "layers": [0], "polys": [[[0], [rect(16.8, 5.8, 17.2, 6.2)]]], "drill": null},
        // Left wall split to leave a 0.36 mm slot at y = [5.82 .. 6.18]: fits neck 0.10 + 2*0.098 = 0.296, NOT full 0.30 + 2*0.098 = 0.496
        {"ref": "W1A", "num": "1", "net": "BLK", "pos": [16.2, 5.4], "layers": [0], "polys": [[[0], [rect(16.0, 5.0, 16.4, 5.82)]]], "drill": null},
        {"ref": "W1B", "num": "1", "net": "BLK", "pos": [16.2, 6.6], "layers": [0], "polys": [[[0], [rect(16.0, 6.18, 16.4, 7.0)]]], "drill": null},
        {"ref": "W2", "num": "1", "net": "BLK", "pos": [17.8, 6.0], "layers": [0], "polys": [[[0], [rect(17.6, 5.0, 18.0, 7.0)]]], "drill": null},
        {"ref": "W3", "num": "1", "net": "BLK", "pos": [17.0, 5.2], "layers": [0], "polys": [[[0], [rect(16.0, 5.0, 18.0, 5.4)]]], "drill": null},
        {"ref": "W4", "num": "1", "net": "BLK", "pos": [17.0, 6.8], "layers": [0], "polys": [[[0], [rect(16.0, 6.6, 18.0, 7.0)]]], "drill": null},
        {"ref": "W5", "num": "1", "net": "BLK", "pos": [17.0, 6.0], "layers": [3], "polys": [[[3], [rect(15.5, 4.5, 18.5, 7.5)]]], "drill": null}
    ]);
    m_neck["fps"] = json!([
        {"ref": "S0", "pos": [2.0, 6.0], "side": "F"},
        {"ref": "S1", "pos": [17.0, 6.0], "side": "F"}
    ]);
    let mut s_neck = spec(&["SIG"], &[0, 3], json!({"res": 0.025, "clearance": 0.09}));
    s_neck["nets"][0] = json!({"name": "SIG", "width": 0.30, "neck": 0.10, "neck_len": 2.0});
    s_neck["params"]["gr_iters"] = json!(0);
    s_neck["params"]["margin"] = json!(5.0);
    let (sol_neck, log_neck) = run_env("pocket_neck_ok", &m_neck, &s_neck, &[]);
    assert!(net(&sol_neck, "SIG")["routed"].as_bool().unwrap(), "tight-neck reachable target must not be pruned:\n{log_neck}");

    // (b) completely closed copper wall on F.Cu, with room for a single escape via inside the pocket to B.Cu
    let mut m_via = model(&[]);
    m_via["outline"] = json!([[[0.0, 0.0], [20.0, 0.0], [20.0, 12.0], [0.0, 12.0]]]);
    m_via["pads"] = json!([
        {"ref": "S0", "num": "1", "net": "SIG", "pos": [2.0, 6.0], "layers": [0], "polys": [[[0], [rect(1.6, 5.6, 2.4, 6.4)]]], "drill": null},
        {"ref": "S1", "num": "1", "net": "SIG", "pos": [17.0, 6.0], "layers": [0], "polys": [[[0], [rect(16.8, 5.8, 17.2, 6.2)]]], "drill": null},
        {"ref": "W1", "num": "1", "net": "BLK", "pos": [15.9, 6.0], "layers": [0], "polys": [[[0], [rect(15.7, 4.7, 16.1, 7.3)]]], "drill": null},
        {"ref": "W2", "num": "1", "net": "BLK", "pos": [18.1, 6.0], "layers": [0], "polys": [[[0], [rect(17.9, 4.7, 18.3, 7.3)]]], "drill": null},
        {"ref": "W3", "num": "1", "net": "BLK", "pos": [17.0, 4.9], "layers": [0], "polys": [[[0], [rect(15.7, 4.7, 18.3, 5.1)]]], "drill": null},
        {"ref": "W4", "num": "1", "net": "BLK", "pos": [17.0, 7.1], "layers": [0], "polys": [[[0], [rect(15.7, 6.9, 18.3, 7.3)]]], "drill": null}
    ]);
    m_via["fps"] = json!([
        {"ref": "S0", "pos": [2.0, 6.0], "side": "F"},
        {"ref": "S1", "pos": [17.0, 6.0], "side": "F"}
    ]);
    let mut s_via = spec(&["SIG"], &[0, 3], json!({"res": 0.025, "clearance": 0.09}));
    s_via["nets"][0]["width"] = json!(0.10);
    s_via["params"]["gr_iters"] = json!(0);
    s_via["params"]["margin"] = json!(5.0);
    let (sol_via, log_via) = run_env("pocket_via_ok", &m_via, &s_via, &[]);
    assert!(net(&sol_via, "SIG")["routed"].as_bool().unwrap(), "via-reachable target must not be pruned:\n{log_via}");
    assert!(net(&sol_via, "SIG")["vias"].as_array().unwrap().len() >= 2, "expected via escape out of F.Cu pocket:\n{log_via}");
}

#[test]
fn coarse_to_fine_diff_pair_routes_cleanly_and_cuts_expansions() {
    // 20 x 14 mm board at 0.025 mm resolution with a diff pair DP/DN detouring around a central obstacle wall.
    let mut m = model(&[("DP", (2.0, 6.6), (18.0, 6.6)), ("DN", (2.0, 7.4), (18.0, 7.4))]);
    m["outline"] = json!([[[0.0, 0.0], [20.0, 0.0], [20.0, 14.0], [0.0, 14.0]]]);
    m["rules"]["clearance"] = json!(0.09);
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "OBS", "num": "1", "net": "BLK", "pos": [10.0, 7.0], "layers": [0],
        "polys": [[[0], [rect(9.5, 4.5, 10.5, 9.5)]]], "drill": null
    }));
    let mut s = spec(&["DP", "DN"], &[0], json!({
        "res": 0.025, "clearance": 0.09,
        "pairs": [{"p": "DP", "n": "DN", "w": [0.10], "gap": [0.20], "via_pitch": 0.8, "max_skew": 0.1,
                   "neck_w": 0.09, "neck_gap": 0.10, "neck_len": 1.5}]
    }));
    for n in s["nets"].as_array_mut().unwrap() {
        n["width"] = json!(0.09);
    }
    s["params"]["gr_iters"] = json!(0);
    s["params"]["margin"] = json!(5.0);
    let (sol_c, log_c) = run_env("coarse_pair_on", &m, &s, &[]);
    let (sol_f, log_f) = run_env("coarse_pair_off", &m, &s, &[("PCBR_NO_COARSE", "1")]);
    assert!(net(&sol_c, "DP")["routed"].as_bool().unwrap() && net(&sol_c, "DN")["routed"].as_bool().unwrap(), "coarse pair failed:\n{log_c}");
    assert!(net(&sol_f, "DP")["routed"].as_bool().unwrap() && net(&sol_f, "DN")["routed"].as_bool().unwrap(), "fine pair failed:\n{log_f}");
    assert!(log_c.contains("0 pair members apart"), "pair coupling degraded:\n{log_c}");
    let sum_exp = |log: &str| -> f64 {
        log.lines().filter_map(|ln| {
            let i = ln.find(" M expansions")?;
            ln[..i].rsplit(|c: char| !c.is_ascii_digit() && c != '.').next()?.parse::<f64>().ok()
        }).sum()
    };
    let (ec, ef) = (sum_exp(&log_c), sum_exp(&log_f));
    assert!(ec * 2.0 < ef, "expected coarse pair expansions ({ec:.2} M) < half of fine ({ef:.2} M)\ncoarse:\n{log_c}\nfine:\n{log_f}");
}

#[test]
fn walled_in_opt_matches_no_wall_opt_for_bumps_and_far_detours() {
    // 1-layer board with:
    // - pair D (DP/DN) lengthened over pair E (EP/EN) via pair_lengths bumps
    // - net X trapped in a room whose only exit passes below D (bumps directly below D wall in X and must be turned down)
    // - net Y (3 pads) forced to detour far outside its 1 mm window via an open ocean channel
    let mut m = model(&[
        ("DP", (1.0, 5.6), (13.0, 5.6)),
        ("DN", (1.0, 6.4), (13.0, 6.4)),
        ("EP", (3.0, 9.6), (11.0, 9.6)),
        ("EN", (3.0, 10.4), (11.0, 10.4)),
        ("X", (7.0, 3.6), (7.0, 1.0)),
        ("Y", (1.0, 1.0), (13.0, 1.0)),
    ]);
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "Y3", "num": "1", "net": "Y", "pos": [13.0, 3.0], "layers": [0],
        "polys": [[[0], [sq(13.0, 3.0, 0.3)]]], "drill": null
    }));
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (x0, y0, x1, y1)) in [
        (2.6, 6.6, 11.4, 6.9),
        (5.9, 2.6, 6.5, 4.9),
        (7.5, 2.6, 8.1, 4.9),
        (5.9, 2.6, 8.1, 2.9),
    ]
    .into_iter()
    .enumerate()
    {
        pads.push(json!({"ref": format!("W{k}"), "num": "1", "net": "W", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0], "layers": [0],
                         "polys": [[[0], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    let pair = |p: &str, n: &str| json!({"p": p, "n": n, "w": [0.15], "gap": [0.15], "via_pitch": 0.8, "max_skew": 1.0, "neck_w": 0.15, "neck_gap": 0.15, "neck_len": 0.5});
    let mut s = spec(&["DP", "DN", "EP", "EN", "X", "Y"], &[0], json!({
        "res": 0.025,
        "pairs": [pair("DP", "DN"), pair("EP", "EN")],
        "pair_lengths": [{"name": "ck", "p": "DP", "n": "DN", "over": ["EP", "EN"], "by": 20.0}]
    }));
    s["params"]["margin"] = json!(1.5);
    let (sol_opt, log_opt) = run_env("wall_opt_on", &m, &s, &[]);
    for n in sol_opt["nets"].as_array().unwrap() {
        assert!(n["routed"].as_bool().unwrap(), "opt: {} not routed:\n{log_opt}", n["name"]);
    }
    let lo = log_opt.lines().find(|l| l.contains("pair length ck (before phase 1):")).unwrap_or_else(|| panic!("{log_opt}"));
    assert!(lo.contains("turned down (they wall in [\"X\"])"), "walled_in missed X:\n{lo}");
}

#[test]
fn mini_pathfinder_pocket_solves_corridor_deadlock() {
    // 1-layer 4-lane corridor at x = 4.5..9.5, y = 5.36..6.64 (width 1.28 mm, legal track centers
    // y in [5.55, 6.45], span 0.90 mm): fits FOUR 0.15 mm tracks at 0.30 mm pitch (5.55, 5.85, 6.15, 6.45).
    // Three higher-priority bus nets N1, N2, N3 settle centered at y = 5.70, 6.00, 6.30, leaving only 0.15 mm
    // on either wall (< 0.258 mm track pitch) so N0 is left open after max_iters = 1 + legalize.
    // Greedy sequential rip_route (depth = 1) ripples N0 -> N1 -> N2, hits N3 at depth 0, and fails/rolls back.
    // Local mini-PathFinder pocket negotiation pulls the 4-net pocket together and shifts the entire bundle cleanly.
    let mut m = model(&[
        ("N0", (1.2, 4.60), (12.8, 4.60)),
        ("N1", (3.2, 5.70), (10.8, 5.70)),
        ("N2", (2.4, 6.00), (11.6, 6.00)),
        ("N3", (1.6, 6.30), (12.4, 6.30)),
    ]);
    for p in m["pads"].as_array_mut().unwrap() {
        let nm = p["net"].as_str().unwrap();
        if nm != "N0" {
            let x = p["pos"][0].as_f64().unwrap();
            let y = p["pos"][1].as_f64().unwrap();
            p["polys"] = json!([[[0], [sq(x, y, 0.08)]]]);
        }
    }
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (x0, y0, x1, y1)) in [
        (4.5, 0.2, 9.5, 5.36),
        (4.5, 6.64, 9.5, 11.8),
    ]
    .into_iter()
    .enumerate()
    {
        pads.push(json!({"ref": format!("WALL{k}"), "num": "1", "net": "WALL", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0],
                         "layers": [0], "polys": [[[0], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    let mut s = spec(&["N0", "N1", "N2", "N3"], &[0], json!({}));
    s["nets"] = json!([
        {"name": "N1", "width": 0.15, "priority": 10.0},
        {"name": "N2", "width": 0.15, "priority": 10.0},
        {"name": "N3", "width": 0.15, "priority": 10.0},
        {"name": "N0", "width": 0.15, "priority": 0.0}
    ]);
    s["params"]["max_iters"] = json!(1);
    s["params"]["gr_iters"] = json!(0);
    s["params"]["local_rounds"] = json!(0);
    s["params"]["schedule"] = json!("batches");

    // Greedy sequential rip-up/reroute alone (pocket negotiation disabled) hits depth limit and leaves N0 open.
    let mut s_off = s.clone();
    s_off["params"]["rrr_pocket_max"] = json!(0);
    let (sol_off, log_off) = run_raw("pocket_deadlock_off", &m, &s_off);
    assert_eq!(sol_off["unrouted"], 1, "expected greedy rrr alone to leave 1 net open:\n{log_off}");

    // With local mini-PathFinder pocket negotiation enabled, all 4 nets route cleanly with 0 open nets.
    let mut s_on = s.clone();
    s_on["params"]["rrr_pocket_max"] = json!(10);
    s_on["params"]["rrr_pocket_iters"] = json!(20);
    let (sol_on, log_on) = run_raw("pocket_deadlock_on", &m, &s_on);
    assert_eq!(sol_on["unrouted"], 0, "expected mini-PathFinder pocket to solve 4-net bus shift deadlock:\n{log_on}");
    assert!(
        log_on.contains("routed by pocket negotiation") || log_on.contains("routed by widened pocket negotiation"),
        "expected pocket negotiation log line:\n{log_on}"
    );
}

#[test]
fn anti_cycle_perturbation_pulls_clean_1hop_neighbor() {
    // 1-layer board where SIG_A and SIG_B cross edge-to-edge (forming a conflict plateau) while clean net SIG_C
    // runs within 1 mm of their crossing point. Anti-cycle perturbation detects the plateau and pulls clean
    // 1-hop neighbor SIG_C into reroute while nudging congestion pressure.
    let m = model(&[
        ("SIG_A", (0.6, 6.0), (13.4, 6.0)),
        ("SIG_B", (7.0, 0.6), (7.0, 11.4)),
        ("SIG_C", (4.0, 5.2), (10.0, 5.2)),
    ]);
    let mut s = spec(&["SIG_A", "SIG_B", "SIG_C"], &[0], json!({}));
    s["params"]["gr_iters"] = json!(0);
    s["params"]["max_iters"] = json!(12);
    s["params"]["stall_iters"] = json!(12);
    s["params"]["anti_cycle_iters"] = json!(2);
    s["params"]["rrr_rounds"] = json!(1);
    let (_sol, log) = run_raw("anti_cycle", &m, &s);
    assert!(
        log.contains("anti-cycle perturbation") && log.contains("\"SIG_C\""),
        "expected anti-cycle perturbation pulling clean 1-hop neighbor SIG_C:\n{log}"
    );
}

#[test]
fn anti_cycle_solves_stalled_corridor_plateau() {
    // Same 4-lane corridor where N1..N3 pin N0 during Phase 1: with anti-cycling disabled and no pocket
    // negotiation, Phase 1 stalls with N0 open; with anti-cycle 1-hop perturbation enabled, clean bystanders
    // N2/N3 are pulled into negotiation and Phase 1 converges to 0 conflicts and 0 open nets on its own.
    let mut m = model(&[
        ("N0", (1.2, 4.60), (12.8, 4.60)),
        ("N1", (3.2, 5.70), (10.8, 5.70)),
        ("N2", (2.4, 6.00), (11.6, 6.00)),
        ("N3", (1.6, 6.30), (12.4, 6.30)),
    ]);
    for p in m["pads"].as_array_mut().unwrap() {
        if p["net"].as_str().unwrap() != "N0" {
            let x = p["pos"][0].as_f64().unwrap();
            let y = p["pos"][1].as_f64().unwrap();
            p["polys"] = json!([[[0], [sq(x, y, 0.08)]]]);
        }
    }
    let pads = m["pads"].as_array_mut().unwrap();
    for (k, (x0, y0, x1, y1)) in [(4.5, 0.2, 9.5, 5.36), (4.5, 6.64, 9.5, 11.8)].into_iter().enumerate() {
        pads.push(json!({"ref": format!("WALL{k}"), "num": "1", "net": "WALL", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0],
                         "layers": [0], "polys": [[[0], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    let mut s = spec(&["N0", "N1", "N2", "N3"], &[0], json!({}));
    s["nets"] = json!([
        {"name": "N1", "width": 0.15, "priority": 10.0},
        {"name": "N2", "width": 0.15, "priority": 10.0},
        {"name": "N3", "width": 0.15, "priority": 10.0},
        {"name": "N0", "width": 0.15, "priority": 0.0}
    ]);
    s["params"]["max_iters"] = json!(30);
    s["params"]["gr_iters"] = json!(0);
    s["params"]["local_rounds"] = json!(0);
    s["params"]["rrr_pocket_max"] = json!(0);
    s["params"]["schedule"] = json!("batches");

    let mut s_off = s.clone();
    s_off["params"]["anti_cycle_iters"] = json!(0);
    let (sol_off, log_off) = run_raw("ac_plateau_off", &m, &s_off);
    assert_eq!(sol_off["unrouted"], 1, "expected baseline without anti-cycle to stall with 1 open:\n{log_off}");

    let mut s_on = s.clone();
    s_on["params"]["anti_cycle_iters"] = json!(4);
    let (sol_on, log_on) = run_raw("ac_plateau_on", &m, &s_on);
    assert_eq!(sol_on["unrouted"], 0, "expected anti-cycle perturbation to converge to 0 open:\n{log_on}");
    assert!(log_on.contains("anti-cycle perturbation"), "expected anti-cycle log:\n{log_on}");
}

#[test]
fn single_thread_queue_and_dag_do_not_deadlock() {
    let m = model(&[
        ("SIG_A", (2.0, 2.0), (12.0, 8.0)),
        ("SIG_B", (2.0, 8.0), (12.0, 2.0)),
        ("SIG_C", (2.0, 5.0), (12.0, 5.0)),
    ]);
    for sched in ["queue"] {
        let mut s = spec(&["SIG_A", "SIG_B", "SIG_C"], &[0, 3], json!({}));
        s["params"]["threads"] = json!(1);
        s["params"]["schedule"] = json!(sched);
        s["params"]["max_iters"] = json!(15);
        let (sol, log) = run_raw(&format!("single_thread_{sched}"), &m, &s);
        assert_eq!(sol["unrouted"], 0, "single-thread {sched} failed:\n{log}");
        assert!(!log.contains("SCHED_WAKE_LOST"), "unexpected SCHED_WAKE_LOST under threads=1 ({sched}):\n{log}");
    }
}

#[test]
fn congestion_gate_detects_polarity_swap_bus_crossings_and_walled_in() {
    // 1. Clean board with unswapped pair and parallel bus -> gate passes
    let m_clean = model(&[
        ("DIFF_P", (2.0, 3.0), (12.0, 3.0)),
        ("DIFF_N", (2.0, 4.0), (12.0, 4.0)),
        ("BUS_0", (2.0, 7.0), (12.0, 7.0)),
        ("BUS_1", (2.0, 8.5), (12.0, 8.5)),
    ]);
    let s_clean = spec(&["BUS_0", "BUS_1"], &[0, 3], json!({
        "pairs": [{"p": "DIFF_P", "n": "DIFF_N", "w": [0.15, 0.15], "gap": [0.15, 0.15], "via_pitch": 0.6, "max_skew": 0.2, "neck_w": 0.12, "neck_gap": 0.12, "neck_len": 0.5}],
        "length_groups": [{"name": "bus0", "nets": ["BUS_0", "BUS_1"], "max_delta": 1.0}],
    }));
    let dir = std::env::temp_dir().join(format!("pcbr_tiny_cgate_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, rp) = (dir.join("m.json"), dir.join("s.json"), dir.join("gate.json"));
    std::fs::write(&mp, m_clean.to_string()).unwrap();
    std::fs::write(&sp, s_clean.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr"))
        .args([mp.to_str().unwrap(), sp.to_str().unwrap(), "--congestion-gate", rp.to_str().unwrap(), "--fail-on-gate"])
        .output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "clean gate should pass:\n{log}");
    let rep: Value = serde_json::from_slice(&std::fs::read(&rp).unwrap()).unwrap();
    assert_eq!(rep["gate_pass"], true, "expected clean gate_pass:\n{rep}");
    assert_eq!(rep["pair_polarity_swaps"].as_array().unwrap().len(), 0);
    assert_eq!(rep["bus_crossings"], 0);
    assert_eq!(rep["walled_in_proxy"].as_array().unwrap().len(), 0);

    // 2. Inverted pair polarity + crossed bus + walled-in pad -> gate fails & --fail-on-gate exits 1
    let mut m_bad = model(&[
        ("DIFF_P", (2.0, 3.0), (12.0, 4.0)),
        ("DIFF_N", (2.0, 4.0), (12.0, 3.0)),
        ("BUS_0", (2.0, 7.0), (12.0, 9.0)),
        ("BUS_1", (2.0, 9.0), (12.0, 7.0)),
        ("TRAPPED", (5.0, 10.5), (11.0, 10.5)),
    ]);
    // Surround TRAPPED pad at (5.0, 10.5) on F.Cu with a closed foreign copper box (single-layer spec)
    let pads = m_bad["pads"].as_array_mut().unwrap();
    for (k, (x0, y0, x1, y1)) in [
        (4.2, 9.7, 5.8, 10.0), (4.2, 11.0, 5.8, 11.3),
        (4.2, 9.7, 4.5, 11.3), (5.5, 9.7, 5.8, 11.3),
    ].into_iter().enumerate() {
        pads.push(json!({"ref": format!("BOX{k}"), "num": "1", "net": "FENCE", "pos": [(x0 + x1) / 2.0, (y0 + y1) / 2.0],
                         "layers": [0], "polys": [[[0], [rect(x0, y0, x1, y1)]]], "drill": null}));
    }
    let s_bad = spec(&["BUS_0", "BUS_1", "TRAPPED"], &[0], json!({
        "pairs": [{"p": "DIFF_P", "n": "DIFF_N", "w": [0.15], "gap": [0.15], "via_pitch": 0.6, "max_skew": 0.2, "neck_w": 0.12, "neck_gap": 0.12, "neck_len": 0.5}],
        "length_groups": [{"name": "bus0", "nets": ["BUS_0", "BUS_1"], "max_delta": 1.0}],
    }));
    std::fs::write(&mp, m_bad.to_string()).unwrap();
    std::fs::write(&sp, s_bad.to_string()).unwrap();
    let out2 = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr"))
        .args([mp.to_str().unwrap(), sp.to_str().unwrap(), "--congestion-gate", rp.to_str().unwrap(), "--fail-on-gate"])
        .output().unwrap();
    assert!(!out2.status.success(), "bad gate with --fail-on-gate must exit non-zero");
    let rep2: Value = serde_json::from_slice(&std::fs::read(&rp).unwrap()).unwrap();
    assert_eq!(rep2["gate_pass"], false);
    assert_eq!(rep2["pair_polarity_swaps"].as_array().unwrap().len(), 1, "expected 1 polarity swap: {rep2}");
    assert_eq!(rep2["bus_crossings"], 1, "expected 1 bus crossing: {rep2}");
    assert!(
        rep2["walled_in_proxy"].as_array().unwrap().iter().any(|w| w["net"] == "TRAPPED"),
        "expected TRAPPED in walled_in_proxy: {rep2}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn why_json_exports_open_pockets_and_blocking_components() {
    // Single-layer board bisected vertically by SIG_A from top edge to bottom edge so SIG_B cannot cross;
    // --why-json must export SIG_B's open pocket, SIG_A as blocking routed net, and components/pins in the hot box.
    let mut m = model(&[
        ("SIG_A", (7.0, 0.2), (7.0, 11.8)),
        ("SIG_B", (0.2, 6.0), (13.8, 6.0)),
    ]);
    // Add a 2-pin passive R1 sitting inside SIG_B's crossing pocket
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "R1", "num": "1", "net": "AUX1", "pos": [6.0, 6.0], "layers": [0],
        "polys": [[[0], [sq(6.0, 6.0, 0.25)]]], "drill": null
    }));
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "R1", "num": "2", "net": "AUX2", "pos": [8.0, 6.0], "layers": [0],
        "polys": [[[0], [sq(8.0, 6.0, 0.25)]]], "drill": null
    }));
    m["fps"].as_array_mut().unwrap().push(json!({"ref": "R1", "pos": [7.0, 6.0], "side": "F"}));
    let mut s = spec(&["SIG_A", "SIG_B"], &[0], json!({}));
    s["nets"] = json!([
        {"name": "SIG_A", "width": 0.15, "priority": 10.0},
        {"name": "SIG_B", "width": 0.15, "priority": 0.0}
    ]);
    s["params"]["max_iters"] = json!(8);
    s["params"]["rrr_rounds"] = json!(1);
    let dir = std::env::temp_dir().join(format!("pcbr_tiny_whyjson_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mp, sp, op, wp) = (dir.join("m.json"), dir.join("s.json"), dir.join("sol.json"), dir.join("why.json"));
    std::fs::write(&mp, m.to_string()).unwrap();
    std::fs::write(&sp, s.to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr"))
        .args([mp.to_str().unwrap(), sp.to_str().unwrap(), op.to_str().unwrap(), "--why-json", wp.to_str().unwrap()])
        .output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "pcbr --why-json failed:\n{log}");
    assert!(log.contains("PCBR_WHY_JSON"), "expected PCBR_WHY_JSON log:\n{log}");
    let why: Value = serde_json::from_slice(&std::fs::read(&wp).unwrap()).unwrap();
    assert_eq!(why["unrouted_count"], 1, "expected 1 unrouted net in why.json: {why}");
    assert!(!why["hot_boxes"].as_array().unwrap().is_empty(), "expected non-empty hot_boxes: {why}");
    assert!(
        why["blocking_components"].as_array().unwrap().iter().any(|c| c["ref"] == "R1" && c["pad_count"] == 2),
        "expected passive R1 in blocking_components: {why}"
    );
    assert!(!why["blocking_pins"].as_array().unwrap().is_empty(), "expected blocking_pins: {why}");
    let u0 = &why["unrouted_nets"][0];
    assert!(!u0["blocking_nets"].as_array().unwrap().is_empty(), "expected blocking routed net named: {why}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn multi_candidate_with_walled_in_why_need_never_deadlocks() {
    // Regression: running multiple side-by-side candidates (including candidates >= threads) when multiple
    // unroutable nets trigger WHY NEED previously deadlocked via:
    //  1) Rayon worker-pool starvation (candidates occupying all workers while blocked in queue_round's next_result),
    //  2) nested Rayon work-stealing self-deadlock on pool[slot()].lock() and WHY_LOCK across WHY NEED's par_iter.
    let mut m = model(&[
        ("A", (2.0, 2.0), (12.0, 2.0)),
        ("B", (2.0, 4.0), (12.0, 4.0)),
        ("TRAPPED_A", (2.0, 8.5), (12.0, 8.5)),
        ("TRAPPED_B", (2.0, 10.5), (12.0, 10.5)),
    ]);
    // Full-height copper wall blocking TRAPPED_A & TRAPPED_B on the only routing layer so WHY NEED runs concurrently
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "W0", "num": "1", "net": "W", "pos": [7.0, 9.5], "layers": [0],
        "polys": [[[0], [rect(6.7, 6.2, 7.3, 11.9)]]], "drill": null
    }));
    m["pads"].as_array_mut().unwrap().push(json!({
        "ref": "W1", "num": "1", "net": "W", "pos": [1.0, 6.4], "layers": [0],
        "polys": [[[0], [rect(0.1, 6.2, 7.3, 6.6)]]], "drill": null
    }));
    for threads in [2, 4] {
        let mut s = spec(&["A", "B", "TRAPPED_A", "TRAPPED_B"], &[0], json!({}));
        s["params"]["candidates"] = json!(4);
        s["params"]["threads"] = json!(threads);
        s["params"]["max_iters"] = json!(6);
        s["params"]["rrr_rounds"] = json!(1);
        let dir = std::env::temp_dir().join(format!("pcbr_tiny_multicand_deadlock_{}_{}", std::process::id(), threads));
        std::fs::create_dir_all(&dir).unwrap();
        let (mp, sp, op) = (dir.join("m.json"), dir.join("s.json"), dir.join("sol.json"));
        std::fs::write(&mp, m.to_string()).unwrap();
        std::fs::write(&sp, s.to_string()).unwrap();
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_pcbr"))
            .args([&mp, &sp, &op])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let t0 = std::time::Instant::now();
        let st = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break Some(st);
            }
            if t0.elapsed().as_secs() >= 30 {
                child.kill().ok();
                child.wait().ok();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert!(st.is_some(), "4-candidate run with threads={threads} and WHY NEED deadlocked (>30s)");
        assert!(st.unwrap().success(), "4-candidate run with threads={threads} failed");
        let sol: Value = serde_json::from_slice(&std::fs::read(&op).unwrap()).unwrap();
        assert_eq!(sol["unrouted_nets"], json!(["TRAPPED_A", "TRAPPED_B"]));
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn placement_stream_and_live_view_use_pcbr() {
    use std::process::{Command, Stdio};
    let m = model(&[("CLK", (2.0, 3.0), (12.0, 3.0))]);
    let s = spec(&["CLK"], &[0, 3], json!({}));
    let dir = std::env::temp_dir().join(format!("pcbr-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sp = dir.join("spec.json");
    std::fs::write(&sp, s.to_string()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pcbr"))
        .arg("-").arg(&sp).arg("-").env("PCBR_QUICK", "1").env("PCBR_LIVE", dir.join("live"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &m).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let sol: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(sol["unrouted"], 0);
    assert!(sol["length_mm"].as_f64().unwrap() > 0.0);
    let read = |file: &str| -> Value {
        serde_json::from_slice(&std::fs::read(dir.join("live").join(file)).unwrap()).unwrap()
    };
    let head = read("head.json");
    assert_eq!(head["engine"], "pcbr");
    assert_eq!(head["done"], true);
    let frame = read(&format!("k{}.json", head["seq"]));
    assert_eq!(frame["stats"]["open"], 0);
    assert!(!frame["state"]["nets"][0][1][0].as_array().unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}
