//! The repair of a finished route (PCBR_REPAIR_FROM=<its solution.json>, run with the model and spec it was routed
//! from). The nets with a problem - the route's open nets, and the nets PCBR_REPAIR_NETS names (a length group out of
//! its limit, say) - are routed again together with the nets in their way; every other net keeps its copper exactly
//! as it is (put on the board as fixed copper: main.rs solution_into), so nothing far off moves and no far-off check
//! changes. A pair member among the problem nets takes its mate along; the other pairs and the plane nets always keep
//! their copper.
//!
//! The nets in the way: a probe (a child run of this binary, PCBR_REPAIR_PROBE=1) routes the problem nets with only
//! the pairs' and the planes' copper in place - where each would run if no other net were routed - and the nets
//! whose copper comes within PCBR_REPAIR_RING mm (1.0) of that way, nearest first, at most PCBR_REPAIR_MAX (60), are
//! routed again with them. PCBR_REPAIR_RING=0: no probe, the problem nets alone. The nets of the length groups keep
//! their (tuned) copper too unless they are a problem net (PCBR_REPAIR_GROUPS=keep, the default since 2026-12-09; redo:
//! they are routed again when they are in the way - board G np_s2 with redo: R4_CLK40 routed again, CLK40 3 ps over its
//! 180 ps where it had 6 ps left; with keep the same repair closed in two passes and no group got worse).
//!
//! Passes: while nets stay open (the problem moved to a net in the way), the repair runs again from its own result - a
//! child run on `<out>.pass<k>.json`, at most PCBR_REPAIR_PASSES (3) in all - and the best result (fewest open nets,
//! then fewest length groups over their limit, then the shortest) is the one written. A repair run negotiates with
//! side-by-side candidates (PCBR_REPAIR_CANDIDATES, else a third of the threads, at most 4 - whatever the spec's
//! params say for its full runs) however few nets it routes: its
//! nets all crowd one spot, so its searches mostly go one after another and the cores are free for other seeds
//! (board G np_s5: 13 threads as slow as 3).
//!
//! The solution written is the whole board's (the kept nets' copper from the old solution, the new copper of the nets
//! routed again, the fixed copper either run dropped), so it goes on into pcbr_apply as a whole route does. Its
//! "repair" key says what was done; the log's PCBR_REPAIR_DONE line the board's state after it.

use crate::geom::{seg_dist, seg_seg_dist};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub struct Repair {
    pub from: String,
    pub old: Value,
    pub problems: BTreeSet<String>,
    pub redo: BTreeSet<String>,
    /// this run is the probe (routes the problem nets with only the pairs and planes in place, writes their ways)
    pub probe: bool,
    pub report: Value,
}

/// a net's copper in a solution: segments (copper layer, x1, y1, x2, y2, width) and vias (x, y, radius, top, bottom)
#[derive(Default)]
pub struct Cu {
    segs: Vec<(usize, f64, f64, f64, f64, f64)>,
    vias: Vec<(f64, f64, f64, usize, usize)>,
}

fn names(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
}

fn copper(sol: &Value, n: &Value, ncu: usize, cu: &mut Cu) {
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    // via_types[0] is the through via (main.rs solution_into); older solutions: "via"
    let vts: Vec<(f64, usize, usize)> = sol["via_types"].as_array().into_iter().flatten()
        .map(|t| (f(&t["d"]), t["top"].as_u64().unwrap_or(0) as usize, t["bottom"].as_u64().unwrap_or(ncu as u64 - 1) as usize)).collect();
    let through = vts.first().copied().unwrap_or((f(&sol["via"]["d"]), 0, ncu - 1));
    for s in n["segments"].as_array().into_iter().flatten() {
        cu.segs.push((s[0].as_u64().unwrap_or(0) as usize, f(&s[1]), f(&s[2]), f(&s[3]), f(&s[4]), f(&s[5])));
    }
    for v in n["vias"].as_array().into_iter().flatten() {
        cu.vias.push((f(&v[0]), f(&v[1]), through.0 / 2.0, through.1, through.2));
    }
    for v in n["tvias"].as_array().into_iter().flatten() {
        let t = vts.get(v[2].as_u64().unwrap_or(0) as usize).copied().unwrap_or(through);
        cu.vias.push((f(&v[0]), f(&v[1]), t.0 / 2.0, t.1, t.2));
    }
}

