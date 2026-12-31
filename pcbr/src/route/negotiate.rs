//! PathFinder negotiated congestion, legalize, targeted rip-up/reroute, mini-PathFinder pockets, and local repair.

use super::ocean::route_bbox;
use super::sched::{boxes_hit_gap, grown_win, make_full_foot, net_reach, patch_plan, queue_round, route_chunk, BatchFoot, Patch, BATCH_SLACK, PATCH_SKIP};
use super::search::{fresh, route_ladder, route_net_walled, search_pool, Costs, PocketWall, Search, LADDER};
use super::stamp::{runs, touches, State};
use super::why::{why_blockers, WHY_OFF};
use super::{Ctx, FxMap, NetR, Outcome, Route, RRR_CUTS, TIME_CUTS};
use crate::geom::seg_dist;
use rayon::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};

/// open nets that get a local repair in one round, each with `local_s` of its own; the others are named in the log
const LOCAL_NETS: usize = 4;

/// a local repair's time: `local_s` is one open net's whole step. Its rounds get 60 % of it (the small negotiation's
/// time_limit_s), the rip-up round after them the rest, and never more than the run's own rip-up budget. Before
/// 2026-12-08 the rounds alone had local_s and the clean-up came on top with the whole rrr_s (board G: 517 s for
/// one net against local_s 300)
pub(super) fn local_budget(local_s: f64, rrr_s: f64) -> (f64, f64) {
    let rounds = 0.6 * local_s;
    (rounds, rrr_s.min(local_s - rounds))
}

/// one line on how a local repair went, from its own log (seconds since its start, line): how long its rounds took
/// and whether their time limit ended them, what the legalize did and when, the rip-up round, the whole time
pub(super) fn local_summary(lines: &[(f64, String)], total: f64) -> String {
    let last = |pre: &str| lines.iter().rev().find(|(_, l)| l.starts_with(pre));
    let mut out: Vec<String> = Vec::new();
    if let Some((t, _)) = last("negotiation end") {
        let cut = lines.iter().any(|(_, l)| l == "time limit");
        out.push(format!("rounds {:.0} s{}", t, if cut { ", ended by their time limit" } else { "" }));
    }
    for pre in ["legalize:", "rip-up/reroute round"] {
        if let Some((t, l)) = last(pre) {
            out.push(format!("{} at {:.0} s", l, t));
        }
    }
    if last("rip-up/reroute: this step's short budget").is_some() {
        out.push("the rip-up's budget ended".to_string());
    }
    out.push(format!("{:.0} s in all", total));
    out.join("; ")
}

/// the nets whose cells come nearest to one of `probe`'s cells (grid units), nearest first, at most `max`: a local
/// repair's neighbours. A net without a cell is not a neighbour.
/// how many of the nearest plans join a group of pair plans stuck on each other's cells, trial by trial (negotiate_sub,
/// plan_repair): two, four, eight - as far as there are that many; the last trial takes all there are, at most eight
pub(super) fn widen_steps(near: usize) -> Vec<usize> {
    let mut v: Vec<usize> = [2usize, 4, 8].iter().map(|&k| k.min(near)).filter(|&k| k > 0).collect();
    v.dedup();
    v
}

pub(super) fn nearest_first<I: Iterator<Item = (i32, i32)>>(cands: impl Iterator<Item = (usize, I)>, probe: &[(i32, i32)], max: usize) -> Vec<usize> {
    let mut near: Vec<(i64, usize)> = cands.filter_map(|(i, pts)| {
        pts.map(|(x, y)| probe.iter().map(|&(cx, cy)| ((x - cx) as i64).pow(2) + ((y - cy) as i64).pow(2)).min().unwrap_or(i64::MAX)).min().map(|d| (d, i))
    }).collect();
    near.sort();
    near.into_iter().take(max).map(|x| x.1).collect()
}

/// PathFinder over all nets; then legalize (conflicting nets re-routed with walls, else left unrouted)
pub fn negotiate(ctx: &Ctx, st: &mut State, nets: &mut [NetR], p: &crate::model::Params, t0: std::time::Instant,
                 log: &dyn Fn(&str)) -> Outcome {
    let all: Vec<usize> = (0..nets.len()).collect();
    let mut last = negotiate_sub(ctx, st, nets, &all, p, t0, log);
    // end game: an open net, ripped up together with every net routed through its surroundings, negotiated again as
    // a small problem (the history of the whole run kept); kept only when more of the group ends up routed
    if p.local_rounds > 0 && p.legalize {
        let mut s_loc = Search::new();
        for round in 0..p.local_rounds {
            let open: Vec<usize> = all.iter().copied().filter(|&i| nets[i].route.is_none() && (nets[i].islands.len() >= 2 || nets[i].via_goal.is_some())).collect();
            if open.is_empty() {
                break;
            }
            // each open net has a budget of its own (local_s); the first LOCAL_NETS of a round get a try, the others
            // are named. One clock for the whole round, as before 2026-12-08, gave the first net all of it and the
            // others none, without a word
            if open.len() > LOCAL_NETS {
                let names: Vec<&str> = open[LOCAL_NETS..].iter().map(|&i| nets[i].name.as_str()).collect();
                log(&format!("local re-negotiation round {}: {} open nets, a try for the first {} - none for {:?}", round + 1, open.len(), LOCAL_NETS, names));
            }
            let mut gained = 0;
            for &u in open.iter().take(LOCAL_NETS) {
                if nets[u].route.is_some() {
                    continue;
                }
                let t_u = std::time::Instant::now();
                let m_ = (1.0 / ctx.g.res) as i32;
                let (x0, y0, x1, y1) = nets[u].win;
                let (rx0, ry0, rx1, ry1) = (x0 - m_, y0 - m_, x1 + m_, y1 + m_);
                // where u is held up: its cheapest path THROUGH the other nets' routes (the rip-up step's question)
                // and the cells where that path collides with them. Its neighbours are the nets nearest to those
                // cells - not to the middle of u's window: for a net that runs round a cut-out of the board the
                // middle lies in the cut-out (board G, R2_UART_TX: 20 mm from the nets in its way; this step
                // gained nothing in 8 of 8 runs). Only a net with no collision to show falls back on the window.
                let exp = AtomicU64::new(0);
                let mut spots: Vec<(i32, i32)> = Vec::new();
                if let Some(ru) = route_ladder(ctx, st, &nets[u], &mut s_loc, &Costs { pres: 30.0, hard: false }, &exp) {
                    ctx.stamp(st, &nets[u], &ru, true);
                    spots = ctx.conflicts(st, &nets[u], &ru).iter().map(|&(_, x, y, _)| (x, y)).collect();
                    ctx.stamp(st, &nets[u], &ru, false);
                }
                let by_window = spots.is_empty();
                if by_window {
                    spots.push(((rx0 + rx1) / 2, (ry0 + ry1) / 2));
                }
                let probe: Vec<(i32, i32)> = spots.iter().step_by(spots.len().div_ceil(48)).copied().collect();
                let cands = all.iter().filter_map(|&i| nets[i].route.as_ref().map(|r| {
                    (i, r.paths.iter().flatten().filter(move |nd| !by_window || (nd.x >= rx0 && nd.x <= rx1 && nd.y >= ry0 && nd.y <= ry1)).map(|nd| (nd.x, nd.y)))
                }));
                let mut group: Vec<usize> = nearest_first(cands, &probe, p.local_max);
                let (px, py) = ctx.g.mm(probe[probe.len() / 2].0, probe[probe.len() / 2].1);
                log(&format!("local re-negotiation round {}: {} with the {} nets nearest to {} ({:.2}, {:.2}) mm", round + 1, nets[u].name, group.len(),
                             if by_window { "its window's middle - no collision with another net's route to go by -" } else { "where its path through the others collides," }, px, py));
                group.push(u);
                let before = group.iter().filter(|&&i| nets[i].route.is_some()).count();
                let saved: Vec<(usize, Option<Route>, i32)> = group.iter().map(|&i| (i, nets[i].route.clone(), nets[i].grow)).collect();
                for &i in &group {
                    nets[i].fails = 0;
                }
                let mut p2 = p.clone();
                p2.max_iters = p.local_iters;
                p2.local_rounds = 0;
                p2.rrr_rounds = 1;
                // local_s is this net's whole step: the rounds and the clean-up after them (local_budget)
                (p2.time_limit_s, p2.rrr_s) = local_budget(p.local_s, p.rrr_s);
                p2.sub = true;
                // the step's own log is kept for one line on how it went (the rounds, the clean-up, their times): its
                // lines are a trial's. And no why report inside it, as in every other trial step - a net the trial
                // leaves open is routed again when the trial is put back, so a report on it reads as a finding that
                // is none, and each report is whole-board passes, one net at a time (board G 2026-12-08: the
                // reports of 13 nets that were routed in the result, the step 1840 s against local_s 300 on one
                // thread, nothing gained)
                let kept: std::cell::RefCell<Vec<(f64, String)>> = Default::default();
                let keep = |s: &str| kept.borrow_mut().push((t_u.elapsed().as_secs_f64(), s.to_string()));
                WHY_OFF.fetch_add(1, Ordering::Relaxed);
                negotiate_sub(ctx, st, nets, &group, &p2, t0, &keep);
                WHY_OFF.fetch_sub(1, Ordering::Relaxed);
                let how = local_summary(&kept.into_inner(), t_u.elapsed().as_secs_f64());
                let after = group.iter().filter(|&&i| nets[i].route.is_some()).count();
                if after > before {
                    gained += after - before;
                    log(&format!("local re-negotiation round {}: {} + {} nets round it: {} -> {} routed ({})", round + 1, nets[u].name,
                                 group.len() - 1, before, after, how));
                } else {
                    log(&format!("local re-negotiation round {}: {} + {} nets round it: {} -> {} routed, no gain - every route put back as it was ({})",
                                 round + 1, nets[u].name, group.len() - 1, before, after, how));
                    for &(i, ref r, gr) in &saved {
                        if let Some(rn) = nets[i].route.take() {
                            ctx.stamp(st, &nets[i], &rn, false);
                        }
                        if let Some(r) = r {
                            ctx.stamp(st, &nets[i], r, true);
                        }
                        nets[i].route = r.clone();
                        nets[i].grow = gr;
                        nets[i].conflicts = 0;
                    }
                }
            }
            let unrouted = all.iter().filter(|&&i| nets[i].route.is_none()).count();
            log(&format!("local re-negotiation round {}: +{} (open {} -> {})", round + 1, gained, open.len(), unrouted));
            last = Outcome { iters: last.iters, conflicts: 0, unrouted };
            if gained == 0 {
                break;
            }
        }
    }
    last
}

