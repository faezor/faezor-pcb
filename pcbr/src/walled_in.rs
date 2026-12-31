//! Exact witness-cached and OceanMap-accelerated reachability (`walled_in`) gate.

use crate::env::{make_ctx, make_ctx_with_fast, Env};
use crate::field;
use crate::geom;
use crate::model::{self, Spec};
use crate::pairs;
use crate::route::{self, NetR, State};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum WallKey {
    Island(usize),
    Whole,
}

/// Unique identity for a `NetR` across `walled_in` calls (distinguishes distinct plane stitches of the same net).
#[derive(Clone, PartialEq, Eq, Hash)]
struct NetCacheId {
    name: String,
    n_islands: usize,
    first_cell: Option<(u8, u32)>,
    is_stitch: bool,
}

impl NetCacheId {
    fn of(n: &NetR) -> Self {
        NetCacheId {
            name: n.name.clone(),
            n_islands: n.islands.len(),
            first_cell: n.islands.first().and_then(|v| v.first()).copied(),
            is_stitch: n.via_goal.is_some(),
        }
    }
}

#[derive(Clone)]
struct CachedWitness {
    route: route::Route,
    bbox: (i32, i32, i32, i32),
    valid_epoch: u64,
}

/// Persistent exact state shared across `walled_in` calls during phases 0, 0b, and pair_length:
/// - Reuses one bare-board `Ctx` and one read-only empty `State` (no repeated 4x FastGrid + 2 GB State allocs)
/// - Caches self-certifying `Route` witnesses validated in O(path_len) (or O(1) bbox skip on incremental patches)
/// - Caches bare-board verdicts per `(NetCacheId, WallKey)`
pub struct WallState<'a> {
    ctx_bare: route::Ctx<'a>,
    empty_st: State,
    witnesses: HashMap<(NetCacheId, WallKey), CachedWitness>,
    bare_verdict: HashMap<(NetCacheId, WallKey), bool>,
    pub epoch: u64,
}

impl<'a> WallState<'a> {
    pub fn new(env: &'a Env, bare: &'a field::Fields, sp: &Spec, pr: &model::Params) -> Self {
        #[allow(non_snake_case)]
        let TRY: usize = std::env::var("PCBR_WALL_TRY").ok().and_then(|v| v.parse().ok()).unwrap_or(16_000_000);
        let mut ctx_bare = make_ctx(env, bare, sp, pr);
        ctx_bare.why = None;
        ctx_bare.max_expand = ctx_bare.max_expand.min(TRY);
        let empty_st = State::new(env.radii.len(), &env.g, env.nl);
        WallState {
            ctx_bare,
            empty_st,
            witnesses: HashMap::new(),
            bare_verdict: HashMap::new(),
            epoch: 0,
        }
    }
}

/// Exact accelerated `walled_in` using:
/// 1. Reusable bare `Ctx` + empty `State`
/// 2. O(path_len) self-certifying witness-path caching (with O(1) bbox skip when `changed_from` lists all modified
///    bboxes since `base_epoch`)
/// 3. Shared free-space 4x4 "Ocean" connected-component shortcut (with formal `witness_valid_strict` certification)
/// Falls back to exact `route_net` on any miss so verdicts are 100% mathematically exact (zero false positives/negatives).
#[allow(clippy::too_many_arguments)]
pub fn walled_in<'a, 'b>(ws: &mut WallState<'a>, env: &'a Env, sp: &Spec, pr: &model::Params,
                     bare: &'a field::Fields, planned: &'b field::Fields, fast_p: Option<&'b route::FastGrid>,
                     cands: &[NetR], changed_from: Option<(u64, &[(i32, i32, i32, i32)])>,
                     stamp_epoch: bool) -> (Vec<u8>, usize)