/// copper edge to copper edge between two nets' copper on a common layer (f64::INFINITY: none shares a layer)
fn gap(a: &Cu, b: &Cu) -> f64 {
    let mut best = f64::INFINITY;
    for s in &a.segs {
        for t in b.segs.iter().filter(|t| t.0 == s.0) {
            best = best.min(seg_seg_dist([s.1, s.2], [s.3, s.4], [t.1, t.2], [t.3, t.4]) - s.5 / 2.0 - t.5 / 2.0);
        }
        for v in b.vias.iter().filter(|v| v.3 <= s.0 && s.0 <= v.4) {
            best = best.min(seg_dist(v.0, v.1, s.1, s.2, s.3, s.4) - s.5 / 2.0 - v.2);
        }
    }
    for v in &a.vias {
        for t in b.segs.iter().filter(|t| v.3 <= t.0 && t.0 <= v.4) {
            best = best.min(seg_dist(v.0, v.1, t.1, t.2, t.3, t.4) - t.5 / 2.0 - v.2);
        }
        for w in b.vias.iter().filter(|w| w.3 <= v.4 && v.3 <= w.4) {
            best = best.min((v.0 - w.0).hypot(v.1 - w.1) - v.2 - w.2);
        }
    }
    best.max(0.0)
}

fn bbox(c: &Cu) -> (f64, f64, f64, f64) {
    let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for s in &c.segs {
        b = (b.0.min(s.1.min(s.3) - s.5), b.1.min(s.2.min(s.4) - s.5), b.2.max(s.1.max(s.3) + s.5), b.3.max(s.2.max(s.4) + s.5));
    }
    for v in &c.vias {
        b = (b.0.min(v.0 - v.2), b.1.min(v.1 - v.2), b.2.max(v.0 + v.2), b.3.max(v.1 + v.2));
    }
    b
}