/// a dependency stage's result into the net (the stage stamped it already): failure counts; a guided net found only in
/// its window searches its window from then on; an unguided net whose path left its window (found only on the whole
/// board) gets the window grown over it
pub(super) fn settle(ctx: &Ctx, nets: &mut [NetR], i: usize, r: Option<Route>, lvl: usize) {
    nets[i].failed = r.is_none();
    if r.is_none() {
        nets[i].fails += 1;
        return;
    }
    let r = r.unwrap();
    if lvl >= 2 && !nets[i].guide.is_empty() {
        nets[i].skip_guide = true;
    }
    if nets[i].guide.is_empty() || nets[i].skip_guide {
        let (wx0, wy0, wx1, wy1) = grown_win(ctx, &nets[i]);
        let over = r.paths.iter().flatten().map(|nd| (wx0 - nd.x).max(wy0 - nd.y).max(nd.x - wx1).max(nd.y - wy1)).max().unwrap_or(0);
        if over > 0 {
            nets[i].grow += (over + ctx.gs) / ctx.gs + 1;
        }
    }
    nets[i].route = Some(r);
}

/// a negotiation result into the state: the net's last route (if still stamped) removed, the new one stamped, failure
/// counts kept; an unguided net whose path left its window (found only on the whole board) gets the window grown over
/// it, so the next rounds search there first
pub(super) fn commit(ctx: &Ctx, st: &mut State, nets: &mut [NetR], i: usize, r: Option<Route>) {
    if let Some(old) = nets[i].route.take() {
        ctx.stamp(st, &nets[i], &old, false);
    }
    nets[i].failed = r.is_none();
    if r.is_none() {
        nets[i].fails += 1; // no path at all, even over the whole board: stop retrying after two rounds
    }
    if let Some(r) = r {
        if nets[i].guide.is_empty() {
            let (wx0, wy0, wx1, wy1) = grown_win(ctx, &nets[i]);
            let over = r.paths.iter().flatten().map(|nd| (wx0 - nd.x).max(wy0 - nd.y).max(nd.x - wx1).max(nd.y - wy1)).max().unwrap_or(0);
            if over > 0 {
                nets[i].grow += (over + ctx.gs) / ctx.gs + 1;
            }
        }
        ctx.stamp(st, &nets[i], &r, true);
        nets[i].route = Some(r);
    }
}


