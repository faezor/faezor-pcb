//! Negotiated-congestion detailed routing (PathFinder) of all nets together on the fine grid.
//!
//! Every routed net is stamped into one occupancy raster per keep-out class (a class = a keep-out radius: track half
//! width + clearance + raster margin, or the via's): occ_k[cell] counts the nets whose copper lies within r_k of the
//! cell. A net of class k may put its centreline where occ_k (others) is 0; during negotiation other nets are a cost
//! (present congestion x pres + history), at the end a wall (legalize).

use crate::field::{Fields, Grid};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::AtomicUsize;

/// Fast non-cryptographic hasher for integer cell keys in the A* hot loop (avoids SipHash overhead).
#[derive(Default)]
pub struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        // fold high bits into low bits so power-of-2 grid widths don't cluster vertical cell columns into few buckets
        self.0 ^ (self.0 >> 32)
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x517cc1b727220a95);
        }
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517cc1b727220a95);
    }
}

pub type FxSet<T> = HashSet<T, BuildHasherDefault<FxHasher>>;
pub type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

mod fast_grid;
mod negotiate;
mod ocean;
mod sched;
mod search;
mod stamp;
mod why;
#[cfg(test)]
mod tests;

pub use fast_grid::{FastGrid, FastGridPatch, FastRef, VIA_ANY_OK, VIA_HARD_NO};
pub use negotiate::negotiate;
pub use ocean::{ocean_key, ocean_prove_net, route_bbox, witness_valid, witness_valid_strict, OceanKey, OceanMap, OceanScratch};
pub use sched::{patch_plan, Patch, PATCH_SKIP};
pub use search::{checkout_search, fresh, print_coarse_stats, route_ladder, route_ladder_lv, route_ladder_own, route_net, route_net_walled, search_pool, single_via, slot, Costs, DHeap, PocketWall, Search, SearchLease, LADDER, SEARCH_BIG, SEARCH_BYTES, SEARCH_CAP};
pub use stamp::{runs, vpair_cells, PatchStampDelta, State};

/// negotiations the time limit cut (params time_limit_s): reported at the end of the run and in the solution
pub static TIME_CUTS: AtomicUsize = AtomicUsize::new(0);
/// rip-up / reroute steps their time budget (params rrr_s) ended while open nets had not had their try: reported at the
/// end of the run and in the solution (a trial at a stall and a refill round have a short budget on purpose: not counted)
pub static RRR_CUTS: AtomicUsize = AtomicUsize::new(0);
/// searches that ended on the expansion budget (params max_expand) and not on an empty queue: their "no path" is
/// not proven. Reported at the end of the run and in the solution
pub static BUDGET_ENDS: AtomicUsize = AtomicUsize::new(0);

pub const DIRS: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    pub l: u8,
    pub x: i32,
    pub y: i32,
    pub narrow: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Route {
    pub paths: Vec<Vec<Node>>,
    /// widths the end of a run gave the nodes drawn narrow (main.rs widen): per path and node in 0.001 mm, 0 = the
    /// net's width or neck as the node says. Empty: no path was widened
    pub wide: Vec<Vec<u16>>,
    /// paths that start on a cell where the net's track does not fit, because no cell of the copper they start from
    /// fits it (route_net's start cells)
    pub rim_starts: u32,
    /// per path: its layer changes are single vias although the net's are via groups - a path that joins a pad off the
    /// current's way (NetR.trunk). Empty: none
    pub single: Vec<bool>,
}