/// the problem nets, the nets routed again with them, and the old solution reduced to the nets that keep their copper
/// (for main.rs solution_into); the spec reduced to the nets routed again (and the planes). None: no repair run
pub fn setup(a: &[String], spec: &mut Value, model_nets: &HashSet<String>, ncu: usize, log: &dyn Fn(&str)) -> Option<(Repair, Value)> {
    let from = std::env::var("PCBR_REPAIR_FROM").ok()?;
    let old: Value = serde_json::from_slice(&std::fs::read(&from).unwrap_or_else(|e| panic!("PCBR_REPAIR_FROM: cannot read {from}: {e}")))
        .unwrap_or_else(|e| panic!("PCBR_REPAIR_FROM: {from} is no solution json: {e}"));
    let old_nets: Vec<&Value> = old["nets"].as_array().unwrap_or_else(|| panic!("PCBR_REPAIR_FROM: {from} has no nets")).iter().collect();
    let name = |n: &Value| n["name"].as_str().unwrap_or("").to_string();
    let unknown: Vec<String> = old_nets.iter().map(|n| name(n)).filter(|n| !model_nets.contains(n)).collect();
    assert!(unknown.is_empty(), "PCBR_REPAIR_FROM: {from} has nets this model does not know {:?} - it is not a route of this board", &unknown[..unknown.len().min(10)]);
    let spec_nets: BTreeSet<String> = spec["nets"].as_array().into_iter().flatten().map(name).collect();
    let planes: BTreeSet<String> = names(&spec["planes"]).into_iter().collect();
    let pairs: Vec<(String, String)> = spec["pairs"].as_array().into_iter().flatten()
        .map(|p| (p["p"].as_str().unwrap_or("").to_string(), p["n"].as_str().unwrap_or("").to_string())).collect();
    let member = |n: &str| pairs.iter().any(|(p, q)| p == n || q == n);
    let keep_groups = match std::env::var("PCBR_REPAIR_GROUPS").as_deref() {
        Ok("keep") | Err(_) => true,
        Ok("redo") => false,
        Ok(v) => panic!("PCBR_REPAIR_GROUPS: keep or redo, not {v}"),
    };
    let grouped: BTreeSet<String> = spec["length_groups"].as_array().into_iter().flatten().flat_map(|g| names(&g["nets"])).collect();
    let mut groups_kept: Vec<String> = Vec::new();
    let probe = std::env::var("PCBR_REPAIR_PROBE").is_ok_and(|v| v == "1");
    let named: Vec<String> = std::env::var("PCBR_REPAIR_NETS").unwrap_or_default().split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty()).map(String::from).collect();
    for n in &named {
        assert!(spec_nets.contains(n), "PCBR_REPAIR_NETS: {n} is no net of the spec");
        assert!(!planes.contains(n), "PCBR_REPAIR_NETS: {n} is a plane net - its copper always stays (name the nets of its pads' way instead)");
    }
    let open: Vec<String> = old_nets.iter().filter(|n| n["routed"] == false).map(|n| name(n)).filter(|n| spec_nets.contains(n) && !planes.contains(n)).collect();
    let mut problems: BTreeSet<String> = open.iter().chain(&named).cloned().collect();
    for (p, q) in &pairs {
        if problems.contains(p) || problems.contains(q) {
            problems.insert(p.clone());
            problems.insert(q.clone());
        }
    }
    if problems.is_empty() {
        log(&format!("PCBR_REPAIR_NOTHING {from}: no open net and none named (PCBR_REPAIR_NETS) - nothing to route again; the solution is written as it was"));
        std::fs::write(&a[3], serde_json::to_vec(&old).unwrap()).expect("write solution");
        std::process::exit(0);
    }
    let mut redo = problems.clone();
    let mut report = json!({"from": from, "open": open, "named": named, "problems": problems});
    if !probe {
        let ring: f64 = std::env::var("PCBR_REPAIR_RING").ok().map(|v| v.parse().expect("PCBR_REPAIR_RING: mm")).unwrap_or(1.0);
        let maxn: usize = std::env::var("PCBR_REPAIR_MAX").ok().map(|v| v.parse().expect("PCBR_REPAIR_MAX: a count")).unwrap_or(60);
        if ring > 0.0 {
            // the probe: the problem nets routed with only the pairs' and the planes' copper in place
            let (out, lg) = (format!("{}.probe.json", a[3]), format!("{}.probe.log", a[3]));
            let t = std::time::Instant::now();
            let st = std::process::Command::new(std::env::current_exe().expect("this binary"))
                .args([&a[1], &a[2], &out])
                .env("PCBR_REPAIR_PROBE", "1")
                .env("PCBR_REPAIR_NETS", problems.iter().cloned().collect::<Vec<_>>().join(" "))
                .env_remove("PCBR_STOP_AFTER")
                .stdout(std::process::Stdio::null())
                .stderr(std::fs::File::create(&lg).unwrap_or_else(|e| panic!("PCBR_REPAIR: cannot write {lg}: {e}")))
                .status().expect("the probe run");
            assert!(st.success(), "PCBR_REPAIR: the probe run failed ({st}) - its log: {lg}");
            let pv: Value = serde_json::from_slice(&std::fs::read(&out).expect("the probe's ways")).expect("the probe's json");
            let mut way = Cu::default();
            let mut no_way = Vec::new();
            for n in pv["nets"].as_array().into_iter().flatten().filter(|n| problems.contains(&name(n))) {
                copper(&pv, n, ncu, &mut way);
                if n["routed"] == false {
                    no_way.push(name(n));
                }
            }
            // the nets in the way: copper within the ring of the problem nets' ways, nearest first
            let wb = bbox(&way);
            let mut near: Vec<(f64, String)> = Vec::new();
            for n in &old_nets {
                let nm = name(n);
                if problems.contains(&nm) || planes.contains(&nm) || member(&nm) || !spec_nets.contains(&nm) {
                    continue;
                }
                if keep_groups && grouped.contains(&nm) {
                    groups_kept.push(nm);
                    continue;
                }
                let mut c = Cu::default();
                copper(&old, n, ncu, &mut c);
                let b = bbox(&c);
                if b.0 > wb.2 + ring || b.2 < wb.0 - ring || b.1 > wb.3 + ring || b.3 < wb.1 - ring {
                    continue;
                }
                let d = gap(&way, &c);
                if d <= ring {
                    near.push((d, nm));
                }
            }
            near.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.cmp(&y.1)));
            let cut = near.len().saturating_sub(maxn);
            near.truncate(maxn);
            log(&format!("repair: the probe ({:.1} s, its log {lg}) routed the {} problem nets with only the pairs' and the planes' copper in place{}; {} nets have copper within {ring} mm of their ways and are routed again with them{}: {:?}",
                         t.elapsed().as_secs_f64(), problems.len(),
                         if no_way.is_empty() { String::new() } else { format!(" - NO WAY even so for {no_way:?}: fixed copper walls them in, a repair by routing cannot help (placement or spec)") },
                         near.len(), if cut > 0 { format!(" ({cut} more farther off left out: PCBR_REPAIR_MAX {maxn})") } else { String::new() },
                         near.iter().map(|(d, n)| format!("{n} {d:.2}")).collect::<Vec<_>>()));
            if keep_groups {
                // (the ring's group nets only, those farther off would keep theirs anyway)
                groups_kept.retain(|g| {
                    let mut c = Cu::default();
                    old_nets.iter().filter(|n| name(n) == *g).for_each(|n| copper(&old, n, ncu, &mut c));
                    gap(&way, &c) <= ring
                });
                log(&format!("repair: {} nets of length groups in the ring keep their copper (PCBR_REPAIR_GROUPS=keep, the default): {:?}", groups_kept.len(), groups_kept));
            }
            report["probe"] = json!({"seconds": t.elapsed().as_secs_f64(), "log": lg, "no_way": no_way, "ring": ring, "max": maxn, "left_out": cut,
                                     "near": near.iter().map(|(d, n)| json!([n, d])).collect::<Vec<_>>()});
            redo.extend(near.into_iter().map(|x| x.1));
        }
    }
    // the copper that stays: in the probe only the pairs' and the planes', else every net's not routed again
    let keep = |n: &str| if probe { planes.contains(n) || (member(n) && !redo.contains(n)) } else { !redo.contains(n) };
    let mut kept = old.clone();
    kept["nets"] = json!(old_nets.iter().filter(|n| keep(&name(n))).cloned().cloned().collect::<Vec<Value>>());
    for key in ["drop_tracks", "drop_vias"] {
        kept[key] = json!(old[key].as_array().into_iter().flatten()
            .filter(|d| d[0].as_str().is_some_and(keep)).cloned().collect::<Vec<Value>>());
    }
    let (ks, kv) = kept["nets"].as_array().unwrap().iter().fold((0, 0), |acc, n| {
        (acc.0 + n["segments"].as_array().map_or(0, |v| v.len()), acc.1 + n["vias"].as_array().map_or(0, |v| v.len()) + n["tvias"].as_array().map_or(0, |v| v.len()))
    });
    // the spec: only the nets routed again (and the planes, whose islands a cut may leave apart) are routed
    let inr = |v: &Value| v.as_str().is_some_and(|s| redo.contains(s));
    let retain = |spec: &mut Value, key: &str, f: &dyn Fn(&Value) -> bool| {
        // (get_mut: indexing a missing key would put a null there, which the spec's defaults do not take)
        if let Some(arr) = spec.get_mut(key).and_then(|v| v.as_array_mut()) {
            arr.retain(|x| f(x));
        }
    };
    retain(spec, "nets", &|n| inr(&n["name"]) || n["name"].as_str().is_some_and(|s| planes.contains(s)));
    retain(spec, "pairs", &|p| inr(&p["p"]) && inr(&p["n"]));
    retain(spec, "early", &inr);
    retain(spec, "fanout", &|s| inr(&s["net"]));
    retain(spec, "stitches", &|s| inr(&s["net"]));
    retain(spec, "pair_lengths", &|p| inr(&p["p"]) && inr(&p["n"]));
    log(&format!("repair{} of {from}: {} problem nets {:?}, {} nets routed again in all, {} nets keep their copper ({ks} segments, {kv} vias put on the board as fixed copper)",
                 if probe { " probe" } else { "" }, problems.len(), problems, redo.len(), kept["nets"].as_array().unwrap().len()));
    report["redo"] = json!(redo);
    // candidates side by side (main.rs phase 1) whatever the spec's params say for its full runs (board G: 1, for their
    // memory): PCBR_REPAIR_CANDIDATES, else 0 - a third of the threads, at most 4. Not in the probe (one route each)
    if !probe {
        let c: usize = std::env::var("PCBR_REPAIR_CANDIDATES").ok().map(|v| v.parse().expect("PCBR_REPAIR_CANDIDATES: a count")).unwrap_or(0);
        spec["params"]["candidates"] = json!(c);
    }
    Some((Repair { from, old, problems, redo, probe, report }, kept))
}