/// PathFinder over the nets `sub` (the others stay stamped as they are); then legalize (conflicting nets re-routed with
/// walls, else left unrouted) and targeted rip-up and reroute
fn negotiate_sub(ctx: &Ctx, st: &mut State, nets: &mut [NetR], sub: &[usize], p: &crate::model::Params, t0: std::time::Instant,
                 log: &dyn Fn(&str)) -> Outcome {
    let threads = if p.threads > 0 { p.threads } else { rayon::current_num_threads() };
    let max_inflight = if p.batch > 0 { p.batch } else { threads + 2 };
    let mut order: Vec<usize> = sub.to_vec();
    let in_sub: std::collections::HashSet<usize> = sub.iter().copied().collect();
    order.sort_by(|&a, &b| nets[b].priority.partial_cmp(&nets[a].priority).unwrap().then(a.cmp(&b)));
    let mut pres = p.pres0 as f32;
    // the limit counts from this negotiation's own start: counted from the program's start it left every negotiation
    // after the one it cut a single round (and a slower machine fewer rounds of the first); 0 = none
    let deadline = (p.time_limit_s > 0.0).then(|| std::time::Instant::now() + std::time::Duration::from_secs_f64(p.time_limit_s));
    let pool = search_pool();
    let mut last = Outcome { iters: 0, conflicts: usize::MAX, unrouted: 0 };
    let mut rng: u64 = p.seed.max(1);
    let mut best = (usize::MAX, 0usize); // (fewest conflicting + unrouted nets, round)
    let mut trials = 0u32; // trial repairs at stalls
    let mut open_names: Vec<String> = Vec::new(); // the nets without a path, as last logged
    // nets whose last patch box had no way: routed whole until a whole route of theirs is made
    let mut patch_fail: std::collections::HashSet<usize> = std::collections::HashSet::new();
    // anti-cycling 1-hop perturbation state: when conflicts plateau or repeat the same conflicting-net
    // signature in Phase 1, pull nearby clean 1-hop neighbor nets into the next round and nudge `pres`
    let mut extra_todo: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut plateau_streak: usize = 0;
    let mut last_conf_total: usize = usize::MAX;
    let mut best_conf_cells: usize = usize::MAX;
    let mut seen_sigs: FxMap<u64, u32> = FxMap::default();
    let mut anti_cycles: usize = 0;
    let mut last_ac_it: usize = 0;
    for it in 0..p.max_iters {
        let (mut patched, mut patch_noway) = (0usize, 0usize);
        // search steps and searches per kind this round (logged with patch_from): patched, plane stitch, pair, via
        // groups, other
        let kind_exp: [(AtomicU64, AtomicU64); 5] = Default::default();
        PATCH_SKIP.iter().for_each(|c| c.store(0, Ordering::Relaxed));
        let ti = std::time::Instant::now();
        // which nets to (re)route: all in the first round, then those with conflicts, unrouted, or pulled by anti-cycle
        let perturbed = !extra_todo.is_empty();
        let todo: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&i| it == 0 || (nets[i].route.is_none() && nets[i].fails < 2) || nets[i].conflicts > 0 || extra_todo.contains(&i))
            .collect();
        let extra_now = std::mem::take(&mut extra_todo);
        let exp = AtomicU64::new(0);
        // batches of nets with disjoint guides (bitsets over gcells; unguided nets: their window's gcells), so a batch
        // routed in parallel sees the same state as a sequential pass would; a fresh random order every round
        let mut todo = todo;
        // a fresh random order every round (the first round too for another seed than 1: candidates side by side)
        if it > 0 || p.seed > 1 {
            for i in (1..todo.len()).rev() {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let j = ((rng >> 33) as usize) % (i + 1);
                todo.swap(i, j);
            }
        }
        // a couple trial of the pair plans (plan_repair): this net first in the first round
        if it == 0 {
            if let Some(k) = p.lead.and_then(|l| todo.iter().position(|&i| i == l)) {
                let x = todo.remove(k);
                todo.insert(0, x);
            }
        }
        let cost = Costs { pres, hard: false };
        let (nb, again);
        {
            // batches / work-queue of nets with disjoint footprints (guides, windows, or patch boxes)
            // piece re-routes (params patch_from): the nets that get one this round, and their boxes as footprints
            let mut plan_of: Vec<Option<Patch>> = (0..nets.len()).map(|_| None).collect();
            if p.patch_from > 0 && it + 1 >= p.patch_from {
                let (pm, px) = ((p.patch_margin / ctx.g.res).round() as i32, (p.patch_max / ctx.g.res).round() as i32);
                let netref: &[NetR] = nets;
                let pf = &patch_fail;
                let ex = &extra_now;
                let made: Vec<(usize, Option<Patch>)> = todo.par_iter().map(|&i| {
                    let n = &netref[i];
                    let want = n.conflicts > 0 && !pf.contains(&i) && !ex.contains(&i)
                        && (p.patch_full_every == 0 || n.conf_streak % p.patch_full_every != 0);
                    (i, if want { patch_plan(ctx, n, pm, px) } else { None })
                }).collect();
                for (i, pp) in made {
                    plan_of[i] = pp;
                }
            }
            let foot: Vec<BatchFoot<'_>> = {
                let netref: &[NetR] = nets;
                let pref = &plan_of;
                todo.par_iter().map(|&i| {
                    let (write_r, read_r) = net_reach(ctx, &netref[i]);
                    match &pref[i] {
                        Some(pp) => BatchFoot::Patch { wins: &pp.wins, write_r, read_r },
                        None => make_full_foot(ctx, &netref[i], write_r, read_r),
                    }
                }).collect()
            };
            let deterministic = p.schedule != "queue";
            let (res, most) = queue_round(ctx, st, nets, &todo, &foot, &plan_of, &cost, pool, &exp, &kind_exp, deterministic, max_inflight);
            let mut beyond = 0;
            for (k, r) in res.into_iter().enumerate() {
                let i = todo[k];
                if plan_of[i].take().is_some() && nets[i].route.is_some() {
                    match r {
                        Some((route, _)) => {
                            patched += 1;
                            settle(ctx, nets, i, Some(route), 0);
                        }
                        None => {
                            patch_noway += 1;
                            patch_fail.insert(i); // its old route stays (stamped again)
                        }
                    }
                    continue;
                }
                patch_fail.remove(&i);
                match r {
                    Some((route, lvl)) => {
                        if lvl >= 2 && !nets[i].guide.is_empty() && !nets[i].skip_guide {
                            beyond += 1;
                        }
                        settle(ctx, nets, i, Some(route), lvl);
                    }
                    None => {
                        nets[i].route = None;
                        settle(ctx, nets, i, None, 4);
                    }
                }
            }
            nb = most;
            again = beyond;
        }
        // conflicts: read-only per-net conflict extraction in parallel, deterministic sequential hist accumulation
        let confs: Vec<Option<Vec<(u8, i32, i32, bool)>>> = {
            let stref: &State = st;
            let netref: &[NetR] = nets;
            sub.par_iter().map(|&i| netref[i].route.as_ref().map(|r| ctx.conflicts(stref, &netref[i], r))).collect()
        };
        let mut total = 0usize;
        let mut nconf = 0usize;
        let mut unrouted = 0usize;
        for (&i, c_opt) in sub.iter().zip(confs) {
            let Some(c) = c_opt else {
                unrouted += 1;
                nets[i].conflicts = 0;
                continue;
            };
            nets[i].conflicts = c.len();
            nets[i].conf_cells = c.iter().map(|&(l, x, y, _)| (l, x, y)).collect();
            if !c.is_empty() {
                nconf += 1;
                total += c.len();
                st.add_hist(ctx, &c, p.hist);
            }
        }
        let lad: Vec<u64> = LADDER.iter().map(|a| a.swap(0, Ordering::Relaxed)).collect();
        log(&(format!(
            "iter {:3}: routed {} nets in {} batches ({} beyond their guide), {} with conflicts ({} cells), {} unrouted, pres {:.2}, {:.2}s, {:.1} M expansions, found in guide/guide+3/window/board/none {:?}",
            it + 1,
            todo.len(),
            nb,
            again,
            nconf,
            total,
            unrouted,
            pres,
            ti.elapsed().as_secs_f64(),
            exp.load(Ordering::Relaxed) as f64 / 1e6,
            lad
        ) + &if p.patch_from > 0 && it + 1 >= p.patch_from { {
            let k: Vec<u64> = PATCH_SKIP.iter().map(|c| c.load(Ordering::Relaxed)).collect();
            let ke: Vec<String> = ["patched", "stitch", "pair", "via groups", "other"].iter().zip(&kind_exp)
                .map(|(nm, (e, c))| format!("{nm} {:.1} M / {}", e.load(Ordering::Relaxed) as f64 / 1e6, c.load(Ordering::Relaxed))).collect();
            format!(", patched {patched} (no way in the box {patch_noway}; no patch: kind {} / box over patch_max {} / nothing cut {} / a part off the boxes {}); steps by kind: {}", k[0], k[1], k[2], k[3], ke.join(", "))
        } } else { String::new() }));
        // which nets have no path, said whenever the set changes: the count alone leaves a long run blind until its end
        let open_now: Vec<String> = sub.iter().filter(|&&i| nets[i].route.is_none()).map(|&i| nets[i].name.clone()).collect();
        if open_now != open_names {
            if !open_now.is_empty() {
                log(&format!("no path in round {}: {:?}{}", it + 1, &open_now[..open_now.len().min(60)],
                             if open_now.len() > 60 { format!(" and {} more", open_now.len() - 60) } else { String::new() }));
            }
            open_names = open_now;
        }
        // nets that keep conflicting get a wider guide (every `grow_every` rounds, up to grow_max gcells)
        for &i in sub {
            if nets[i].conflicts > 0 {
                nets[i].conf_streak += 1;
                if p.grow_every > 0 && nets[i].conf_streak % p.grow_every == 0 && nets[i].grow < p.grow_max {
                    nets[i].grow += 1;
                }
            } else {
                nets[i].conf_streak = 0;
            }
        }
        last = Outcome { iters: it + 1, conflicts: nconf, unrouted };
        if nconf == 0 && (unrouted == 0 || it > 0 && todo.iter().all(|&i| nets[i].failed)) {
            break;
        }
        // candidates side by side (main.rs phase 1): a clean one stopped the race, or this one lags far behind
        if let Some(race) = &p.race {
            let mut cf = race.conf.lock().unwrap();
            cf[p.race_id].push(nconf + unrouted);
            let best_other = cf.iter().enumerate().filter(|(c, _)| *c != p.race_id).filter_map(|(_, v)| v.get(it).copied()).min();
            drop(cf);
            if race.done.load(Ordering::Relaxed) {
                log("another candidate ended clean: this one stops");
                return Outcome { iters: it + 1, conflicts: nconf, unrouted: usize::MAX };
            }
            if let Some(b) = best_other {
                if it >= 7 && (nconf + unrouted) as f64 > 1.5 * b as f64 + 5.0 {
                    log(&format!("{} conflicting / unrouted nets against {} of the best candidate at this round: this one stops", nconf + unrouted, b));
                    return Outcome { iters: it + 1, conflicts: nconf, unrouted: usize::MAX };
                }
            }
        }
        // anti-cycling 1-hop perturbation: if conflicts plateau or repeat an exact conflicting-net cycle,
        // pull nearby clean 1-hop neighbor nets into the next round and nudge congestion pressure so
        // frozen clean corridors yield and oscillating pairs break symmetry
        let mut did_ac = false;
        if p.anti_cycle_iters > 0 && nconf > 0 && !perturbed {
            // Do not treat an iteration as plateaued while conflict cells set a new low (>= 5% below best seen).
            // Comparing against the running minimum (rather than only the prior round) prevents 2-cycle oscillations
            // from falsely resetting plateau_streak while still letting steadily shrinking conflict clusters converge.
            let cells_improving = best_conf_cells != usize::MAX && total * 100 < best_conf_cells * 95;
            if best_conf_cells == usize::MAX || cells_improving || nconf + unrouted < last_conf_total {
                best_conf_cells = best_conf_cells.min(total);
            }
            if nconf + unrouted < last_conf_total || cells_improving {
                plateau_streak = 0;
                if nconf + unrouted < last_conf_total {
                    last_conf_total = nconf + unrouted;
                }
            } else {
                plateau_streak += 1;
            }
            let mut sig = 0xcbf29ce484222325u64;
            for &i in sub {
                if nets[i].conflicts > 0 {
                    sig ^= i as u64;
                    sig = sig.wrapping_mul(0x100000001b3);
                }
            }
            let sig_hits = seen_sigs.entry(sig).or_insert(0);
            *sig_hits += 1;
            let cooldown_ok = anti_cycles == 0 || it >= last_ac_it + p.anti_cycle_iters.max(2);
            let max_ac = if p.sub { 2 } else { 3 };
            if !cells_improving && anti_cycles < max_ac && cooldown_ok && (plateau_streak >= p.anti_cycle_iters || *sig_hits >= 3) {
                let mut spots: Vec<(i32, i32)> = Vec::new();
                for &i in sub {
                    if nets[i].conflicts > 0 {
                        for &(_, x, y) in &nets[i].conf_cells {
                            spots.push((x, y));
                        }
                    }
                }
                let probe: Vec<(i32, i32)> = spots.iter().step_by(spots.len().div_ceil(48).max(1)).copied().collect();
                let rad_cells = (1.5 / ctx.g.res).ceil() as i64;
                let rad2 = rad_cells * rad_cells;
                let cap = (2 * nconf + 4).min(16);
                let mut cands: Vec<(i64, usize)> = Vec::new();
                if !probe.is_empty() {
                    for &i in sub {
                        if nets[i].conflicts > 0 {
                            continue;
                        }
                        let Some(r) = nets[i].route.as_ref() else { continue };
                        let mut d2_min = i64::MAX;
                        for nd in r.paths.iter().flatten() {
                            for &(px, py) in &probe {
                                let d2 = (nd.x as i64 - px as i64).pow(2) + (nd.y as i64 - py as i64).pow(2);
                                if d2 < d2_min {
                                    d2_min = d2;
                                }
                            }
                        }
                        if d2_min <= rad2 {
                            cands.push((d2_min, i));
                        }
                    }
                }
                cands.sort_unstable();
                cands.truncate(cap);
                if !cands.is_empty() || (*sig_hits >= 3 && nconf >= 3) {
                    anti_cycles += 1;
                    last_ac_it = it;
                    plateau_streak = 0;
                    did_ac = true;
                    for &(_, i) in &cands {
                        extra_todo.insert(i);
                    }
                    // Nudge congestion pressure down gently so pulled clean nets and conflicting nets can swap lanes
                    pres = (pres * 0.72).max(p.pres0 as f32);
                    let pnames: Vec<&str> = cands.iter().take(8).map(|&(_, i)| nets[i].name.as_str()).collect();
                    log(&format!(
                        "anti-cycle perturbation {} (round {}, {} conflicting): pulling {} 1-hop clean neighbor(s) {:?}, pres -> {:.2}",
                        anti_cycles, it + 1, nconf, cands.len(), pnames, pres
                    ));
                }
            }
        }
        // stalled: no round with fewer conflicting + unrouted nets for stall_iters rounds - the repair step (legalize,
        // rip-up and reroute) takes over (board-a t28: 10 conflicting at round 35, 8 at round 50)
        if nconf + unrouted < best.0 {
            best = (nconf + unrouted, it);
        } else if p.stall_iters > 0 && it - best.1 >= p.stall_iters {
            // stalled: the repair step is tried on the state as it is; if it routes everything the negotiation is over,
            // else the state goes back and the rounds go on (2 trials at most; then a stall ends the rounds)
            if !p.legalize || trials >= p.trials {
                log(&format!("stalled: no fewer than {} conflicting / unrouted nets since round {}", best.0, best.1 + 1));
                break;
            }
            trials += 1;
            let snap = snapshot(nets, sub);
            let quiet = |_: &str| {};
            let mut pt = p.clone();
            pt.rrr_s = p.rrr_s.min(60.0); // a trial: a short rip-up budget
            pt.rrr_short = true;
            WHY_OFF.fetch_add(1, Ordering::Relaxed);
            let o = repair(ctx, st, nets, sub, &order, &in_sub, &pt, &quiet, Outcome { iters: it + 1, conflicts: nconf, unrouted });
            WHY_OFF.fetch_sub(1, Ordering::Relaxed);
            if o.unrouted == 0 {
                log(&format!("stalled at {} conflicting / unrouted nets since round {}: the repair step routed everything (trial {trials})",
                             best.0, best.1 + 1));
                return o;
            }
            log(&format!("stalled at {} conflicting / unrouted nets since round {}: a trial repair left {} open, rounds go on (trial {trials})",
                         best.0, best.1 + 1, o.unrouted));
            restore(ctx, st, nets, snap);
            best.1 = it;
        }
        if deadline.is_some_and(|d| std::time::Instant::now() > d) {
            if p.sub {
                log("time limit");
            } else {
                TIME_CUTS.fetch_add(1, Ordering::Relaxed);
                log(&format!("TIME LIMIT: this negotiation was cut after round {} ({} s, params time_limit_s) with {} nets in conflict and {} without a path - not the router's own end (max_iters, stall rule); raise the limit or set it to 0",
                             it + 1, p.time_limit_s, nconf, unrouted));
            }
            break;
        }
        if !did_ac {
            pres = (pres * p.pres_mult as f32).min(p.pres_max as f32);
        }
    }
    let names = |f: &dyn Fn(&NetR) -> bool| -> Vec<String> { sub.iter().map(|&i| &nets[i]).filter(|n| f(n)).map(|n| n.name.clone()).take(40).collect() };
    if ctx.why.is_some() {
        // the nets that end in conflict: with whom and where (they have a path, and lose it to each other)
        let conf: Vec<usize> = sub.iter().copied().filter(|&i| nets[i].conflicts > 0 && nets[i].route.is_some()).take(40).collect();
        for &i in &conf {
            let ri = nets[i].route.as_ref().unwrap();
            let cells = ctx.conflicts(st, &nets[i], ri);
            if cells.is_empty() {
                continue;
            }
            let with: Vec<&str> = conf.iter().filter(|&&j| j != i && touches(ctx, &nets[i], ri, &nets[j], nets[j].route.as_ref().unwrap()))
                .map(|&j| nets[j].name.as_str()).collect();
            let (x0, y0) = (cells.iter().map(|c| c.1).min().unwrap(), cells.iter().map(|c| c.2).min().unwrap());
            let (x1, y1) = (cells.iter().map(|c| c.1).max().unwrap(), cells.iter().map(|c| c.2).max().unwrap());
            let layers: std::collections::BTreeSet<u8> = cells.iter().map(|c| c.0).collect();
            let ((ax, ay), (bx, by)) = (ctx.g.mm(x0, y0), ctx.g.mm(x1, y1));
            log(&format!("WHY {} CONTESTED with {:?}: {} cells in ({:.2}, {:.2})-({:.2}, {:.2}) mm, routing layers {:?}", nets[i].name, with, cells.len(),
                         ax, ay, bx, by, layers));
        }
        // where the board is too tight: the conflict cells of every net in conflict, in tiles of 2 mm per routing layer
        // (a cell two nets share counts for each of them)
        let t = ((2.0 / ctx.g.res) as i32).max(1);
        let mut hot: std::collections::HashMap<(u8, i32, i32), (usize, std::collections::BTreeSet<usize>)> = Default::default();
        for &i in sub.iter().filter(|&&i| nets[i].conflicts > 0 && nets[i].route.is_some()) {
            for c in ctx.conflicts(st, &nets[i], nets[i].route.as_ref().unwrap()) {
                let e = hot.entry((c.0, c.1.div_euclid(t), c.2.div_euclid(t))).or_default();
                e.0 += 1;
                e.1.insert(i);
            }
        }
        let mut tiles: Vec<_> = hot.into_iter().collect();
        tiles.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
        let total: usize = tiles.iter().map(|q| q.1.0).sum();
        for ((l, tx, ty), (n, who)) in tiles.iter().take(16) {
            let ((ax, ay), (bx, by)) = (ctx.g.mm(tx * t, ty * t), ctx.g.mm(tx * t + t, ty * t + t));
            let names: Vec<&str> = who.iter().take(8).map(|&j| nets[j].name.as_str()).collect();
            log(&format!("WHY HOT ({:.1}, {:.1})-({:.1}, {:.1}) mm routing layer {}: {} of the {} cells in conflict, {} nets {:?}",
                         ax, ay, bx, by, l, n, total, who.len(), names));
        }
    }
    log(&format!("negotiation end: conflicting {:?}, no path {:?}", names(&|n| n.conflicts > 0), names(&|n| n.route.is_none())));
    if !p.legalize {
        // the pair plans: two plans left on each other's cells are no plans (main.rs: "end on another plan's cells").
        // A negotiation can end so in a state its prices never leave (board G t28: R2's and R3's D0 / FRCLK plans,
        // 170 cells for 45 rounds at the price cap; t23's first pass the same with R1's D1 / FRCLK, clean only because
        // a walled-in net started a second pass): two plans in swapped ways, each crossing the other, each one's
        // other way taken by the other one - no move of one plan alone is cheaper than the crossing. Two steps are
        // tried and kept only when the plans come clean; else the negotiated state stands and the crossing is
        // reported as before
        // (a plan with no path beside them does not switch the steps off: board G t44q - SS_RX had no way out of
        // U36, and R1's D0 / R3's FRCLK, 40 mm away on In7, were left on each other's cells with nothing tried. The
        // open plan stays open and is counted; step (b), whose verdict is "no plan open", is for a state without one)
        if p.plan_repair && last.conflicts > 0 {
            // (a) the plans in conflict, in the groups that touch each other, negotiated again among themselves from
            // fresh routes at the starting price - the other plans stay where they are
            let conf: Vec<usize> = sub.iter().copied().filter(|&i| nets[i].conflicts > 0 && nets[i].route.is_some()).collect();
            let mut grp: Vec<usize> = (0..conf.len()).collect();
            for a in 0..conf.len() {
                for b in a + 1..conf.len() {
                    if grp[a] != grp[b] && touches(ctx, &nets[conf[a]], nets[conf[a]].route.as_ref().unwrap(), &nets[conf[b]], nets[conf[b]].route.as_ref().unwrap()) {
                        let (ga, gb) = (grp[a], grp[b]);
                        for g in grp.iter_mut() {
                            if *g == gb { *g = ga; }
                        }
                    }
                }
            }
            let mut ids: Vec<usize> = grp.clone();
            ids.sort();
            ids.dedup();
            for id in ids {
                let g: Vec<usize> = (0..conf.len()).filter(|&k| grp[k] == id).map(|k| conf[k]).collect();
                let names: Vec<String> = g.iter().map(|&i| nets[i].name.clone()).collect();
                // the starting order decides (board G t28, R3's D0 / FRCLK): the plan routed first takes the lane
                // the other one needs, and from then on each one's best answer to the other keeps the swap. So each
                // member is tried as the first of the first round, the group's own order first; the first trial that
                // ends clean is kept
                let mut lead: Vec<usize> = g.clone();
                lead.sort_by(|&a, &b| nets[b].priority.partial_cmp(&nets[a].priority).unwrap().then(a.cmp(&b)));
                lead.truncate(4);
                let mut done = false;
                let mut tried: Vec<String> = Vec::new();
                for &first in &lead {
                    let snap = snapshot(nets, &g);
                    for &i in &g {
                        if let Some(r) = nets[i].route.take() {
                            ctx.stamp(st, &nets[i], &r, false);
                        }
                        let f = fresh(&nets[i]);
                        nets[i] = f;
                    }
                    let mut p2 = p.clone();
                    p2.plan_repair = false;
                    p2.lead = Some(first);
                    p2.seed = 1;
                    p2.max_iters = 25;
                    p2.stall_iters = 0;
                    p2.local_rounds = 0;
                    p2.sub = true;
                    let quiet = |_: &str| {};
                    WHY_OFF.fetch_add(1, Ordering::Relaxed);
                    let o = negotiate_sub(ctx, st, nets, &g, &p2, t0, &quiet);
                    WHY_OFF.fetch_sub(1, Ordering::Relaxed);
                    if g.iter().all(|&i| nets[i].route.is_some() && nets[i].conflicts == 0) {
                        log(&format!("plans: {:?} ended on each other's cells - negotiated again among themselves from fresh routes, {} first: clean after {} rounds{}",
                                     names, nets[first].name, o.iters,
                                     if tried.is_empty() { String::new() } else { format!(" (not clean with {} first)", tried.join(", ")) }));
                        done = true;
                        break;
                    }
                    tried.push(nets[first].name.clone());
                    restore(ctx, st, nets, snap);
                }
                if !done {
                    log(&format!("plans: {:?} negotiated again among themselves from fresh routes, each of {:?} first: none ends clean in 25 rounds - as they were", names, tried));
                    // (a2) the same with their neighbours (board G s44n / s44o, R2's D0 / FRCLK on In7): the two alone find
                    // no way past each other when the way one of them needs is held by a plan that settled before them - a clean
                    // plan is never routed again, and the repair step below moves one only with walls (there the plan it moved
                    // found no way back). So the plans that run nearest to where the group collides join it - two, four, then
                    // eight of them - and all are negotiated from fresh routes at the starting price, each plan of the group
                    // first in turn; kept only when every one of them ends clean, else all as they were
                    let mut spots: Vec<(i32, i32)> = Vec::new();
                    for &i in &g {
                        if let Some(r) = nets[i].route.as_ref() {
                            spots.extend(ctx.conflicts(st, &nets[i], r).iter().map(|c| (c.1, c.2)));
                        }
                    }
                    let probe: Vec<(i32, i32)> = spots.iter().step_by(spots.len().div_ceil(48).max(1)).copied().collect();
                    let near: Vec<usize> = if probe.is_empty() { Vec::new() } else {
                        nearest_first(sub.iter().copied().filter(|i| !g.contains(i))
                                          .filter_map(|i| nets[i].route.as_ref().map(|r| (i, r.paths.iter().flatten().map(|nd| (nd.x, nd.y))))), &probe, 8)
                    };
                    'widen: for take in widen_steps(near.len()) {
                        let mut g2 = g.clone();
                        g2.extend(&near[..take]);
                        let names2: Vec<String> = near[..take].iter().map(|&i| nets[i].name.clone()).collect();
                        let rounds = 25 + 5 * take;
                        for &first in &lead {
                            let snap = snapshot(nets, &g2);
                            for &i in &g2 {
                                if let Some(r) = nets[i].route.take() {
                                    ctx.stamp(st, &nets[i], &r, false);
                                }
                                let f = fresh(&nets[i]);
                                nets[i] = f;
                            }
                            let mut p2 = p.clone();
                            p2.plan_repair = false;
                            p2.lead = Some(first);
                            p2.seed = 1;
                            p2.max_iters = rounds;
                            p2.stall_iters = 0;
                            p2.local_rounds = 0;
                            p2.sub = true;
                            let quiet = |_: &str| {};
                            WHY_OFF.fetch_add(1, Ordering::Relaxed);
                            let o = negotiate_sub(ctx, st, nets, &g2, &p2, t0, &quiet);
                            WHY_OFF.fetch_sub(1, Ordering::Relaxed);
                            if g2.iter().all(|&i| nets[i].route.is_some() && nets[i].conflicts == 0) {
                                log(&format!("plans: {:?} negotiated again from fresh routes together with the {} plans nearest to where they collide {:?}, {} first: clean after {} rounds",
                                             names, take, names2, nets[first].name, o.iters));
                                break 'widen;
                            }
                            restore(ctx, st, nets, snap);
                        }
                        log(&format!("plans: {:?} negotiated again from fresh routes together with the {} plans nearest to where they collide {:?}: none ends clean in {} rounds - as they were",
                                     names, take, names2, rounds));
                    }
                }
            }
            let left: Vec<usize> = sub.iter().copied().filter(|&i| nets[i].conflicts > 0).collect();
            let open = sub.iter().filter(|&&i| nets[i].route.is_none()).count();
            if left.is_empty() || open > 0 {
                return Outcome { iters: last.iters, conflicts: left.len(), unrouted: open };
            }
            // (b) what is left: the repair step - ripped up and routed again with walls, then rip-up and reroute -
            // kept only when no plan stays open; else the negotiated state stands and the crossing is reported
            let nconf = left.len();
            let snap = snapshot(nets, sub);
            let mut pt = p.clone();
            pt.rrr_s = p.rrr_s.min(60.0);
            pt.rrr_short = true;
            let o = repair(ctx, st, nets, sub, &order, &in_sub, &pt, log, Outcome { iters: last.iters, conflicts: nconf, unrouted: 0 });
            if o.unrouted == 0 {
                for &i in sub {
                    nets[i].conf_cells.clear();
                }
                log(&format!("plans: the {nconf} left on each other's cells are routed again with walls, all clean (the repair step)"));
                return o;
            }
            log(&format!("plans: the repair step left {} of the {nconf} plans in conflict open - the negotiated state stands", o.unrouted));
            restore(ctx, st, nets, snap);
            return Outcome { iters: o.iters, conflicts: nconf, unrouted: 0 };
        }
        return last;
    }
    repair(ctx, st, nets, sub, &order, &in_sub, p, log, last)
}