pub struct NetR {
    pub name: String,
    pub label: u16,
    pub w: f64,
    pub wn: f64,
    pub k_full: usize,
    pub k_neck: usize,
    pub r_full: u16, // keep-out radii in distance units
    pub r_neck: u16,
    pub lmask: u32,
    /// what a step at the neck costs more than a step at the width, as a share of the step (0: nothing - a neck less
    /// than 0.1 mm under the width; else width / neck - 1, the copper's resistance: main.rs make_net)
    pub neck_cost: f32,
    /// via: keep-out class, keep-out radius (units), copper radius (mm), hole distance (units); a pair's "via" is its
    /// via pair (one disk over both)
    pub vk: usize,
    pub vr: u16,
    pub vhw: f64,
    pub vh: u16,
    /// a net with via groups: per island whether the current flows through it (main.rs: the pads of via_between). Those
    /// are joined first, each layer change a group; the other islands after, with one via per layer change. Empty: every
    /// layer change of the net is alike
    pub trunk: Vec<bool>,
    pub islands: Vec<Vec<(u8, u32)>>,
    pub win: (i32, i32, i32, i32), // inclusive cell box
    /// the neck zone's box (inclusive): the islands' box widened by the margin or the net's neck length, whichever is
    /// more. With the search window's box (`win`) a neck longer than the margin ended at the window: board G build
    /// 10, R2_1V0 with a 6.05 mm neck had no path - its narrow spot lay 4.8 mm from its pads, 0.3 mm outside the window
    pub nwin: (i32, i32, i32, i32),
    pub neck: Vec<u64>,            // nwin-local bitset: within neck_len of own fixed copper
    pub deep: FxSet<u64>, // (routing layer * n + cell) inside own fixed copper by more than the half width
    pub guide: Vec<u64>,           // bitset over 2D gcells (empty: no guide)
    pub gwin: (i32, i32, i32, i32), // fine-cell bbox of the guide
    pub conf_cells: Vec<(u8, i32, i32)>,
    pub length_cost: f32,
    pub priority: f64,
    pub route: Option<Route>,
    pub conflicts: usize,
    pub failed: bool,
    /// guide growth (gcells) for nets that keep conflicting
    pub grow: i32,
    pub conf_streak: u32,
    pub fails: u32,
    /// multiplier of the congestion + history price this net sees (pair middles: low, they keep their corridor)
    pub pres_scale: f32,
    /// price factor of a new via of this net (NetSpec.via_cost_mult; 1 = the plain via_cost). Infinite: the search has no
    /// layer change for it - it starts on whatever layers its own copper is on (a fixed via of the net is on all of
    /// them) and stays on the one it left on
    pub via_mult: f32,
    /// pair middles: per island the direction (DIRS index) the path leaves it in; the path also goes straight
    /// through every via (a via pair across a bend makes the members cross)
    pub src_dir: Vec<u8>,
    /// pair middles: half the via pair's pitch (cells); its two vias sit +-vpair across the path direction
    pub vpair: f64,
    /// pair middles: straight cells needed before and after a via pair (bends next to one make the members cross)
    pub vstraight: u8,
    /// cells the net's search may not enter (a pair's own port -> tip pieces: it must not come back over them)
    pub nogo: FxSet<u64>,
    /// pair members: cells (routing layer * n + cell) on the member's ideal line from the planned pair; stepping onto
    /// them costs `attract_f` of a normal step (vias at planned via-pair spots likewise): the member follows its plan
    pub attract: FxSet<u64>,
    pub attract_v: FxSet<u64>,
    /// pair members with a plan: what a layer change costs more the farther it is from the member's planned via spots -
    /// per 2D cell near a spot (.0), and everywhere else (.1; all of it for a plan without a layer change). None: no
    /// such price. The pull of `attract_v` alone is a quarter of one via's price, a step or less: a member took its via
    /// where it came cheapest and went back to its line there (board G n27t33: SS_RX changed from In7 to F with
    /// its two vias 2.6 mm apart, 7 mm of F run uncoupled at first). A price, not a rule: a spot can lie where no via
    /// stands, and bound to its spot such a member found no via at all - it ran its whole length on one layer to its
    /// escape via (n27t40: SS_RX's plan turned at its layer change, N's spot lay 0.26 mm from a row of pads; SS_RX_N
    /// 18.8 mm on F.Cu, 9.2 mm apart from its mate)
    pub via_plan: Option<std::sync::Arc<(FxMap<u64, f32>, f32)>>,
    /// the cells of `attract` that lie on the ideal line itself (the nearest cell along it); the others are the band of
    /// one cell round it and cost ATTRACT_BAND. Empty: every cell of `attract` costs ATTRACT_F. With one price for the
    /// whole band a member ran on any of its three rows and a pair's centre distance came out anywhere between its
    /// pitch - 2 and + 2 cells (board G n27b11p: 0.25 to 0.35 mm for 0.295, 95 to 102 ohm for a 100 ohm class)
    pub attract_core: FxSet<u64>,
    /// plane stitches: 2D cells (bitset) where a via of the net lands inside its own plane; the net is done when
    /// its islands are joined and one path ends in such a via
    pub via_goal: Option<std::sync::Arc<Vec<u64>>>,
    /// plane stitches: per 2D cell the chamfer (3-4) distance to the nearest goal cell (x3): the A* heuristic
    pub goal_h: Option<std::sync::Arc<Vec<u16>>>,
    /// its guide proved too narrow (found only in its window): searched in its window from then on
    pub skip_guide: bool,
    /// the island the tree starts from (None: the one with the most cells)
    pub start: Option<usize>,
    /// a net that must stay over its reference planes: per routing layer the cells (bitset) with no reference under
    /// them; a step there costs Ctx::ref_penalty steps more
    pub noref: Option<std::sync::Arc<Vec<Vec<u64>>>>,
    /// a pair plan: the 2D cells (bitset) it takes no step into - those within the spec's `plan_edge` of the
    /// board's outline, but for the reach round its own ends (None: no such rule - every net but a plan under it)
    pub edge: Option<std::sync::Arc<Vec<u64>>>,
}

