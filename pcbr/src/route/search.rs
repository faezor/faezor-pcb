//! Single-net fine and 4x4 coarse-to-fine A* search, search buffer pool, and window ladder.

use super::fast_grid::{VIA_ANY_OK, VIA_HARD_NO};
use super::sched::grown_win;
use super::stamp::{active_layers, rasterize_prims_box, state_base, state_idx, RoutePrims, StampScratch, State};
use super::why::{WHY_DONE, WHY_OFF};
use super::{path_vias, vpair_cells, Ctx, Geo, NetR, Node, Route, ATTRACT_BAND, ATTRACT_F, BUDGET_ENDS, CORE_BEND, DIRS};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// per-thread search buffers over the net's window
/// a search state's bookkeeping in one 8-byte aligned record (8 states / 64 B cache line, 2 cache lines per 4x4 block)
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct Ss {
    g: f32,
    /// packed metadata:
    /// - bits  0..12: generation `gn` (1..=4095)
    /// - bit      12: CLOSED_BIT (set when expanded at current `g`; cleared by `set`/`set_gen` whenever `g` improves)
    /// - bit      13: TGT_BIT (marks a target cell for the current Prim join; preserved on `set`/`set_gen`)
    /// - bits 14..20: `code` (0..8 fine dir, 8..16 coarse dir, 16..48 via from-layer 0..31, 63 = source)
    /// - bits 20..24: `vd` (0..8 last planar dir, 8 = none)
    /// - bits 24..32: `since` (0..=255 steps since the last via on the best path)
    meta: u32,
}

const GEN_LIMIT: u32 = 1 << 12;
const GEN_MASK: u32 = GEN_LIMIT - 1;
const CLOSED_BIT: u32 = 1 << 12;
const TGT_BIT: u32 = 1 << 13;
const CODE_SHIFT: u32 = 14;
const CODE_MASK: u32 = 0x3F;
const CODE_SRC: u8 = 63;
const VD_SHIFT: u32 = 20;
const VD_MASK: u32 = 0x0F;
const VD_NONE: u8 = 8;
const SINCE_SHIFT: u32 = 24;

impl Ss {
    #[inline]
    fn is_gen(&self, gn: u32) -> bool {
        (self.meta & GEN_MASK) == gn
    }
    #[inline]
    fn is_tgt(&self) -> bool {
        (self.meta & TGT_BIT) != 0
    }
    #[inline]
    fn is_closed(&self) -> bool {
        (self.meta & CLOSED_BIT) != 0
    }
    #[inline]
    fn set_closed(&mut self) {
        self.meta |= CLOSED_BIT;
    }
    #[inline]
    fn set_gen(&mut self, gn: u32) {
        self.meta = (self.meta & TGT_BIT) | gn;
    }
    #[inline]
    fn set(&mut self, g: f32, gn: u32, code: u8, vd: u8, since: u8) {
        self.g = g;
        self.meta = (self.meta & TGT_BIT)
            | gn
            | ((code as u32) << CODE_SHIFT)
            | ((vd as u32) << VD_SHIFT)
            | ((since as u32) << SINCE_SHIFT);
    }
    #[inline]
    fn code(&self) -> u8 {
        ((self.meta >> CODE_SHIFT) & CODE_MASK) as u8
    }
    #[inline]
    fn vd(&self) -> u8 {
        ((self.meta >> VD_SHIFT) & VD_MASK) as u8
    }
    #[inline]
    fn since(&self) -> u8 {
        (self.meta >> SINCE_SHIFT) as u8
    }
}

/// estimated bytes per state in `Search` (8-byte `Ss` + 2 bytes headroom for `DHeap` and `tgt_cells`): used to size
/// `SEARCH_CAP` from params `search_gb`
pub const SEARCH_BYTES: usize = std::mem::size_of::<Ss>() + 2;

/// A search buffer holds 12 bytes a state (+ ~2 bytes headroom for `DHeap` / `tgt_cells`). Buffers of more than
/// SEARCH_BIG states share a budget (SEARCH_CAP states, params `search_gb`): a search that needs one waits while the
/// budget is spent, and gives back what its own buffer held before it waits, so nobody waits holding a share; one big
/// search always runs. Without it the clean-up after a negotiation searched the whole board G (62 M states) on 16
/// threads at once and OOMed (f8s, 2026-12-03).
pub const SEARCH_BIG: usize = 8_000_000;
pub static SEARCH_CAP: AtomicUsize = AtomicUsize::new(571_000_000);
pub(super) static SEARCH_USED: (std::sync::Mutex<usize>, std::sync::Condvar) = (std::sync::Mutex::new(0), std::sync::Condvar::new());

#[cfg_attr(not(test), allow(dead_code))]
fn budget_take(n: usize) {
    let (m, cv) = &SEARCH_USED;
    let cap = SEARCH_CAP.load(Ordering::Relaxed);
    let mut used = m.lock().unwrap();
    while *used > 0 && *used + n > cap {
        used = cv.wait(used).unwrap();
    }
    *used += n;
}

fn budget_give(n: usize) {
    if n > 0 {
        let (m, cv) = &SEARCH_USED;
        *m.lock().unwrap() -= n;
        cv.notify_all();
    }
}

const HARD_FULL_POCKET_CAP: usize = 1_048_576;
const POCKET_CAP: usize = 32_768;
const MICRO_POCKET_CAP: usize = 4_096;

#[inline]
fn merge_bb(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    if a.0 > a.2 {
        b
    } else if b.0 > b.2 {
        a
    } else {
        (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
    }
}

pub struct Search {
    st: Vec<Ss>,
    run: Vec<u8>,               // lazily allocated only for fat pair-middle nets (`!net.src_dir.is_empty()`)
    tile_dir: Vec<u32>,         // sparse 8x8 macro-tile directory: mt -> dense slab slot in `st` (u32::MAX = untouched)
    touched: Vec<u32>,          // macro-tile indices currently mapped in `tile_dir` (O(touched) reset between joins)
    slot_xy: Vec<u32>,          // dense slot -> packed `(ty << 16) | tx` for division-free pop decode
    used_slots: u32,            // slabs currently allocated in `st` for the active Prim join
    tgt_cells: Vec<(u32, u32)>, // (state index k, island id) of cells currently marked with TGT_BIT in st
    blk: Vec<u32>,              // fused per-4x4-block cache: bits 8..32 = blk_gn, bits 0..8 = open_mask (1 load/block)
    blk_gn: u32,
    gn: u32,
    heap: DHeap, // hk(): smallest f first, ties the larger state index (as (Reverse(f), k) before)
    fwd_q: Vec<u32>,            // forward-side BFS queue for two-sided pocket pruning
    rev_q: Vec<u32>,            // reverse-side BFS queue for two-sided pocket pruning
    pub(super) pocket_dead: bool,          // true when exact fine two-sided pocket BFS proved start/target disconnected
    pub(super) touched_bb: (i32, i32, i32, i32), // exact bounding box of cells read by the last search (or closed pocket)
    pub expanded: usize,
    held: usize, // states taken from the budget (buffers above SEARCH_BIG)
}

impl Drop for Search {
    fn drop(&mut self) {
        budget_give(self.held);
    }
}

impl Search {
    pub fn new() -> Search {
        Search {
            st: Vec::new(),
            run: Vec::new(),
            tile_dir: Vec::new(),
            touched: Vec::new(),
            slot_xy: Vec::new(),
            used_slots: 0,
            tgt_cells: Vec::new(),
            blk: Vec::new(),
            blk_gn: 0,
            gn: 0,
            heap: DHeap::default(),
            fwd_q: Vec::new(),
            rev_q: Vec::new(),
            pocket_dead: false,
            touched_bb: (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
            expanded: 0,
            held: 0,
        }
    }
    fn clear_dir(&mut self) {
        for &mt in &self.touched {
            self.tile_dir[mt as usize] = u32::MAX;
        }
        self.touched.clear();
        self.used_slots = 0;
    }
    fn prepare_dir(&mut self, mwb: usize) {
        self.clear_tgt();
        self.clear_dir();
        if self.tile_dir.len() < mwb {
            self.tile_dir.resize(mwb, u32::MAX);
        }
    }
    #[inline]
    fn slot_of(&mut self, mt: usize, tx: usize, ty: usize, nl: usize, fat: bool) -> usize {
        let slot = self.tile_dir[mt];
        if slot != u32::MAX {
            return slot as usize;
        }
        self.alloc_tile(mt, tx, ty, nl, fat)
    }
    #[cold]
    #[inline(never)]
    fn alloc_tile(&mut self, mt: usize, tx: usize, ty: usize, nl: usize, fat: bool) -> usize {
        let slot = self.used_slots;
        self.used_slots = slot + 1;
        self.tile_dir[mt] = slot;
        self.touched.push(mt as u32);
        let s_idx = slot as usize;
        let xy = ((ty as u32) << 16) | (tx as u32);
        if s_idx == self.slot_xy.len() {
            self.slot_xy.push(xy);
        } else {
            self.slot_xy[s_idx] = xy;
        }
        let stride = nl << 6;
        let need = (s_idx + 1) * stride;
        if self.st.len() < need {
            let cur_slots = self.st.len() / stride;
            let new_slots = (s_idx + 1).max(cur_slots.saturating_mul(2)).max(256);
            self.st.resize(new_slots * stride, Ss { g: 0.0, meta: 0 });
        }
        if fat && self.run.len() < self.st.len() {
            self.run.resize(self.st.len(), 0);
        }
        s_idx
    }
    fn next_gen_keep_tgt(&mut self) -> u32 {
        self.gn += 1;
        if self.gn >= GEN_LIMIT {
            self.st.iter_mut().for_each(|s| s.meta &= TGT_BIT);
            self.gn = 1;
        }
        self.gn
    }
    fn ensure_blk(&mut self, twb: usize) -> u32 {
        if self.blk.len() < twb {
            self.blk.resize(twb, 0);
        }
        self.blk_gn = self.blk_gn.wrapping_add(1) & 0x00FF_FFFF;
        if self.blk_gn == 0 {
            self.blk.fill(0);
            self.blk_gn = 1;
        }
        self.blk_gn << 8
    }
    fn clear_tgt(&mut self) {
        for &(k, _) in &self.tgt_cells {
            self.st[k as usize].meta &= !TGT_BIT;
        }
        self.tgt_cells.clear();
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn ensure(&mut self, states: usize) {
        if self.st.len() < states {
            if states > SEARCH_BIG {
                // the old buffer goes first (it is replaced anyway): nobody waits for the budget holding a share
                self.st = Vec::new();
                self.run = Vec::new();
                self.tgt_cells.clear();
                budget_give(std::mem::take(&mut self.held));
                budget_take(states);
                self.held = states;
            }
            self.st = vec![Ss { g: 0.0, meta: 0 }; states];
            self.tgt_cells.clear();
            self.gn = 0;
        }
    }
    /// drop buffers bigger than `cap` states (a search over the whole board took them; kept, 12 threads would hold
    /// 8 bytes x 30 M states each on board-a)
    pub fn release_if_big(&mut self, cap: usize) {
        if self.st.len() > cap {
            *self = Search::new();
        }
    }
    fn ensure_flat(&mut self, states: usize, fat: bool) {
        self.clear_tgt();
        self.clear_dir();
        if self.st.len() < states {
            self.st.resize(states, Ss { g: 0.0, meta: 0 });
        }
        if fat && self.run.len() < states {
            self.run.resize(states, 0);
        }
    }
    fn next_gen_flat(&mut self) -> u32 {
        self.clear_tgt();
        self.gn += 1;
        if self.gn >= GEN_LIMIT {
            self.st.iter_mut().for_each(|s| s.meta = 0);
            self.gn = 1;
        }
        self.gn
    }
    fn next_gen(&mut self) -> u32 {
        self.clear_tgt();
        self.clear_dir();
        self.gn += 1;
        if self.gn >= GEN_LIMIT {
            self.st.iter_mut().for_each(|s| s.meta = 0);
            self.gn = 1;
        }
        self.gn
    }
}

/// the searches' buffers: one per pool thread (+ one for callers outside the pool), shared by every negotiation -
/// candidates routed side by side too: a thread runs one search at a time, so they never wait for each other
pub fn search_pool() -> &'static [std::sync::Mutex<Search>] {
    static P: std::sync::OnceLock<Vec<std::sync::Mutex<Search>>> = std::sync::OnceLock::new();
    P.get_or_init(|| (0..rayon::current_num_threads() + 1).map(|_| std::sync::Mutex::new(Search::new())).collect())
}

/// this thread's search buffer slot
pub fn slot() -> usize {
    rayon::current_thread_index().unwrap_or_else(rayon::current_num_threads)
}

/// Checked-out search buffer: prefers this thread's pool slot via `try_lock()`, falling back to another free pool slot
/// or a fresh owned `Search` when nested Rayon work-stealing re-enters on a thread already holding a slot (e.g.
/// multi-candidate side-by-side routing when a search runs an inner `par_iter()` such as `WHY NEED`).
pub enum SearchLease<'a> {
    Pooled(std::sync::MutexGuard<'a, Search>),
    Owned(Search),
}

impl std::ops::Deref for SearchLease<'_> {
    type Target = Search;
    fn deref(&self) -> &Search {
        match self {
            Self::Pooled(g) => g,
            Self::Owned(s) => s,
        }
    }
}

impl std::ops::DerefMut for SearchLease<'_> {
    fn deref_mut(&mut self) -> &mut Search {
        match self {
            Self::Pooled(g) => g,
            Self::Owned(s) => s,
        }
    }
}

pub fn checkout_search(pool: &[std::sync::Mutex<Search>]) -> SearchLease<'_> {
    let tid = slot();
    if let Ok(g) = pool[tid].try_lock() {
        return SearchLease::Pooled(g);
    }
    for (k, m) in pool.iter().enumerate() {
        if k != tid {
            if let Ok(g) = m.try_lock() {
                return SearchLease::Pooled(g);
            }
        }
    }
    SearchLease::Owned(Search::new())
}

pub struct Costs {
    pub pres: f32,
    pub hard: bool, // other nets' keep-outs are walls
}

const FQ: f32 = 16.0; // f quantisation for the integer heap key

