//! Board model (tools/board_export.py) and routing spec (tools/pcbr.py) as read from JSON.

use serde::Deserialize;
use std::collections::HashMap;

pub type Pt = [f64; 2];
pub type Poly = Vec<Pt>;

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Rules {
    pub clearance: f64,
    pub edge_clearance: f64,
    pub hole_to_hole: f64,
    #[serde(default)]
    pub hole_clearance: f64,
    /// the board's minimum track width (0: not exported)
    #[serde(default)]
    pub min_width: f64,
}

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Pad {
    #[serde(rename = "ref")]
    pub refdes: String,
    pub num: String,
    pub net: String,
    pub pos: Pt,
    pub layers: Vec<usize>,
    pub polys: Vec<(Vec<usize>, Vec<Poly>)>,
    pub drill: Option<[f64; 2]>,
    #[serde(default = "yes")]
    pub plated: bool,
    /// the pad's own zone connection (None: the zone's)
    #[serde(default)]
    pub zone_conn: Option<String>,
}

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Keepout {
    pub tracks: bool,
    pub vias: bool,
    #[serde(default)]
    pub pours: bool,
}

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Zone {
    pub net: String,
    pub layers: Vec<usize>,
    pub keepout: Option<Keepout>,
    pub outline: Vec<Poly>,
    pub filled: HashMap<String, Vec<Poly>>,
    /// fill settings (tools/board_export.py; older exports: KiCad's defaults)
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub clearance: Option<f64>,
    #[serde(default = "zone_min_w")]
    pub min_width: f64,
    #[serde(default = "always")]
    pub islands: String,
    #[serde(default)]
    pub min_island_area: f64,
    #[serde(default = "half_mm")]
    pub thermal_gap: f64,
    #[serde(default = "thermal")]
    pub pad_conn: String,
}

fn zone_min_w() -> f64 {
    0.25
}
fn half_mm() -> f64 {
    0.5
}
fn always() -> String {
    "always".into()
}
fn thermal() -> String {
    "thermal".into()
}

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Fp {
    #[serde(rename = "ref")]
    pub refdes: String,
    pub pos: Pt,
    pub side: String,
}

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Model {
    pub layers: Vec<String>,
    pub rules: Rules,
    pub outline: Vec<Poly>,
    pub pads: Vec<Pad>,
    /// net, layer, x1, y1, x2, y2, width
    pub tracks: Vec<(String, usize, f64, f64, f64, f64, f64)>,
    /// net, x, y, diameter, drill, top layer, bottom layer
    pub vias: Vec<(String, f64, f64, f64, f64, usize, usize)>,
    pub zones: Vec<Zone>,
    pub fps: Vec<Fp>,
}

fn one() -> f64 {
    1.0
}

#[derive(Deserialize, Clone)]
pub struct NetSpec {
    pub name: String,
    pub width: f64,
    #[serde(default)]
    pub neck: f64,
    /// this net's neck length (mm from its own copper); 0 = the global params.neck_len. A rail link that must step
    /// down through a gap farther from its pads than neck_len gets the gap's distance here
    #[serde(default)]
    pub neck_len: f64,
    /// allowed routing layers (copper indices); empty = all routing layers
    #[serde(default)]
    pub layers: Vec<usize>,
    /// routing-order priority (higher first in the first iteration)
    #[serde(default)]
    pub priority: f64,
    /// cost multiplier for this net's length (e.g. > 1 for nets that must stay short)
    #[serde(default = "one")]
    pub length_cost: f64,
    /// vias per layer change: 1, or 2 to 9 for a net whose current one via does not carry. Each layer change is then a
    /// group of that many default vias round the path's point, joined to it by short tracks on the layers the change
    /// joins (and on any other layer a track of the net ends on there); the search keeps the whole group's room
    #[serde(default = "one_usize")]
    pub via_n: usize,
    /// centre distance of a group's vias, mm; 0 = as close as the board's hole-to-hole distance lets them be
    #[serde(default)]
    pub via_pitch: f64,
    /// the pads the net's current flows between ("REF.NUM"): with via_n > 1 only the paths that join these pads change
    /// layer through a group; the net's other pads (a sense divider, a capacitor) are joined after, with one via per layer
    /// change. Empty: every layer change of the net is a group
    #[serde(default)]
    pub via_between: Vec<String>,
    /// price factor of a new via of this net (x params.via_cost): a number >= 1, or "inf" = the net places no new via.
    /// A via the net already has (fixed copper: one the board's script put in or beside its pad) costs nothing and is on
    /// every layer it spans, so the net changes layer there first. For a bus between two ball parts, whose layer changes
    /// belong at its balls - a via in the lane between the parts takes its disc on every layer there. A factor leaves the
    /// net a via to trade in a negotiation; "inf" takes the layer change out of its search. A pair's plan takes the
    /// larger factor of its two members. Not priced by it: a plane stitch, a fan-out of the spec (routes.yaml
    /// `via_cost_mult`)
    #[serde(default = "one", deserialize_with = "via_mult")]
    pub via_cost_mult: f64,
}