/// the repair step after a negotiation: legalize (every net with conflicts ripped up and routed again with walls -
/// in parallel, a result touching one committed before it in its round goes again), then targeted rip-up and reroute
#[allow(clippy::too_many_arguments)]
fn repair(ctx: &Ctx, st: &mut State, nets: &mut [NetR], sub: &[usize], order: &[usize], in_sub: &std::collections::HashSet<usize>,
          p: &crate::model::Params, log: &dyn Fn(&str), mut last: Outcome) -> Outcome {
    let pool = search_pool();
    // legalize: rip up every net with conflicts, re-route one by one with walls
    let bad: Vec<usize> = order.iter().copied().filter(|&i| nets[i].conflicts > 0).collect();
    if !bad.is_empty() {
        for &i in &bad {
            if let Some(r) = nets[i].route.take() {
                ctx.stamp(st, &nets[i], &r, false);
            }
        }
        let cost = Costs { pres: 0.0, hard: true };
        let mut fixed = 0;
        let exp = AtomicU64::new(0);
        for &i in &bad {
            nets[i].conflicts = 0;
        }
        // with walls, all ripped up: in parallel, a result touching one committed before it in the round goes again
        let chunk_n = if p.spec_par { bad.len().max(1) } else { 1 };
        let mut rounds = 0;
        for chunk in bad.chunks(chunk_n) {
            rounds += route_chunk(ctx, st, nets, chunk, &cost, pool, &exp, false, &mut |_, ok| if ok { fixed += 1 }).0;
        }
        log(&format!("legalize: {} conflicting nets, {} re-routed clean, {} left unrouted ({} rounds)", bad.len(), fixed, bad.len() - fixed, rounds));
        if ctx.why.is_some() {
            for &i in &bad {
                if nets[i].route.is_none() {
                    why_blockers(ctx, st, nets, i, log);
                }
            }
        }
        let unrouted = sub.iter().filter(|&&i| nets[i].route.is_none()).count();
        last = Outcome { iters: last.iters, conflicts: 0, unrouted };
    }
    // targeted rip-up and reroute: an open net takes its cheapest path through the others (as costs), the nets that
    // path collides with are ripped, the open net is routed with walls, then the ripped ones; kept only if all succeed
    let t_rrr = std::time::Instant::now();
    let rrr_budget = std::time::Duration::from_secs_f64(p.rrr_s);
    let rrr_is_short = p.sub || p.rrr_short;
    let mut s = Search::new();
    // Exact unchanged-region skip across rrr rounds: if a failed open net u read only cells inside `tboxes`
    // (its search windows + any closed pocket bboxes) and no committed rrr change since u's last try touched
    // within `max_reach` of `tboxes`, u's entire rip_route tree reads 100% bit-for-bit identical occupancy
    // and is guaranteed to fail identically.
    let r_max = ctx.classes.iter().map(|c| c.r).fold(0.0, f64::max);
    let cu_max = nets.iter().map(|n| (n.w.max(n.wn) / 2.0).max(n.vhw) + n.vpair * ctx.g.res).fold(0.0, f64::max);
    let rrr_reach = ((r_max + cu_max) / ctx.g.res).ceil() as i32 + BATCH_SLACK;
    let mut rrr_epoch = 0u64;
    let mut rrr_changes: Vec<(u64, Vec<(i32, i32, i32, i32)>)> = Vec::new();
    let mut rrr_fail: std::collections::HashMap<usize, (u64, Vec<(i32, i32, i32, i32)>, String)> = std::collections::HashMap::new();
    struct WhyOffGuard;
    impl Drop for WhyOffGuard {
        fn drop(&mut self) {
            WHY_OFF.fetch_sub(1, Ordering::Relaxed);
        }
    }
    // the budget ended with open nets that had no try in this round: said, with their names (a silent end read as
    // "the rip-up found no way" - board G n27b11q: one round of 9 open nets took 480 s of a 300 s budget)
    let cut = |round: usize, tried: usize, left: &[usize], nets: &[NetR]| {
        let names: Vec<&str> = left.iter().map(|&i| nets[i].name.as_str()).collect();
        if rrr_is_short {
            // a trial at a stall, a refill round, a local repair: their budget is short on purpose
            log(&format!("rip-up/reroute: this step's short budget ({} s) ended in round {} after {} of {} open nets, no try for {:?}",
                         p.rrr_s, round + 1, tried, tried + left.len(), names));
        } else {
            log(&format!("RRR BUDGET: rip-up/reroute ended by its time budget (params rrr_s = {} s) in round {} after {} of {} open nets - \
                          no try in this round for {:?}; not the router's own end", p.rrr_s, round + 1, tried, tried + left.len(), names));
            RRR_CUTS.fetch_add(1, Ordering::Relaxed);
        }
    };
    for round in 0..p.rrr_rounds {
        let open: Vec<usize> = sub.iter().copied().filter(|&i| nets[i].route.is_none() && (nets[i].islands.len() >= 2 || nets[i].via_goal.is_some())).collect();
        if open.is_empty() {
            break;
        }
        if rrr_over(t_rrr.elapsed(), rrr_budget, round, rrr_is_short) {
            cut(round, 0, &open, nets);
            break;
        }
        let mut gained = 0;
        let mut tried = 0;
        for &u in &open {
            if rrr_over(t_rrr.elapsed(), rrr_budget, round, rrr_is_short) {
                break;
            }
            tried += 1;
            if let Some((ep, tboxes, prev_said)) = rrr_fail.get(&u) {
                let dirty = rrr_changes.iter().any(|(ce, cboxes)| *ce > *ep && boxes_hit_gap(tboxes, cboxes, rrr_reach));
                if !dirty {
                    log(&format!("rip-up/reroute {}: stays open - {} (unchanged, 0 s)", nets[u].name, prev_said));
                    continue;
                }
            }
            let t_u = std::time::Instant::now();
            let mut said: Vec<String> = Vec::new();
            let mut touch: Vec<(i32, i32, i32, i32)> = Vec::new();
            let mut seen_blockers: Vec<usize> = Vec::new();
            let mut tried_blockers: std::collections::HashSet<Vec<usize>> = std::collections::HashSet::new();
            let mut got = false;
            // three prices for u's path through the others: each crosses different nets
            // Suppress full-board WHY/ALONE diagnostic scans on rolled-back temporary trial victims
            WHY_OFF.fetch_add(1, Ordering::Relaxed);
            let _why_guard = WhyOffGuard;
            for pres in [3.0f32, 30.0, 300.0] {
                if rrr_over(t_rrr.elapsed(), rrr_budget, round, rrr_is_short) {
                    break;
                }
                let mut undo: Vec<(usize, Option<Route>)> = Vec::new();
                let mut protect: std::collections::HashSet<usize> = std::collections::HashSet::new();
                let mut why = String::new();
                if rip_route(ctx, st, nets, u, pres, p.rrr_victims, in_sub, &mut s, 1, &mut protect, &mut undo, &mut why, &mut touch, &mut seen_blockers, Some(&mut tried_blockers)) {
                    gained += 1;
                    got = true;
                    rrr_epoch += 1;
                    let mut cboxes: Vec<(i32, i32, i32, i32)> = Vec::new();
                    for (i, prev) in &undo {
                        if let Some(r) = prev {
                            let bb = route_bbox(r);
                            if bb.0 <= bb.2 { cboxes.push(bb); }
                        }
                        if let Some(r) = &nets[*i].route {
                            let bb = route_bbox(r);
                            if bb.0 <= bb.2 { cboxes.push(bb); }
                        }
                    }
                    rrr_changes.push((rrr_epoch, cboxes));
                    rrr_fail.remove(&u);
                    log(&format!("rip-up/reroute {}: routed at price {} - {} ({:.0} s)", nets[u].name, pres, why, t_u.elapsed().as_secs_f64()));
                    break;
                }
                said.push(format!("price {}: {}", pres, why));
                for (i, prev) in undo.into_iter().rev() {
                    if let Some(r) = nets[i].route.take() {
                        ctx.stamp(st, &nets[i], &r, false);
                    }
                    if let Some(r) = prev {
                        ctx.stamp(st, &nets[i], &r, true);
                        nets[i].route = Some(r);
                    }
                }
            }
            // Local mini-PathFinder pocket negotiation: solves 2..N-net swap deadlocks where greedy sequential
            // rip-up cycles because the first net routed with hard walls hoards the shared corridor.
            // Skip inside short mid-negotiation stall trials, or if the pocket equals the entire sub-set that
            // already ran >= 6 full PathFinder rounds right before repair.
            if !got && !p.rrr_short && p.rrr_pocket_max >= 2 && p.rrr_pocket_iters > 0 && !seen_blockers.is_empty() {
                let mut pocket: Vec<usize> = vec![u];
                for &b in &seen_blockers {
                    if b != u && in_sub.contains(&b) && nets[b].route.is_some() && !pocket.contains(&b) {
                        pocket.push(b);
                        if pocket.len() >= p.rrr_pocket_max {
                            break;
                        }
                    }
                }
                let redundant_whole = pocket.len() <= 2 && pocket.len() >= sub.len() && last.iters >= 6;
                if pocket.len() >= 2 && !redundant_whole {
                    let per_cap = if round == 0 && !rrr_is_short {
                        std::time::Duration::from_secs(10)
                    } else {
                        rrr_budget.saturating_sub(t_rrr.elapsed()).min(std::time::Duration::from_secs(6))
                    };
                    let s1_cap = per_cap / 3;
                    let s2_cap = per_cap - s1_cap;
                    let stage1_iters = p.rrr_pocket_iters.min(8);
                    let mut cboxes: Vec<(i32, i32, i32, i32)> = Vec::new();
                    let mut conflict_pts: Vec<(i32, i32)> = Vec::new();
                    match mini_pathfinder_pocket(ctx, st, nets, &pocket, stage1_iters, &mut s, std::time::Instant::now() + s1_cap, &mut touch, &mut cboxes, &mut conflict_pts) {
                        Ok(rounds_used) => {
                            gained += 1;
                            got = true;
                            rrr_epoch += 1;
                            rrr_changes.push((rrr_epoch, cboxes));
                            rrr_fail.remove(&u);
                            let pnames: Vec<&str> = pocket.iter().map(|&i| nets[i].name.as_str()).collect();
                            log(&format!("rip-up/reroute {}: routed by pocket negotiation ({} nets {:?}, {} rounds) ({:.1} s)",
                                         nets[u].name, pocket.len(), pnames, rounds_used, t_u.elapsed().as_secs_f64()));
                        }
                        Err(err1) => {
                            // Stage 2: if room remains in pocket budget, pull nearest routed neighbors around
                            // Stage 1's conflict spots so clean bystanders pinning the corridor join the pocket.
                            let mut solved2 = false;
                            if pocket.len() < p.rrr_pocket_max {
                                let mut probe: Vec<(i32, i32)> = if !conflict_pts.is_empty() {
                                    conflict_pts
                                } else {
                                    let mut pts = Vec::new();
                                    for &i in &pocket {
                                        for isl in &nets[i].islands {
                                            for &(_, c) in isl.iter().step_by(isl.len().div_ceil(8).max(1)) {
                                                pts.push(((c as usize % ctx.g.w) as i32, (c as usize / ctx.g.w) as i32));
                                            }
                                        }
                                    }
                                    pts
                                };
                                probe = probe.iter().step_by(probe.len().div_ceil(32).max(1)).copied().collect();
                                let extra_cap = (p.rrr_pocket_max - pocket.len()).min(4);
                                let near: Vec<usize> = if probe.is_empty() {
                                    Vec::new()
                                } else {
                                    nearest_first(
                                        sub.iter().copied()
                                            .filter(|i| !pocket.contains(i) && nets[*i].route.is_some())
                                            .map(|i| (i, nets[i].route.as_ref().unwrap().paths.iter().flatten().map(|nd| (nd.x, nd.y)))),
                                        &probe,
                                        extra_cap,
                                    )
                                };
                                if !near.is_empty() {
                                    pocket.extend(near);
                                    cboxes.clear();
                                    let mut cp2 = Vec::new();
                                    if let Ok(rounds_used) = mini_pathfinder_pocket(ctx, st, nets, &pocket, p.rrr_pocket_iters, &mut s, std::time::Instant::now() + s2_cap, &mut touch, &mut cboxes, &mut cp2) {
                                        gained += 1;
                                        got = true;
                                        solved2 = true;
                                        rrr_epoch += 1;
                                        rrr_changes.push((rrr_epoch, cboxes));
                                        rrr_fail.remove(&u);
                                        let pnames: Vec<&str> = pocket.iter().map(|&i| nets[i].name.as_str()).collect();
                                        log(&format!("rip-up/reroute {}: routed by widened pocket negotiation ({} nets {:?}, {} rounds) ({:.1} s)",
                                                     nets[u].name, pocket.len(), pnames, rounds_used, t_u.elapsed().as_secs_f64()));
                                    }
                                }
                            }
                            if !solved2 {
                                said.push(format!("pocket({} nets): {}", pocket.len(), err1));
                            }
                        }
                    }
                }
            }
            drop(_why_guard);
            if !got {
                let summary = said.join("; ");
                log(&format!("rip-up/reroute {}: stays open - {} ({:.0} s)", nets[u].name, summary, t_u.elapsed().as_secs_f64()));
                rrr_fail.insert(u, (rrr_epoch, touch, summary));
            }
        }
        let unrouted = sub.iter().filter(|&&i| nets[i].route.is_none()).count();
        log(&format!("rip-up/reroute round {}: +{} (open {} -> {})", round + 1, gained, open.len(), unrouted));
        last = Outcome { iters: last.iters, conflicts: 0, unrouted };
        if tried < open.len() {
            cut(round, tried, &open[tried..], nets);
            break;
        }
        if gained == 0 {
            break;
        }
    }
    last
}

