//! Parallel round schedulers (`queue` and `batches`), footprint packing, and piece re-route (`Patch`).

use super::negotiate::commit;
use super::ocean::route_bbox;
use super::search::{checkout_search, route_ladder_lv, route_ladder_own, route_net1, widen_copy, Costs, Search};
use super::stamp::{touches, PatchStampDelta, State};
use super::{path_vias, Ctx, NetR, Node, Route};
use rayon::prelude::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Exact un-inflated search gcells of a guided net: `n.guide` dilated by `n.grow`, clipped strictly to `n.win`
/// (matching `widen()`'s `gwin` clip), plus the gcells of `n.route` (ripped up on batch start).
pub(super) fn footprint_gcells(ctx: &Ctx, n: &NetR) -> Vec<u64> {
    let gh = (ctx.g.h as i32 + ctx.gs - 1) / ctx.gs;
    let gw = ctx.gw as i32;
    let words = ((gw * gh) as usize).div_ceil(64);
    let mut out = vec![0u64; words];
    let wx0 = (n.win.0 / ctx.gs).max(0);
    let wy0 = (n.win.1 / ctx.gs).max(0);
    let wx1 = (n.win.2 / ctx.gs).min(gw - 1);
    let wy1 = (n.win.3 / ctx.gs).min(gh - 1);
    if !n.guide.is_empty() && !n.skip_guide {
        let k = n.grow;
        for (wi, &word0) in n.guide.iter().enumerate() {
            let mut word = word0;
            while word != 0 {
                let tz = word.trailing_zeros() as usize;
                word &= word - 1;
                let gi = (wi << 6) + tz;
                if gi >= (gw * gh) as usize {
                    break;
                }
                let (gx, gy) = ((gi as i32) % gw, (gi as i32) / gw);
                let x0 = (gx - k).max(wx0);
                let x1 = (gx + k).min(wx1);
                let y0 = (gy - k).max(wy0);
                let y1 = (gy + k).min(wy1);
                for yy in y0..=y1 {
                    let row = yy * gw;
                    for xx in x0..=x1 {
                        let idx = (row + xx) as usize;
                        out[idx >> 6] |= 1u64 << (idx & 63);
                    }
                }
            }
        }
    } else {
        let (x0, y0, x1, y1) = grown_win(ctx, n);
        let gx0 = (x0 / ctx.gs).max(0);
        let gy0 = (y0 / ctx.gs).max(0);
        let gx1 = (x1 / ctx.gs).min(gw - 1);
        let gy1 = (y1 / ctx.gs).min(gh - 1);
        for gy in gy0..=gy1 {
            let row = gy * gw;
            for gx in gx0..=gx1 {
                let idx = (row + gx) as usize;
                out[idx >> 6] |= 1u64 << (idx & 63);
            }
        }
    }
    if let Some(r) = &n.route {
        for nd in r.paths.iter().flatten() {
            let gx = (nd.x / ctx.gs).clamp(0, gw - 1);
            let gy = (nd.y / ctx.gs).clamp(0, gh - 1);
            let idx = (gy * gw + gx) as usize;
            out[idx >> 6] |= 1u64 << (idx & 63);
        }
    }
    out
}

/// Chebyshev dilation of a gcell bitset by `d` gcells using sparse word-span bitmask ORs
/// (writes each horizontal span `x0..=x1` as 1-2 `u64` masks instead of bit-by-bit inner loops).
pub(super) fn dilate_gcells(ctx: &Ctx, bits: &[u64], d: i32) -> Vec<u64> {
    if d <= 0 {
        return bits.to_vec();
    }
    let gh = (ctx.g.h as i32 + ctx.gs - 1) / ctx.gs;
    let gw = ctx.gw as i32;
    let total = (gw * gh) as usize;
    let mut out = vec![0u64; bits.len()];
    for (wi, &word0) in bits.iter().enumerate() {
        let mut word = word0;
        while word != 0 {
            let tz = word.trailing_zeros() as usize;
            word &= word - 1;
            let gi = (wi << 6) + tz;
            if gi >= total {
                break;
            }
            let (gx, gy) = ((gi as i32) % gw, (gi as i32) / gw);
            let x0 = (gx - d).max(0) as usize;
            let x1 = (gx + d).min(gw - 1) as usize;
            let y0 = (gy - d).max(0) as usize;
            let y1 = (gy + d).min(gh - 1) as usize;
            let span = x1 - x0 + 1;
            let gw_u = gw as usize;
            for yy in y0..=y1 {
                let mut bit = yy * gw_u + x0;
                let mut rem = span;
                while rem > 0 {
                    let w = bit >> 6;
                    let off = bit & 63;
                    let take = rem.min(64 - off);
                    let mask = if take == 64 { u64::MAX } else { ((1u64 << take) - 1) << off };
                    out[w] |= mask;
                    bit += take;
                    rem -= take;
                }
            }
        }
    }
    out
}