/// NetSpec.via_cost_mult: a number >= 1 or the string "inf" (JSON has no infinity)
fn via_mult<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        N(f64),
        S(String),
    }
    match V::deserialize(d)? {
        V::N(x) if x >= 1.0 => Ok(x),
        V::S(s) if s == "inf" => Ok(f64::INFINITY),
        V::N(x) => Err(serde::de::Error::custom(format!("via_cost_mult {x}: a factor >= 1, or \"inf\" for no new via"))),
        V::S(s) => Err(serde::de::Error::custom(format!("via_cost_mult {s:?}: a factor >= 1, or \"inf\" for no new via"))),
    }
}

#[derive(Deserialize, Clone)]
pub struct Params {
    pub max_iters: usize,
    /// seconds a negotiation may take, counted from its own start; 0 (the default) = no limit - a run ends on max_iters
    /// or the stall rule. A negotiation the limit cuts is reported (log "TIME LIMIT", solution `time_limit_cuts`)
    #[serde(default)]
    pub time_limit_s: f64,
    /// set on the params copies local repairs run with: their limit is the budget `local_s`, not a cut to report
    #[serde(skip)]
    pub sub: bool,
    /// the why report: a net without a path says per pad group what stopped it and which neck would get through, nets
    /// that end a negotiation in conflict say with whom and where (log lines "WHY <net> ..."; also PCBR_WHY=1 / =NET,NET)
    #[serde(default)]
    pub why: bool,
    /// mm of track equivalent
    pub via_cost: f64,
    pub bend45: f64,
    pub bend90: f64,
    pub pres0: f64,
    pub pres_mult: f64,
    pub hist: f64,
    pub astar_w: f64,
    pub threads: usize,
    /// window: bbox of the net's terminals + margin (mm)
    pub margin: f64,
    /// seed for the orders
    #[serde(default)]
    pub seed: u64,
    /// nets routed in parallel per batch (0 = threads)
    #[serde(default)]
    pub batch: usize,
    /// max A* expansions per search
    #[serde(default)]
    pub max_expand: usize,
    /// memory (GB) the searches' big buffers may hold together (route.rs SEARCH_CAP; 0 = 8): searches over big windows
    /// wait for each other beyond it. A run's peak is about its fields and state + this + 0.16 GB per thread
    #[serde(default)]
    pub search_gb: f64,
    /// room (mm) on each side of a pair's plan for its length bumps
    #[serde(default)]
    pub bump_room: f64,
    /// after negotiation re-route conflicting nets with walls (false: keep the negotiated state for diagnosis)
    #[serde(default = "yes")]
    pub legalize: bool,
    /// global routing: iterations (0 = no guides), capacity factor, guide growth (gcells)
    #[serde(default)]
    pub gr_iters: usize,
    #[serde(default = "capf")]
    pub gr_cap: f64,
    #[serde(default = "one_usize")]
    pub gr_grow: usize,
    /// conflicting nets: grow the guide by one gcell every grow_every rounds, at most grow_max
    #[serde(default = "three_u32")]
    pub grow_every: u32,
    #[serde(default = "six")]
    pub grow_max: i32,
    /// targeted rip-up and reroute after legalize: rounds, time budget (s), max nets ripped per open net
    #[serde(default = "rrr_rounds")]
    pub rrr_rounds: usize,
    /// local mini-PathFinder negotiation inside rip-up/reroute pockets: max pocket nets (0 = off, default 10)
    #[serde(default = "rrr_pocket_max")]
    pub rrr_pocket_max: usize,
    /// local mini-PathFinder negotiation inside rip-up/reroute pockets: max negotiation rounds (default 16)
    #[serde(default = "rrr_pocket_iters")]
    pub rrr_pocket_iters: usize,
    /// anti-cycling 1-hop clean neighbor perturbation when negotiation conflicts plateau (0 = off, default 4 rounds)
    #[serde(default = "anti_cycle_iters")]
    pub anti_cycle_iters: usize,
    /// end game: open nets re-negotiated with the nets round them (rounds, seconds, group size, iterations).
    /// local_s is ONE open net's whole step - its rounds and the clean-up after them (route.rs local_budget); the
    /// first four open nets of a round get a try (route.rs LOCAL_NETS)
    #[serde(default)]
    pub local_rounds: usize,
    #[serde(default = "local_s")]
    pub local_s: f64,
    #[serde(default = "local_max")]
    pub local_max: usize,
    #[serde(default = "local_iters")]
    pub local_iters: usize,
    #[serde(default = "rrr_s")]
    pub rrr_s: f64,
    /// a rip-up budget cut short on purpose (a trial at a stall, a refill round): its end is no cut of the run's own
    /// repair (route.rs RRR_CUTS; not from the spec)
    #[serde(skip)]
    pub rrr_short: bool,
    /// the pair plans (phase 0; not from the spec): with legalize off, a negotiation that ends with plans on each
    /// other's cells tries the repair step once and keeps it only when every plan comes clean (route.rs)
    #[serde(skip)]
    pub plan_repair: bool,
    /// a couple trial of the pair plans (route.rs, plan_repair; not from the spec): the net routed first in the first
    /// round
    #[serde(skip)]
    pub lead: Option<usize>,
    #[serde(default = "rrr_victims")]
    pub rrr_victims: usize,
    /// cap of the present-congestion factor (history keeps growing)
    #[serde(default = "pres_max")]
    pub pres_max: f64,
    /// stop the negotiation after this many rounds without fewer conflicting + unrouted nets (0: run max_iters)
    #[serde(default = "stall_iters")]
    pub stall_iters: usize,
    /// parallel searches (false: one after the other)
    #[serde(default = "yes")]
    pub spec_par: bool,
    /// a round's order of work: "queue" (default, fastest, non-deterministic) or "batches" (deterministic,
    /// nets with disjoint footprints routed in parallel batch after batch against one snapshot).
    /// With one thread both are identical.
    #[serde(default = "queue_schedule")]
    pub schedule: String,
    /// piece re-route (route.rs Patch): from round `patch_from` on (1-based; 0 = off, the default) a net in conflict is
    /// routed again only where its conflicts are - its route cut at a box round its conflict cells (grown by
    /// `patch_margin` mm), the pieces outside the box kept, the cut ends and the islands left joined again inside the box.
    /// The whole net is routed again as before every `patch_full_every`-th round in a row in conflict (0: never), after a
    /// box that had no way, and when the box would be wider than `patch_max` mm. Schedules "batches" and "queue". Late rounds
    /// spent 5.5 M search steps a net re-searching whole windows for conflicts of a few cells (board G, 2026-12-08)
    #[serde(default)]
    pub patch_from: usize,
    #[serde(default = "patch_margin")]
    pub patch_margin: f64,
    #[serde(default = "patch_full_every")]
    pub patch_full_every: u32,
    #[serde(default = "patch_max")]
    pub patch_max: f64,
    /// with patch_from: the nets of the length groups get no piece re-route - always routed whole. Radar board t42d1
    /// 2026-12-09: with piece re-routes CLK40's shortest net came out 210-257 ps (whole: 275 and more), the bumps found
    /// no room, and seed 1 ended at 186 ps (180 allowed; 1039 was a run with the dropped estimate walls on top). With
    /// this on, seed 1 ended at 172 ps but with 3 nets open instead of 1 - so it stays off by default
    #[serde(default)]
    pub patch_skip_groups: bool,
    /// trial repairs at a stall before the negotiation gives up (route.rs negotiate_sub)
    #[serde(default = "two")]
    pub trials: u32,
    /// phase 1 negotiations run side by side, the best kept (0: a third of the cores, at most 4; 1: one)
    #[serde(default)]
    pub candidates: usize,
    /// extra cost (in steps) of a step of a reference-plane net over a gap in its layer's reference planes
    #[serde(default = "ref_penalty")]
    pub ref_penalty: f64,
    /// pair plans keep off the board's edge: a plan takes no cell within `plan_edge` mm of the outline, but for
    /// `plan_edge_reach` mm round its own two ends, where it comes from or goes to a pad near the edge (0 mm, the
    /// default: no such rule; a reach of 0: twice `plan_edge`). A plan is the shortest way of a fat net, so along a
    /// narrow part of the board the plans took the lanes at its edges and left the middle empty - and the single
    /// nets that come in at the edge had no way past them (board G: a 10 mm neck, chip 2's / 4's pairs at 0.35 -
    /// 1.5 mm from its edges on two layers, 2.4 - 5 mm free in its middle, 2 - 5 nets open at its mouth). A rule and
    /// not a price: a step there at twice its cost moved a chip's four pairs when they were planned alone and none
    /// of them when all 21 negotiated; at 21 times its cost three of the four moved and two plans ended on each
    /// other's cells. A plan that finds no way under the rule is made again without it (the log names it). The reach:
    /// on the board G the default (3 mm for 1.5) left two of a chip's plans crossing where they leave the band
    /// beside another chip's pairs; with 5 mm all 21 plans ended clean, 1.53 - 1.57 mm off the neck's edges
    #[serde(default)]
    pub plan_edge: f64,
    #[serde(default)]
    pub plan_edge_reach: f64,
    /// candidates side by side: the race they are in (not from the spec)
    #[serde(skip)]
    pub race: Option<std::sync::Arc<Race>>,
    #[serde(skip)]
    pub race_id: usize,
}