/// the rip-up / reroute step's time budget (params rrr_s): is it over for a try in this round (0 = the first)? The
/// run's own repair gives every open net its try in the first round whatever the budget - an open net that never had
/// a try is no finding, and the budget is there to end the later rounds (board G n27t33: 300 s ended after 4 of 11
/// open nets, one try took 178 s; four nets stayed open that nothing had tried). A step whose budget is short on
/// purpose (a trial at a stall, a refill round, a local repair: `short`) ends when its time is over, in any round
pub(super) fn rrr_over(elapsed: std::time::Duration, budget: std::time::Duration, round: usize, short: bool) -> bool {
    elapsed > budget && (short || round > 0)
}

/// what a trial repair at a stall may undo: each net's route and bookkeeping (restoring occupancy by un-stamping
/// and re-stamping only the handful of nets whose route actually changed, avoiding a 2.5+ GB `State::occ` clone)
struct Snap {
    nets: Vec<(usize, Option<Route>, usize, Vec<(u8, i32, i32)>, bool, u32, i32, u32, bool)>,
}

fn snapshot(nets: &[NetR], sub: &[usize]) -> Snap {
    Snap {
        nets: sub.iter().map(|&i| {
            let n = &nets[i];
            (i, n.route.clone(), n.conflicts, n.conf_cells.clone(), n.failed, n.fails, n.grow, n.conf_streak, n.skip_guide)
        }).collect(),
    }
}