pub const ATTRACT_F: f32 = 0.25;
/// a step onto a cell of the band beside a member's ideal line (NetR.attract_core)
pub const ATTRACT_BAND: f32 = 0.5;
/// a 45-degree bend on a cell of a member's ideal line itself, in steps at full price (a 90-degree bend: bend90 / bend45
/// times that). Less than a step in the band costs more than one on the line, or a member beside its line never steps
/// onto it (see the bend's price in the search)
pub const CORE_BEND: f32 = 0.1;
const _: () = assert!(CORE_BEND < ATTRACT_BAND - ATTRACT_F);

impl NetR {
    #[inline]
    pub fn in_neck(&self, x: i32, y: i32) -> bool {
        let (x0, y0, x1, _) = self.nwin;
        let ww = (x1 - x0 + 1) as usize;
        let i = (y - y0) as usize * ww + (x - x0) as usize;
        (self.neck[i >> 6] >> (i & 63)) & 1 == 1
    }
    #[inline]
    pub fn is_deep(&self, key: usize) -> bool {
        !self.deep.is_empty() && self.deep.contains(&(key as u64))
    }
}

pub struct Class {
    pub r: f64, // mm
}

/// The board's inside on a coarse grid (cells of 2^sh fine cells). The search's distance estimate is the way inside the
/// outline to the nearest target cell, not the straight line to the targets' bounding box: a target across a cut-out of
/// the board no longer pulls the search into a dead end, and a net with pads all over the board is no longer searched
/// like a flood (board G: BUCK33_PGOOD, 15 pads, ended every search on the step budget)
pub struct Geo {
    pub sh: u32,
    pub w: usize,
    pub h: usize,
    pub ok: Vec<bool>,
    /// what the estimate gives away for the coarse map's error, in coarse cells
    pub blur: f32,
}

impl Geo {
    /// `inside`: the fine cells inside the board outline (field::poly_cells)
    pub fn new(g: &Grid, inside: &[usize], sh: u32) -> Geo {
        let (w, h) = ((g.w >> sh) + 2, (g.h >> sh) + 2);
        let mut ok = vec![false; w * h];
        for &c in inside {
            ok[((c / g.w) >> sh) * w + ((c % g.w) >> sh)] = true;
        }
        // 1.0: on five small boards the same route lengths as without the map in four, 3 to 14 times fewer steps
        // (0.5 and 0.25: fewer steps still, routes 2 % longer in two)
        Geo { sh, w, h, ok, blur: 1.0 }
    }