/// phase 1 candidates side by side: the first one that ends clean (no conflicts left) stops the others; one that lags
/// far behind the best at the same round (from round 8: more than 1.5 x + 5 conflicting nets) gives up
#[derive(Default)]
pub struct Race {
    pub done: std::sync::atomic::AtomicBool,
    /// per candidate its conflicting + unrouted nets after each round
    pub conf: std::sync::Mutex<Vec<Vec<usize>>>,
}

fn two() -> u32 {
    2
}

fn patch_margin() -> f64 {
    1.5
}

fn patch_full_every() -> u32 {
    4
}

fn patch_max() -> f64 {
    40.0
}

fn ref_penalty() -> f64 {
    8.0
}

fn queue_schedule() -> String {
    "queue".into()
}

fn stall_iters() -> usize {
    8
}

fn rrr_rounds() -> usize {
    4
}
fn rrr_pocket_max() -> usize {
    10
}
fn rrr_pocket_iters() -> usize {
    16
}
fn anti_cycle_iters() -> usize {
    4
}
fn rrr_s() -> f64 {
    300.0
}
fn rrr_victims() -> usize {
    8
}
fn pres_max() -> f64 {
    200.0
}
fn three_u32() -> u32 {
    3
}
fn six() -> i32 {
    6
}

fn yes() -> bool {
    true
}
fn capf() -> f64 {
    0.8
}
fn one_usize() -> usize {
    1
}