/// the whole board's solution: the kept nets' copper from the old solution (less what this run dropped of it), the new
/// copper of the nets routed again, and both runs' drops of the board's own fixed copper. Returns (nets, open nets,
/// mm, vias) of the board
pub fn merge(rep: &Repair, sol: &mut Value, log: &dyn Fn(&str)) -> (usize, Vec<String>, f64, usize) {
    sol["repair_pass"] = json!(pass());
    let name = |n: &Value| n["name"].as_str().unwrap_or("").to_string();
    let near = |a: &Value, b: &Value| (a.as_f64().unwrap_or(f64::NAN) - b.as_f64().unwrap_or(f64::NAN)).abs() < 1e-6;
    let new_nets: BTreeMap<String, Value> = sol["nets"].as_array().into_iter().flatten().map(|n| (name(n), n.clone())).collect();
    let mut dt: Vec<Value> = sol["drop_tracks"].as_array().cloned().unwrap_or_default();
    let mut dv: Vec<Value> = sol["drop_vias"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<Value> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let (mut taken_t, mut taken_v) = (0usize, 0usize);
    for o in rep.old["nets"].as_array().into_iter().flatten() {
        let nm = name(o);
        seen.insert(nm.clone());
        if rep.redo.contains(&nm) {
            out.push(new_nets.get(&nm).cloned().unwrap_or_else(|| json!({"name": nm, "routed": false, "segments": [], "vias": [], "tvias": [], "islands": o["islands"], "conf": []})));
            continue;
        }
        let mut e = o.clone();
        // what this run dropped of the kept copper (it was fixed copper here) goes from the kept net's copper
        if let Some(segs) = e["segments"].as_array_mut() {
            segs.retain(|s| {
                let hit = dt.iter().position(|d| d[0].as_str() == Some(nm.as_str()) && d[1].as_u64() == s[0].as_u64() && (1..6).all(|i| near(&d[i + 1], &s[i])));
                if let Some(i) = hit {
                    dt.swap_remove(i);
                    taken_t += 1;
                }
                hit.is_none()
            });
        }
        for key in ["vias", "tvias"] {
            if let Some(vs) = e[key].as_array_mut() {
                vs.retain(|v| {
                    let hit = dv.iter().position(|d| d[0].as_str() == Some(nm.as_str()) && near(&d[1], &v[0]) && near(&d[2], &v[1]));
                    if let Some(i) = hit {
                        dv.swap_remove(i);
                        taken_v += 1;
                    }
                    hit.is_none()
                });
            }
        }
        // copper this run added to a kept net (a plane's stitches, same-net fillers)
        if let Some(nn) = new_nets.get(&nm) {
            for key in ["segments", "vias", "tvias"] {
                let add: Vec<Value> = nn[key].as_array().cloned().unwrap_or_default();
                if let Some(arr) = e[key].as_array_mut() {
                    arr.extend(add);
                } else if !add.is_empty() {
                    e[key] = json!(add);
                }
            }
            e["routed"] = nn["routed"].clone();
        }
        out.push(e);
    }
    for (nm, nn) in &new_nets {
        if !seen.contains(nm) {
            out.push(nn.clone());
        }
    }
    // the board's own fixed copper dropped: kept nets from the old run, re-routed nets from this one
    for (key, mine) in [("drop_tracks", dt), ("drop_vias", dv)] {
        let mut all: Vec<Value> = rep.old[key].as_array().into_iter().flatten()
            .filter(|d| d[0].as_str().is_none_or(|n| !rep.redo.contains(n))).cloned().collect();
        all.extend(mine);
        sol[key] = json!(all);
    }
    let seg_len = |s: &Value| (s[3].as_f64().unwrap_or(0.0) - s[1].as_f64().unwrap_or(0.0)).hypot(s[4].as_f64().unwrap_or(0.0) - s[2].as_f64().unwrap_or(0.0));
    let total: f64 = out.iter().flat_map(|n| n["segments"].as_array().into_iter().flatten()).map(seg_len).sum();
    let vias: usize = out.iter().map(|n| n["vias"].as_array().map_or(0, |v| v.len()) + n["tvias"].as_array().map_or(0, |v| v.len())).sum();
    let open: Vec<String> = out.iter().filter(|n| n["routed"] == false).map(name).collect();
    let nnets = out.len();
    sol["nets"] = json!(out);
    sol["unrouted"] = json!(open.len());
    sol["unrouted_nets"] = json!(open);
    sol["length_mm"] = json!(total);
    sol["vias"] = json!(vias);
    // reports this run made only for what it routed: the old run's for the rest
    for (key, id) in [("pairs", "channel"), ("pair_lengths", "name")] {
        let mine: Vec<Value> = sol[key].as_array().cloned().unwrap_or_default();
        let mut all: Vec<Value> = rep.old[key].as_array().into_iter().flatten().filter(|o| !mine.iter().any(|m| m[id] == o[id])).cloned().collect();
        all.extend(mine);
        sol[key] = json!(all);
    }
    let both = |k: &str| -> Vec<Value> {
        rep.old["same_net"][k].as_array().into_iter().flatten().chain(sol["same_net"][k].as_array().into_iter().flatten()).cloned().collect()
    };
    if rep.old["same_net"].is_object() {
        sol["same_net"] = json!({"spacing": sol["same_net"]["spacing"], "filled": both("filled"), "ties": both("ties"), "left": sol["same_net"]["left"]});
    }
    let mut rim: BTreeSet<String> = rep.old["rim_starts"].as_array().into_iter().flatten().filter_map(|x| x.as_str())
        .filter(|n| !rep.redo.contains(*n)).map(String::from).collect();
    rim.extend(names(&sol["rim_starts"]));
    sol["rim_starts"] = json!(rim);
    let mut r = rep.report.clone();
    r["kept_copper_dropped"] = json!({"tracks": taken_t, "vias": taken_v});
    sol["repair"] = r;
    let was: Vec<String> = rep.old["nets"].as_array().into_iter().flatten().filter(|n| n["routed"] == false).map(name).collect();
    let fixed: Vec<&String> = rep.problems.iter().filter(|p| !open.contains(p)).collect();
    // the length groups (this run measured them over the whole board: the kept nets' copper is fixed copper of theirs)
    let (gb, ga) = (groups_over(&rep.old), groups_over(sol));
    let worse: Vec<String> = ga.iter().filter(|(g, d)| gb.get(*g).is_none_or(|b| **d > b + 1e-6)).map(|(g, d)| format!("{g} {d:.3} over")).collect();
    log(&format!("PCBR_REPAIR_DONE from {}: {} problem nets, {} routed again in all: open before {} {:?}, after {} {:?}; problem nets now routed {:?}; length groups over their limit before {:?}, after {:?}{}; {} kept tracks and {} kept vias dropped by this run (unused); board {:.1} mm, {} vias",
                 rep.from, rep.problems.len(), rep.redo.len(), was.len(), was, open.len(), open, fixed,
                 gb.iter().map(|(g, d)| format!("{g} {d:.3}")).collect::<Vec<_>>(), ga.iter().map(|(g, d)| format!("{g} {d:.3}")).collect::<Vec<_>>(),
                 if worse.is_empty() { String::new() } else { format!(" - WORSE than before: {worse:?}") }, taken_t, taken_v, total, vias));
    (nnets, open, total, vias)
}

/// a solution's length groups over their limit: group -> how far over (its unit)
fn groups_over(s: &Value) -> BTreeMap<String, f64> {
    s["groups"].as_array().into_iter().flatten().filter_map(|g| {
        let (spread, max) = (g["spread"].as_f64()?, g["max_delta"].as_f64()?);
        (spread > max + 1e-9).then(|| (g["group"].as_str().unwrap_or("").to_string(), spread - max))
    }).collect()
}

/// this run's repair pass (PCBR_REPAIR_PASS, set by the pass before; 1: the first)
fn pass() -> usize {
    std::env::var("PCBR_REPAIR_PASS").ok().map(|v| v.parse().expect("PCBR_REPAIR_PASS: a count")).unwrap_or(1)
}

/// The next pass, while nets stay open (PCBR_REPAIR_PASSES, 3 in all): a child run from this pass's result (a[3]) on
/// `<a[3]>.pass<k>.json`; the better of the two (fewest open nets, then fewest length groups over their limit, then the
/// shortest) ends in a[3]. None: no further pass ran; else the kept result's (nets, open nets, mm, vias, pass)
pub fn passes(a: &[String], open: usize, log: &dyn Fn(&str)) -> Option<(usize, Vec<String>, f64, usize, usize)> {
    let (this, most) = (pass(), std::env::var("PCBR_REPAIR_PASSES").ok().map(|v| v.parse().expect("PCBR_REPAIR_PASSES: a count")).unwrap_or(3));
    if open == 0 || this >= most {
        return None;
    }
    let out = format!("{}.pass{}.json", a[3], this + 1);
    log(&format!("repair pass {this} of at most {most} left {open} nets open: pass {} routes again from its result ({out})", this + 1));
    let st = std::process::Command::new(std::env::current_exe().expect("this binary"))
        .args([&a[1], &a[2], &out])
        .env("PCBR_REPAIR_FROM", &a[3])
        .env("PCBR_REPAIR_PASS", (this + 1).to_string())
        .env_remove("PCBR_REPAIR_NETS")
        .env_remove("PCBR_STOP_AFTER")
        .stdin(std::process::Stdio::null())
        .status()
        .expect("start the next repair pass");
    assert!(st.success(), "repair pass {} failed: {st}", this + 1);
    let load = |p: &str| -> Value { serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("read {p}: {e}"))).unwrap_or_else(|e| panic!("parse {p}: {e}")) };
    let (cur, next) = (load(&a[3]), load(&out));
    let score = |s: &Value| (s["unrouted_nets"].as_array().map_or(usize::MAX, |v| v.len()), groups_over(s).len(), s["length_mm"].as_f64().unwrap_or(f64::INFINITY));
    let (sc, sn) = (score(&cur), score(&next));
    let better = sn.0 < sc.0 || (sn.0 == sc.0 && (sn.1 < sc.1 || (sn.1 == sc.1 && sn.2 < sc.2)));
    let kept = if better {
        std::fs::write(&a[3], serde_json::to_vec(&next).unwrap()).expect("write solution");
        &next
    } else {
        &cur
    };
    let k = kept["repair_pass"].as_u64().unwrap_or(this as u64) as usize;
    log(&format!("repair passes {this}..: pass {this} {} open, {} groups over, {:.1} mm; the passes after it at best {} open, {} groups over, {:.1} mm - pass {k}'s result written",
                 sc.0, sc.1, sc.2, sn.0, sn.1, sn.2));
    Some((kept["nets"].as_array().map_or(0, |v| v.len()), names(&kept["unrouted_nets"]), kept["length_mm"].as_f64().unwrap_or(0.0),
          kept["vias"].as_u64().unwrap_or(0) as usize, k))
}