    /// octile distance in fine cells from a coarse cell's centre to the fine cell (x, y)
    #[inline]
    fn to_centre(&self, i: i32, j: i32, x: i32, y: i32) -> f32 {
        let half = (1i32 << self.sh) >> 1;
        let (ex, ey) = ((((i << self.sh) + half) - x).abs() as f32, (((j << self.sh) + half) - y).abs() as f32);
        if ex > ey { ex + 0.41421356 * ey } else { ey + 0.41421356 * ex }
    }

    /// a target cell: the centres of its coarse cell and of the eight around it start at their own distance to it
    /// (one start value for the whole coarse cell made the estimate a staircase)
    fn seed(&self, d: &mut [f32], touched: &mut Vec<u32>, x: i32, y: i32) {
        let (ci, cj) = (x >> self.sh, y >> self.sh);
        for j in (cj - 1).max(0)..=(cj + 1).min(self.h as i32 - 1) {
            for i in (ci - 1).max(0)..=(ci + 1).min(self.w as i32 - 1) {
                let c = j as usize * self.w + i as usize;
                if !self.ok[c] && (i, j) != (ci, cj) {
                    continue;
                }
                let v = self.to_centre(i, j, x, y);
                if v < d[c] {
                    if d[c] == f32::INFINITY {
                        touched.push(c as u32);
                    }
                    d[c] = v;
                }
            }
        }
    }

    /// the way from the fine cell (x, y) to the nearest target: over the nearest of the four coarse centres around it
    #[inline]
    fn at(&self, d: &[f32], x: i32, y: i32) -> f32 {
        let half = (1i32 << self.sh) >> 1;
        let i0 = ((x - half) >> self.sh).clamp(0, self.w as i32 - 2);
        let j0 = ((y - half) >> self.sh).clamp(0, self.h as i32 - 2);
        let mut v = f32::INFINITY;
        for (i, j) in [(i0, j0), (i0 + 1, j0), (i0, j0 + 1), (i0 + 1, j0 + 1)] {
            let dc = d[j as usize * self.w + i as usize];
            if dc < v {
                v = v.min(dc + self.to_centre(i, j, x, y));
            }
        }
        v
    }

    /// octile distances in fine cells from the cells seeded in `d` and queued in `q`, over the board's inside and
    /// inside the coarse cells `win` (x0, y0, x1, y1): a search never leaves its window, so no way outside it counts
    fn spread(&self, d: &mut [f32], q: &mut std::collections::BinaryHeap<(std::cmp::Reverse<u32>, u32)>, win: (i32, i32, i32, i32)) {
        let cs = (1u32 << self.sh) as f32;
        let (w, h) = (self.w as i32, self.h as i32);
        let (bx0, by0, bx1, by1) = (win.0.max(0), win.1.max(0), win.2.min(w - 1), win.3.min(h - 1));
        while let Some((std::cmp::Reverse(key), c)) = q.pop() {
            let c = c as usize;
            let dc = d[c];
            if key as f32 > dc * 4.0 + 1.0 {
                continue; // an older, longer entry
            }
            let (x, y) = ((c % self.w) as i32, (c / self.w) as i32);
            for (dx, dy, k) in [(1, 0, 1.0f32), (-1, 0, 1.0), (0, 1, 1.0), (0, -1, 1.0), (1, 1, 1.41421356), (1, -1, 1.41421356), (-1, 1, 1.41421356), (-1, -1, 1.41421356)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx < bx0 || ny < by0 || nx > bx1 || ny > by1 {
                    continue;
                }
                let n = ny as usize * self.w + nx as usize;
                if !self.ok[n] {
                    continue;
                }
                let nd = dc + k * cs;
                if nd < d[n] {
                    d[n] = nd;
                    q.push((std::cmp::Reverse((nd * 4.0) as u32), n as u32));
                }
            }
        }
    }
}