#[derive(Deserialize, Clone)]
pub struct Spec {
    pub res: f64,
    /// routing layers (copper indices, stack order)
    pub route_layers: Vec<usize>,
    /// per routing layer step-cost multiplier
    pub layer_cost: Vec<f64>,
    pub clearance: f64,
    /// raster margin added to every keep-out radius (mm)
    pub quant: f64,
    pub neck_len: f64,
    pub via_d: f64,
    pub via_drill: f64,
    pub nets: Vec<NetSpec>,
    pub params: Params,
    /// nets whose copper is ignored as an obstacle on routing layers (none by default)
    #[serde(default)]
    pub ignore_nets: Vec<String>,
    /// differential pairs (their members are also in `nets`: routed as pair breakouts in phase 2)
    #[serde(default)]
    pub pairs: Vec<crate::pairs::PairSpec>,
    /// plane-net pads without a way to their plane: each gets a track to the nearest legal via inside the plane (phase 3)
    #[serde(default)]
    pub stitches: Vec<Stitch>,
    #[serde(default = "stitch_w")]
    pub stitch_width: f64,
    /// BGA escape ends that get a via each before the main negotiation (phase 0c)
    #[serde(default)]
    pub fanout: Vec<Stitch>,
    /// no fan-out via within this distance (mm) of any escape end
    #[serde(default)]
    pub fanout_keep: f64,
    /// nets routed with the pair members (phase 0b): they share the pairs' corridor and would be walled in later
    #[serde(default)]
    pub early: Vec<String>,
    /// plane nets (not routed): every island of their copper without a via into their plane gets a stitch
    #[serde(default)]
    pub planes: Vec<String>,
    /// stitch track width per plane net (default stitch_width)
    #[serde(default)]
    pub plane_widths: HashMap<String, f64>,
    /// nets whose zone fills do not block the routing (the pour is refilled round the tracks; e.g. a 2-layer board's
    /// GND pours); their pads and tracks still do
    #[serde(default)]
    pub yield_nets: Vec<String>,
    /// nets whose zone fills are kept: copper the board needs as it was laid (planned supply areas), on whatever copper
    /// layer it lies. A new via of another net keeps its clearance from such a fill as from fixed copper - without
    /// this a fill on a layer that is not routed on gives way to every via (a plane's does, and may), and one on a
    /// routing layer does when its net yields. The net's own vias may stand in its fill.
    #[serde(default)]
    pub keep_fills: Vec<String>,
    /// keep_fills softened, per kept net: mm of the fill's own copper that has to stay between another net's via (its
    /// copper and clearance) and the fill's edge for the via to stand inside the fill. A kept net without an entry
    /// lets no other net's via in
    #[serde(default)]
    pub keep_fill_edge: std::collections::HashMap<String, f64>,
    /// length matching of net groups (a bus): every net within max_delta of the group's longest
    #[serde(default)]
    pub length_groups: Vec<LengthGroup>,
    /// pairs that have to be longer than other nets by a margin (DDR3: the clock after the strobes at the memory)
    #[serde(default)]
    pub pair_lengths: Vec<PairLength>,
    /// per routing layer the copper layers that are its reference planes; nets that must stay over them (pair members
    /// always): a step over a gap in every reference plane costs `ref_penalty` steps more
    #[serde(default)]
    pub ref_layers: Vec<Vec<usize>>,
    #[serde(default)]
    pub ref_nets: Vec<String>,
    /// via types besides the through via (blind / buried / micro): copper layers top..=bottom, sizes, price (x via_cost)
    #[serde(default)]
    pub via_types: Vec<ViaType>,
    /// new vias may sit in (or touch) SMD pads: filled and capped vias (free at JLC on 6+ layers; tools/pcbr.py
    /// default); false: they keep the clearance from every SMD pad
    #[serde(default = "yes")]
    pub via_in_pad: bool,
    /// hole edge to hole edge between a new via and a pad's hole (a connector pin, a screw, a peg), mm; 0 or less than
    /// the board's hole-to-hole distance: that one holds for pad holes too
    #[serde(default)]
    pub pad_hole_to_hole: f64,
    /// what other nets' copper keeps from the hole rim of a plated pad (a connector pin, a plated screw hole), mm:
    /// [outer layers, inner layers]. A new via's hole keeps the same from a plated pad's copper (the larger of the two
    /// on a board with inner layers): KiCad's custom rule for these holes reads both ways. 0 or not more than the
    /// board's hole clearance: that one holds
    #[serde(default)]
    pub pad_hole_clearance: [f64; 2],
    /// what another net's track or new via keeps from a pad's copper, mm (routes.yaml pad_clearance: a fab that etches
    /// tracks 0.09 mm apart can ask more beside a pad - JLC lists "Pad to track clearance 0.1mm"). 0 or not more than
    /// `clearance`: that one holds
    #[serde(default)]
    pub pad_clearance: f64,
    /// the parts whose pads keep `clearance` all the same (ball parts: JLC "Min. 0.09 mm locally for BGA pads")
    #[serde(default)]
    pub pad_clearance_skip: Vec<String>,
    /// a fab's same-net track spacing, mm: the least gap between two tracks of one net that do not join (routes.yaml
    /// same_net_spacing; JLC lists 0.25 mm). The length bumps keep it between their legs. 0: no rule
    #[serde(default)]
    pub same_net_spacing: f64,
    /// nets whose same-net slots are not filled (a sense line that runs beside its own supply track on purpose): they
    /// are named by the check of the routed board instead
    #[serde(default)]
    pub same_net_no_fill: Vec<String>,
    /// signal speed per layer and in a via, for length groups measured in time (LengthGroup.ps)
    #[serde(default)]
    pub delay: Option<Delay>,
}