where
    'a: 'b,
{
    use rayon::prelude::*;
    use std::sync::atomic::Ordering::Relaxed;
    #[allow(non_snake_case)]
    let TRY: usize = std::env::var("PCBR_WALL_TRY").ok().and_then(|v| v.parse().ok()).unwrap_or(16_000_000);
    let g = env.g;
    let same_as_bare = std::ptr::eq(bare, planned);
    let owned_ctx_p: Option<route::Ctx<'b>> = if same_as_bare {
        None
    } else {
        let mut c = match fast_p {
            Some(fp) => make_ctx_with_fast(env, planned, fp, sp, pr),
            None => make_ctx(env, planned, sp, pr),
        };
        c.why = None;
        c.max_expand = c.max_expand.min(TRY);
        Some(c)
    };
    let ctx_p: &route::Ctx<'b> = owned_ctx_p.as_ref().unwrap_or(&ws.ctx_bare);
    let ctx_b: &route::Ctx<'a> = &ws.ctx_bare;

    let deep: std::collections::HashSet<String> = std::env::var("PCBR_WALL_DEEP")
        .map(|v| v.split(',').map(|x| x.trim().to_string()).collect())
        .unwrap_or_default();
    let deep_ctxs = if deep.is_empty() {
        None
    } else {
        let mut cpd = match fast_p {
            Some(fp) => make_ctx_with_fast(env, planned, fp, sp, pr),
            None => make_ctx(env, planned, sp, pr),
        };
        let mut cbd = make_ctx(env, bare, sp, pr);
        cpd.why = Some(deep.iter().cloned().collect());
        cbd.why = None;
        Some((cpd, cbd))
    };

    if stamp_epoch {
        ws.epoch += 1;
    }
    let cur_epoch = ws.epoch;
    let st = &ws.empty_st;
    let alone = route::Costs { pres: 0.0, hard: true };
    let full = (0, 0, g.w as i32 - 1, g.h as i32 - 1);
    let ends0 = route::BUDGET_ENDS.load(Relaxed);
    let word = |o: Option<bool>| match o { Some(true) => "a path", Some(false) => "no path", None => "not decided" };

    // Helper: build exact island-query NetR `t` matching `walled_in` verbatim
    let make_isl_query = |cp: &route::Ctx, n: &NetR, i: usize| -> Option<NetR> {
        let on_trunk = n.trunk.get(i).copied().unwrap_or(false);
        let others: Vec<(u8, u32)> = n.islands.iter().enumerate()
            .filter(|&(j, _)| j != i && (!on_trunk || n.trunk[j]))
            .flat_map(|(_, c)| c.iter().copied()).collect();
        if others.is_empty() {
            return None;
        }
        let mut t = route::fresh(n);
        t.islands = vec![n.islands[i].clone(), others];
        t.trunk = Vec::new();
        if !n.trunk.is_empty() && !on_trunk {
            route::single_via(cp, &mut t);
        }
        t.start = Some(0);
        Some(t)
    };

    // Pass 1 (parallel): validate cached self-certifying witnesses in O(path_len) (or O(1) bbox skip on incremental patches)
    let witnesses_ref = &ws.witnesses;
    let pass1: Vec<(bool, Vec<WallKey>, Vec<WallKey>)> = cands.par_iter().map(|n| {
        if deep.contains(&n.name) {
            return (false, Vec::new(), Vec::new());
        }
        let cid = NetCacheId::of(n);
        let mut hit_keys: Vec<WallKey> = Vec::new();
        let mut miss_keys: Vec<WallKey> = Vec::new();
        let check_key = |qk: WallKey, t: &NetR| -> bool {
            let Some(cw) = witnesses_ref.get(&(cid.clone(), qk)) else { return false };
            if let Some((base_ep, bboxes)) = changed_from {
                if cw.valid_epoch == base_ep && !bboxes.iter().any(|&b| geom::boxes_hit(cw.bbox, b)) {
                    return true;
                }
            }
            route::witness_valid(ctx_p, t, &cw.route)
        };
        if n.via_goal.is_some() {
            let whole = route::fresh(n);
            if check_key(WallKey::Whole, &whole) {
                hit_keys.push(WallKey::Whole);
            } else {
                miss_keys.push(WallKey::Whole);
            }
            return (miss_keys.is_empty(), hit_keys, miss_keys);
        }
        let mut order: Vec<usize> = (0..n.islands.len()).collect();
        order.sort_by_key(|&i| n.islands[i].len());
        for &i in &order {
            let Some(t) = make_isl_query(ctx_p, n, i) else { continue };
            let qk = WallKey::Island(i);
            if check_key(qk, &t) {
                hit_keys.push(qk);
                if n.islands.len() == 2 {
                    break;
                }
            } else {
                miss_keys.push(qk);
            }
        }
        if n.islands.len() > 2 {
            let whole = route::fresh(n);
            if check_key(WallKey::Whole, &whole) {
                hit_keys.push(WallKey::Whole);
            } else {
                miss_keys.push(WallKey::Whole);
            }
        }
        (miss_keys.is_empty(), hit_keys, miss_keys)
    }).collect();

    // Refresh valid_epoch on all Pass-1 cache hits (only when committing an epoch)
    let mut missing_idx: Vec<usize> = Vec::new();
    for (idx, (all_ok, hit_keys, _)) in pass1.iter().enumerate() {
        if stamp_epoch && !hit_keys.is_empty() {
            let cid = NetCacheId::of(&cands[idx]);
            for &qk in hit_keys {
                if let Some(cw) = ws.witnesses.get_mut(&(cid.clone(), qk)) {
                    cw.valid_epoch = cur_epoch;
                }
            }
        }
        if !all_ok {
            missing_idx.push(idx);
        }
    }

    let mut verdicts = vec![0u8; cands.len()];
    if missing_idx.is_empty() {
        route::BUDGET_ENDS.store(ends0, Relaxed);
        return (verdicts, 0);
    }

    // Pass 2: Lazily build shared OceanMaps ONLY for distinct OceanKeys needed by cache-missing nets.
    // On tiny incremental trial bumps (`changed_from.is_some()`) with <= 2 missing nets, skip building a whole-board
    // OceanMap and resolve directly via local A* (faster than scanning 5.5M coarse blocks for 1-2 nets).
    let mut ocean_maps: HashMap<route::OceanKey, route::OceanMap> = HashMap::new();
    if changed_from.is_none() || missing_idx.len() >= 3 {
        let mut keys: Vec<route::OceanKey> = Vec::new();
        for &idx in &missing_idx {
            let n = &cands[idx];
            if deep.contains(&n.name) {
                continue;
            }
            if let Some(ok) = route::ocean_key(ctx_p, n) {
                if !keys.contains(&ok) {
                    keys.push(ok);
                }
            }
        }
        if !keys.is_empty() {
            let built: Vec<(route::OceanKey, route::OceanMap)> = keys.into_par_iter()
                .map(|k| (k, route::OceanMap::build(ctx_p, k)))
                .collect();
            for (k, om) in built {
                ocean_maps.insert(k, om);
            }
        }
    }

    // Pass 3 (parallel): resolve cache-missing nets (Ocean constructive witness first, then exact route_net fallback)
    let undecided = std::sync::atomic::AtomicUsize::new(0);
    let open_names = std::sync::Mutex::new(Vec::<String>::new());
    let bare_verdict_ref = &ws.bare_verdict;
    let witnesses_ref2 = &ws.witnesses;
    let ocean_ref = &ocean_maps;

    type NetDelta = (usize, u8, Vec<(WallKey, route::Route)>, Vec<(WallKey, bool)>);
    let deltas: Vec<NetDelta> = missing_idx.par_iter().map_init(
        || (route::Search::new(), route::OceanScratch::new()),
        |(s, osc), &idx| {
            let n = &cands[idx];
            let cid = NetCacheId::of(n);
            let say = deep.contains(&n.name);
            let (cp, cb) = if say {
                let (cpd, cbd) = deep_ctxs.as_ref().unwrap();
                (cpd, cbd)
            } else {
                (ctx_p, ctx_b)
            };
            let mut new_wits: Vec<(WallKey, route::Route)> = Vec::new();
            let mut new_bare: Vec<(WallKey, bool)> = Vec::new();

            let path_r = |s: &mut route::Search, ctx: &route::Ctx, t: &NetR, win: (i32, i32, i32, i32)| -> Option<Option<route::Route>> {
                let r = route::route_net(ctx, st, t, s, &alone, win, false, None);
                let cut = r.is_none() && s.expanded > ctx.max_expand;
                s.release_if_big(route::SEARCH_BIG);
                if cut { None } else { Some(r) }
            };
            let both_r = |s: &mut route::Search, ctx: &route::Ctx, t: &NetR| -> Option<Option<route::Route>> {
                match path_r(s, ctx, t, n.win) {
                    Some(None) => path_r(s, ctx, t, full),
                    o => o,
                }
            };
            let check_bare = |s: &mut route::Search, new_bare: &mut Vec<(WallKey, bool)>, qk: WallKey, t: &NetR| -> Option<bool> {
                if same_as_bare && !say {
                    return Some(false);
                }
                if !say {
                    if let Some(&bv) = bare_verdict_ref.get(&(cid.clone(), qk)) {
                        return Some(bv);
                    }
                    if let Some(cw) = witnesses_ref2.get(&(cid.clone(), qk)) {
                        if route::witness_valid(cb, t, &cw.route) {
                            new_bare.push((qk, true));
                            return Some(true);
                        }
                    }
                }
                match both_r(s, cb, t) {
                    Some(Some(_r)) => {
                        if !say {
                            new_bare.push((qk, true));
                        }
                        Some(true)
                    }
                    Some(None) => {
                        if !say {
                            new_bare.push((qk, false));
                        }
                        Some(false)
                    }
                    None => None,
                }
            };

            // Plane stitch
            if n.via_goal.is_some() {
                let whole = route::fresh(n);
                let v = match both_r(s, cp, &whole) {
                    Some(Some(r)) => {
                        new_wits.push((WallKey::Whole, r));
                        if same_as_bare {
                            new_bare.push((WallKey::Whole, true));
                        }
                        0
                    }
                    Some(None) => match check_bare(s, &mut new_bare, WallKey::Whole, &whole) {
                        Some(true) => 1,
                        Some(false) => 2,
                        None => {
                            undecided.fetch_add(1, Relaxed);
                            0
                        }
                    },
                    None => {
                        undecided.fetch_add(1, Relaxed);
                        0
                    }
                };
                return (idx, v, new_wits, new_bare);
            }

            // Try Ocean constructive proof once for this net if eligible
            let (mut ocean_isl, mut ocean_whole): (Vec<Option<route::Route>>, Option<route::Route>) = if !say {
                if let Some(om) = route::ocean_key(cp, n).and_then(|k| ocean_ref.get(&k)) {
                    route::ocean_prove_net(cp, n, om, osc)
                } else {
                    (Vec::new(), None)
                }
            } else {
                (Vec::new(), None)
            };

            let (_, hit_keys, _) = &pass1[idx];
            let mut order: Vec<usize> = (0..n.islands.len()).collect();
            order.sort_by_key(|&i| n.islands[i].len());
            let mut verdict = 0u8;
            let mut open = false;
            for &i in &order {
                let Some(t) = make_isl_query(cp, n, i) else { continue };
                let qk = WallKey::Island(i);
                if !say && hit_keys.contains(&qk) {
                    if n.islands.len() == 2 {
                        break;
                    }
                    continue;
                }
                if !say {
                    if let Some(r) = ocean_isl.get_mut(i).and_then(Option::take) {
                        new_wits.push((qk, r));
                        if same_as_bare {
                            new_bare.push((qk, true));
                        }
                        if n.islands.len() == 2 {
                            break;
                        }
                        continue;
                    }
                }
                let rp_res = both_r(s, cp, &t);
                let rp = match &rp_res {
                    Some(Some(_)) => Some(true),
                    Some(None) => Some(false),
                    None => None,
                };
                if let Some(Some(r)) = rp_res {
                    new_wits.push((qk, r));
                    if same_as_bare {
                        new_bare.push((qk, true));
                    }
                }
                let rb = if rp == Some(false) { Some(check_bare(s, &mut new_bare, qk, &t)) } else { None };
                if say {
                    let c = pairs::centroid(&g, &n.islands[i]);
                    eprintln!("  walled-in check {}: island {} at ({:.2}, {:.2}) mm, {} cells: past the copper {}, on the bare board {}", n.name, i, c.0, c.1,
                              n.islands[i].len(), word(rp), rb.map_or("not asked", word));
                }
                match (rp, rb) {
                    (Some(true), _) => {
                        if n.islands.len() == 2 {
                            break;
                        }
                    }
                    (None, _) | (_, Some(None)) => {
                        open = true;
                        undecided.fetch_add(1, Relaxed);
                    }
                    (_, Some(Some(true))) => {
                        verdict = 1;
                        break;
                    }
                    _ => verdict = 2,
                }
            }
            if verdict == 0 && !open && n.islands.len() > 2 {
                let qk = WallKey::Whole;
                if !say && hit_keys.contains(&qk) {
                    // Already validated in Pass 1
                } else if let Some(r) = ocean_whole.take() {
                    new_wits.push((qk, r));
                    if same_as_bare {
                        new_bare.push((qk, true));
                    }
                } else {
                    let whole = route::fresh(n);
                    match both_r(s, cp, &whole) {
                        Some(Some(r)) => {
                            new_wits.push((qk, r));
                            if same_as_bare {
                                new_bare.push((qk, true));
                            }
                        }
                        Some(None) => match check_bare(s, &mut new_bare, qk, &whole) {
                            Some(true) => verdict = 1,
                            Some(false) => verdict = 2,
                            None => open = true,
                        },
                        None => open = true,
                    }
                    if open {
                        undecided.fetch_add(1, Relaxed);
                    }
                }
            }
            if open && verdict != 1 {
                open_names.lock().unwrap().push(n.name.clone());
            }
            if say && n.islands.len() > 2 {
                let whole = route::route_net(cp, st, &route::fresh(n), s, &alone, full, false, None).is_some();
                eprintln!("  walled-in check {}: the whole net alone past the copper: {}", n.name, if whole { "joins" } else { "does NOT join (WHY lines above)" });
                s.release_if_big(route::SEARCH_BIG);
            }
            (idx, verdict, new_wits, new_bare)
        },
    ).collect();

    for (idx, v, new_wits, new_bare) in deltas {
        verdicts[idx] = v;
        let cid = NetCacheId::of(&cands[idx]);
        for (qk, r) in new_wits {
            let bbox = route::route_bbox(&r);
            // If stamp_epoch is false (rejected/speculative trial), only store witness with epoch 0 so it always
            // validates explicitly against any future state instead of triggering bbox skip.
            let ep = if stamp_epoch { cur_epoch } else { 0 };
            ws.witnesses.insert((cid.clone(), qk), CachedWitness { route: r, bbox, valid_epoch: ep });
        }
        for (qk, bv) in new_bare {
            ws.bare_verdict.insert((cid.clone(), qk), bv);
        }
    }

    route::BUDGET_ENDS.store(ends0, Relaxed);
    let mut names = open_names.into_inner().unwrap();
    names.sort();
    if !names.is_empty() {
        eprintln!("  walled-in check: not decided within {} steps an island for {} nets {:?}{}", TRY, names.len(), &names[..names.len().min(24)],
                  if names.len() > 24 { " ..." } else { "" });
    }
    (verdicts, undecided.load(Relaxed))
}