pub struct Ctx<'a> {
    pub g: Grid,
    /// None: the estimate is the octile distance to the targets' bounding box alone (PCBR_NO_GEO, for comparison)
    pub geo: Option<&'a Geo>,
    /// nets that get no piece re-route (params patch_skip_groups: the length groups' nets)
    pub no_patch: std::collections::HashSet<String>,
    pub f: &'a Fields,
    pub fast: FastRef<'a>,
    pub nl: usize,
    pub layer_cost: Vec<f32>,
    pub classes: Vec<Class>,
    pub k_via: usize,
    pub r_via: u16,  // via keep-out radius (units)
    pub r_hole: u16, // via centre to any drill edge (units)
    pub via_hw: f64, // the radius other copper keeps a via at, mm (main.rs via_keep: its ring's, or more for the hole clearance)
    pub via_over: f64, // how far that reaches beyond the via's copper, mm
    pub via_cost: f32,
    pub bend45: f32,
    pub bend90: f32,
    pub astar_w: f32,
    pub max_expand: usize,
    /// the why report (params `why`, PCBR_WHY=1 or PCBR_WHY=NET,NET): None = off, empty = every net, else these nets
    pub why: Option<Vec<String>>,
    pub via_gap_steps: u8, // min steps between two vias of one path (hole-to-hole)
    pub own_via_c: f64,    // min centre distance (cells) between two vias of one net (hole-to-hole)
    pub gs: i32,           // gcell size (fine cells) for guides
    pub gw: usize,         // gcells per row
    pub ref_penalty: f32,  // extra steps for a step over a reference-plane gap
    /// via types: [0] the through via (a net's own via class), then blind / buried / micro vias (spec via_types)
    pub vt: Vec<ViaT>,
}

/// a via type: the routing layers it spans (lo..=hi), its keep-out class and radius (units), the hole distance it needs
/// (units), its copper radius (mm) and price (x via_cost)
#[derive(Clone)]
pub struct ViaT {
    pub lo: u8,
    pub hi: u8,
    pub k: usize,
    pub r: u16,
    pub h: u16,
    pub hw: f64,
    pub cost: f32,
    /// its size and copper layers top..=bottom (the solution's via types)
    pub d: f64,
    pub drill: f64,
    pub top: usize,
    pub bottom: usize,
}

/// the via type for a hop over routing layers lo..=hi: the cheapest that spans them (0 for a pair's via pair)
pub fn via_type_of(vt: &[ViaT], vpair: bool, lo: u8, hi: u8) -> usize {
    if vpair || vt.len() < 2 {
        return 0;
    }
    (0..vt.len()).filter(|&t| vt[t].lo <= lo && hi <= vt[t].hi)
        .min_by(|&x, &y| vt[x].cost.partial_cmp(&vt[y].cost).unwrap().then(x.cmp(&y))).unwrap_or(0)
}

/// the vias of a path: (x, y, lowest routing layer, highest) over each run of nodes at one cell on different layers
pub fn path_vias(p: &[Node]) -> Vec<(i32, i32, u8, u8)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < p.len() {
        if p[i].l != p[i + 1].l && (p[i].x, p[i].y) == (p[i + 1].x, p[i + 1].y) {
            let (x, y) = (p[i].x, p[i].y);
            let (mut lo, mut hi) = (p[i].l, p[i].l);
            let mut j = i;
            while j + 1 < p.len() && (p[j + 1].x, p[j + 1].y) == (x, y) {
                j += 1;
                lo = lo.min(p[j].l);
                hi = hi.max(p[j].l);
            }
            out.push((x, y, lo, hi));
            i = j;
        } else {
            i += 1;
        }
    }
    out
}


pub struct Outcome {
    pub iters: usize,
    pub conflicts: usize,
    pub unrouted: usize,
}