#[derive(Deserialize, Clone)]
pub struct ViaType {
    pub d: f64,
    pub drill: f64,
    pub top: usize,
    pub bottom: usize,
    #[serde(default = "one")]
    pub cost: f64,
}

#[derive(Deserialize, Clone)]
pub struct LengthGroup {
    pub name: String,
    pub nets: Vec<String>,
    pub max_delta: f64,
    /// how far inside the tolerance a net that is too short is brought, mm: bumps take it to the longest - max_delta +
    /// reserve, and every net shorter than that gets them. 0 (the default): only nets outside the tolerance, to its
    /// middle. A small reserve is for a group measured against a reference that is its longest member (a bus against
    /// its clock pair): the short ones come up to the limit, not half way to the clock
    #[serde(default)]
    pub reserve: f64,
    /// the group is measured in time: each net's delay by the spec's `delay` (its tracks at their layers' speed + its
    /// vias' barrels), max_delta and reserve in ps. A bus is matched to its clock in time, not in length: on a ten-layer
    /// board a mm of outer layer is 5.9 ps, a mm of inner layer 7, a via through the board 10 (board G n27b10r: of
    /// two address lines the 13.4 mm one with three vias passed the board's delay check, the 14.4 mm one with two failed)
    #[serde(default)]
    pub ps: bool,
    /// measured pad to pad instead of as whole nets: two lists of part references. A net is measured along its copper
    /// from its pad on a part of the first list to its pad on a part of the second (skew::pad_path) - a branch off
    /// that way does not count, and only the tracks on the way are bent. Empty: whole nets
    #[serde(default)]
    pub between: Vec<Vec<String>>,
    /// what each net carries besides its copper on the board, in the group's unit (mm, or ps with `ps`): added to the
    /// net's measure wherever the group compares its members - the longest, the tolerance, the bumps, the report's
    /// min / max / spread (`each` stays the copper's own measure). For a bus against its clock where the parts' package
    /// traces differ (board G: an FPGA's address balls 99 to 168 ps, its clock balls 122 - a line 104 ps ahead of
    /// the clock on the board was 70 ahead in all and needed no bumps, the one to watch was another). A net not named
    /// has none; a member that is not joined (measure 0) gets none either
    #[serde(default)]
    pub offsets: std::collections::HashMap<String, f64>,
}