/// a max-heap of u64 with 8 children per node: 7-slot prefix aligns every 8-child group `[c0..c0+8]` to an exact
/// 64-byte cache line (`c0 = (i - 6) << 3`, parent `(c >> 3) + 6`, root at index 7) so sifting never straddles two
/// cache lines. Pops in the same order as any other max-heap (keys are totally ordered).
#[derive(Default)]
pub struct DHeap {
    v: Vec<u64>,
}

impl DHeap {
    const D: usize = 8;
    const OFF: usize = 7;
    #[inline]
    pub fn clear(&mut self) {
        self.v.clear();
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.v.len() <= Self::OFF
    }
    #[inline]
    pub fn entries(&self) -> &[u64] {
        if self.v.len() > Self::OFF { &self.v[Self::OFF..] } else { &[] }
    }
    #[inline]
    pub fn peek_k(&self) -> Option<u32> {
        (self.v.len() > Self::OFF).then(|| self.v[Self::OFF] as u32)
    }
    #[inline]
    pub fn push(&mut self, key: u64) {
        if self.v.is_empty() {
            self.v.resize(Self::OFF, 0);
        }
        let mut i = self.v.len();
        self.v.push(key);
        while i > Self::OFF {
            let p = (i >> 3) + (Self::OFF - 1);
            if self.v[p] >= key {
                break;
            }
            self.v[i] = self.v[p];
            i = p;
        }
        self.v[i] = key;
    }
    #[inline]
    pub fn pop(&mut self) -> Option<u64> {
        if self.v.len() <= Self::OFF {
            return None;
        }
        let top = self.v[Self::OFF];
        let last = self.v.pop().unwrap();
        let n = self.v.len();
        if n > Self::OFF {
            let mut i = Self::OFF;
            loop {
                let c0 = (i - (Self::OFF - 1)) << 3;
                if c0 >= n {
                    break;
                }
                let (b, bv) = if c0 + Self::D <= n {
                    let ch = &self.v[c0..c0 + Self::D];
                    let (mut b, mut bv) = (0usize, ch[0]);
                    for j in 1..Self::D {
                        if ch[j] > bv {
                            b = j;
                            bv = ch[j];
                        }
                    }
                    (c0 + b, bv)
                } else {
                    let (mut b, mut bv) = (c0, self.v[c0]);
                    for c in c0 + 1..n {
                        if self.v[c] > bv {
                            b = c;
                            bv = self.v[c];
                        }
                    }
                    (b, bv)
                };
                if bv <= last {
                    break;
                }
                self.v[i] = bv;
                i = b;
            }
            self.v[i] = last;
        }
        Some(top)
    }
}

/// heap key: the max-heap pops the smallest f, ties the larger k - one u64 compare per sift step
#[inline]
pub(super) fn hk(f: u32, k: u32) -> u64 {
    ((!f as u64) << 32) | k as u64
}

#[inline(always)]
fn prefetch_read<T>(ptr: *const T) {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::x86_64::_mm_prefetch(ptr as *const i8, std::arch::x86_64::_MM_HINT_T0);
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = ptr;
    }
}

/// route one net inside its window: joins all its islands (Prim: tree = first island, grow to the nearest other)
/// Compact local obstacle mask of non-pocket routes inside a rip-up/reroute pocket window.
/// Built from `st.occ` after unstamping the pocket nets: any bit set here represents copper of a
/// non-pocket net and acts as a hard wall during local mini-PathFinder pocket negotiation, while
/// `st.occ` on unmasked cells tracks exact pocket-only soft occupancy.
pub struct PocketWall {
    pub win: (i32, i32, i32, i32),
    ww: usize,
    wh: usize,
    class_idx: Vec<Option<usize>>,
    bits: Vec<Vec<u64>>,
}

impl PocketWall {
    pub fn build(ctx: &Ctx, st: &State, win: (i32, i32, i32, i32), classes: &[usize]) -> PocketWall {
        let (x0, y0, x1, y1) = (
            win.0.clamp(0, ctx.g.w as i32 - 1),
            win.1.clamp(0, ctx.g.h as i32 - 1),
            win.2.clamp(0, ctx.g.w as i32 - 1),
            win.3.clamp(0, ctx.g.h as i32 - 1),
        );
        let ww = (x1 - x0 + 1).max(0) as usize;
        let wh = (y1 - y0 + 1).max(0) as usize;
        let nl = ctx.nl;
        let plane = ww * wh * nl;
        let words = plane.div_ceil(64);
        let mut class_idx = vec![None; st.occ.len()];
        let mut uniq: Vec<usize> = Vec::new();
        for &k in classes {
            if k < class_idx.len() && class_idx[k].is_none() {
                class_idx[k] = Some(uniq.len());
                uniq.push(k);
            }
        }
        let g = ctx.g;
        let (cw, ch) = (st.cw, st.ch);
        let mut bits: Vec<Vec<u64>> = Vec::with_capacity(uniq.len());
        for &k in &uniq {
            let mut bm = vec![0u64; words];
            let occ_k = &st.occ[k];
            let occ_ck = &st.occ_c[k];
            // Scan in 4x4 coarse blocks where inside (cw, ch) to skip empty space quickly
            let mut y = y0;
            while y <= y1 {
                let cy = (y >> 2) as usize;
                let y_end = if cy < ch { ((cy as i32 + 1) << 2).min(y1 + 1) } else { y1 + 1 };
                let mut x = x0;
                while x <= x1 {
                    let cx = (x >> 2) as usize;
                    let x_end = if cx < cw { ((cx as i32 + 1) << 2).min(x1 + 1) } else { x1 + 1 };
                    let use_coarse = cx < cw && cy < ch;
                    for l in 0..nl {
                        if use_coarse && occ_ck[(cy * cw + cx) * nl + l].load(Ordering::Relaxed) == 0 {
                            continue;
                        }
                        for yy in y..y_end {
                            let row = (l * wh + (yy - y0) as usize) * ww;
                            for xx in x..x_end {
                                let gc = state_idx(g.t(xx as usize, yy as usize), nl, l);
                                if occ_k[gc].load(Ordering::Relaxed) > 0 {
                                    let idx = row + (xx - x0) as usize;
                                    bm[idx >> 6] |= 1u64 << (idx & 63);
                                }
                            }
                        }
                    }
                    x = x_end;
                }
                y = y_end;
            }
            bits.push(bm);
        }
        PocketWall { win: (x0, y0, x1, y1), ww, wh, class_idx, bits }
    }

    #[inline]
    pub fn blocked(&self, k: usize, l: usize, x: i32, y: i32) -> bool {
        if x < self.win.0 || x > self.win.2 || y < self.win.1 || y > self.win.3 {
            return true;
        }
        let Some(Some(ci)) = self.class_idx.get(k) else { return false };
        let idx = (l * self.wh + (y - self.win.1) as usize) * self.ww + (x - self.win.0) as usize;
        (self.bits[*ci][idx >> 6] >> (idx & 63)) & 1 != 0
    }
}

/// `own`: the net's route of the last round, still stamped in the state (searches of a chunk run in parallel while
/// every other net keeps its route): its own occupancy is not counted against it
#[allow(clippy::too_many_arguments)]
pub fn route_net(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, win: (i32, i32, i32, i32), guided: bool,
                 own: Option<&Route>) -> Option<Route> {
    route_net_walled(ctx, st, net, s, cost, win, guided, own, None)
}

#[allow(clippy::too_many_arguments)]
pub fn route_net_walled(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, win: (i32, i32, i32, i32), guided: bool,
                        own: Option<&Route>, wall: Option<&PocketWall>) -> Option<Route> {
    if net.trunk.is_empty() || net.via_goal.is_some() {
        return route_net1(ctx, st, net, s, cost, win, guided, own, &[], wall);
    }
    // via groups on the current's way only (NetR.trunk): the islands the current flows through are joined first, each
    // layer change a group; then the others (a sense divider, a capacitor) are joined to that tree as it stands, with
    // one via per layer change. Two searches of the same kind, the second from the first's tree
    let g = ctx.g;
    let ti: Vec<usize> = (0..net.islands.len()).filter(|&i| net.trunk[i]).collect();
    let mut tn = widen_copy(net);
    tn.trunk = Vec::new();
    tn.islands = ti.iter().map(|&i| net.islands[i].clone()).collect();
    tn.start = net.start.and_then(|s0| ti.iter().position(|&i| i == s0));
    let mut route = if ti.is_empty() { Route::default() } else { route_net1(ctx, st, &tn, s, cost, win, guided, own, &[], wall)? };
    route.single = vec![false; route.paths.len()];
    if ti.len() == net.islands.len() {
        return Some(route);
    }
    let exp1 = if ti.is_empty() { 0 } else { s.expanded };
    let mut tree: Vec<(u8, u32)> = tn.islands.iter().flatten().copied().collect();
    for nd in route.paths.iter().flatten() {
        tree.push((nd.l, (nd.y as usize * g.w + nd.x as usize) as u32));
    }
    let rest = (0..net.islands.len()).filter(|&i| !net.trunk[i]).map(|i| net.islands[i].clone());
    let mut bn = widen_copy(net);
    bn.trunk = Vec::new();
    single_via(ctx, &mut bn);
    if tree.is_empty() {
        bn.islands = rest.collect();
        bn.start = None;
    } else {
        bn.islands = std::iter::once(tree).chain(rest).collect();
        bn.start = Some(0);
    }
    // a single via keeps the hole distance from every via of a group made so far: the group's reach more than from one
    let reach = (net.vhw - ctx.via_hw).max(0.0) / g.res;
    let pre: Vec<(i32, i32, f64)> = route.paths.iter().flat_map(|p| path_vias(p)).map(|(x, y, _, _)| (x, y, reach)).collect();
    let r2 = route_net1(ctx, st, &bn, s, cost, win, guided, own, &pre, wall)?;
    s.expanded += exp1;
    route.rim_starts += r2.rim_starts;
    route.single.extend(std::iter::repeat_n(true, r2.paths.len()));
    route.paths.extend(r2.paths);
    Some(route)
}

/// the via of a net's islands off the current's way (NetR.trunk): one plain via per layer change, not the net's group.
/// route_net joins them so; a check that asks about such an island alone has to ask the same (main.rs walled_in)
pub fn single_via(ctx: &Ctx, net: &mut NetR) {
    (net.vk, net.vr, net.vhw, net.vh) = (ctx.k_via, ctx.r_via, ctx.via_hw, ctx.r_hole);
}

pub(super) fn no_coarse() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::var("PCBR_NO_COARSE").is_ok())
}

pub(super) fn no_pocket() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::var("PCBR_NO_POCKET").is_ok())
}

fn coarse_stats() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::var("PCBR_COARSE_STATS").is_ok())
}

static STAT_COARSE_OK: AtomicU64 = AtomicU64::new(0);
static STAT_COARSE_FB: AtomicU64 = AtomicU64::new(0);
static STAT_FINE_ONLY: AtomicU64 = AtomicU64::new(0);
static STAT_EXP_COARSE: AtomicU64 = AtomicU64::new(0);
static STAT_EXP_FINE: AtomicU64 = AtomicU64::new(0);

pub fn print_coarse_stats() {
    if coarse_stats() {
        eprintln!(
            "COARSE_STATS ok={} fallback={} fine_only={} exp_coarse={:.2}M exp_fine={:.2}M",
            STAT_COARSE_OK.load(Ordering::Relaxed),
            STAT_COARSE_FB.load(Ordering::Relaxed),
            STAT_FINE_ONLY.load(Ordering::Relaxed),
            STAT_EXP_COARSE.load(Ordering::Relaxed) as f64 / 1e6,
            STAT_EXP_FINE.load(Ordering::Relaxed) as f64 / 1e6,
        );
    }
}

/// route_net's search: the net's islands joined one path at a time. `pre`: vias the net has already (cell, and how much
/// farther than a plain via's hole distance a new via keeps from it, in cells)
#[allow(clippy::too_many_arguments)]
pub(super) fn route_net1(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, win: (i32, i32, i32, i32), guided: bool,
              own: Option<&Route>, pre: &[(i32, i32, f64)], wall: Option<&PocketWall>) -> Option<Route> {
    // Multi-resolution 4x4 (0.1 mm) coarse-to-fine A* in open space, dropping automatically to 0.025 mm fine grid
    // around pads, vias, necks, targets, sources, noref/edge/attract/via_plan/nogo areas and congestion; falls back
    // to pure fine if a join misses (unless reverse-pocket BFS already proved the exact fine graph disconnected).
    let can_coarse = !no_coarse()
        && ctx.nl <= 8
        && net.via_goal.is_none()
        && ctx.gs % 4 == 0
        && ctx.fast.cw > 0
        && ctx.fast.ch > 0;
    if can_coarse {
        if let Some(r) = route_net1_inner(ctx, st, net, s, cost, win, guided, own, pre, true, wall) {
            if coarse_stats() {
                STAT_COARSE_OK.fetch_add(1, Ordering::Relaxed);
                STAT_EXP_COARSE.fetch_add(s.expanded as u64, Ordering::Relaxed);
            }
            return Some(r);
        }
        let exp_c = s.expanded;
        let tbb_c = s.touched_bb;
        if s.pocket_dead {
            if coarse_stats() {
                STAT_COARSE_FB.fetch_add(1, Ordering::Relaxed);
                STAT_EXP_COARSE.fetch_add(exp_c as u64, Ordering::Relaxed);
            }
            return None;
        }
        // On intermediate ladder windows (soft search on a sub-board window), let route_ladder step up to a larger
        // window directly instead of burning millions of fine expansions on a window that has no path; always run
        // the exact fine fallback on whole-board or hard (clean-up/rip-up) searches for 100% completeness & exact WHY.
        let full_board = (win.2 - win.0 + 1) as usize == ctx.g.w && (win.3 - win.1 + 1) as usize == ctx.g.h;
        if !cost.hard && !full_board && wall.is_none() {
            if coarse_stats() {
                STAT_COARSE_FB.fetch_add(1, Ordering::Relaxed);
                STAT_EXP_COARSE.fetch_add(exp_c as u64, Ordering::Relaxed);
            }
            return None;
        }
        let res = route_net1_inner(ctx, st, net, s, cost, win, guided, own, pre, false, wall);
        s.expanded += exp_c;
        s.touched_bb = merge_bb(tbb_c, s.touched_bb);
        if coarse_stats() {
            STAT_COARSE_FB.fetch_add(1, Ordering::Relaxed);
            STAT_EXP_FINE.fetch_add(s.expanded as u64, Ordering::Relaxed);
        }
        return res;
    }
    let res = route_net1_inner(ctx, st, net, s, cost, win, guided, own, pre, false, wall);
    if coarse_stats() {
        STAT_FINE_ONLY.fetch_add(1, Ordering::Relaxed);
        STAT_EXP_FINE.fetch_add(s.expanded as u64, Ordering::Relaxed);
    }
    res
}