fn restore(ctx: &Ctx, st: &State, nets: &mut [NetR], snap: Snap) {
    for (i, r, c, cc, f, fs, g, cs, sg) in snap.nets {
        let n = &mut nets[i];
        if n.route != r {
            if let Some(cur) = n.route.take() {
                ctx.stamp(st, n, &cur, false);
            }
            if let Some(ref old) = r {
                ctx.stamp(st, n, old, true);
            }
            n.route = r;
        }
        n.conflicts = c;
        n.conf_cells = cc;
        n.failed = f;
        n.fails = fs;
        n.grow = g;
        n.conf_streak = cs;
        n.skip_guide = sg;
    }
}

/// targeted rip-up and reroute for net u: its cheapest path through the others at `pres` names the nets in the way
/// (at most `victims`, none protected); they are ripped, u is routed with walls, then each of them with walls - one
/// that fails gets the same treatment once more (`depth`). Every change goes to `undo` (net, its route before): on
/// false the caller restores from it. Every bounding box queried by searches or blockers is appended to `touch`.
#[allow(clippy::too_many_arguments)]
fn rip_route(ctx: &Ctx, st: &mut State, nets: &mut [NetR], u: usize, pres: f32, victims: usize,
             in_sub: &std::collections::HashSet<usize>, s: &mut Search, depth: u32,
             protect: &mut std::collections::HashSet<usize>, undo: &mut Vec<(usize, Option<Route>)>,
             why: &mut String, touch: &mut Vec<(i32, i32, i32, i32)>, seen_blockers: &mut Vec<usize>,
             tried_blockers: Option<&mut std::collections::HashSet<Vec<usize>>>) -> bool {
    let exp = AtomicU64::new(0);
    let push_bb = |touch: &mut Vec<(i32, i32, i32, i32)>, bb: (i32, i32, i32, i32)| {
        if bb.0 <= bb.2 && bb.1 <= bb.3 {
            touch.push(bb);
        }
    };
    let note = |undo: &mut Vec<(usize, Option<Route>)>, i: usize, r: &Option<Route>| {
        if !undo.iter().any(|e| e.0 == i) {
            undo.push((i, r.clone()));
        }
    };
    let soft = Costs { pres, hard: false };
    let ru_opt = route_ladder(ctx, st, &nets[u], s, &soft, &exp);
    push_bb(touch, s.touched_bb);
    let Some(ru) = ru_opt else {
        *why = "no path even through the other nets' routes".into();
        return false;
    };
    push_bb(touch, route_bbox(&ru));
    ctx.stamp(st, &nets[u], &ru, true);
    let bad_nodes: Vec<(u8, i32, i32, bool)> = ctx.conflicts(st, &nets[u], &ru);
    ctx.stamp(st, &nets[u], &ru, false);
    if bad_nodes.is_empty() {
        let prev = nets[u].route.clone();
        note(undo, u, &prev);
        if let Some(r) = nets[u].route.take() {
            ctx.stamp(st, &nets[u], &r, false);
        }
        ctx.stamp(st, &nets[u], &ru, true);
        nets[u].route = Some(ru);
        protect.insert(u);
        *why = "a free path, nothing ripped up".into();
        return true;
    }
    let ru_r = ctx.classes[nets[u].k_full].r;
    let rv_r = ctx.classes[nets[u].vk].r;
    let (mut bx0, mut by0, mut bx1, mut by1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(_, x, y, _) in &bad_nodes {
        bx0 = bx0.min(x);
        by0 = by0.min(y);
        bx1 = bx1.max(x);
        by1 = by1.max(y);
    }
    let r_pad_base = (ru_r.max(rv_r) / ctx.g.res).ceil() as i32 + 2;
    let mut blockers: Vec<usize> = Vec::new();
    for (i, n) in nets.iter().enumerate() {
        if i == u || n.route.is_none() || !in_sub.contains(&i) {
            continue;
        }
        let r = n.route.as_ref().unwrap();
        let rbb = route_bbox(r);
        let pad = r_pad_base + ((n.w.max(n.wn) / 2.0).max(n.vhw) / ctx.g.res).ceil() as i32;
        if rbb.0 > rbb.2 || rbb.2 + pad < bx0 || rbb.0 - pad > bx1 || rbb.3 + pad < by0 || rbb.1 - pad > by1 {
            continue;
        }
        let hit = r.paths.iter().any(|p| {
            let (rs, vs) = runs(p);
            bad_nodes.iter().any(|&(l, x, y, via)| {
                let r0 = if via { rv_r } else { ru_r } + ctx.g.res;
                rs.iter().any(|&(rl, a, b, nar)| (via || rl == l) && {
                    let hw = if nar { n.wn } else { n.w } / 2.0;
                    seg_dist(x as f64, y as f64, a.0 as f64, a.1 as f64, b.0 as f64, b.1 as f64) * ctx.g.res < r0 + hw
                }) || vs.iter().any(|&(vx, vy)| (((x - vx).pow(2) + (y - vy).pow(2)) as f64).sqrt() * ctx.g.res < r0 + n.vhw)
            })
        });
        if hit {
            blockers.push(i);
            if !seen_blockers.contains(&i) {
                seen_blockers.push(i);
            }
        }
    }
    let names: Vec<String> = blockers.iter().map(|&b| nets[b].name.clone()).collect();
    if blockers.is_empty() {
        *why = "its path through the others collides only with copper this step may not rip up (fixed copper, nets of another phase)".into();
        return false;
    }
    if blockers.len() > victims {
        *why = format!("{} nets in the way, more than the {} this step rips up {:?}", blockers.len(), victims, &names[..names.len().min(12)]);
        return false;
    }
    if let Some(&b) = blockers.iter().find(|b| protect.contains(b)) {
        *why = format!("{} in the way was routed by this step just before", nets[b].name);
        return false;
    }
    // Everything below uses hard walls (pres = 0) and a fixed inner pres = 30.0, so an identical blocker set from
    // an earlier outer price is guaranteed to yield the exact same failure — skip it without re-searching.
    if let Some(tried) = tried_blockers {
        if !tried.insert(blockers.clone()) {
            *why = format!("same blockers {:?} as earlier price", names);
            return false;
        }
    }
    for &b in &blockers {
        let r = nets[b].route.take();
        note(undo, b, &r);
        if let Some(r) = r {
            push_bb(touch, route_bbox(&r));
            ctx.stamp(st, &nets[b], &r, false);
        }
    }
    let hard = Costs { pres: 0.0, hard: true };
    let r_opt = route_ladder(ctx, st, &nets[u], s, &hard, &exp);
    push_bb(touch, s.touched_bb);
    let Some(r) = r_opt else {
        *why = format!("no way with {:?} ripped up", names);
        return false;
    };
    push_bb(touch, route_bbox(&r));
    let prev = nets[u].route.clone();
    note(undo, u, &prev);
    ctx.stamp(st, &nets[u], &r, true);
    nets[u].route = Some(r);
    protect.insert(u);
    for &b in &blockers {
        let rb_opt = route_ladder(ctx, st, &nets[b], s, &hard, &exp);
        push_bb(touch, s.touched_bb);
        match rb_opt {
            Some(r) => {
                push_bb(touch, route_bbox(&r));
                ctx.stamp(st, &nets[b], &r, true);
                nets[b].route = Some(r);
                protect.insert(b);
            }
            None => {
                let mut inner = String::new();
                if depth == 0 || !rip_route(ctx, st, nets, b, 30.0, 2, in_sub, s, depth - 1, protect, undo, &mut inner, touch, seen_blockers, None) {
                    *why = format!("with {:?} ripped up it routes, but {} finds no way back{}", names, nets[b].name,
                                   if inner.is_empty() { String::new() } else { format!(" ({inner})") });
                    return false;
                }
            }
        }
    }
    *why = format!("ripped up and routed again: {:?}", names);
    true
}

/// Local mini-PathFinder negotiation over `pocket` (2..10 mutually-blocking nets) while keeping all
/// non-pocket routes fixed as hard walls via `PocketWall`. Restores all temporary history entries
/// unconditionally, and rolls back routes cleanly if no conflict-free solution is found.
#[allow(clippy::too_many_arguments)]
fn mini_pathfinder_pocket(ctx: &Ctx, st: &mut State, nets: &mut [NetR], pocket: &[usize], max_iters: usize,
                          s: &mut Search, deadline: std::time::Instant,
                          touch: &mut Vec<(i32, i32, i32, i32)>, cboxes: &mut Vec<(i32, i32, i32, i32)>,
                          conflict_pts: &mut Vec<(i32, i32)>) -> Result<usize, String> {
    const MAX_POCKET_CELLS: usize = 4_000_000;
    let g = ctx.g;
    // Save original routes & compute pocket bounding box
    let mut saved: Vec<(usize, Option<Route>)> = Vec::with_capacity(pocket.len());
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    let mut classes: Vec<usize> = Vec::new();
    for &i in pocket {
        let n = &nets[i];
        x0 = x0.min(n.win.0);
        y0 = y0.min(n.win.1);
        x1 = x1.max(n.win.2);
        y1 = y1.max(n.win.3);
        if let Some(r) = &n.route {
            let bb = route_bbox(r);
            if bb.0 <= bb.2 {
                x0 = x0.min(bb.0);
                y0 = y0.min(bb.1);
                x1 = x1.max(bb.2);
                y1 = y1.max(bb.3);
            }
        }
        classes.push(n.k_full);
        classes.push(n.k_neck);
        classes.push(n.vk);
    }
    for vt in &ctx.vt {
        classes.push(vt.k);
    }
    let pad = (2.0 / g.res).ceil() as i32;
    let mut pwin = (
        (x0 - pad).max(0),
        (y0 - pad).max(0),
        (x1 + pad).min(g.w as i32 - 1),
        (y1 + pad).min(g.h as i32 - 1),
    );
    let area = (pwin.2 - pwin.0 + 1).max(0) as usize * (pwin.3 - pwin.1 + 1).max(0) as usize;
    if area == 0 || area > MAX_POCKET_CELLS {
        // Retry with tight bbox (0.5 mm pad) before giving up on oversized pockets
        let tpad = (0.5 / g.res).ceil() as i32;
        pwin = (
            (x0 - tpad).max(0),
            (y0 - tpad).max(0),
            (x1 + tpad).min(g.w as i32 - 1),
            (y1 + tpad).min(g.h as i32 - 1),
        );
        let area2 = (pwin.2 - pwin.0 + 1).max(0) as usize * (pwin.3 - pwin.1 + 1).max(0) as usize;
        if area2 == 0 || area2 > MAX_POCKET_CELLS {
            return Err("pocket bbox too large".into());
        }
    }
    // Unstamp all pocket nets so `st.occ` holds strictly non-pocket routes
    for &i in pocket {
        let prev = nets[i].route.take();
        if let Some(r) = &prev {
            ctx.stamp(st, &nets[i], r, false);
        }
        saved.push((i, prev));
    }
    let pw = PocketWall::build(ctx, st, pwin, &classes);
    // Zero any stale Phase-1 history inside `pwin` (saving exact values to restore unconditionally on exit)
    // so the local pocket starts from a clean slate rather than being chased out of optimal lanes by stale history.
    let saved_hstep = st.hstep;
    let mut saved_hist: FxMap<usize, u16> = FxMap::default();
    let mut saved_hist_c: FxMap<usize, u16> = FxMap::default();
    if st.hstep != 0.0 {
        let (cw, ch, nl) = (st.cw, st.ch, ctx.nl);
        let mut y = pwin.1;
        while y <= pwin.3 {
            let cy = (y >> 2) as usize;
            let y_end = if cy < ch { ((cy as i32 + 1) << 2).min(pwin.3 + 1) } else { pwin.3 + 1 };
            let mut x = pwin.0;
            while x <= pwin.2 {
                let cx = (x >> 2) as usize;
                let x_end = if cx < cw { ((cx as i32 + 1) << 2).min(pwin.2 + 1) } else { pwin.2 + 1 };
                let use_c = cx < cw && cy < ch;
                let cb = if use_c { cy * cw + cx } else { 0 };
                let mask = if use_c { st.hist_c[cb] } else { u16::MAX };
                if use_c && mask != 0 {
                    saved_hist_c.entry(cb).or_insert(mask);
                    st.hist_c[cb] = 0;
                }
                for l in 0..nl {
                    if use_c && l < 16 && (mask & (1u16 << l)) == 0 {
                        continue;
                    }
                    for yy in y..y_end {
                        for xx in x..x_end {
                            let idx = ctx.sl(l, xx, yy);
                            let v = st.hist[idx];
                            if v != 0 {
                                saved_hist.entry(idx).or_insert(v);
                                st.hist[idx] = 0;
                            }
                        }
                    }
                }
                x = x_end;
            }
            y = y_end;
        }
    }
    let bump_local = |st: &mut State, cells: &[(u8, i32, i32, bool)], inc: u16,
                      sh: &mut FxMap<usize, u16>, shc: &mut FxMap<usize, u16>| {
        if cells.is_empty() {
            return;
        }
        if st.hstep == 0.0 {
            st.hstep = 1.0;
        }
        let (cw, ch, nl) = (st.cw, st.ch, ctx.nl);
        let all_mask = if nl >= 16 { u16::MAX } else { ((1u32 << nl) - 1) as u16 };
        for &(l, x, y, via) in cells {
            let in_c = x >= 0 && y >= 0 && (x as usize) < (cw << 2) && (y as usize) < (ch << 2);
            let cb = if in_c { (y as usize >> 2) * cw + (x as usize >> 2) } else { 0 };
            if via {
                for q in 0..nl {
                    let idx = ctx.sl(q, x, y);
                    sh.entry(idx).or_insert(st.hist[idx]);
                    st.hist[idx] = st.hist[idx].saturating_add(inc);
                }
                if in_c {
                    shc.entry(cb).or_insert(st.hist_c[cb]);
                    st.hist_c[cb] |= all_mask;
                }
            } else {
                let idx = ctx.sl(l as usize, x, y);
                sh.entry(idx).or_insert(st.hist[idx]);
                st.hist[idx] = st.hist[idx].saturating_add(inc);
                if in_c && (l as usize) < 16 {
                    shc.entry(cb).or_insert(st.hist_c[cb]);
                    st.hist_c[cb] |= 1u16 << l;
                }
            }
        }
    };
    let restore_hist = |st: &mut State, sh: FxMap<usize, u16>, shc: FxMap<usize, u16>, hstep: f32| {
        for (idx, val) in sh {
            st.hist[idx] = val;
        }
        for (idx, val) in shc {
            st.hist_c[idx] = val;
        }
        st.hstep = hstep;
    };
    let mut pres = 0.5f32;
    let mut solved_round: Option<usize> = None;
    let mut last_conf = pocket.len();
    let mut last_open = pocket.len();
    let mut best_metric = (usize::MAX, usize::MAX, usize::MAX);
    let mut stall_cnt = 0usize;
    let mut last_cells: Vec<(i32, i32)> = Vec::new();
    // Helper: try routing the whole pocket cleanly with hard walls in a candidate net ordering
    let try_hard_order = |st: &mut State, nets: &mut [NetR], s: &mut Search, ord: &[usize]| -> bool {
        let hard = Costs { pres: 0.0, hard: true };
        let mut ok = true;
        for &i in ord {
            if let Some(rr) = route_net_walled(ctx, st, &nets[i], s, &hard, pwin, false, None, Some(&pw)) {
                ctx.stamp(st, &nets[i], &rr, true);
                nets[i].route = Some(rr);
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            for &i in ord {
                if let Some(rr) = nets[i].route.take() {
                    ctx.stamp(st, &nets[i], &rr, false);
                }
            }
        }
        ok
    };
    // First try canonical spatial pack orders (by pad centroid Y asc/desc and X asc/desc):
    // solves ordered bus-shift deadlocks in milliseconds before running iterative negotiation.
    let net_centroid = |i: usize| -> (i64, i64) {
        let (mut sx, mut sy, mut cnt) = (0i64, 0i64, 0i64);
        for isl in &nets[i].islands {
            for &(_, c) in isl {
                sx += (c as usize % g.w) as i64;
                sy += (c as usize / g.w) as i64;
                cnt += 1;
            }
        }
        if cnt > 0 { (sx / cnt, sy / cnt) } else { (0, 0) }
    };
    let centroids: Vec<(usize, i64, i64)> = pocket.iter().map(|&i| { let (cx, cy) = net_centroid(i); (i, cx, cy) }).collect();
    let mut spatial_orders: Vec<Vec<usize>> = Vec::with_capacity(4);
    for mode in 0..4 {
        let mut ord: Vec<usize> = pocket.to_vec();
        ord.sort_by_key(|&i| {
            let (_, cx, cy) = centroids.iter().find(|c| c.0 == i).copied().unwrap();
            match mode {
                0 => (cy, cx, i),
                1 => (-cy, cx, i),
                2 => (cx, cy, i),
                _ => (-cx, cy, i),
            }
        });
        if !spatial_orders.contains(&ord) {
            spatial_orders.push(ord);
        }
    }
    for ord in &spatial_orders {
        if try_hard_order(st, nets, s, ord) {
            solved_round = Some(1);
            break;
        }
    }
    let mut prng: u64 = 0x9e3779b97f4a7c15u64 ^ (pocket[0] as u64 + 1).wrapping_mul(0xbf58476d1ce4e5b9);
    for it in 0..max_iters {
        if solved_round.is_some() {
            break;
        }
        if it > 0 && std::time::Instant::now() > deadline {
            break;
        }
        // Deterministic Fisher-Yates shuffle every round to break cyclic ordering deadlocks
        let mut ord: Vec<usize> = pocket.to_vec();
        if it > 0 {
            for k in (1..ord.len()).rev() {
                prng = prng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let j = ((prng >> 33) as usize) % (k + 1);
                ord.swap(k, j);
            }
        }
        let reroute_all = it == 0 || it % 4 == 3;
        let cost = Costs { pres, hard: false };
        for &i in &ord {
            let need = reroute_all || nets[i].route.is_none() || nets[i].conflicts > 0 || (it % 2 == 1 && i == ord[0]);
            if !need {
                continue;
            }
            if let Some(old) = nets[i].route.take() {
                ctx.stamp(st, &nets[i], &old, false);
            }
            let r = route_net_walled(ctx, st, &nets[i], s, &cost, pwin, false, None, Some(&pw));
            if let Some(rr) = r {
                ctx.stamp(st, &nets[i], &rr, true);
                nets[i].route = Some(rr);
            }
        }
        let mut nconf = 0usize;
        let mut nopen = 0usize;
        let mut all_cells: Vec<(u8, i32, i32, bool)> = Vec::new();
        for &i in pocket {
            match &nets[i].route {
                None => {
                    nopen += 1;
                    nets[i].conflicts = 0;
                }
                Some(r) => {
                    let c = ctx.conflicts(st, &nets[i], r);
                    nets[i].conflicts = c.len();
                    if !c.is_empty() {
                        nconf += 1;
                        all_cells.extend(c);
                    }
                }
            }
        }
        last_conf = nconf;
        last_open = nopen;
        if !all_cells.is_empty() {
            last_cells.clear();
            last_cells.extend(all_cells.iter().map(|c| (c.1, c.2)));
        }
        if nopen == 0 && nconf == 0 {
            solved_round = Some(it + 1);
            break;
        }
        let metric = (nopen, nconf, all_cells.len());
        if metric < best_metric {
            best_metric = metric;
            stall_cnt = 0;
        } else {
            stall_cnt += 1;
            if it >= 6 && stall_cnt >= 7 {
                break;
            }
        }
        bump_local(st, &all_cells, 1, &mut saved_hist, &mut saved_hist_c);
        if it % 5 == 4 {
            pres = (pres * 0.75).max(0.5);
        } else {
            pres = (pres * 1.22).min(30.0);
        }
        // At mid-point or final round, try a quick hard-wall legalize inside the pocket in 2 rotated orders
        if nopen == 0 && nconf <= 2 && (it == max_iters / 2 || it + 1 == max_iters) {
            let mut try_routes: Vec<(usize, Option<Route>)> = Vec::with_capacity(pocket.len());
            for &i in pocket {
                let r = nets[i].route.take();
                if let Some(rr) = &r {
                    ctx.stamp(st, &nets[i], rr, false);
                }
                try_routes.push((i, r));
            }
            let mut rev = pocket.to_vec();
            rev.reverse();
            if try_hard_order(st, nets, s, pocket) || try_hard_order(st, nets, s, &rev) {
                solved_round = Some(it + 1);
                break;
            }
            // Restore negotiated pocket routes for next round
            for (i, r) in try_routes {
                if let Some(rr) = r {
                    ctx.stamp(st, &nets[i], &rr, true);
                    nets[i].route = Some(rr);
                }
            }
        }
    }
    if solved_round.is_none() {
        conflict_pts.extend(last_cells);
    }
    restore_hist(st, saved_hist, saved_hist_c, saved_hstep);
    if let Some(used) = solved_round {
        for &(i, ref prev) in &saved {
            nets[i].conflicts = 0;
            nets[i].conf_cells.clear();
            if let Some(r) = prev {
                let bb = route_bbox(r);
                if bb.0 <= bb.2 { cboxes.push(bb); }
            }
            if let Some(r) = &nets[i].route {
                let bb = route_bbox(r);
                if bb.0 <= bb.2 { cboxes.push(bb); }
            }
        }
        return Ok(used);
    }
    // Failed: roll back all pocket nets to their saved routes cleanly
    for &i in pocket {
        if let Some(r) = nets[i].route.take() {
            ctx.stamp(st, &nets[i], &r, false);
        }
    }
    for (i, prev) in saved {
        if let Some(r) = prev {
            ctx.stamp(st, &nets[i], &r, true);
            nets[i].route = Some(r);
        }
        nets[i].conflicts = 0;
    }
    touch.push(pwin);
    Err(format!("not clean ({last_conf} conf, {last_open} open)"))
}