/// Spec.delay: what a mm of track and of via barrel costs in time
#[derive(Deserialize, Clone)]
pub struct Delay {
    /// ps per mm of track, per copper layer (the model's layer order)
    pub layer_ps_mm: Vec<f64>,
    /// each copper layer's depth in the board, mm: a via's barrel between two layers is the difference
    pub layer_z: Vec<f64>,
    /// ps per mm of via barrel
    pub via_ps_mm: f64,
}

/// the pair p / n has to be at least `by` mm longer than the longest of the nets `over` (`aim`: what its bumps try
/// for where there is room; 0 = `by`)
#[derive(Deserialize, Clone)]
pub struct PairLength {
    pub name: String,
    pub p: String,
    pub n: String,
    pub over: Vec<String>,
    /// `by_ps` / `by_mm` (and `aim_ps` / `aim_mm`): how tools/pcbr.py writes the margin of a rule that carries
    /// `ps`, `between` or `offsets` - a router built before those keys finds no `by` and stops, instead of reading
    /// 155 ps as 155 mm over whole nets (serde skips keys it does not know)
    #[serde(alias = "by_ps", alias = "by_mm")]
    pub by: f64,
    #[serde(default, alias = "aim_ps", alias = "aim_mm")]
    pub aim: f64,
    /// measured in time, as a length group with `ps`: `by` / `aim` are ps, each net's delay by the spec's `delay`
    #[serde(default)]
    pub ps: bool,
    /// pad to pad, as a length group's `between`: two lists of part references - each net of the rule (the pair's
    /// members and `over`) from its pad on a part of the first list to its pad on a part of the second
    #[serde(default)]
    pub between: Vec<Vec<String>>,
    /// what each net of the rule carries besides its copper on the board, in the rule's unit (a part's package trace):
    /// added to the net's measure wherever the rule compares the pair with `over`
    #[serde(default)]
    pub offsets: std::collections::HashMap<String, f64>,
}

#[derive(Deserialize, Clone)]
pub struct Stitch {
    pub net: String,
    /// "REF.PAD"
    pub pad: String,
    /// track width (0: the spec's stitch_width)
    #[serde(default)]
    pub width: f64,
}

fn stitch_w() -> f64 {
    0.2
}

pub fn load<T: serde::de::DeserializeOwned>(path: &str) -> T {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    serde_json::from_slice(&b).unwrap_or_else(|e| panic!("parse {path}: {e}"))
}

fn local_s() -> f64 {
    300.0
}
fn local_max() -> usize {
    60
}
fn local_iters() -> usize {
    40
}