/// Fine-cell inclusive bounding box of all set gcells in `bits`.
pub(super) fn gcells_bbox_fine(ctx: &Ctx, bits: &[u64]) -> (i32, i32, i32, i32) {
    let gh = (ctx.g.h as i32 + ctx.gs - 1) / ctx.gs;
    let gw = ctx.gw as i32;
    let total = (gw * gh) as usize;
    let (mut gx0, mut gy0, mut gx1, mut gy1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (wi, &word0) in bits.iter().enumerate() {
        let mut word = word0;
        while word != 0 {
            let tz = word.trailing_zeros() as usize;
            word &= word - 1;
            let gi = (wi << 6) + tz;
            if gi >= total {
                break;
            }
            let (gx, gy) = ((gi as i32) % gw, (gi as i32) / gw);
            gx0 = gx0.min(gx);
            gy0 = gy0.min(gy);
            gx1 = gx1.max(gx);
            gy1 = gy1.max(gy);
        }
    }
    if gx0 > gx1 {
        return (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    }
    (
        gx0 * ctx.gs,
        gy0 * ctx.gs,
        ((gx1 + 1) * ctx.gs - 1).min(ctx.g.w as i32 - 1),
        ((gy1 + 1) * ctx.gs - 1).min(ctx.g.h as i32 - 1),
    )
}

/// an unguided net's search window, grown by its `grow` (gcells) once it keeps conflicting
pub(super) fn grown_win(ctx: &Ctx, n: &NetR) -> (i32, i32, i32, i32) {
    let k = n.grow * ctx.gs;
    let (x0, y0, x1, y1) = n.win;
    ((x0 - k).max(0), (y0 - k).max(0), (x1 + k).min(ctx.g.w as i32 - 1), (y1 + k).min(ctx.g.h as i32 - 1))
}


/// a scheduler's searches so far: begun, and ended (counted right before the result is sent)
#[derive(Default)]
pub(super) struct Tally {
    pub(super) started: AtomicUsize,
    pub(super) sent: AtomicUsize,
}

/// how long a scheduler waits for a result before it looks at its searches' state
pub(super) const SCHED_WAIT: Duration = Duration::from_secs(1);

/// The next result for a scheduler (`dag_stage`, `queue_round`): a wait that a lost wake-up cannot make eternal.
/// The scheduler waits on a channel while its searches wait in the pool for a thread; a release build of a tiny case
/// hung so once (2026-12-10, sample: the scheduler in recv(), the pool's other thread asleep, no search running, no
/// CPU) and nothing in the code leaves a search unsent - so either the pool slept on a search that was never begun
/// or a sent result did not wake the waiting thread. Neither showed again in tens of thousands of runs; this wait
/// takes away both and says which it was: every `every` it looks - searches launched (`launched`) but not begun
/// while none runs: the pool is woken (`wake`) and the log says so; a result that lay in the channel across such a
/// look is taken and the log says so.
pub(super) fn next_result<R>(rx: &std::sync::mpsc::Receiver<(usize, R, Instant)>, launched: usize, tally: &Tally, every: Duration,
                  wake: &dyn Fn()) -> (usize, R) {
    let mut looked: Option<Instant> = None;
    let in_rayon = rayon::current_thread_index().is_some();
    let mut last_wake = Instant::now();
    loop {
        let wait = if in_rayon { every.min(Duration::from_millis(5)) } else { every };
        match rx.recv_timeout(wait) {
            Ok((k, r, at)) => {
                if let Some(t) = looked {
                    let lay = t.saturating_duration_since(at);
                    if lay > every / 20 {
                        eprintln!("SCHED_WAKE_LOST result: a search's result lay unheard in the scheduler's channel for {:.2} s or more (the waiting thread was not woken) - taken now",
                                  lay.as_secs_f64());
                    }
                }
                return (k, r);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if in_rayon && tally.started.load(Ordering::SeqCst) < launched {
                    while matches!(rayon::yield_now(), Some(rayon::Yield::Executed)) {
                        if let Ok((k, r, _)) = rx.try_recv() {
                            return (k, r);
                        }
                    }
                }
                if !in_rayon || last_wake.elapsed() >= every {
                    last_wake = Instant::now();
                    looked = Some(last_wake);
                    let (s, e) = (tally.started.load(Ordering::SeqCst), tally.sent.load(Ordering::SeqCst));
                    if s == e && s < launched {
                        eprintln!("SCHED_WAKE_LOST pool: {} of {} launched searches not begun after {:.1} s with no search running (the pool sleeps on its work) - woken now",
                                  launched - s, launched, every.as_secs_f64());
                        wake();
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("a scheduler's searches are gone without their results"),
        }
    }
}

/// A spawned search's result, or the panic it died of - for the scheduler that waits for it. rayon keeps a job's panic
/// until its scope ends, and the schedulers' scopes end only when every result is in: where a panic unwinds (debug
/// builds - the release profile aborts on one) a search that died would send nothing and the scheduler would wait for
/// it for ever, no CPU, no word in the log. So the panic travels as the result and heard() raises it again.
pub(super) fn told<T>(f: impl FnOnce() -> T) -> std::thread::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
}

/// the scheduler's side of `told`: the result - or the run ends here with the search's own panic, its net named
pub(super) fn heard<T>(r: std::thread::Result<T>, net: &str) -> T {
    r.unwrap_or_else(|e| {
        eprintln!("pcbr: the search of {net} died - the run ends with its panic");
        std::panic::resume_unwind(e)
    })
}

/// test switch (tests/tiny.rs): a scheduler's search of the net named in PCBR_TEST_SEARCH_PANIC dies
pub(super) fn dies(name: &str) {
    static D: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    if D.get_or_init(|| std::env::var("PCBR_TEST_SEARCH_PANIC").ok()).as_deref() == Some(name) {
        panic!("PCBR_TEST_SEARCH_PANIC: the search of {name} dies");
    }
}

/// Per-net footprint used for parallel batch / queue non-overlap checks.
/// - `Patch`: patched nets use their exact tight patch boxes (`&pp.wins`) with per-net fine-cell reach.
/// - `Boxes`: unguided nets / plane stitches use exact fine-cell window boxes (no coarse gcell quantization or double padding).
/// - `Gcells`: guided nets use exact un-inflated gcells (clipped to `n.win`) + pre-dilated `dil1` for exact 1-sided reach checks.
pub(super) enum BatchFoot<'a> {
    Patch { wins: &'a [(i32, i32, i32, i32)], write_r: i32, read_r: i32 },
    Boxes { wins: Vec<(i32, i32, i32, i32)>, write_r: i32, read_r: i32 },
    Gcells { bits: Vec<u64>, dil1: Vec<u64>, bbox: (i32, i32, i32, i32), write_r: i32, read_r: i32 },
}

pub(super) fn make_full_foot(ctx: &Ctx, n: &NetR, write_r: i32, read_r: i32) -> BatchFoot<'static> {
    if !n.guide.is_empty() && !n.skip_guide {
        let bits = footprint_gcells(ctx, n);
        let dil1 = dilate_gcells(ctx, &bits, 1);
        let bbox = gcells_bbox_fine(ctx, &bits);
        BatchFoot::Gcells { bits, dil1, bbox, write_r, read_r }
    } else {
        let w = grown_win(ctx, n);
        let mut wins = vec![w];
        if let Some(r) = &n.route {
            let rb = route_bbox(r);
            if rb.0 <= rb.2 && (rb.0 < w.0 || rb.1 < w.1 || rb.2 > w.2 || rb.3 > w.3) {
                wins.push(rb);
            }
        }
        BatchFoot::Boxes { wins, write_r, read_r }
    }
}

/// 4 cells for 4x4 `occ_c` coarse-block alignment + 2 cells rounding slack
pub(super) const BATCH_SLACK: i32 = 6;

pub(super) fn net_reach(ctx: &Ctx, n: &NetR) -> (i32, i32) {
    let res = ctx.g.res;
    let mut cu = (n.w.max(n.wn) / 2.0).max(n.vhw) + n.vpair * res;
    let mut r = ctx.classes[n.k_full].r.max(ctx.classes[n.k_neck].r).max(ctx.classes[n.vk].r);
    if n.vpair == 0.0 && ctx.vt.len() > 1 {
        for vt in &ctx.vt {
            cu = cu.max(vt.hw);
            r = r.max(ctx.classes[vt.k].r);
        }
    }
    let write_r = (cu / res).ceil() as i32;
    let read_r = (r / res).ceil() as i32 + n.vpair.ceil() as i32;
    (write_r, read_r)
}

#[inline]
pub(super) fn boxes_hit_gap(wa: &[(i32, i32, i32, i32)], wb: &[(i32, i32, i32, i32)], gap: i32) -> bool {
    for a in wa {
        for b in wb {
            if a.0 - gap <= b.2 && b.0 - gap <= a.2 && a.1 - gap <= b.3 && b.1 - gap <= a.3 {
                return true;
            }
        }
    }
    false
}

#[inline]
fn boxes_hit_gcells(ctx: &Ctx, wins: &[(i32, i32, i32, i32)], gap: i32, bits: &[u64]) -> bool {
    let gh = ctx.g.h.div_ceil(ctx.gs as usize) as i32;
    let gw = ctx.gw as i32;
    for w in wins {
        let gx0 = ((w.0 - gap) / ctx.gs).max(0);
        let gx1 = ((w.2 + gap) / ctx.gs).min(gw - 1);
        let gy0 = ((w.1 - gap) / ctx.gs).max(0);
        let gy1 = ((w.3 + gap) / ctx.gs).min(gh - 1);
        for gy in gy0..=gy1 {
            let row = gy * gw;
            for gx in gx0..=gx1 {
                let i = (row + gx) as usize;
                if (bits[i >> 6] >> (i & 63)) & 1 != 0 {
                    return true;
                }
            }
        }
    }
    false
}

/// True iff any set gcell in `a` is within Chebyshev distance `<= d_g` of any set gcell in `b`.
fn gcells_hit_dist(ctx: &Ctx, a: &[u64], b: &[u64], d_g: i32) -> bool {
    let gh = (ctx.g.h as i32 + ctx.gs - 1) / ctx.gs;
    let gw = ctx.gw as i32;
    let total = (gw * gh) as usize;
    for (wi, &word0) in a.iter().enumerate() {
        let mut word = word0;
        while word != 0 {
            let tz = word.trailing_zeros() as usize;
            word &= word - 1;
            let gi = (wi << 6) + tz;
            if gi >= total {
                break;
            }
            let (gx, gy) = ((gi as i32) % gw, (gi as i32) / gw);
            let x0 = (gx - d_g).max(0);
            let x1 = (gx + d_g).min(gw - 1);
            let y0 = (gy - d_g).max(0);
            let y1 = (gy + d_g).min(gh - 1);
            for yy in y0..=y1 {
                let row = yy * gw;
                for xx in x0..=x1 {
                    let j = (row + xx) as usize;
                    if (b[j >> 6] >> (j & 63)) & 1 != 0 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

impl<'a> BatchFoot<'a> {
    #[inline]
    fn as_boxes(&self) -> Option<(&[(i32, i32, i32, i32)], i32, i32)> {
        match self {
            BatchFoot::Patch { wins, write_r, read_r } => Some((wins, *write_r, *read_r)),
            BatchFoot::Boxes { wins, write_r, read_r } => Some((wins.as_slice(), *write_r, *read_r)),
            BatchFoot::Gcells { .. } => None,
        }
    }

    fn conflicts(&self, other: &BatchFoot<'_>, ctx: &Ctx) -> bool {
        if let (Some((wa, wa_w, wa_r)), Some((wb, wb_w, wb_r))) = (self.as_boxes(), other.as_boxes()) {
            let gap = (wa_w + wb_r).max(wb_w + wa_r) + BATCH_SLACK;
            return boxes_hit_gap(wa, wb, gap);
        }
        match (self, other) {
            (BatchFoot::Gcells { bits: a, dil1: ad1, bbox: ba, write_r: wa, read_r: ra },
             BatchFoot::Gcells { bits: b, bbox: bb, write_r: wb, read_r: rb, .. }) => {
                if ba.0 > ba.2 || bb.0 > bb.2 {
                    return false;
                }
                let gap = (*wa + *rb).max(*wb + *ra) + BATCH_SLACK;
                if ba.0 - gap > bb.2 || bb.0 - gap > ba.2 || ba.1 - gap > bb.3 || bb.1 - gap > ba.3 {
                    return false;
                }
                let d_g = (gap + ctx.gs - 1) / ctx.gs;
                if d_g <= 1 {
                    ad1.iter().zip(b).any(|(x, y)| x & y != 0)
                } else {
                    gcells_hit_dist(ctx, a, b, d_g)
                }
            }
            (BatchFoot::Gcells { bits, bbox, write_r: gw, read_r: gr, .. }, o)
            | (o, BatchFoot::Gcells { bits, bbox, write_r: gw, read_r: gr, .. }) => {
                if bbox.0 > bbox.2 {
                    return false;
                }
                let (wins, pw, pr) = o.as_boxes().unwrap();
                let gap = (pw + *gr).max(*gw + pr) + BATCH_SLACK;
                if !boxes_hit_gap(wins, &[*bbox], gap) {
                    return false;
                }
                boxes_hit_gcells(ctx, wins, gap, bits)
            }
            _ => unreachable!(),
        }
    }
}

/// Pack `todo` nets into deterministic non-overlapping parallel batches (at most `batch` nets per batch).
/// Uses fast union-bitset checks for standard-reach guided nets (`gap <= ctx.gs`) and exact per-member
/// checks for wide-reach nets and fine-cell `Patch`/`Boxes` nets (zero max-reach contamination).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn pack_batches(ctx: &Ctx, todo: &[usize], feet: &[BatchFoot<'_>], batch: usize) -> Vec<Vec<usize>> {
    struct Slot {
        members: Vec<usize>,
        box_k: Vec<usize>,
        wide_k: Vec<usize>,
        std_k: Vec<usize>,
        std_bits: Option<(Vec<u64>, Vec<u64>, i32, i32)>, // (union bits, union dil1, max_w, max_r)
    }
    let mut slots: Vec<Slot> = Vec::new();
    for (k, &i) in todo.iter().enumerate() {
        let fp = &feet[k];
        let pos = slots.iter().position(|sl| {
            if sl.members.len() >= batch {
                return false;
            }
            if sl.box_k.iter().any(|&m| feet[m].conflicts(fp, ctx))
                || sl.wide_k.iter().any(|&m| feet[m].conflicts(fp, ctx))
            {
                return false;
            }
            match fp {
                BatchFoot::Gcells { bits, write_r, read_r, .. } => {
                    if let Some((_ubits, udil1, sw, sr)) = &sl.std_bits {
                        let gap = (*write_r + *sr).max(*sw + *read_r) + BATCH_SLACK;
                        if gap <= ctx.gs {
                            if bits.iter().zip(udil1).any(|(a, b)| a & b != 0) {
                                return false;
                            }
                        } else if sl.std_k.iter().any(|&m| feet[m].conflicts(fp, ctx)) {
                            return false;
                        }
                    }
                    true
                }
                _ => {
                    let (wins, pw, pr) = fp.as_boxes().unwrap();
                    if let Some((ubits, _, sw, sr)) = &sl.std_bits {
                        let gap = (pw + *sr).max(*sw + pr) + BATCH_SLACK;
                        // Fast reject: if even inflated by slot max reach it misses ubits, guaranteed disjoint!
                        if boxes_hit_gcells(ctx, wins, gap, ubits)
                            && sl.std_k.iter().any(|&m| feet[m].conflicts(fp, ctx))
                        {
                            return false;
                        }
                    }
                    true
                }
            }
        });
        let is_std_gcell = matches!(fp, BatchFoot::Gcells { write_r, read_r, .. } if write_r + read_r + BATCH_SLACK <= ctx.gs);
        match pos {
            Some(b) => {
                let sl = &mut slots[b];
                sl.members.push(i);
                match fp {
                    BatchFoot::Gcells { bits, dil1, write_r, read_r, .. } if is_std_gcell => {
                        sl.std_k.push(k);
                        match &mut sl.std_bits {
                            Some((ub, ud, sw, sr)) => {
                                for (c, a) in ub.iter_mut().zip(bits) { *c |= a; }
                                for (c, a) in ud.iter_mut().zip(dil1) { *c |= a; }
                                *sw = (*sw).max(*write_r);
                                *sr = (*sr).max(*read_r);
                            }
                            None => sl.std_bits = Some((bits.clone(), dil1.clone(), *write_r, *read_r)),
                        }
                    }
                    BatchFoot::Gcells { .. } => sl.wide_k.push(k),
                    _ => sl.box_k.push(k),
                }
            }
            None => {
                let mut sl = Slot { members: vec![i], box_k: Vec::new(), wide_k: Vec::new(), std_k: Vec::new(), std_bits: None };
                match fp {
                    BatchFoot::Gcells { bits, dil1, write_r, read_r, .. } if is_std_gcell => {
                        sl.std_k.push(k);
                        sl.std_bits = Some((bits.clone(), dil1.clone(), *write_r, *read_r));
                    }
                    BatchFoot::Gcells { .. } => sl.wide_k.push(k),
                    _ => sl.box_k.push(k),
                }
                slots.push(sl);
            }
        }
    }
    slots.into_iter().map(|s| s.members).collect()
}

/// One round's searches as a barrier-free dependency DAG wave (`schedule: queue` or deterministic `schedule: batches`):
/// a net starts as soon as every earlier net of `todo` whose footprint meets its own is committed, prioritized by
/// weighted critical-path DAG height so long conflict chains never wait behind leaf nets.
///
/// When `deterministic` is `true` (`schedule: batches`):
/// - Phase A (barrier-free DAG wave): every net searches strictly inside its exact footprint (`route_patch` for patched
///   nets, level `0..1` for guided nets, level `2..3` for unguided nets). Because no concurrent net writes inside
///   `foot[k]`, every Phase A search reads 100% identical `State` regardless of thread count or timing.
/// - Phase B (rare deferred fallbacks that failed in-footprint): runs the remaining ladder (`1..4` guided, `3..4`
///   unguided) using deterministic parallel search + ascending-`k` non-touching commit, repeating until all deferred
///   nets are committed. 100% bit-exact deterministic across all runs and thread counts.
///
/// Returns per entry the route found (None: none) and the most searches that ran at once.
#[allow(clippy::too_many_arguments)]
pub(super) fn queue_round(ctx: &Ctx, st: &State, nets: &[NetR], todo: &[usize], foot: &[BatchFoot<'_>], plan_of: &[Option<Patch>],
               cost: &Costs, pool: &[std::sync::Mutex<Search>], exp: &AtomicU64, kexp: &[(AtomicU64, AtomicU64); 5],
               deterministic: bool, max_inflight: usize)
               -> (Vec<Option<(Route, usize)>>, usize) {
    let t = todo.len();
    let mut out: Vec<Option<(Route, usize)>> = vec![None; t];
    if t == 0 {
        return (out, 0);
    }
    let mut deferred: Vec<usize> = Vec::new();
    let net_kind = |n: &NetR| -> usize {
        if n.via_goal.is_some() { 1 } else if n.vpair > 0.0 || !n.attract.is_empty() { 2 } else if !n.trunk.is_empty() { 3 } else { 4 }
    };
    let in_foot_lv = |n: &NetR| -> std::ops::Range<usize> {
        if !n.guide.is_empty() && !n.skip_guide { 0..1 } else { 2..3 }
    };
    let fallback_lv = |n: &NetR| -> std::ops::Range<usize> {
        if !n.guide.is_empty() && !n.skip_guide { 1..4 } else { 3..4 }
    };

    let most: usize;
    if rayon::current_num_threads() <= 1 || t == 1 {
        let mut s = checkout_search(pool);
        for k in 0..t {
            let i = todo[k];
            let n = &nets[i];
            let mut delta: Option<PatchStampDelta> = None;
            if let Some(r) = &n.route {
                if let Some(pp) = &plan_of[i] {
                    delta = Some(ctx.stamp_patch_diff(st, n, r, &pp.keep, &pp.wins, true));
                } else {
                    ctx.stamp(st, n, r, false);
                }
            }
            let local = AtomicU64::new(0);
            let (kind, r) = if let Some(pp) = &plan_of[i] {
                (0, route_patch(ctx, st, n, pp, &mut s, cost, &local).map(|r| (r, 0)))
            } else {
                let lv = if deterministic { in_foot_lv(n) } else { 0..4 };
                (net_kind(n), route_ladder_lv(ctx, st, n, &mut s, cost, &local, None, lv))
            };
            let e = local.load(Ordering::Relaxed);
            exp.fetch_add(e, Ordering::Relaxed);
            kexp[kind].0.fetch_add(e, Ordering::Relaxed);
            kexp[kind].1.fetch_add(1, Ordering::Relaxed);
            if let Some(pp) = &plan_of[i] {
                if n.route.is_some() {
                    match &r {
                        Some((route, _)) => {
                            let _ = ctx.stamp_patch_diff(st, n, &pp.keep, route, &pp.wins, false);
                        }
                        None => {
                            if let Some(d) = delta {
                                ctx.apply_patch_delta_rev(st, &d);
                            }
                        }
                    }
                } else if let Some((route, _)) = &r {
                    ctx.stamp(st, n, route, true);
                }
                out[k] = r;
            } else if let Some((route, _)) = &r {
                ctx.stamp(st, n, route, true);
                out[k] = r;
            } else if deterministic {
                deferred.push(k);
            }
        }
        most = 1;
    } else {
        let preds: Vec<Vec<usize>> = (0..t).into_par_iter()
            .map(|k| (0..k).filter(|&k2| foot[k].conflicts(&foot[k2], ctx)).collect()).collect();
        let mut indeg: Vec<usize> = preds.iter().map(|p| p.len()).collect();
        let mut succ: Vec<Vec<usize>> = vec![Vec::new(); t];
        for (k, ps) in preds.iter().enumerate() {
            for &k2 in ps {
                succ[k2].push(k);
            }
        }
        // Weighted critical-path height (reverse topological order since all edges satisfy k2 < k)
        let mut height: Vec<usize> = vec![0; t];
        for k in (0..t).rev() {
            let i = todo[k];
            let n = &nets[i];
            let w = if plan_of[i].is_some() {
                1
            } else if n.guide.is_empty() || n.skip_guide || n.vpair > 0.0 || !n.attract.is_empty() || n.via_goal.is_some() {
                16
            } else {
                4
            };
            let best_s = succ[k].iter().map(|&s| height[s]).max().unwrap_or(0);
            height[k] = w + best_s;
        }
        let in_rayon = rayon::current_thread_index().is_some();
        let cap = if in_rayon {
            max_inflight.min(rayon::current_num_threads()).max(1)
        } else {
            max_inflight.max(1)
        };
        let (tx, rx) = std::sync::mpsc::channel::<(usize, std::thread::Result<Option<(Route, usize)>>, Instant)>();
        let tally = &Tally::default();
        let rx = std::sync::Mutex::new(rx); // (the scope's closure is shared with the pool: a receiver only behind a lock)
        let mut patch_deltas: Vec<Option<PatchStampDelta>> = (0..t).map(|_| None).collect();
        let mut peak = 0usize;
        rayon::scope(|sc| {
            let launch = |k: usize, patch_deltas: &mut [Option<PatchStampDelta>]| {
                let i = todo[k];
                let n = &nets[i];
                if let Some(r) = &n.route {
                    if let Some(pp) = &plan_of[i] {
                        patch_deltas[k] = Some(ctx.stamp_patch_diff(st, n, r, &pp.keep, &pp.wins, true));
                    } else {
                        ctx.stamp(st, n, r, false);
                    }
                }
                let tx = tx.clone();
                sc.spawn(move |_| {
                    tally.started.fetch_add(1, Ordering::SeqCst);
                    let r = told(|| {
                        dies(&n.name);
                        let mut s = checkout_search(pool);
                        let local = AtomicU64::new(0);
                        let (kind, r) = if let Some(pp) = &plan_of[i] {
                            (0, route_patch(ctx, st, n, pp, &mut s, cost, &local).map(|r| (r, 0)))
                        } else {
                            let lv = if deterministic { in_foot_lv(n) } else { 0..4 };
                            (net_kind(n), route_ladder_lv(ctx, st, n, &mut s, cost, &local, None, lv))
                        };
                        drop(s);
                        let e = local.load(Ordering::Relaxed);
                        exp.fetch_add(e, Ordering::Relaxed);
                        kexp[kind].0.fetch_add(e, Ordering::Relaxed);
                        kexp[kind].1.fetch_add(1, Ordering::Relaxed);
                        r
                    });
                    tally.sent.fetch_add(1, Ordering::SeqCst);
                    let _ = tx.send((k, r, Instant::now()));
                });
            };
            let mut ready: std::collections::BinaryHeap<(usize, std::cmp::Reverse<usize>)> = std::collections::BinaryHeap::new();
            for k in 0..t {
                if indeg[k] == 0 {
                    ready.push((height[k], std::cmp::Reverse(k)));
                }
            }
            let mut running = 0usize;
            while running < cap {
                let Some((_, std::cmp::Reverse(k))) = ready.pop() else { break };
                launch(k, &mut patch_deltas);
                running += 1;
            }
            peak = running;
            let mut done = 0;
            while done < t {
                let (k, r) = next_result(&rx.lock().unwrap(), done + running, tally, SCHED_WAIT, &|| rayon::spawn(|| {}));
                let r = heard(r, &nets[todo[k]].name);
                running -= 1;
                let i = todo[k];
                let n = &nets[i];
                if let Some(pp) = &plan_of[i] {
                    if n.route.is_some() {
                        let delta = patch_deltas[k].take();
                        match &r {
                            Some((route, _)) => {
                                let _ = ctx.stamp_patch_diff(st, n, &pp.keep, route, &pp.wins, false);
                            }
                            None => {
                                if let Some(d) = delta {
                                    ctx.apply_patch_delta_rev(st, &d);
                                }
                            }
                        }
                    } else if let Some((route, _)) = &r {
                        ctx.stamp(st, n, route, true);
                    }
                    out[k] = r;
                } else if let Some((route, _)) = &r {
                    ctx.stamp(st, n, route, true);
                    out[k] = r;
                } else if deterministic {
                    deferred.push(k);
                }
                done += 1;
                for &k2 in &succ[k] {
                    indeg[k2] -= 1;
                    if indeg[k2] == 0 {
                        ready.push((height[k2], std::cmp::Reverse(k2)));
                    }
                }
                while running < cap {
                    let Some((_, std::cmp::Reverse(k2))) = ready.pop() else { break };
                    launch(k2, &mut patch_deltas);
                    running += 1;
                }
                peak = peak.max(running);
            }
        });
        most = peak;
    }

    // Phase B (deterministic mode only): deferred nets that failed inside their exact footprint run their remaining
    // ladder levels (guide+3 / window / whole board) in deterministic parallel rounds with ascending-k commit.
    if deterministic && !deferred.is_empty() {
        deferred.sort_unstable();
        let mut pending = deferred;
        while !pending.is_empty() {
            let results: Vec<(usize, Option<(Route, usize)>)> = pending
                .par_iter()
                .map(|&k| {
                    let i = todo[k];
                    let n = &nets[i];
                    let mut s = checkout_search(pool);
                    let local = AtomicU64::new(0);
                    let r = route_ladder_lv(ctx, st, n, &mut s, cost, &local, None, fallback_lv(n));
                    drop(s);
                    let e = local.load(Ordering::Relaxed);
                    exp.fetch_add(e, Ordering::Relaxed);
                    kexp[net_kind(n)].0.fetch_add(e, Ordering::Relaxed);
                    (k, r)
                })
                .collect();
            let mut next_pending: Vec<usize> = Vec::new();
            let mut committed: Vec<(usize, Route)> = Vec::new();
            for (k, r) in results {
                let i = todo[k];
                if let Some((rr, _)) = &r {
                    if committed.iter().any(|&(j, ref rj)| touches(ctx, &nets[i], rr, &nets[j], rj)) {
                        next_pending.push(k);
                        continue;
                    }
                    ctx.stamp(st, &nets[i], rr, true);
                    committed.push((i, rr.clone()));
                }
                out[k] = r;
            }
            pending = next_pending;
        }
    }
    (out, most)
}

/// Speculative parallel routing of a chunk of nets. Every pending net is searched in parallel against the same state:
/// with `keep` the other nets keep their last routes stamped (each search does not count its own last route), as a
/// one-after-the-other negotiation round sees them; without it the chunk was ripped up before (legalize, walls). The
/// results are committed in the chunk's order; a net whose new path comes within its keep-out of the new copper of a
/// net committed before it in this round waits for the next round, which searches those again - in parallel -
/// against the updated state. Every round commits at least its first net. With walls this is exactly the
/// one-after-the-other result (a path that touches nothing new stays the cheapest); while negotiating the only
/// difference is room a chunk-mate vacated in the same round, which the next round sees. Deterministic.
/// Returns (rounds, re-searched nets).
#[allow(clippy::too_many_arguments)]
pub(super) fn route_chunk(ctx: &Ctx, st: &mut State, nets: &mut [NetR], chunk: &[usize], cost: &Costs, pool: &[std::sync::Mutex<Search>],
               exp: &AtomicU64, keep: bool, on_commit: &mut dyn FnMut(usize, bool)) -> (usize, usize) {
    let mut pending: Vec<usize> = chunk.to_vec();
    let (mut rounds, mut again) = (0usize, 0usize);
    while !pending.is_empty() {
        rounds += 1;
        let stref: &State = st;
        let netref: &[NetR] = nets;
        let results: Vec<(usize, Option<Route>)> = pending
            .par_iter()
            .map(|&i| {
                let mut s = checkout_search(pool);
                let own = if keep { netref[i].route.as_ref() } else { None };
                (i, route_ladder_own(ctx, stref, &netref[i], &mut s, cost, exp, own))
            })
            .collect();
        let mut next = Vec::new();
        let mut done: Vec<usize> = Vec::new(); // committed this round
        for (i, r) in results {
            if let Some(rr) = &r {
                if done.iter().any(|&j| nets[j].route.as_ref().is_some_and(|rj| touches(ctx, &nets[i], rr, &nets[j], rj))) {
                    next.push(i);
                    continue;
                }
            }
            let ok = r.is_some();
            commit(ctx, st, nets, i, r);
            on_commit(i, ok);
            done.push(i);
        }
        again += next.len();
        pending = next;
    }
    (rounds, again)
}

/// a piece re-route (params `patch_from`): the net's route cut at boxes round its conflict cells (one per cluster of
/// them). The pieces of its paths outside the boxes are kept, each reaching one node into a box (the cut end a new way
/// joins); `comps` are the islands and kept pieces that still hang together (cells: (layer, cell)); joining, box by box,
/// the parts that reach into a box is the whole search. `pre`: the kept pieces' vias (a new via keeps the hole distance)
pub struct Patch {
    pub wins: Vec<(i32, i32, i32, i32)>,
    pub keep: Route,
    pub comps: Vec<Vec<(u8, u32)>>,
    pub pre: Vec<(i32, i32, f64)>,
}

/// why a net in conflict got no patch (counted per round): 0 a net of a kind it does not take, 1 a box wider than
/// patch_max, 2 nothing of the route inside the boxes, 3 a part that reaches no box on the net's layers
pub static PATCH_SKIP: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// boxes round the clusters of a net's conflict cells: cells within 2 x margin join a cluster, a cluster's box is its
/// cells' bounding box grown by `margin`, boxes that touch merge
pub(super) fn patch_boxes(gw: i32, gh: i32, cells: &[(u8, i32, i32)], margin: i32) -> Vec<(i32, i32, i32, i32)> {
    let b = (2 * margin).max(1);
    let mut boxes: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut buckets: std::collections::HashMap<(i32, i32), (i32, i32, i32, i32)> = std::collections::HashMap::new();
    for &(_, x, y) in cells {
        let e = buckets.entry((x / b, y / b)).or_insert((x, y, x, y));
        *e = (e.0.min(x), e.1.min(y), e.2.max(x), e.3.max(y));
    }
    for (_, bb) in buckets {
        boxes.push(((bb.0 - margin).max(0), (bb.1 - margin).max(0), (bb.2 + margin).min(gw - 1), (bb.3 + margin).min(gh - 1)));
    }
    // merge boxes that touch or overlap until none do (a box per cluster)
    loop {
        let mut merged = false;
        'outer: for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                let (p, q) = (boxes[i], boxes[j]);
                if p.0 <= q.2 + 1 && q.0 <= p.2 + 1 && p.1 <= q.3 + 1 && q.1 <= p.3 + 1 {
                    boxes[i] = (p.0.min(q.0), p.1.min(q.1), p.2.max(q.2), p.3.max(q.3));
                    boxes.swap_remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            break;
        }
    }
    boxes.sort_unstable();
    boxes
}

/// the patch of a net in conflict (None: no patch - PATCH_SKIP says why)
pub fn patch_plan(ctx: &Ctx, net: &NetR, margin: i32, max_side: i32) -> Option<Patch> {
    let skip = |k: usize| {
        PATCH_SKIP[k].fetch_add(1, Ordering::Relaxed);
        None
    };
    let r = net.route.as_ref()?;
    if net.vpair > 0.0 || !net.attract.is_empty() || net.via_goal.is_some() || !net.trunk.is_empty() || !net.src_dir.is_empty()
        || ctx.no_patch.contains(&net.name)
        || net.islands.iter().any(|i| i.is_empty()) || !r.wide.is_empty() || !r.single.is_empty() || net.conf_cells.is_empty()
    {
        return skip(0);
    }
    let g = ctx.g;
    let cc: Vec<(u8, i32, i32)> = net.conf_cells.iter().map(|&(l, x, y)| (l as u8, x, y)).collect();
    let wins = patch_boxes(g.w as i32, g.h as i32, &cc, margin);
    if wins.iter().any(|w| w.2 - w.0 > max_side || w.3 - w.1 > max_side) {
        return skip(1);
    }
    let inb = |nd: &Node| wins.iter().any(|w| nd.x >= w.0 && nd.y >= w.1 && nd.x <= w.2 && nd.y <= w.3);
    let mut pieces: Vec<Vec<Node>> = Vec::new();
    let mut removed = 0usize;
    for p in &r.paths {
        let n = p.len();
        let mut covered = vec![false; n];
        let mut i = 0;
        while i < n {
            if inb(&p[i]) {
                i += 1;
                continue;
            }
            let c = i;
            while i < n && !inb(&p[i]) {
                i += 1;
            }
            let (a, b) = (c.saturating_sub(1), i.min(n - 1));
            covered[a..=b].iter_mut().for_each(|v| *v = true);
            pieces.push(p[a..=b].to_vec());
        }
        removed += covered.iter().filter(|&&v| !v).count();
    }
    if removed == 0 {
        return skip(2);
    }
    // what still hangs together: islands and kept pieces sharing a cell (a path starts on a cell of the tree as it
    // stood and ends on a cell of an island - route_net1)
    let ni = net.islands.len();
    let mut uf: Vec<usize> = (0..ni + pieces.len()).collect();
    fn find(uf: &mut [usize], mut a: usize) -> usize {
        while uf[a] != a {
            uf[a] = uf[uf[a]];
            a = uf[a];
        }
        a
    }
    let mut at: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    let key = |l: u8, c: usize| ((l as u64) << 40) | c as u64;
    let join = |uf: &mut Vec<usize>, kk: u64, e: usize, at: &mut std::collections::HashMap<u64, usize>| match at.get(&kk) {
        Some(&o) => {
            let (ra, rb) = (find(uf, o), find(uf, e));
            if ra != rb {
                uf[rb] = ra;
            }
        }
        None => {
            at.insert(kk, e);
        }
    };
    for (k, isl) in net.islands.iter().enumerate() {
        for &(l, c) in isl {
            join(&mut uf, key(l, c as usize), k, &mut at);
        }
    }
    for (q, pc) in pieces.iter().enumerate() {
        for nd in pc {
            join(&mut uf, key(nd.l, nd.y as usize * g.w + nd.x as usize), ni + q, &mut at);
        }
    }
    let mut comp: std::collections::BTreeMap<usize, Vec<(u8, u32)>> = std::collections::BTreeMap::new();
    for k in 0..ni {
        let r0 = find(&mut uf, k);
        comp.entry(r0).or_default().extend(net.islands[k].iter().copied());
    }
    for (q, pc) in pieces.iter().enumerate() {
        let r0 = find(&mut uf, ni + q);
        comp.entry(r0).or_default().extend(pc.iter().map(|nd| (nd.l, (nd.y as usize * g.w + nd.x as usize) as u32)));
    }
    if comp.len() < 2 {
        return skip(2);
    }
    let mut comps: Vec<Vec<(u8, u32)>> = Vec::new();
    for (_, mut cells) in comp {
        cells.sort_unstable();
        cells.dedup();
        // every part must reach a box on a layer of the net's list
        let reach = cells.iter().any(|&(l, c)| {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            (net.lmask >> l) & 1 == 1 && wins.iter().any(|w| x >= w.0 && y >= w.1 && x <= w.2 && y <= w.3)
        });
        if !reach {
            return skip(3);
        }
        comps.push(cells);
    }
    let pre = pieces.iter().flat_map(|p| path_vias(p)).map(|(x, y, _, _)| (x, y, 0.0)).collect();
    let keep = Route { paths: pieces, wide: Vec::new(), rim_starts: r.rim_starts, single: Vec::new() };
    Some(Patch { wins, keep, comps, pre })
}

/// a patch's search, box by box: the parts reaching into a box joined inside it (the kept pieces stamped, not counted
/// against the net); the route when every part ends up joined
pub(super) fn route_patch(ctx: &Ctx, st: &State, net: &NetR, pp: &Patch, s: &mut Search, cost: &Costs, exp: &AtomicU64) -> Option<Route> {
    let g = ctx.g;
    let mut comps = pp.comps.clone();
    let mut out = pp.keep.clone();
    for &w in &pp.wins {
        let inw = |cells: &Vec<(u8, u32)>| cells.iter().any(|&(l, c)| {
            let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
            (net.lmask >> l) & 1 == 1 && x >= w.0 && y >= w.1 && x <= w.2 && y <= w.3
        });
        let reach: Vec<usize> = (0..comps.len()).filter(|&k| inw(&comps[k])).collect();
        if reach.len() < 2 {
            continue;
        }
        let mut pn = widen_copy(net);
        pn.islands = reach.iter().map(|&k| comps[k].clone()).collect();
        pn.start = None;
        let r = route_net1(ctx, st, &pn, s, cost, w, false, Some(&pp.keep), &pp.pre, None);
        let expanded = s.expanded;
        s.release_if_big(8_000_000);
        exp.fetch_add(expanded as u64, Ordering::Relaxed);
        let r = r?;
        // the joined parts become one (with the new ways' cells)
        let mut merged: Vec<(u8, u32)> = Vec::new();
        for &k in reach.iter().rev() {
            merged.extend(comps.swap_remove(k));
        }
        for p in &r.paths {
            merged.extend(p.iter().map(|nd| (nd.l, (nd.y as usize * g.w + nd.x as usize) as u32)));
        }
        comps.push(merged);
        out.rim_starts += r.rim_starts;
        out.paths.extend(r.paths);
    }
    if comps.len() != 1 {
        return None;
    }
    Some(out)
}