#[allow(clippy::too_many_arguments)]
fn route_net1_inner(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, win: (i32, i32, i32, i32), guided: bool,
                    own: Option<&Route>, pre: &[(i32, i32, f64)], use_coarse: bool, wall: Option<&PocketWall>) -> Option<Route> {
    // Hybrid flat/sparse Search.st: flat direct indexing for windows <= 4 M states (32 MB, zero tile_dir overhead),
    // sparse on-demand 2.5 KB 8x8 tile slabs for huge/full-board windows (avoids 704 MB allocations and SEARCH_CAP waits).
    const SPARSE_THRESH: usize = 4_000_000;
    let mww = ((win.2 >> 3) - (win.0 >> 3) + 1) as usize;
    let mwh = ((win.3 >> 3) - (win.1 >> 3) + 1) as usize;
    if ((mww * mwh) << 6) * ctx.nl <= SPARSE_THRESH {
        route_net1_impl::<false>(ctx, st, net, s, cost, win, guided, own, pre, use_coarse, wall)
    } else {
        route_net1_impl::<true>(ctx, st, net, s, cost, win, guided, own, pre, use_coarse, wall)
    }
}

#[allow(clippy::too_many_arguments)]
fn route_net1_impl<const SPARSE: bool>(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, win: (i32, i32, i32, i32), guided: bool,
                    own: Option<&Route>, pre: &[(i32, i32, f64)], use_coarse: bool, wall: Option<&PocketWall>) -> Option<Route> {
    s.pocket_dead = false;
    s.touched_bb = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    let mut touched_bb = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    let g = ctx.g;
    let n = g.n();
    let nl = ctx.nl;
    let (wx0, wy0, wx1, wy1) = win;
    let ww = (wx1 - wx0 + 1) as usize;
    let wh = (wy1 - wy0 + 1) as usize;
    let wn = ww * wh;
    // 8x8-macro-tiled + layer-adjacent Search.st aligned to global (x & 7, y & 7):
    // - Flat mode (`!SPARSE`): direct `mt = ty * mww + tx` indexing (zero indirection for windows <= 32 MB).
    // - Sparse mode (`SPARSE`): on-demand 2.5 KB slabs via <= 1.1 MB `tile_dir` (eliminates 704 MB full-board allocs).
    let mx0 = wx0 >> 3;
    let my0 = wy0 >> 3;
    let mww = ((wx1 >> 3) - mx0 + 1) as usize;
    let mwh = ((wy1 >> 3) - my0 + 1) as usize;
    let mwb = mww * mwh;
    let bx0_c = mx0 << 1;
    let by0_c = my0 << 1;
    let tww = mww << 1;
    let twh = mwh << 1;
    let twb = tww * twh;
    let twn = twb << 4;
    let fat_net = !net.src_dir.is_empty();
    if SPARSE {
        s.prepare_dir(mwb);
    } else {
        s.ensure_flat(twn * nl, fat_net);
    }
    let inv_nl = if nl > 1 { (u64::MAX / nl as u64).wrapping_add(1) } else { 0 };
    let inv_mww = if mww > 1 { (u64::MAX / mww as u64).wrapping_add(1) } else { 0 };
    // Logical index for static per-window `own_bits` bitset (independent of sparse tile allocation order)
    let loc_log = |l: usize, x: i32, y: i32| -> usize {
        let bx = ((x >> 2) - bx0_c) as usize;
        let by = ((y >> 2) - by0_c) as usize;
        let mt = (by >> 1) * mww + (bx >> 1);
        let sub_b = ((by & 1) << 1) | (bx & 1);
        ((mt * nl + l) << 6) | (sub_b << 4) | (((y & 3) as usize) << 2) | (x & 3) as usize
    };
    let loc_mut = |s: &mut Search, l: usize, x: i32, y: i32| -> usize {
        let bx = ((x >> 2) - bx0_c) as usize;
        let by = ((y >> 2) - by0_c) as usize;
        let tx = bx >> 1;
        let ty = by >> 1;
        let mt = ty * mww + tx;
        let slot = if SPARSE { s.slot_of(mt, tx, ty, nl, fat_net) } else { mt };
        let sub_b = ((by & 1) << 1) | (bx & 1);
        ((slot * nl + l) << 6) | (sub_b << 4) | (((y & 3) as usize) << 2) | (x & 3) as usize
    };
    let loc_get = |s: &Search, l: usize, x: i32, y: i32| -> Option<usize> {
        let bx = ((x >> 2) - bx0_c) as usize;
        let by = ((y >> 2) - by0_c) as usize;
        let mt = (by >> 1) * mww + (bx >> 1);
        let slot = if SPARSE {
            let sl = s.tile_dir[mt];
            if sl == u32::MAX {
                return None;
            }
            sl as usize
        } else {
            mt
        };
        let sub_b = ((by & 1) << 1) | (bx & 1);
        Some(((slot * nl + l) << 6) | (sub_b << 4) | (((y & 3) as usize) << 2) | (x & 3) as usize)
    };
    let decode_k = |slot_xy: &[u32], k: usize| -> (usize, usize, usize, usize, usize, usize, i32, i32, usize) {
        let sub = k & 15;
        let sub_b = (k >> 4) & 3;
        let tl = k >> 6;
        let slot = if nl > 1 { ((tl as u128 * inv_nl as u128) >> 64) as usize } else { tl };
        let l = tl - slot * nl;
        let (tx, ty) = if SPARSE {
            let xy = slot_xy[slot];
            ((xy & 0xFFFF) as usize, (xy >> 16) as usize)
        } else {
            let ty = if mww > 1 { ((slot as u128 * inv_mww as u128) >> 64) as usize } else { slot };
            (slot - ty * mww, ty)
        };
        let bx = (tx << 1) | (sub_b & 1);
        let by = (ty << 1) | (sub_b >> 1);
        let x = ((bx0_c + bx as i32) << 2) + (sub & 3) as i32;
        let y = ((by0_c + by as i32) << 2) + (sub >> 2) as i32;
        (l, slot, tx, ty, bx, by, x, y, sub)
    };
    // Blocks that must stay at 0.025 mm fine resolution: own-route footprint, pair ideal lines / via spots / nogo.
    let need_fine_blk = use_coarse
        && (own.is_some()
            || !net.attract.is_empty()
            || !net.attract_v.is_empty()
            || net.via_plan.is_some()
            || !net.nogo.is_empty());
    let mut own_fine_blk: Vec<u64> = if need_fine_blk { vec![0u64; twb.div_ceil(64)] } else { Vec::new() };
    if !own_fine_blk.is_empty() {
        let mut mark_xy = |x: i32, y: i32, halo: bool| {
            if x >= wx0 && y >= wy0 && x <= wx1 && y <= wy1 {
                let bx = (x >> 2) - bx0_c;
                let by = (y >> 2) - by0_c;
                let r = if halo { 1 } else { 0 };
                for dy in -r..=r {
                    let ny = by + dy;
                    if ny < 0 || ny as usize >= twh {
                        continue;
                    }
                    for dx in -r..=r {
                        let nx = bx + dx;
                        if nx < 0 || nx as usize >= tww {
                            continue;
                        }
                        let bi = ny as usize * tww + nx as usize;
                        own_fine_blk[bi >> 6] |= 1 << (bi & 63);
                    }
                }
            }
        };
        for &gc in &net.attract {
            let c = (gc as usize) % n;
            mark_xy((c % g.w) as i32, (c / g.w) as i32, true);
        }
        for &c2 in &net.attract_v {
            let c = c2 as usize;
            mark_xy((c % g.w) as i32, (c / g.w) as i32, true);
        }
        if let Some(vp) = &net.via_plan {
            for &c2 in vp.0.keys() {
                let c = c2 as usize;
                mark_xy((c % g.w) as i32, (c / g.w) as i32, true);
            }
        }
        for &gc in &net.nogo {
            let c = (gc as usize) % n;
            mark_xy((c % g.w) as i32, (c / g.w) as i32, false);
        }
    }
    // the own route's keep-out cells per class (0 full width, 1 neck, 2 via), window-local bitsets
    // Clipped directly to `win` via RoutePrims + rasterize_prims_box (skips out-of-window segments in O(1),
    // word-level span fill for H/V/vias, exact narrow capsule band for diagonals).
    let own_bits: Vec<Vec<u64>> = match own {
        Some(or) => {
            let prims = RoutePrims::extract(ctx, net, or);
            let layers = active_layers(prims.lmask, nl);
            let bw = (wx1 - wx0 + 1) as usize;
            let bh = (wy1 - wy0 + 1) as usize;
            let row_words = bw.div_ceil(64);
            let plane_words = bh * row_words;
            let total_words = layers.len() * plane_words;
            let mut sc = StampScratch::default();
            let ks = [net.k_full, net.k_neck, net.vk];
            let mut out: Vec<Vec<u64>> = Vec::with_capacity(3);
            for (si, &k) in ks.iter().enumerate() {
                if let Some(prev) = (0..si).find(|&p| ks[p] == k) {
                    out.push(out[prev].clone());
                    continue;
                }
                let mut b = vec![0u64; (twn * nl).div_ceil(64)];
                if !layers.is_empty() && !prims.is_empty() {
                    let rk = ctx.classes[k].r;
                    sc.prepare_a(total_words, layers.len() * bh);
                    rasterize_prims_box(
                        &prims, g.res, rk, (wx0, wy0, wx1, wy1), &layers, bw, bh, row_words,
                        &mut sc.bm_a, Some((&mut sc.row_lo, &mut sc.row_hi)), &mut sc.spans,
                    );
                    let mark_blk = si == 0 && !own_fine_blk.is_empty();
                    for (li, &l) in layers.iter().enumerate() {
                        let l_off = li * plane_words;
                        let r_off_base = li * bh;
                        for ry in 0..bh {
                            let wlo = sc.row_lo[r_off_base + ry] as usize;
                            let whi = sc.row_hi[r_off_base + ry] as usize;
                            if wlo > whi {
                                continue;
                            }
                            let y = wy0 + ry as i32;
                            let row_off = l_off + ry * row_words;
                            for wi in wlo..=whi {
                                let mut word = sc.bm_a[row_off + wi];
                                while word != 0 {
                                    let tz = word.trailing_zeros() as usize;
                                    word &= word - 1;
                                    let x = wx0 + ((wi << 6) + tz) as i32;
                                    let i = loc_log(l, x, y);
                                    b[i >> 6] |= 1 << (i & 63);
                                    if mark_blk {
                                        let bi = ((y >> 2) - by0_c) as usize * tww + ((x >> 2) - bx0_c) as usize;
                                        own_fine_blk[bi >> 6] |= 1 << (bi & 63);
                                    }
                                }
                            }
                        }
                    }
                }
                out.push(b);
            }
            out
        }
        None => Vec::new(),
    };
    let has_own = !own_bits.is_empty();
    let (cw, ch) = (ctx.fast.cw, ctx.fast.ch);
    let occ_ff = &st.occ[net.k_full];
    let occ_nn = &st.occ[net.k_neck];
    let occ_vv = &st.occ[net.vk];
    let occ_c_ff = &st.occ_c[net.k_full];
    // the others' occupancy of class `slot` at (l, x, y) - t: tiled cell g.t(x, y) - the own route's
    // share taken off
    let occ_b = |slot: usize, t: usize, l: usize, x: i32, y: i32| -> u8 {
        let gc = state_idx(t, nl, l);
        let v = match slot { 0 => &occ_ff[gc], 1 => &occ_nn[gc], _ => &occ_vv[gc] }.load(Ordering::Relaxed);
        if v > 0 && has_own && x >= wx0 && y >= wy0 && x <= wx1 && y <= wy1 {
            let i = loc_log(l, x, y);
            v.saturating_sub(((own_bits[slot][i >> 6] >> (i & 63)) & 1) as u8)
        } else {
            v
        }
    };
    let occ_at = |slot: usize, l: usize, x: i32, y: i32| -> u8 { occ_b(slot, g.t(x as usize, y as usize), l, x, y) };
    let wall_hit = |k: usize, l: usize, x: i32, y: i32| -> bool { wall.is_some_and(|pw| pw.blocked(k, l, x, y)) };
    let wall_slot = |slot: usize, l: usize, x: i32, y: i32| -> bool {
        let k = match slot { 0 => net.k_full, 1 => net.k_neck, _ => net.vk };
        wall_hit(k, l, x, y)
    };
    let gd = guided && !net.guide.is_empty();
    let (gsz, ggw) = (ctx.gs, ctx.gw);
    let inwin = |x: i32, y: i32| {
        x >= wx0 && y >= wy0 && x <= wx1 && y <= wy1 && (!gd || {
            let gi = (y / gsz) as usize * ggw + (x / gsz) as usize;
            (net.guide[gi >> 6] >> (gi & 63)) & 1 == 1
        })
    };
    let (nwx0, nwy0, nwx1, nwy1) = net.nwin;
    let in_nwin = |x: i32, y: i32| x >= nwx0 && y >= nwy0 && x <= nwx1 && y <= nwy1;
    let isl = &net.islands;
    let live: Vec<usize> = (0..isl.len()).filter(|&i| !isl[i].is_empty()).collect();
    let vg = net.via_goal.as_deref();
    let mut goal_left = vg.is_some();
    if live.len() < 2 && !goal_left {
        return if isl.iter().filter(|i| !i.is_empty()).count() == isl.len() { Some(Route::default()) } else { None };
    }
    if live.is_empty() {
        return None;
    }
    // tree: the island with the most cells
    let first = net.start.filter(|i| live.contains(i)).unwrap_or_else(|| *live.iter().max_by_key(|&&i| isl[i].len()).unwrap());
    let mut joined = vec![false; isl.len()];
    joined[first] = true;
    let mut tree: Vec<(u8, i32, i32)> = isl[first].iter().map(|&(l, c)| (l, (c as usize % g.w) as i32, (c as usize / g.w) as i32)).collect();
    let mut route = Route::default();
    let mut expanded = 0usize;
    let mut geo_d: Vec<f32> = Vec::new();
    let mut geo_q: std::collections::BinaryHeap<(std::cmp::Reverse<u32>, u32)> = std::collections::BinaryHeap::new();
    let mut geo_t: Vec<u32> = Vec::new();
    let tree_isl = first;
    // static checks (fast-path bitsets skip 5-6 cache-line reads on 95%+ of cells)
    let fd = &ctx.f.fd;
    let off_list: Vec<bool> = (0..nl).map(|q| (net.lmask >> q) & 1 == 0).collect();
    let has_nogo = !net.nogo.is_empty();
    let can_fast_tr_ok = nl <= 8 && net.r_full <= ctx.fast.r_full_std;
    let can_fast_tr_no = nl <= 8 && net.r_neck >= ctx.fast.r_neck_std;
    let track_ok = |t: usize, sb: usize, l: usize, x: i32, y: i32| -> Option<bool> {
        // Some(narrow) if the net may put a centreline here (t = g.t(x, y), sb = state_base(t, nl))
        if has_nogo && net.nogo.contains(&((l * n + y as usize * g.w + x as usize) as u64)) {
            return None;
        }
        if off_list[l] && !(in_nwin(x, y) && net.in_neck(x, y)) {
            return None;
        }
        let bit = 1u32 << l;
        let fl = ctx.fast.cell_flags[t];
        if can_fast_tr_ok && (fl & bit) != 0 {
            return Some(false);
        }
        if can_fast_tr_no && (fl & (bit << 8)) != 0 {
            return None;
        }
        // a keep-out for tracks alone counts like foreign copper here, and nowhere else (vias pass it)
        let kt = &ctx.f.keep_tr[l];
        let d = if kt.is_empty() { fd[sb + (l << 6)].foreign(net.label) } else { fd[sb + (l << 6)].foreign(net.label).min(kt[t]) };
        if d >= net.r_full {
            Some(false)
        } else if d >= net.r_neck && in_nwin(x, y) && net.in_neck(x, y) {
            Some(true)
        } else {
            None
        }
    };
    // a net whose layer change is a group of vias (main.rs via groups: vhw then reaches over the whole group): two of
    // its changes keep that reach from each other on both sides, so that no two of their vias come under the
    // hole-to-hole distance
    let grp = if net.vpair == 0.0 { 2.0 * (net.vhw - ctx.via_hw).max(0.0) / g.res } else { 0.0 };
    let own_c = ctx.own_via_c + grp;
    let gap_steps = ctx.via_gap_steps as u32 + grp.ceil() as u32;
    // the net's own vias of earlier paths (Prim): a new via keeps the hole-to-hole distance from them
    let mut own_vias: Vec<(i32, i32, f64)> = pre.to_vec();
    let smd_r = net.vhw - ctx.via_over;
    let can_fast_via_ok = net.vr <= ctx.fast.r_via_std && net.vh <= ctx.fast.r_hole_std && smd_r <= ctx.fast.smd_r_std + 1e-9;
    let can_fast_via_no = net.vr >= ctx.fast.r_via_std && net.vh >= ctx.fast.r_hole_std && smd_r >= ctx.fast.smd_r_std - 1e-9;
    let smd_thr = ctx.f.smd_thresh(&g, smd_r);
    let via_ok = |x: i32, y: i32, own: &[(i32, i32, f64)]| -> bool {
        let t = g.t(x as usize, y as usize);
        let vf = ctx.fast.via_flag(t);
        if can_fast_via_no && (vf & VIA_HARD_NO) != 0 {
            return false;
        }
        if can_fast_via_ok && (vf & VIA_ANY_OK) != 0 {
            return own.is_empty()
                || own.iter().all(|&(vx, vy, e)| (((vx - x).pow(2) + (vy - y).pow(2)) as f64) >= (own_c + e) * (own_c + e));
        }
        if ctx.f.hole[t] < net.vh || smd_thr.is_some_and(|thr| (ctx.f.smd[t] as u32) < thr) {
            return false;
        }
        let sb = state_base(t, nl);
        own.iter().all(|&(vx, vy, e)| (((vx - x).pow(2) + (vy - y).pow(2)) as f64) >= (own_c + e) * (own_c + e))
            && (0..nl).all(|l| fd[sb + (l << 6)].foreign(net.label) >= net.vr)
            && ctx.f.off_kept(t, net.label, net.vr, 0, usize::MAX)
            && ctx.f.off_pth(t, net.label, net.vh)
    };
    let in_goal = |x: i32, y: i32| -> bool {
        vg.is_some_and(|b| {
            let c = y as usize * g.w + x as usize;
            (b[c >> 6] >> (c & 63)) & 1 == 1
        })
    };
    let cw_i = cw as i32;
    let ch_i = ch as i32;
    let allowed_mask: u8 = (0..nl).fold(0u8, |acc, l| if !off_list[l] { acc | (1u8 << l) } else { acc });
    let has_own_fb = !own_fine_blk.is_empty();
    let hist_c = &st.hist_c;
    let has_hist = st.hstep != 0.0;
    let coarse_min = &ctx.fast.coarse_min_d1;
    let fat_net = !net.src_dir.is_empty();
    let (ox, oy) = if use_coarse && fat_net && !tree.is_empty() {
        (tree[0].1 & 3, tree[0].2 & 3)
    } else {
        (0, 0)
    };
    let sub_c = ((oy as usize) << 2) | (ox as usize);
    const TERM: u32 = 1 << 31; // heap entry: end the path with a via into the plane at this state
    loop {
        let todo: Vec<usize> = live.iter().copied().filter(|&i| !joined[i]).collect();
        if todo.is_empty() && !goal_left {
            break;
        }
        let mut gn = if SPARSE { s.next_gen() } else { s.next_gen_flat() };
        let blk_gn = if use_coarse { s.ensure_blk(twb) } else { 0 };
        // targets
        let geo = if goal_left { None } else { ctx.geo };
        if let Some(gm) = geo {
            geo_d.clear();
            geo_d.resize(gm.w * gm.h, f32::INFINITY);
            geo_q.clear();
            geo_t.clear();
        }
        let (mut tx0, mut ty0, mut tx1, mut ty1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &i in &todo {
            for &(l, c) in &isl[i] {
                let (x, y) = ((c as usize % g.w) as i32, (c as usize / g.w) as i32);
                if !inwin(x, y) || (net.lmask >> l) & 1 == 0 {
                    continue;
                }
                let k = loc_mut(s, l as usize, x, y);
                s.st[k].meta |= TGT_BIT;
                s.tgt_cells.push((k as u32, i as u32));
                if use_coarse {
                    let bi = ((y >> 2) - by0_c) as usize * tww + ((x >> 2) - bx0_c) as usize;
                    s.blk[bi] = blk_gn;
                }
                tx0 = tx0.min(x);
                ty0 = ty0.min(y);
                tx1 = tx1.max(x);
                ty1 = ty1.max(y);
                if let Some(gm) = geo {
                    gm.seed(&mut geo_d, &mut geo_t, x, y);
                }
            }
        }
        if tx0 == i32::MAX && !goal_left {
            return None;
        }
        // the estimate's second part: the way inside the outline to the nearest target, less what the coarse cells blur
        let geo_h: Option<(&[f32], &Geo, f32)> = geo.map(|gm| {
            for &c in &geo_t {
                geo_q.push((std::cmp::Reverse((geo_d[c as usize] * 4.0) as u32), c));
            }
            gm.spread(&mut geo_d, &mut geo_q, ((wx0 >> gm.sh) - 1, (wy0 >> gm.sh) - 1, (wx1 >> gm.sh) + 1, (wy1 >> gm.sh) + 1));
            (&geo_d[..], gm, gm.blur * (1u32 << gm.sh) as f32)
        });
        let smin = ctx.layer_cost.iter().cloned().fold(f32::INFINITY, f32::min) * net.length_cost;
        let hw = ctx.astar_w;
        let h_scale = smin * hw * if net.attract.is_empty() { 1.0 } else { ATTRACT_F };
        let hfun = |x: i32, y: i32| -> f32 {
            if goal_left {
                // the nearest spot of the plane (chamfer distance, never more than the octile one)
                return net.goal_h.as_ref().map_or(0.0, |h| h[y as usize * g.w + x as usize] as f32 / 3.0 * smin * hw);
            }
            let dx = (tx0 - x).max(0).max(x - tx1) as f32;
            let dy = (ty0 - y).max(0).max(y - ty1) as f32;
            let (a, b) = if dx > dy { (dx, dy) } else { (dy, dx) };
            let mut d = a + 0.41421356 * b;
            if let Some((gd, gm, blur)) = geo_h {
                let v = gm.at(gd, x, y) - blur;
                if v.is_finite() && v > d {
                    d = v;
                }
            }
            d * h_scale
        };
        // the coarse map lets through whatever the board does: when it has no way from the tree to a target inside the
        // outline and the window, neither has the search (a window across a cut-out of the board), and it is not run
        let geo_cut = geo_h.is_some_and(|(gd, gm, _)| {
            !tree.iter().any(|&(_, x, y)| inwin(x, y) && gd[(y as usize >> gm.sh) * gm.w + (x as usize >> gm.sh)].is_finite())
        });
        s.heap.clear();
        // a net kept off some layers (spec nets[].layers) does not start on such a layer from copper that is on a layer
        // of its list too - a via or a plated hole of its own. The list was looked at on via steps and on targets only,
        // and a walk from a via's copper never takes a via step (board G, In5 for 44 nets only: 22 others ran on
        // it from their escape vias, R1_CLK40 for 64 mm). A pad that is on such a layer alone starts there as before
        // (its way to a via). Two passes: the listed layers first, then the others where no listed layer has the spot
        let limited = (0..nl).any(|q| (net.lmask >> q) & 1 == 0);
        // a route starts where its own track fits. No step leads to a start cell, so nothing looked at it: from a cell
        // at the rim of the net's copper (a pad's corner, the edge of a fill piece) the track's end stood up to half
        // its width outside that copper, inside another net's clearance (board G b7i, KiCad's DRC: BUCK5_FB from
        // a pad's corner 0.0891 mm from a via, R3_V12 and R2_RF2 from the edge of a fill piece 0.0842 and 0.0863 mm,
        // for 0.09). Where no cell of the tree fits, every cell starts as before and the route counts it (rim_starts)
        let fits = |l: u8, x: i32, y: i32| {
            let t = g.t(x as usize, y as usize);
            track_ok(t, state_base(t, nl), l as usize, x, y).is_some()
        };
        let any_fit = tree.iter().any(|&(l, x, y)| inwin(x, y) && fits(l, x, y));
        for (pass, &(l, x, y)) in (0..if limited { 2 } else { 1 }).flat_map(|p| tree.iter().map(move |t| (p, t))) {
            if !inwin(x, y) || geo_cut {
                continue;
            }
            if limited {
                let off = (net.lmask >> l) & 1 == 0;
                if (pass == 1) != off || (off && (0..nl).any(|q| (net.lmask >> q) & 1 == 1 && loc_get(s, q, x, y).is_some_and(|qk| s.st[qk].is_gen(gn)))) {
                    continue;
                }
            }
            let k = loc_mut(s, l as usize, x, y);
            let pk = k;
            if s.st[pk].is_gen(gn) {
                continue;
            }
            if any_fit && !fits(l, x, y) {
                if limited && pass == 0 {
                    // no start, but still the net's spot on a layer of its list: the second pass reads the stamp
                    s.st[pk].set(f32::INFINITY, gn, CODE_SRC, VD_NONE, 255);
                }
                continue;
            }
            if use_coarse {
                let bi = ((y >> 2) - by0_c) as usize * tww + ((x >> 2) - bx0_c) as usize;
                s.blk[bi] = blk_gn;
            }
            if !net.src_dir.is_empty() {
                // a pair middle leaves its port tip in the port's direction (bend limits apply from here on); the
                // port -> tip piece is straight, so a via pair may sit right at the tip
                let sd = net.src_dir[tree_isl];
                let (sc, sv) = if sd < 8 { (sd, sd) } else { (CODE_SRC, VD_NONE) };
                s.st[pk].set(0.0, gn, sc, sv, 0); // no via pair at the tip itself (it would join the port piece at an angle)
                s.run[pk] = net.vstraight.min(127);
            } else {
                s.st[pk].set(0.0, gn, CODE_SRC, VD_NONE, 255);
            }
            s.heap.push(hk((hfun(x, y) * FQ) as u32, k as u32));
        }
        // Lazy per-block openness evaluation (O(touched blocks), zero full-window scan).
        // For fat pair middles (`!net.src_dir.is_empty()`), keep a 2-block (0.20 mm) clearance halo from fixed
        // copper and a 1-block halo from other routes/history so parallel diff-pairs pack into BGA corridors and
        // pass downstream pads at full 0.025 mm precision while stepping 4x4 across wide-open areas.
        let fat_net = !net.src_dir.is_empty();
        let dmax_u = ((ctx.f.dmax / g.res) * crate::field::DQ).floor().min(65000.0) as u16;
        let min_open_d = if fat_net {
            let want = net.r_full.saturating_add((16.0 * crate::field::DQ) as u16);
            want.min(dmax_u.saturating_sub(crate::field::DQ as u16)).max(net.r_full)
        } else {
            net.r_full
        };
        let get_open = |blk: &mut [u32], bx: usize, by: usize| -> u8 {
            let bi = by * tww + bx;
            let cur_b = blk[bi];
            if (cur_b & 0xFFFF_FF00) == blk_gn {
                return (cur_b & 0xFF) as u8;
            }
            let cx = bx0_c + bx as i32;
            let cy = by0_c + by as i32;
            if (cx << 2) < wx0 || (cx << 2) + 3 > wx1 || (cy << 2) < wy0 || (cy << 2) + 3 > wy1
                || cx < 0 || cy < 0 || cx >= cw_i || cy >= ch_i
                || (has_own_fb && ((own_fine_blk[bi >> 6] >> (bi & 63)) & 1 != 0))
                || (gd && {
                    let gi = ((cy << 2) / gsz) as usize * ggw + ((cx << 2) / gsz) as usize;
                    (net.guide[gi >> 6] >> (gi & 63)) & 1 == 0
                })
            {
                blk[bi] = blk_gn;
                return 0;
            }
            let cbi = cy as usize * cw + cx as usize;
            let gbase = cbi * nl;
            let hmask = if has_hist { hist_c[cbi] } else { 0 };
            let mut m = 0u8;
            for l in 0..nl {
                if (allowed_mask >> l) & 1 != 0
                    && coarse_min[gbase + l] >= min_open_d
                    && occ_c_ff[gbase + l].load(Ordering::Relaxed) == 0
                    && (!has_hist || (l < 16 && (hmask & (1u16 << l)) == 0))
                {
                    if fat_net {
                        if cx <= 0 || cy <= 0 || cx + 1 >= cw_i || cy + 1 >= ch_i {
                            continue;
                        }
                        let lbit16 = 1u16 << l;
                        let mut halo_ok = true;
                        'fh: for dy_ in -1..=1i32 {
                            let rbase = (cy + dy_) as usize * cw;
                            for dx_ in -1..=1i32 {
                                if dx_ == 0 && dy_ == 0 {
                                    continue;
                                }
                                let ncbi = rbase + (cx + dx_) as usize;
                                let nb = ncbi * nl + l;
                                if occ_c_ff[nb].load(Ordering::Relaxed) != 0 || (has_hist && (l >= 16 || (hist_c[ncbi] & lbit16) != 0)) {
                                    halo_ok = false;
                                    break 'fh;
                                }
                            }
                        }
                        if !halo_ok {
                            continue;
                        }
                    }
                    m |= 1u8 << l;
                }
            }
            if m != 0 {
                if let Some(nr) = &net.noref {
                    let x4 = (cx << 2) as usize;
                    let y4 = (cy << 2) as usize;
                    for l in 0..nl {
                        if (m >> l) & 1 == 0 {
                            continue;
                        }
                        let nrl = &nr[l];
                        'nr_chk: for dy in 0..4 {
                            let row_c = (y4 + dy) * g.w + x4;
                            for dx in 0..4 {
                                let c2 = row_c + dx;
                                if (nrl[c2 >> 6] >> (c2 & 63)) & 1 != 0 {
                                    m &= !(1u8 << l);
                                    break 'nr_chk;
                                }
                            }
                        }
                    }
                }
            }
            if m != 0 {
                if let Some(eb) = &net.edge {
                    let x4 = (cx << 2) as usize;
                    let y4 = (cy << 2) as usize;
                    'eb_chk: for dy in 0..4 {
                        let row_c = (y4 + dy) * g.w + x4;
                        for dx in 0..4 {
                            let c2 = row_c + dx;
                            if (eb[c2 >> 6] >> (c2 & 63)) & 1 != 0 {
                                m = 0;
                                break 'eb_chk;
                            }
                        }
                    }
                }
            }
            blk[bi] = blk_gn | (m as u32);
            m
        };
        let mut found: Option<usize> = None;
        let mut found_via = false;
        // the budget is one search's (one join of the tree): summed over a net's joins it called a 15-pad net across
        // the whole board G "no path" every round (14 searches, 124 M steps together, each with a path)
        let mut exp_join = 0usize;
        let mut cut = false;
        let mut pocket_dead = false;
        let mut pocket_empty = false;
        // Bounded two-sided (bidirectional, smaller-frontier-first) pocket BFS on exact fine legality supergraph G:
        // uses O(1) direct `s.st` generation stamps (no hash table, zero extra memory). On large/whole-board or hard
        // searches, if EITHER the start side OR the target side empties its exact pocket before meeting the other side
        // or hitting `pocket_cap`, prove unreachability in milliseconds instead of expanding 85-90M A* states.
        let full_board = ww == g.w && wh == g.h;
        let pocket_cap = if no_pocket() || goal_left || geo_cut || s.heap.is_empty() {
            0
        } else if full_board && cost.hard {
            HARD_FULL_POCKET_CAP
        } else if full_board || (cost.hard && wn >= 16_384) {
            POCKET_CAP
        } else if wn >= 65_536 {
            MICRO_POCKET_CAP
        } else {
            0
        };
        if pocket_cap > 0 {
            let typed_rev = net.vpair == 0.0 && ctx.vt.len() > 1;
            let in_edge = |x: i32, y: i32| -> bool {
                net.edge.as_ref().is_some_and(|eb| {
                    let c2 = y as usize * g.w + x as usize;
                    (eb[c2 >> 6] >> (c2 & 63)) & 1 == 1
                })
            };
            let cell_passable = |l: usize, x: i32, y: i32| -> bool {
                if !inwin(x, y) {
                    return false;
                }
                let t = g.t(x as usize, y as usize);
                let sb = state_base(t, nl);
                let Some(nar) = track_ok(t, sb, l, x, y) else { return false };
                let gc = l * n + y as usize * g.w + x as usize;
                if net.is_deep(gc) {
                    return true;
                }
                if !cost.hard {
                    if wall.is_none() {
                        return true;
                    }
                    return if nar {
                        !wall_slot(1, l, x, y)
                    } else if !wall_slot(0, l, x, y) {
                        true
                    } else {
                        net.k_neck != net.k_full && in_nwin(x, y) && net.in_neck(x, y)
                            && fd[sb + (l << 6)].foreign(net.label).min(ctx.f.keep(l, t)) >= net.r_neck
                            && !wall_slot(1, l, x, y)
                    };
                }
                let o = if nar {
                    occ_b(1, t, l, x, y)
                } else {
                    let o0 = occ_b(0, t, l, x, y);
                    if o0 > 0 && net.k_neck != net.k_full && in_nwin(x, y) && net.in_neck(x, y) {
                        let on_ = occ_b(1, t, l, x, y);
                        if on_ < o0 && fd[sb + (l << 6)].foreign(net.label).min(ctx.f.keep(l, t)) >= net.r_neck {
                            on_
                        } else {
                            o0
                        }
                    } else {
                        o0
                    }
                };
                o == 0
            };
            let through_via_ok = |x: i32, y: i32, tcx: usize| -> bool {
                if net.vpair > 0.0 {
                    (0u8..4).any(|d| {
                        let vc = vpair_cells(x, y, d, net.vpair);
                        vc.iter().all(|&(vx, vy)| {
                            vx >= 0 && vy >= 0 && vx < g.w as i32 && vy < g.h as i32
                                && via_ok(vx, vy, &own_vias)
                                && (wall.is_none() || (0..nl).all(|q| !wall_slot(2, q, vx, vy)))
                                && (!cost.hard || {
                                    let vt = g.t(vx as usize, vy as usize);
                                    (0..nl).all(|q| occ_b(2, vt, q, vx, vy) == 0)
                                })
                        })
                    })
                } else {
                    via_ok(x, y, &own_vias)
                        && (wall.is_none() || (0..nl).all(|q| !wall_slot(2, q, x, y)))
                        && (!cost.hard || (0..nl).all(|q| occ_b(2, tcx, q, x, y) == 0))
                }
            };
            let typed_via_ok = |x: i32, y: i32, tcx: usize, sbx: usize, t: usize| -> bool {
                if t == 0 {
                    return through_via_ok(x, y, tcx);
                }
                let (k, r_, _hw, h, lo, hi) = ctx.via_of(net, t);
                if !(ctx.f.hole[tcx] >= h && ctx.f.off_smd(&g, tcx, ctx.vt[t].d / 2.0)
                    && own_vias.iter().all(|&(vx, vy, e)| (((vx - x).pow(2) + (vy - y).pow(2)) as f64) >= (own_c + e) * (own_c + e))
                    && (lo..=hi).all(|l| fd[sbx + ((l as usize) << 6)].foreign(net.label) >= r_)
                    && ctx.f.off_kept(tcx, net.label, r_, ctx.vt[t].top, ctx.vt[t].bottom)
                    && ctx.f.off_pth(tcx, net.label, h))
                {
                    return false;
                }
                if wall.is_some() && (lo..=hi).any(|l| wall_hit(k, l as usize, x, y)) {
                    return false;
                }
                if !cost.hard {
                    return true;
                }
                (lo..=hi).all(|l| st.occ[k][sbx + ((l as usize) << 6)].load(Ordering::Relaxed) == 0)
            };
            let can_via = net.via_mult.is_finite() && nl > 1;
            let gn_f = s.next_gen_keep_tgt();
            let gn_b = s.next_gen_keep_tgt();
            s.fwd_q.clear();
            s.rev_q.clear();
            let mut met = false;
            let mut hit_cap = false;
            let (mut f_head, mut r_head) = (0usize, 0usize);
            {
                // Seed forward queue from all valid start cells currently in heap
                for &entry in s.heap.entries() {
                    let k_u32 = entry as u32;
                    let kk = k_u32 as usize;
                    if s.st[kk].is_tgt() {
                        met = true;
                        break;
                    }
                    if !s.st[kk].is_gen(gn_f) {
                        s.st[kk].set_gen(gn_f);
                        s.fwd_q.push(k_u32);
                    }
                }
                // Seed reverse queue from all target cells that can be entered in G (cell_passable)
                if !met {
                    let ntgt = s.tgt_cells.len();
                    for ti in 0..ntgt {
                        let k_u32 = s.tgt_cells[ti].0;
                        let kk = k_u32 as usize;
                        if s.st[kk].is_gen(gn_f) {
                            met = true;
                            break;
                        }
                        if s.st[kk].is_gen(gn_b) {
                            continue;
                        }
                        let (cl, _, _, _, _, _, x, y, _) = decode_k(&s.slot_xy, kk);
                        if cell_passable(cl, x, y) {
                            s.st[kk].set_gen(gn_b);
                            s.rev_q.push(k_u32);
                            if s.fwd_q.len() + s.rev_q.len() >= pocket_cap {
                                hit_cap = true;
                                break;
                            }
                        }
                    }
                }
                // Smaller-frontier-first alternating BFS
                while !met && !hit_cap && f_head < s.fwd_q.len() && r_head < s.rev_q.len() {
                    let f_rem = s.fwd_q.len() - f_head;
                    let r_rem = s.rev_q.len() - r_head;
                    if f_rem <= r_rem {
                        // Expand forward side
                        let uk = s.fwd_q[f_head] as usize;
                        f_head += 1;
                        let (cl, _, _, _, _, _, x, y, _) = decode_k(&s.slot_xy, uk);
                        for &(dx, dy) in DIRS.iter() {
                            let (vx, vy) = (x + dx, y + dy);
                            if !inwin(vx, vy) {
                                continue;
                            }
                            if let Some(vk) = loc_get(s, cl, vx, vy) {
                                if s.st[vk].is_gen(gn_f) {
                                    continue;
                                }
                            }
                            if !in_edge(vx, vy) && cell_passable(cl, vx, vy) {
                                let vk = loc_mut(s, cl, vx, vy);
                                if s.st[vk].is_gen(gn_b) || s.st[vk].is_tgt() {
                                    met = true;
                                    break;
                                }
                                s.st[vk].set_gen(gn_f);
                                s.fwd_q.push(vk as u32);
                                if s.fwd_q.len() + s.rev_q.len() >= pocket_cap {
                                    hit_cap = true;
                                    break;
                                }
                            }
                        }
                        if !met && !hit_cap && can_via {
                            let other_l = (net.lmask & (u32::MAX >> (32 - nl)) & !(1u32 << cl)) != 0;
                            if other_l {
                                let tcx = g.t(x as usize, y as usize);
                                let sbx = state_base(tcx, nl);
                                let base_vok = if typed_rev { true } else { through_via_ok(x, y, tcx) };
                                if base_vok {
                                    let uk_l0 = uk - (cl << 6);
                                    for ol in 0..nl {
                                        if ol == cl || (net.lmask >> ol) & 1 == 0 {
                                            continue;
                                        }
                                        let vk = uk_l0 + (ol << 6);
                                        if s.st[vk].is_gen(gn_f) {
                                            continue;
                                        }
                                        if typed_rev {
                                            let vt_idx = ctx.via_t(net, cl as u8, ol as u8);
                                            if !typed_via_ok(x, y, tcx, sbx, vt_idx) {
                                                continue;
                                            }
                                        }
                                        if cell_passable(ol, x, y) {
                                            if s.st[vk].is_gen(gn_b) || s.st[vk].is_tgt() {
                                                met = true;
                                                break;
                                            }
                                            s.st[vk].set_gen(gn_f);
                                            s.fwd_q.push(vk as u32);
                                            if s.fwd_q.len() + s.rev_q.len() >= pocket_cap {
                                                hit_cap = true;
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        // Expand reverse side
                        let vk = s.rev_q[r_head] as usize;
                        r_head += 1;
                        let (cl, _, _, _, _, _, x, y, _) = decode_k(&s.slot_xy, vk);
                        // Planar predecessors (forward u -> v requires !in_edge(v) and cell_passable(v))
                        if !in_edge(x, y) {
                            for &(dx, dy) in DIRS.iter() {
                                let (ux, uy) = (x - dx, y - dy);
                                if !inwin(ux, uy) {
                                    continue;
                                }
                                if let Some(uk) = loc_get(s, cl, ux, uy) {
                                    if s.st[uk].is_gen(gn_f) {
                                        met = true;
                                        break;
                                    }
                                    if s.st[uk].is_gen(gn_b) {
                                        continue;
                                    }
                                }
                                if cell_passable(cl, ux, uy) {
                                    let uk = loc_mut(s, cl, ux, uy);
                                    s.st[uk].set_gen(gn_b);
                                    s.rev_q.push(uk as u32);
                                    if s.fwd_q.len() + s.rev_q.len() >= pocket_cap {
                                        hit_cap = true;
                                        break;
                                    }
                                }
                            }
                        }
                        // Via predecessors (forward u=(ol,x,y) -> v=(cl,x,y) requires cl in lmask)
                        if !met && !hit_cap && can_via && (net.lmask >> cl) & 1 != 0 {
                            let tcx = g.t(x as usize, y as usize);
                            let sbx = state_base(tcx, nl);
                            let base_vok = if typed_rev { true } else { through_via_ok(x, y, tcx) };
                            if base_vok {
                                let vk_l0 = vk - (cl << 6);
                                for ol in 0..nl {
                                    if ol == cl {
                                        continue;
                                    }
                                    let uk = vk_l0 + (ol << 6);
                                    if s.st[uk].is_gen(gn_f) {
                                        met = true;
                                        break;
                                    }
                                    if s.st[uk].is_gen(gn_b) {
                                        continue;
                                    }
                                    if typed_rev {
                                        let vt_idx = ctx.via_t(net, ol as u8, cl as u8);
                                        if !typed_via_ok(x, y, tcx, sbx, vt_idx) {
                                            continue;
                                        }
                                    }
                                    if cell_passable(ol, x, y) {
                                        s.st[uk].set_gen(gn_b);
                                        s.rev_q.push(uk as u32);
                                        if s.fwd_q.len() + s.rev_q.len() >= pocket_cap {
                                            hit_cap = true;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !met && !hit_cap && (f_head == s.fwd_q.len() || r_head == s.rev_q.len()) {
                // One side's exact frontier emptied without meeting the other: proven unreachable!
                let rev_emptied = r_head == s.rev_q.len();
                pocket_dead = true;
                pocket_empty = rev_emptied && s.rev_q.is_empty();
                s.pocket_dead = true;
                expanded += s.fwd_q.len() + s.rev_q.len();
                let pad_p = 1 + net.vpair.ceil() as i32;
                let (mut px0, mut py0, mut px1, mut py1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                let mut note_k = |k_u32: u32| {
                    let (_, _, _, _, _, _, x, y, _) = decode_k(&s.slot_xy, k_u32 as usize);
                    px0 = px0.min(x);
                    py0 = py0.min(y);
                    px1 = px1.max(x);
                    py1 = py1.max(y);
                };
                if rev_emptied {
                    for &vk in &s.rev_q { note_k(vk); }
                    for &(tk, _) in &s.tgt_cells { note_k(tk); }
                    gn = gn_b;
                } else {
                    for &uk in &s.fwd_q { note_k(uk); }
                    gn = gn_f;
                }
                if px0 <= px1 {
                    let pbb = (
                        (px0 - pad_p).max(wx0),
                        (py0 - pad_p).max(wy0),
                        (px1 + pad_p).min(wx1),
                        (py1 + pad_p).min(wy1),
                    );
                    touched_bb = merge_bb(touched_bb, pbb);
                } else {
                    touched_bb = merge_bb(touched_bb, win);
                }
                s.fwd_q.clear();
                s.rev_q.clear();
            } else {
                // Reachable or hit cap: restore A* generation on the exact valid start cells in s.heap.v
                touched_bb = merge_bb(touched_bb, win);
                s.fwd_q.clear();
                s.rev_q.clear();
                gn = s.next_gen_keep_tgt();
                let has_sd = !net.src_dir.is_empty();
                let (sc, sv) = if has_sd {
                    let sd = net.src_dir[tree_isl];
                    if sd < 8 { (sd, sd) } else { (CODE_SRC, VD_NONE) }
                } else {
                    (CODE_SRC, VD_NONE)
                };
                let srun = if has_sd { net.vstraight.min(127) } else { 0 };
                let ssince = if has_sd { 0 } else { 255 };
                for &entry in s.heap.entries() {
                    let pk = (entry as u32) as usize;
                    s.st[pk].set(0.0, gn, sc, sv, ssince);
                    if has_sd {
                        s.run[pk] = srun;
                    }
                }
            }
        } else {
            touched_bb = merge_bb(touched_bb, win);
        }
        let typed = net.vpair == 0.0 && ctx.vt.len() > 1;
        let min_vbase = {
            let base = if typed {
                ctx.vt.iter().map(|v| ctx.via_cost * v.cost * net.via_mult).fold(f32::INFINITY, f32::min)
            } else {
                ctx.via_cost * net.via_mult
            };
            if net.attract_v.is_empty() { base } else { base * ATTRACT_F }
        };
        let min_voff = net.via_plan.as_ref().map_or(0.0, |z| z.0.values().copied().fold(z.1, f32::min));
        let lmask_all = net.lmask & (u32::MAX >> (32 - nl));
        let min_af = if net.attract.is_empty() { 1.0f32 } else { ATTRACT_F };
        let fat = !net.src_dir.is_empty();
        let min_bm = if fat {
            8.0f32
        } else if !net.attract.is_empty() && !net.attract_core.is_empty() && ctx.bend45 > 0.0 {
            (CORE_BEND / ctx.bend45).min(ATTRACT_F)
        } else {
            min_af
        };
        while !pocket_dead {
            let Some(key) = s.heap.pop() else { break };
            let k_u32 = key as u32;
            if k_u32 & TERM != 0 {
                found = Some((k_u32 & !TERM) as usize);
                found_via = true;
                break;
            }
            let k = k_u32 as usize;
            let pk = k;
            let st_k = s.st[pk];
            // stale entry? (already expanded at current or better g; re-opening clears CLOSED_BIT)
            if st_k.is_closed() {
                continue;
            }
            if let Some(nk_next) = s.heap.peek_k() {
                if nk_next & TERM == 0 {
                    let ni = nk_next as usize;
                    if ni < s.st.len() {
                        prefetch_read(s.st.as_ptr().wrapping_add(ni));
                    }
                }
            }
            s.st[pk].set_closed();
            let (l, slot, tx, ty, bx, by, x, y, sub) = decode_k(&s.slot_xy, k);
            let gk = st_k.g;
            expanded += 1;
            exp_join += 1;
            if exp_join > ctx.max_expand {
                // not proven, but the why report below still says which groups stayed open and how near the search came
                BUDGET_ENDS.fetch_add(1, Ordering::Relaxed);
                cut = true;
                break;
            }
            if st_k.is_tgt() {
                found = Some(k);
                break;
            }
            let code = st_k.code();
            let since = st_k.since();
            let vdk = st_k.vd();
            let cl = l;
            let runk = if fat { s.run[pk] } else { 0 };
            let (pv, cnt) = (runk & 0x80 != 0, runk & 0x7F);
            let prev_dir = if code < 16 { code & 7 } else { VD_NONE };
            let mut coarse_only = false;
            if use_coarse && sub == sub_c {
                let lbit = 1u8 << cl;
                let (o00, o10, o01, o11, any_open, all_open) = if sub_c == 0 {
                    let o11 = (get_open(&mut s.blk, bx, by) & lbit) != 0;
                    let o01 = bx > 0 && (get_open(&mut s.blk, bx - 1, by) & lbit) != 0;
                    let o10 = by > 0 && (get_open(&mut s.blk, bx, by - 1) & lbit) != 0;
                    let o00 = bx > 0 && by > 0 && (get_open(&mut s.blk, bx - 1, by - 1) & lbit) != 0;
                    (o00, o10, o01, o11, o00 || o10 || o01 || o11, o00 && o10 && o01 && o11)
                } else {
                    let cur_o = (get_open(&mut s.blk, bx, by) & lbit) != 0;
                    let all_9 = cur_o && bx > 0 && by > 0 && bx + 1 < tww && by + 1 < twh && {
                        let mut ok = true;
                        'blk9: for dy_ in -1..=1i32 {
                            for dx_ in -1..=1i32 {
                                if (get_open(&mut s.blk, (bx as i32 + dx_) as usize, (by as i32 + dy_) as usize) & lbit) == 0 {
                                    ok = false;
                                    break 'blk9;
                                }
                            }
                        }
                        ok
                    };
                    (false, false, false, false, cur_o, all_9)
                };
                if any_open {
                    coarse_only = all_open && !(fat && pv && cnt < net.vstraight);
                    let base_c = ctx.layer_cost[cl] * net.length_cost;
                    for (d, &(dx, dy)) in DIRS.iter().enumerate() {
                        if fat && pv && cnt < net.vstraight && vdk != VD_NONE && d as u8 != vdk {
                            continue;
                        }
                        let mid_ok = if sub_c == 0 {
                            match (dx < 0, dy < 0) {
                                (true, true) => o00,
                                (false, true) => o10,
                                (true, false) => o01,
                                (false, false) => o11,
                            }
                        } else {
                            let mut ok = true;
                            for s_ in 1..=3 {
                                let (mx, my) = (x + s_ * dx, y + s_ * dy);
                                if !inwin(mx, my) {
                                    ok = false;
                                    break;
                                }
                                let mbx = ((mx >> 2) - bx0_c) as usize;
                                let mby = ((my >> 2) - by0_c) as usize;
                                if (get_open(&mut s.blk, mbx, mby) & lbit) == 0 {
                                    ok = false;
                                    break;
                                }
                            }
                            ok
                        };
                        if !mid_ok {
                            continue;
                        }
                        let turn = if prev_dir < 8 {
                            let t = (d as i32 - prev_dir as i32) & 7;
                            let t = t.min(8 - t);
                            if t >= 3 {
                                continue;
                            }
                            t
                        } else {
                            0
                        };
                        let (nx, ny) = (x + (dx << 2), y + (dy << 2));
                        if !inwin(nx, ny) {
                            continue;
                        }
                        let nbx = (bx as i32 + dx) as usize;
                        let nby = (by as i32 + dy) as usize;
                        let step_len = if dx != 0 && dy != 0 { 1.41421356f32 } else { 1.0f32 };
                        let sc = step_len * base_c;
                        let mut min_ng = gk + 3.0 * sc + sc * min_af;
                        if turn == 1 {
                            min_ng += ctx.bend45 * min_bm;
                        } else if turn == 2 {
                            min_ng += ctx.bend90 * min_bm;
                        }
                        let ntx = nbx >> 1;
                        let nty = nby >> 1;
                        let nsub_b = ((nby & 1) << 1) | (nbx & 1);
                        let existing_nk = if SPARSE {
                            if ntx == tx && nty == ty {
                                Some(((slot * nl + cl) << 6) | (nsub_b << 4) | sub_c)
                            } else {
                                let dslot = s.tile_dir[nty * mww + ntx];
                                if dslot != u32::MAX {
                                    Some((((dslot as usize) * nl + cl) << 6) | (nsub_b << 4) | sub_c)
                                } else {
                                    None
                                }
                            }
                        } else {
                            Some((((nty * mww + ntx) * nl + cl) << 6) | (nsub_b << 4) | sub_c)
                        };
                        if let Some(nk) = existing_nk {
                            let st_n = s.st[nk];
                            if st_n.is_gen(gn) && st_n.g <= min_ng {
                                continue;
                            }
                        }
                        let dest_open = nbx < tww && nby < twh && (get_open(&mut s.blk, nbx, nby) & lbit) != 0;
                        let (dest_o, dest_h, dest_narrow, dest_noref, dest_af) = if dest_open {
                            (0u8, 0.0f32, false, false, 1.0f32)
                        } else {
                            if let Some(eb) = &net.edge {
                                let c2 = ny as usize * g.w + nx as usize;
                                if (eb[c2 >> 6] >> (c2 & 63)) & 1 == 1 {
                                    continue;
                                }
                            }
                            let t = g.t(nx as usize, ny as usize);
                            let sb = state_base(t, nl);
                            let Some(nar) = track_ok(t, sb, cl, nx, ny) else { continue };
                            let gc = cl * n + ny as usize * g.w + nx as usize;
                            let (mut o, narrow) = if nar {
                                (occ_b(1, t, cl, nx, ny), true)
                            } else {
                                let o0 = occ_b(0, t, cl, nx, ny);
                                let w0 = wall_slot(0, cl, nx, ny);
                                if (o0 > 0 || w0) && net.k_neck != net.k_full && in_nwin(nx, ny) && net.in_neck(nx, ny) {
                                    let on_ = occ_b(1, t, cl, nx, ny);
                                    let w1 = wall_slot(1, cl, nx, ny);
                                    if ((w0 && !w1) || (!w0 && !w1 && on_ < o0)) && fd[sb + (cl << 6)].foreign(net.label).min(ctx.f.keep(cl, t)) >= net.r_neck {
                                        (on_, true)
                                    } else {
                                        (o0, false)
                                    }
                                } else {
                                    (o0, false)
                                }
                            };
                            if o > 0 {
                                if net.is_deep(gc) {
                                    o = 0;
                                } else if cost.hard || wall_slot(if narrow { 1 } else { 0 }, cl, nx, ny) {
                                    continue;
                                }
                            } else if wall.is_some() && wall_slot(if narrow { 1 } else { 0 }, cl, nx, ny) && !net.is_deep(gc) {
                                continue;
                            }
                            let dn = net.noref.as_ref().is_some_and(|nr| {
                                let c2 = ny as usize * g.w + nx as usize;
                                (nr[cl][c2 >> 6] >> (c2 & 63)) & 1 == 1
                            });
                            let af = if net.attract.is_empty() || !net.attract.contains(&(gc as u64)) {
                                1.0
                            } else if net.attract_core.is_empty() || net.attract_core.contains(&(gc as u64)) {
                                ATTRACT_F
                            } else {
                                ATTRACT_BAND
                            };
                            (o, st.h_at(nx, ny, cl, sb + (cl << 6)), narrow, dn, af)
                        };
                        let mut dest_sc = if dest_narrow { sc * (1.0 + net.neck_cost) } else { sc };
                        if dest_noref {
                            dest_sc *= 1.0 + ctx.ref_penalty;
                        }
                        dest_sc *= dest_af;
                        let mut ng = gk + 3.0 * sc + dest_sc + net.pres_scale * (cost.pres * dest_o as f32 + dest_h);
                        if turn > 0 {
                            let bm = if fat {
                                8.0
                            } else if dest_af == ATTRACT_F && !net.attract_core.is_empty() && ctx.bend45 > 0.0 {
                                (CORE_BEND / ctx.bend45).min(dest_af)
                            } else {
                                dest_af
                            };
                            if turn == 1 {
                                ng += ctx.bend45 * bm;
                            } else if turn == 2 {
                                ng += ctx.bend90 * bm;
                            }
                        }
                        let nk = match existing_nk {
                            Some(nk) => nk,
                            None => {
                                let nslot = s.slot_of(nty * mww + ntx, ntx, nty, nl, fat);
                                ((nslot * nl + cl) << 6) | (nsub_b << 4) | sub_c
                            }
                        };
                        if !s.st[nk].is_gen(gn) || ng < s.st[nk].g {
                            s.st[nk].set(ng, gn, 8 + d as u8, d as u8, since.saturating_add(4));
                            if fat {
                                let nc = if vdk == d as u8 { (cnt + 4).min(127) } else { 4 };
                                s.run[nk] = if pv && nc < net.vstraight { 0x80 | nc } else { nc };
                            }
                            s.heap.push(hk(((ng + hfun(nx, ny)) * FQ) as u32, nk as u32));
                        }
                    }
                }
            }
            if !coarse_only {
                let lbit = 1u8 << cl;
                let fat_snap = fat && (pv || since <= net.vstraight.saturating_add(4));
                let cl_cost = ctx.layer_cost[cl];
                let min_orth = ((1.0f32 * cl_cost) * net.length_cost) * min_af;
                let min_diag = ((1.41421356f32 * cl_cost) * net.length_cost) * min_af;
                let b_tx = (x as usize) >> 3;
                let b_ty = (y as usize) >> 3;
                let b_tile = b_ty * g.tw() + b_tx;
                let b_t0 = b_tile << 6;
                let b_sb0 = (b_tile * nl) << 6;
                for (d, &(dx, dy)) in DIRS.iter().enumerate() {
                    if fat && pv && cnt < net.vstraight && vdk != VD_NONE && d as u8 != vdk {
                        continue; // straight on for vstraight cells after a via pair
                    }
                    let turn = if prev_dir < 8 {
                        let t = (d as i32 - prev_dir as i32) & 7;
                        let t = t.min(8 - t);
                        if t >= 3 {
                            continue;
                        }
                        t
                    } else {
                        0
                    };
                    let (nx, ny) = (x + dx, y + dy);
                    if !inwin(nx, ny) {
                        continue;
                    }
                    let is_diag = dx != 0 && dy != 0;
                    let mut min_ng = gk + if is_diag { min_diag } else { min_orth };
                    if turn == 1 {
                        min_ng += ctx.bend45 * min_bm;
                    } else if turn == 2 {
                        min_ng += ctx.bend90 * min_bm;
                    }
                    let ntx = ((nx >> 3) - mx0) as usize;
                    let nty = ((ny >> 3) - my0) as usize;
                    let nsub_b = ((((ny >> 2) & 1) << 1) | ((nx >> 2) & 1)) as usize;
                    let nsub_f = (nsub_b << 4) | (((ny & 3) as usize) << 2) | (nx & 3) as usize;
                    let existing_nk = if SPARSE {
                        if ntx == tx && nty == ty {
                            Some(((slot * nl + cl) << 6) | nsub_f)
                        } else {
                            let dslot = s.tile_dir[nty * mww + ntx];
                            if dslot != u32::MAX {
                                Some((((dslot as usize) * nl + cl) << 6) | nsub_f)
                            } else {
                                None
                            }
                        }
                    } else {
                        Some((((nty * mww + ntx) * nl + cl) << 6) | nsub_f)
                    };
                    let existing_st = if let Some(pn) = existing_nk {
                        let st_n = s.st[pn];
                        if st_n.is_gen(gn) && st_n.g <= min_ng {
                            continue;
                        }
                        Some((pn, st_n))
                    } else {
                        None
                    };
                    if use_coarse && !fat_snap && ((nx & 3) != ox || (ny & 3) != oy) {
                        let nbx = ((nx >> 2) - bx0_c) as usize;
                        let nby = ((ny >> 2) - by0_c) as usize;
                        if (get_open(&mut s.blk, nbx, nby) & lbit) != 0 {
                            let border = if sub_c == 0 {
                                let rx = nx & 3;
                                let ry = ny & 3;
                                (rx == 0 && (nbx == 0 || (get_open(&mut s.blk, nbx - 1, nby) & lbit) == 0))
                                    || (rx == 3 && (nbx + 1 >= tww || (get_open(&mut s.blk, nbx + 1, nby) & lbit) == 0))
                                    || (ry == 0 && (nby == 0 || (get_open(&mut s.blk, nbx, nby - 1) & lbit) == 0))
                                    || (ry == 3 && (nby + 1 >= twh || (get_open(&mut s.blk, nbx, nby + 1) & lbit) == 0))
                            } else {
                                nbx == 0 || nbx + 1 >= tww || nby == 0 || nby + 1 >= twh
                                    || (get_open(&mut s.blk, nbx - 1, nby) & lbit) == 0
                                    || (get_open(&mut s.blk, nbx + 1, nby) & lbit) == 0
                                    || (get_open(&mut s.blk, nbx, nby - 1) & lbit) == 0
                                    || (get_open(&mut s.blk, nbx, nby + 1) & lbit) == 0
                            };
                            if !border {
                                continue;
                            }
                        }
                    }
                    // a pair plan keeps off the board's edge band (NetR.edge): a rule, not a price - a price lost against
                    // the other plans' cells when all of them negotiated
                    if let Some(eb) = &net.edge {
                        let c2 = ny as usize * g.w + nx as usize;
                        if (eb[c2 >> 6] >> (c2 & 63)) & 1 == 1 {
                            continue;
                        }
                    }
                    let nb_tx = (nx as usize) >> 3;
                    let nb_ty = (ny as usize) >> 3;
                    let b_sub = (((ny as usize) & 7) << 3) | ((nx as usize) & 7);
                    let (t, sb) = if nb_tx == b_tx && nb_ty == b_ty {
                        (b_t0 | b_sub, b_sb0 | b_sub)
                    } else {
                        let nt = nb_ty * g.tw() + nb_tx;
                        ((nt << 6) | b_sub, ((nt * nl) << 6) | b_sub)
                    };
                    let Some(nar) = track_ok(t, sb, cl, nx, ny) else { continue };
                    let gc = cl * n + ny as usize * g.w + nx as usize;
                    let (mut o, narrow) = if nar {
                        (occ_b(1, t, cl, nx, ny), true)
                    } else {
                        let o0 = occ_b(0, t, cl, nx, ny);
                        let w0 = wall_slot(0, cl, nx, ny);
                        if (o0 > 0 || w0) && net.k_neck != net.k_full && in_nwin(nx, ny) && net.in_neck(nx, ny) {
                            // narrower copper clears a neighbour in the neck zone
                            let on_ = occ_b(1, t, cl, nx, ny);
                            let w1 = wall_slot(1, cl, nx, ny);
                            if ((w0 && !w1) || (!w0 && !w1 && on_ < o0)) && fd[sb + (cl << 6)].foreign(net.label).min(ctx.f.keep(cl, t)) >= net.r_neck {
                                (on_, true)
                            } else {
                                (o0, false)
                            }
                        } else {
                            (o0, false)
                        }
                    };
                    if o > 0 {
                        if net.is_deep(gc) {
                            o = 0;
                        } else if cost.hard || wall_slot(if narrow { 1 } else { 0 }, cl, nx, ny) {
                            continue;
                        }
                    } else if wall.is_some() && wall_slot(if narrow { 1 } else { 0 }, cl, nx, ny) && !net.is_deep(gc) {
                        continue;
                    }
                    let mut step = if is_diag { 1.41421356f32 } else { 1.0f32 };
                    // a step at the neck costs as much more as the copper is narrower, for a net that carries current
                    // (neck_cost). Inside a net's neck zone the neck was free: the way hugged whatever it passed at neck
                    // width instead of keeping its width a little farther out, and took a narrow gap over a wide way round
                    if narrow {
                        step *= 1.0 + net.neck_cost;
                    }
                    if let Some(nr) = &net.noref {
                        let c2 = ny as usize * g.w + nx as usize;
                        if (nr[cl][c2 >> 6] >> (c2 & 63)) & 1 == 1 {
                            step *= 1.0 + ctx.ref_penalty;
                        }
                    }
                    let af = if net.attract.is_empty() || !net.attract.contains(&(gc as u64)) {
                        1.0
                    } else if net.attract_core.is_empty() || net.attract_core.contains(&(gc as u64)) {
                        ATTRACT_F
                    } else {
                        ATTRACT_BAND
                    };
                    let mut ng = gk + step * cl_cost * net.length_cost * af
                        + net.pres_scale * (cost.pres * o as f32 + st.h_at(nx, ny, cl, sb + (cl << 6)));
                    if turn > 0 {
                        let bm = if fat {
                            8.0
                        } else if af == ATTRACT_F && !net.attract_core.is_empty() && ctx.bend45 > 0.0 {
                            (CORE_BEND / ctx.bend45).min(af)
                        } else {
                            af
                        };
                        if turn == 1 {
                            ng += ctx.bend45 * bm;
                        } else if turn == 2 {
                            ng += ctx.bend90 * bm;
                        }
                    }
                    let (pn, better) = match existing_st {
                        Some((pn, st_n)) => (pn, !st_n.is_gen(gn) || ng < st_n.g),
                        None => {
                            let nslot = s.slot_of(nty * mww + ntx, ntx, nty, nl, fat);
                            (((nslot * nl + cl) << 6) | nsub_f, true)
                        }
                    };
                    if better {
                        s.st[pn].set(ng, gn, d as u8, d as u8, since.saturating_add(1));
                        if fat {
                            let nc = if vdk == d as u8 { (cnt + 1).min(127) } else { 1 };
                            s.run[pn] = if pv && nc < net.vstraight { 0x80 | nc } else { nc };
                        }
                        s.heap.push(hk(((ng + hfun(nx, ny)) * FQ) as u32, pn as u32));
                    }
                }
            }
            // via (not straight after another via, not from a source cell of a pad without room)
            if goal_left && net.via_mult.is_finite() && since as u32 >= gap_steps && in_goal(x, y) && via_ok(x, y, &own_vias) {
                let tcx = g.t(x as usize, y as usize);
                let sbx = state_base(tcx, nl);
                let vw = wall.is_some() && (0..nl).any(|q| wall_slot(2, q, x, y));
                let vo: u32 = (0..nl).map(|q| occ_b(2, tcx, q, x, y) as u32).sum();
                if !vw && !(cost.hard && vo > 0) {
                    let vh: f32 = st.h_sum_at(x, y, 0, nl, sbx) / nl as f32;
                    let ng = gk + ctx.via_cost * net.via_mult + net.pres_scale * (cost.pres * vo as f32 + vh);
                    s.heap.push(hk((ng * FQ) as u32, k as u32 | TERM));
                }
            }
            // a via's own cells are checked only where a via may go at all (and another layer is allowed)
            let other_mask = lmask_all & !(1u32 << cl);
            let via_time = other_mask != 0 && net.via_mult.is_finite() && since as u32 >= gap_steps && (net.vpair == 0.0 || (vdk != VD_NONE && !pv && cnt >= net.vstraight));
            if via_time {
                let (vca, vcn) = if net.vpair > 0.0 && vdk != VD_NONE { (vpair_cells(x, y, vdk, net.vpair), 2) } else { ([(x, y), (x, y)], 1) };
                let vcells = &vca[..vcn];
                let vcells_ok = vcells.iter().all(|&(vx, vy)| vx >= 0 && vy >= 0 && vx < g.w as i32 && vy < g.h as i32
                    && via_ok(vx, vy, &own_vias)
                    && (wall.is_none() || (0..nl).all(|q| !wall_slot(2, q, vx, vy))));
                if vcells_ok || typed {
                    let k_l0 = k - (cl << 6);
                    let g_lb = (gk + min_vbase) + min_voff;
                    let mut need_ol = 0u32;
                    let mut rem = other_mask;
                    while rem != 0 {
                        let ol = rem.trailing_zeros() as usize;
                        rem &= rem - 1;
                        let st_o = s.st[k_l0 + (ol << 6)];
                        if !(fat && st_o.is_tgt()) && (!st_o.is_gen(gn) || g_lb < st_o.g) {
                            need_ol |= 1u32 << ol;
                        }
                    }
                    if need_ol != 0 {
                        let tcx = g.t(x as usize, y as usize);
                        let sbx = state_base(tcx, nl);
                        // other via types (blind / buried / micro: spec via_types): legal where their own span is clear
                        let mut tcache: [Option<Option<(u32, f32)>>; 8] = [None; 8]; // ctx.vt: at most 8 (main.rs via_types)
                        let mut typed_ok = |t: usize| -> Option<(u32, f32)> {
                            if let Some(r) = tcache[t] {
                                return r;
                            }
                            let (k, r_, _hw, h, lo, hi) = ctx.via_of(net, t);
                            let ok = ctx.f.hole[tcx] >= h && ctx.f.off_smd(&g, tcx, ctx.vt[t].d / 2.0)
                                && own_vias.iter().all(|&(vx, vy, e)| (((vx - x).pow(2) + (vy - y).pow(2)) as f64) >= (own_c + e) * (own_c + e))
                                && (lo..=hi).all(|l| fd[sbx + ((l as usize) << 6)].foreign(net.label) >= r_)
                                && ctx.f.off_kept(tcx, net.label, r_, ctx.vt[t].top, ctx.vt[t].bottom)
                                && ctx.f.off_pth(tcx, net.label, h)
                                && (wall.is_none() || (lo..=hi).all(|l| !wall_hit(k, l as usize, x, y)));
                            let res_ = if ok {
                                let vo: u32 = (lo..=hi).map(|l| {
                                    let v = st.occ[k][sbx + ((l as usize) << 6)].load(Ordering::Relaxed);
                                    // the own last route's via (own_bits slot 2 is the through class: subtract only for it)
                                    if t == 0 { occ_b(2, tcx, l as usize, x, y) as u32 } else { v as u32 }
                                }).sum();
                                let vh: f32 = st.h_sum_at(x, y, lo as usize, hi as usize + 1, sbx) / (hi - lo + 1) as f32;
                                Some((vo, vh))
                            } else {
                                None
                            };
                            tcache[t] = Some(res_);
                            res_
                        };
                        let cc = y as usize * g.w + x as usize;
                        let (vo, vh) = if vcells_ok {
                            let vo: u32 = if !typed && cost.hard {
                                u32::from(vcells.iter().any(|&(vx, vy)| {
                                    let vt = g.t(vx as usize, vy as usize);
                                    (0..nl).any(|q| occ_b(2, vt, q, vx, vy) > 0)
                                }))
                            } else {
                                vcells.iter().map(|&(vx, vy)| {
                                    let vt = g.t(vx as usize, vy as usize);
                                    (0..nl).map(|q| occ_b(2, vt, q, vx, vy) as u32).sum::<u32>()
                                }).sum()
                            };
                            let vh: f32 = if !typed && cost.hard && vo > 0 {
                                0.0
                            } else {
                                vcells.iter().map(|&(vx, vy)| {
                                    let sb2 = state_base(g.t(vx as usize, vy as usize), nl);
                                    st.h_sum_at(vx, vy, 0, nl, sb2)
                                }).sum::<f32>() / nl as f32
                            };
                            (vo, vh)
                        } else {
                            (0, 0.0)
                        };
                        if typed || !(cost.hard && vo > 0) {
                            let mut rem_ol = need_ol;
                            while rem_ol != 0 {
                                let ol = rem_ol.trailing_zeros() as usize;
                                rem_ol &= rem_ol - 1;
                                // the via this hop takes, its occupancy and history, its price
                                let (vo, vh, vcost) = if typed {
                                    let t = ctx.via_t(net, cl as u8, ol as u8);
                                    let Some((tvo, tvh)) = (if t == 0 { if vcells_ok { Some((vo, vh)) } else { None } } else { typed_ok(t) }) else { continue };
                                    if cost.hard && tvo > 0 {
                                        continue;
                                    }
                                    (tvo, tvh, ctx.via_cost * ctx.vt[t].cost * net.via_mult)
                                } else {
                                    (vo, vh, ctx.via_cost * net.via_mult)
                                };
                                let Some(nar) = track_ok(tcx, sbx, ol, x, y) else { continue };
                                let gc = sbx + (ol << 6);
                                let o = if nar { occ_b(1, tcx, ol, x, y) } else { occ_b(0, tcx, ol, x, y) };
                                if (cost.hard && o > 0) || wall_slot(if nar { 1 } else { 0 }, ol, x, y) {
                                    continue;
                                }
                                let vf = if !net.attract_v.is_empty() && net.attract_v.contains(&(cc as u64)) { ATTRACT_F } else { 1.0 };
                                let voff = net.via_plan.as_ref().map_or(0.0, |z| z.0.get(&(cc as u64)).copied().unwrap_or(z.1));
                                let ng = gk + vcost * vf + voff + net.pres_scale * (cost.pres * (vo as f32 + o as f32) + vh + st.h_at(x, y, ol, gc));
                                let nk = k_l0 + (ol << 6);
                                let pn = nk;
                                if !s.st[pn].is_gen(gn) || ng < s.st[pn].g {
                                    s.st[pn].set(ng, gn, 16 + cl as u8, vdk, 0);
                                    if fat {
                                        s.run[pn] = 0x80;
                                    }
                                    s.heap.push(hk(((ng + hfun(x, y)) * FQ) as u32, nk as u32));
                                }
                            }
                        }
                    }
                }
            }
        }
        let Some(end) = found else {
            // Suppress WHY during coarse attempt unless reverse-pocket already proved the exact fine graph disconnected.
            if (!use_coarse || pocket_dead) && ww == g.w && wh == g.h && ctx.why.as_ref().is_some_and(|l| l.is_empty() || l.iter().any(|q| q == &net.name))
                && WHY_OFF.load(Ordering::Relaxed) == 0
                && WHY_DONE.lock().unwrap().insert(format!("{}{}", net.name, if cost.hard { " with walls" } else { "" }))
            {
                let reached = |l: usize, x: i32, y: i32| loc_get(s, l, x, y).is_some_and(|qk| s.st[qk].is_gen(gn));
                super::why::report_no_path(
                    ctx, net, cost.hard, cut, geo_cut, pocket_dead, pocket_empty, expanded, own_c,
                    isl, &live, &joined, &tree, &own_vias, &off_list,
                    &reached, &track_ok, &via_ok, &occ_b, &in_nwin,
                );
            }
            s.expanded = if cut { expanded.max(ctx.max_expand + 1) } else { expanded };
            s.touched_bb = touched_bb;
            return None;
        };
        // trace back
        let mut path: Vec<Node> = Vec::new();
        let mut k = end;
        loop {
            let (l, _, _, _, _, _, x, y, _) = decode_k(&s.slot_xy, k);
            let code = s.st[k].code();
            path.push(Node { l: l as u8, x, y, narrow: false });
            if code == CODE_SRC || s.st[k].g == 0.0 {
                break;
            }
            k = if code < 8 {
                let (dx, dy) = DIRS[code as usize];
                loc_get(s, l, x - dx, y - dy).unwrap()
            } else if code < 16 {
                let (dx, dy) = DIRS[(code - 8) as usize];
                for s_ in 1..4 {
                    path.push(Node { l: l as u8, x: x - s_ * dx, y: y - s_ * dy, narrow: false });
                }
                loc_get(s, l, x - (dx << 2), y - (dy << 2)).unwrap()
            } else {
                k - (l << 6) + (((code - 16) as usize) << 6)
            };
        }
        path.reverse();
        if found_via {
            // the via into the plane: a hop to another layer at the end cell
            let (l, x, y) = (path.last().unwrap().l, path.last().unwrap().x, path.last().unwrap().y);
            let ol = (0..nl as u8).find(|&q| q != l && (net.lmask >> q) & 1 == 1).unwrap_or(if l == 0 { 1 } else { 0 });
            path.push(Node { l: ol, x, y, narrow: false });
        }
        // a start where the track does not fit (no cell of the tree did: see the start cells)
        // (a path that leaves its first cell through a via has no track there)
        if path.len() >= 2 && path[0].l == path[1].l {
            let a = path[0];
            let ta = g.t(a.x as usize, a.y as usize);
            if track_ok(ta, state_base(ta, nl), a.l as usize, a.x, a.y).is_none() {
                route.rim_starts += 1;
            }
        }
        // width per node: full where the fixed copper and the others' full-width keep-outs allow it
        for nd in path.iter_mut() {
            let tnd = g.t(nd.x as usize, nd.y as usize);
            let nar = track_ok(tnd, state_base(tnd, nl), nd.l as usize, nd.x, nd.y).unwrap_or(true);
            let (of, on) = (occ_at(0, nd.l as usize, nd.x, nd.y), occ_at(1, nd.l as usize, nd.x, nd.y));
            nd.narrow = nar || (of > 0 && on < of && in_nwin(nd.x, nd.y) && net.in_neck(nd.x, nd.y));
        }
        for w in path.windows(2) {
            if w[0].l != w[1].l && (w[0].x, w[0].y) == (w[1].x, w[1].y) {
                own_vias.push((w[0].x, w[0].y, 0.0));
            }
        }
        if found_via {
            goal_left = false;
        } else {
            // which island did we reach
            let ti = s.tgt_cells.iter().rev().find(|&&(kk, _)| kk == end as u32).unwrap().1 as usize;
            joined[ti] = true;
            for &(l, c) in &isl[ti] {
                tree.push((l, (c as usize % g.w) as i32, (c as usize / g.w) as i32));
            }
        }
        for nd in &path {
            tree.push((nd.l, nd.x, nd.y));
        }
        route.paths.push(path);
    }
    s.expanded = expanded;
    s.touched_bb = touched_bb;
    Some(route)
}


/// the ladder of windows a net tries: its guide, its own window, the whole board
pub static LADDER: [AtomicU64; 5] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

pub fn route_ladder(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, exp: &AtomicU64) -> Option<Route> {
    route_ladder_own(ctx, st, net, s, cost, exp, None)
}

/// the ladder with the net's own last route still stamped (not counted against it)
pub fn route_ladder_own(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, exp: &AtomicU64, own: Option<&Route>) -> Option<Route> {
    route_ladder_lv(ctx, st, net, s, cost, exp, own, 0..4).map(|x| x.0)
}

/// the ladder's tries in `lv` only: 0 the guide (grown by the net's `grow`), 1 the guide grown by 3 more gcells, 2 the
/// net's window, 3 the whole board; the route and the level it was found at
#[allow(clippy::too_many_arguments)]
pub fn route_ladder_lv(ctx: &Ctx, st: &State, net: &NetR, s: &mut Search, cost: &Costs, exp: &AtomicU64, own: Option<&Route>,
                       lv: std::ops::Range<usize>) -> Option<(Route, usize)> {
    let full = (0, 0, ctx.g.w as i32 - 1, ctx.g.h as i32 - 1);
    let tries: [((i32, i32, i32, i32), u8); 4] = [(net.gwin, 1), (net.gwin, 2), (grown_win(ctx, net), 0), (full, 0)];
    let mut ladder_bb = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (k, &(w, guided)) in tries.iter().enumerate() {
        if !lv.contains(&k) || guided > 0 && (net.guide.is_empty() || net.skip_guide) {
            continue;
        }
        let wide;
        let g = if guided == 2 { net.grow + 3 } else { net.grow };
        let (net, w) = if guided > 0 && g > 0 {
            wide = widen(ctx, net, g);
            (&wide, wide.gwin)
        } else {
            (net, w)
        };
        let r = route_net(ctx, st, net, s, cost, w, guided > 0, own);
        // read the count and touched bbox before release_if_big replaces the Search
        let expanded = s.expanded;
        ladder_bb = merge_bb(ladder_bb, s.touched_bb);
        s.release_if_big(8_000_000);
        exp.fetch_add(expanded as u64, Ordering::Relaxed);
        if std::env::var("PCBR_TRACE").is_ok() {
            eprintln!("  trace {} try {} guided {} win {:?} -> {} ({} expansions)", net.name, k, guided, w, r.is_some(), expanded);
        }
        if let Some(r) = r {
            LADDER[k.min(3)].fetch_add(1, Ordering::Relaxed);
            s.touched_bb = ladder_bb;
            return Some((r, k));
        }
    }
    if lv.end == 4 {
        LADDER[4].fetch_add(1, Ordering::Relaxed);
    }
    s.touched_bb = ladder_bb;
    None
}

/// a copy of the net for a fresh negotiation (no route, growth or failure counts)
pub fn fresh(net: &NetR) -> NetR {
    let mut c = widen_copy(net);
    c.grow = 0;
    c
}

pub(super) fn widen_copy(net: &NetR) -> NetR {
    NetR {
        name: net.name.clone(), label: net.label, w: net.w, wn: net.wn, k_full: net.k_full, k_neck: net.k_neck,
        r_full: net.r_full, r_neck: net.r_neck, lmask: net.lmask, neck_cost: net.neck_cost, vk: net.vk, vr: net.vr, vhw: net.vhw, vh: net.vh,
        islands: net.islands.clone(), win: net.win, nwin: net.nwin, neck: net.neck.clone(), deep: net.deep.clone(), guide: net.guide.clone(),
        gwin: net.gwin, conf_cells: Vec::new(), length_cost: net.length_cost, priority: net.priority, route: None, conflicts: 0,
        failed: false, grow: net.grow, conf_streak: 0, fails: 0, pres_scale: net.pres_scale, src_dir: net.src_dir.clone(),
        vpair: net.vpair, vstraight: net.vstraight, nogo: net.nogo.clone(), attract: net.attract.clone(),
        attract_core: net.attract_core.clone(), attract_v: net.attract_v.clone(), via_plan: net.via_plan.clone(), via_goal: net.via_goal.clone(), goal_h: net.goal_h.clone(), skip_guide: net.skip_guide,
        noref: net.noref.clone(), edge: net.edge.clone(), start: net.start, trunk: net.trunk.clone(), via_mult: net.via_mult,
    }
}

/// a view of the net with its guide grown by `k` gcells (window clipped to the net's own window)
pub(super) fn widen(ctx: &Ctx, net: &NetR, k: i32) -> NetR {
    let gh = (ctx.g.h as i32 + ctx.gs - 1) / ctx.gs;
    let gw = ctx.gw as i32;
    let mut out = vec![0u64; net.guide.len()];
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for gi in 0..(gw * gh) as usize {
        if (net.guide[gi >> 6] >> (gi & 63)) & 1 == 1 {
            let (gx, gy) = ((gi as i32) % gw, (gi as i32) / gw);
            for dy in -k..=k {
                for dx in -k..=k {
                    let (xx, yy) = (gx + dx, gy + dy);
                    if xx >= 0 && yy >= 0 && xx < gw && yy < gh {
                        let j = (yy * gw + xx) as usize;
                        out[j >> 6] |= 1 << (j & 63);
                        x0 = x0.min(xx * ctx.gs);
                        y0 = y0.min(yy * ctx.gs);
                        x1 = x1.max(xx * ctx.gs + ctx.gs - 1);
                        y1 = y1.max(yy * ctx.gs + ctx.gs - 1);
                    }
                }
            }
        }
    }
    NetR {
        name: net.name.clone(), label: net.label, w: net.w, wn: net.wn, k_full: net.k_full, k_neck: net.k_neck,
        r_full: net.r_full, r_neck: net.r_neck, lmask: net.lmask, neck_cost: net.neck_cost, vk: net.vk, vr: net.vr, vhw: net.vhw, vh: net.vh,
        islands: net.islands.clone(), win: net.win, nwin: net.nwin,
        neck: net.neck.clone(), deep: net.deep.clone(), guide: out,
        gwin: (x0.max(net.win.0), y0.max(net.win.1), x1.min(net.win.2), y1.min(net.win.3)),
        conf_cells: Vec::new(), length_cost: net.length_cost, priority: net.priority, route: None, conflicts: 0,
        failed: false, grow: 0, conf_streak: 0, fails: 0, pres_scale: net.pres_scale, src_dir: net.src_dir.clone(), vpair: net.vpair, vstraight: net.vstraight, nogo: net.nogo.clone(),
        attract: net.attract.clone(), attract_core: net.attract_core.clone(), attract_v: net.attract_v.clone(), via_plan: net.via_plan.clone(), via_goal: net.via_goal.clone(),
        goal_h: net.goal_h.clone(), skip_guide: net.skip_guide, noref: net.noref.clone(), edge: net.edge.clone(), start: net.start, trunk: net.trunk.clone(),
        via_mult: net.via_mult,
    }
}
