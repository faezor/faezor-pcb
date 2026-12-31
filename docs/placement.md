# Placement: derived rules, Rust placer, place-and-route

Most parts can go anywhere; what matters are implicit engineering rules. They are
**derived** from the netlist and the part specs, never hand-written.

```
place_export.py  (pcbnew)   footprints, pad offsets for 8 rotations in 45-degree steps (KiCad computes them), courtyards
derive_rules.py  (python)   netlist + specs -> run/state/place_rules.json + run/out/place_rules.md
pcbplace         (Rust)     scores / optimises placements against those rules
autoplace.py     (pcbnew)   pcbplace once per seed -> route every placement with pcbr (side by side) -> rank -> report / --apply
place_check.py              gate step: current placement vs the rules (warnings); collisions fail (overlapping
                            courtyards - or, on a board with erc.yaml `part_spacing: jlc_table`, JLC's spacing
                            table for a pair it has a cell for -, touching copper, a part in a screw keep-out)
```

## Rule vocabulary (what Rust understands)

| type | meaning | penalty |
|---|---|---|
| `near` | pad A within `max` mm of pad B: pad centres, or with `edge: true` pad edge to pad edge (the copper gap) | `w·max(0, d−max)` |
| `closer` | pad A nearer to B than pad C is | `w·max(0, d_AB − d_CB)` |
| `loop` | polygon through the pads under `max` mm² | `w·max(0, area − max)` |
| `apart` | nets A and B at least `min` mm apart | `w·max(0, min − d)` |
| `fixed` | part does not move | hard |

plus implicit hard terms: courtyards (union of courtyard graphics and pads + 0.15 mm)
must not overlap on the same side, parts stay inside the outline minus the edge
clearance. Every rule carries a human `why`.

**Pad edge to pad edge** (`edge: true`, all rail-cap rules): the distance between the two pads' copper in the
parts' current rotations, 0 where they overlap. Each pad is its bounding box (`hw`, `hh` from `place_export.py`:
exact for rectangular pads at right angles, within 1 degree of one); a pad turned by another angle (45 degrees, or
board-c's 67 / 113 degree parts) counts as its inscribed circle (`r`), so the measure is never shorter than the real
gap and a 45-degree turn never makes a rule look met (it is at most 0.14 mm longer for an 0402 pad, 0.7 mm for a
SOIC lead). The same measure in Python: `pcbgeom.pad_box` / `pad_gap` (loopcheck's DECOUPLING). Why: between
centres both pads' reach is added, and that depends on the package - a 100 nF cap could never meet 1.5 mm at a
SOIC-16 pin (1.95 mm long pads; the site's USB-UART board had its caps 0.77 mm from the pads, 2.2 mm between
centres, and was flagged wherever they went), while at a BGA ball the same 1.5 mm left 1 mm of gap. The edge limits
are the former centre limits minus 0.65 mm (an 0402 pad plus a QFN pin end-on), so small packages keep their
verdicts; 0.85 mm is also within the placer's reach for an 0603 at a KiCad IC pin (courtyard margins 0.28 + 0.28 +
the 0.25 mm routing gap = 0.81 mm). The placer's jump move puts the cap's pad centre within `max` plus both pads'
reach of the pin.

Centre vs edge on the boards (2026-10-09, `place_check`, committed placements; rail-cap rules only, every other rule
unchanged):

| board | rules outside limits | verdicts that changed (centre mm / limit -> gap mm / limit) |
|---|---|---|
| USB-UART (site board, CH340C SOIC-16) | 2 -> 0 of 6 | C5, C6 100 nF at VCC / V3: 2.2 / 1.5 -> 0.77, 0.75 / 0.85 |
| board-d | 39 -> 38 of 57 | C6 1 µF at U5 OUT (TSOT-23-5, 1.04 mm pads): 2.74 / 2.5 -> 1.56 / 1.85 |
| board-a | 67 -> 65 of 230 | C32 1 µF at U4 LDO2IN: 2.64 / 2.5 -> 1.79 / 1.85; C21 22 µF bulk (1206): 6.2 / 6 -> 4.84 / 5.35 |
| board-c | 37 -> 35 of 74 | C35 bulk at a 1 mm long PMIC pin: 3.59 / 3.5 -> 2.55 / 2.85; C8 10 µF bulk: 6.02 / 6 -> 5.32 / 5.35 |
| board-f, -ap, -rs, board-e | 4/4, 2/4, 4/4, 7/7 unchanged | none |

No rule went from met to missed; far caps stay flagged (board-d's C25 6.6 mm, board-a's 22-47 µF bulk caps 16-31 mm, board-e's
100 nF 1.7 mm from the sensor E's 1.87 mm pads). loopcheck's DECOUPLING on the same measure (warn 2.35 / error 5.35 mm):
11 warnings fewer (caps at 3.1-3.7 mm between centres, 1.7-2.3 mm gap: LQFP / sensor E pins, 0603 caps), none new,
errors unchanged. pcbplace on the USB-UART board (3 seeds, 12 x 60 k moves): the V3 cap at 0.82-0.85 mm, the VCC cap at
1.02 mm (the SOIC's corner pin: its courtyard reaches 0.48 mm past the end pads); with centres both stayed at
1.77-2.27 mm > 1.5 on every seed.

## What is derived

| rule | source |
|---|---|
| decoupling: every supply pin gets its nearest small cap (global matching per net, by pad centres), leftover caps are bulk caps near their nearest supply pin; limits pad edge to pad edge 0.85 / 1.85 / 3.35 mm by value (≤ 0.15 / ≤ 1.5 / > 1.5 µF; regulator output caps ≤ 1.85, proximity bulk caps + 2, bead-output / power-entry bulk 2.35 / 4.35, datasheet caps 1.35 or the spec's `place_max`) | spec `type: supply`, cap values |
| smaller cap closer than bigger cap on the same pin (pad centres, as every rule below) | cap values |
| buck: input hot loop ≤ 6 mm², input cap ≤ 1.5 mm (the cap the netlist anchors to VIN, else the nearest large one it anchors to no other pin), SW → inductor ≤ 2 mm, output caps at the inductor (caps of 4 µF and more on the output rail that are no other converter's input cap and that the netlist anchors to no pin), bootstrap cap, FB divider at FB, FB net ≥ 1 mm from SW | spec `kind: buck` |
| crystal next to the MCU pins, load caps at the crystal | spec `kind: crystal` |
| bead feeds its downstream cap | beads between rails |
| parts on non-rail nets that only touch a connector (termination / protection) at that connector | netlist |
| fixed: connectors, mounting holes, parts locked in KiCad, `erc.yaml place.fixed`, parts the user placed by hand in the browser editor (`run/user_placement.yaml`, `tools/user_placement.py`; `place.free` cannot lift those); everything else (sensors too) moves and rotates | kinds |

Override per board in `erc.yaml`:

```yaml
place:
  fixed: {U6: "thermal: next to the copper pour"}
  free: [J3]
  rot_step: 90        # right angles only (default 45)
```

Rotations: parts turn in 45-degree steps. A part at 45 degrees costs `--angle-cost` (default 2, about one airwire
crossing) in the placer's score, so it is only turned that way when that pays off: odd angles are a risk at assembly
(orientation mix-ups between KiCad and the assembler's placement file), so ask JLCPCB when ordering such a board and
put a note in the order. At 45 degrees the courtyard box is the bounding box of the turned courtyard (never smaller
than the part). Older exports with 4 rotations give the same results as before.

## Review: keeping the derivation honest

Every part must be placed *for a reason*. `derive_rules.py` checks its own output:

| finding | meaning |
|---|---|
| `UNANCHORED` | a cap / inductor / bead / crystal got no rule at all |
| `WEAK_ANCHOR` | a part is anchored only by "nearest pin in the current placement" (leftover bulk caps) |
| `REGULATOR_CAP` (error) | an LDO/buck input or output has no cap rule although a cap exists on that net |

Findings go to `run/state/place_rules_review.json`, the `## Review` section of
`run/out/place_rules.md`, and the `placement rules` gate step. `place_check` also draws
`run/out/place_anchors.png`: every rule as a line from the part to its anchor pin
(green within limit, orange over, red weak), so a mis-anchored part is obvious.

Reasoned anchors, in priority order: datasheet-required caps (spec pin `cap:`, optional
`place_max`) → the netlist's own anchors for caps (`graph["anchors"]`: gen/build.py names the pin each
cap serves; limit by value, pad edge to pad edge) → buck parts → regulator output caps (stability) → per-pin decoupling
(global nearest matching) → filter bulk caps at the bead output → input bulk caps at the
power connector → signal filter caps (e.g. NRST) at their IC pin → only then proximity
(flagged weak). Whose cap it is, the netlist says first: a pin's datasheet-required cap is the one anchored to that
pin (without such an anchor: the caps anchored to no other pin), and a cap anchored to a pin is no buck's output cap
because it sits on that buck's output rail. Before 2026-12-04 both rules took every cap on the net - a 5 V rail
feeding twelve converters had twelve rules "output cap at the inductor, 3 mm" for their input caps 70 - 100 mm away,
and a regulator's VIN held eight caps, among them the buck's output caps before it and four loads' 100 nF.

An anchored cap's limit is the one by its value - what the placer aims for. Where the part's own spec gives that cap
a reach (a `decoupling` rule with `within` for the pin's group and the cap's value, the rule `tools/speccheck.py`
judges), the rule carries it (`spec: {within, pins}`), and `place_check` and `anchorcheck` list a cap that is over
the limit by value and inside that reach apart instead of as a finding: one verdict for one cap, the spec's. A BGA
whose spec holds its vendor's layout as 37 reach rules had 61 caps "over their limit" in both reports, 34 of them
inside the reach the same gate's spec check passes.

Proximity alone cannot catch a part placed far from its pin: a cap anchored by proximity is anchored to whatever
pin it happens to sit next to. A board's 10 µF buck input cap - anchored to VIN in its netlist - was placed 121 mm
away while a 100 nF at the pin satisfied the decoupling rule, and every check passed. Hence the netlist anchors here,
and `tools/anchorcheck.py` in the gate: a cap far from the pin its anchor or its datasheet names fails the gate
(more than 5x its limit and 15 mm), where a placement rule is only a warning.

This came from a real miss: the sensor F's 10 µF LDO output cap was a leftover
"bulk cap near U1" and the placer parked it away from the LDO. The review then found
five more such parts on the radar board (input bulk, NRST cap, three bead-filter caps);
all now have reasoned rules and regression tests.

## Place and route with pcbr (`tools/autoplace.py`)

```
python3 tools/jobs.py start --board <b> --label autoplace -- tools/ws.sh run boards/<b> \
    'cd $PCB_WS && $KPY wb/autoplace.py [--seeds 1,2,3,4,5,6] [--parallel 4] [--apply]'
```

The placer's score is a quick stand-in (microseconds per move); the router decides. So: one placement per seed (each
the best of its own population-annealing run - independent placements, not near-copies of one run's best), each plus
the current placement routed by the whole pcbr flow on a scratch board (tracks off, the project's rules, zones
refilled), `--parallel` flows side by side with the same router settings, ranked by unconnected, routed nets, DRC
errors, then length + via cost + rule penalty. The report (`run/out/autoplace.md`) gives the rank correlation between
the placer's score and the routed result - how far the quick estimate can be trusted on this board. `--apply` writes
the winner's routed board to `project/board.kicad_pcb` (backup in `run/state/place/`); otherwise nothing committed
changes.

### Benchmark (2026-10-08): automatic vs the committed placements, all routed by pcbr

After the pour weight, the per-part routing gap and linear rule penalties (seeds 1-6, 4 flows side by side on the Mac):

| board | best automatic | committed placement |
|---|---|---|
| board-e | 91 mm, 12 vias | 176 mm, 10 vias |
| board-f / -rs | 34 mm, 9 vias | 131 mm, 13 vias |
| board-f-ap | 31 mm, 9 vias | 30 mm, 9 vias (itself auto-placed in September) |
| board-d | 611-693 mm, 78-88 vias | 510 mm, 72 vias |

Everything routed, 0 DRC errors. board-d: 3 of 6 automatic placements without unconnected GND (before the changes 0 of 6);
they meet more rules (28-32 of 57 missed vs 39) but are 20-35 % longer - the committed placement's structure (power chain
in signal-flow order, functional groups) is what the placer does not find yet. The placer's score still hardly predicts
the routed ranking there (correlation 0.07; 0.7 on the board-f boards).

### Live view (`pcbplace --live <dir>`)

With `PCBW_LIVE=1` (the web site's job image) autoplace gives each seed's pcbplace `--live run/live/place-seed<n>`:
a step log of chain 0 (16 samples of its parts per temperature step, the step's temperature and cost terms, the best
of all chains, selections that replace chain 0, routed steps with `--route`, the final placement), which the site's
board page plays while the placer runs. The recording happens between pieces of chain 0's move loop, so the moves,
their random numbers and the result are the same with or without it (test `live_does_not_change_the_search`, and
byte-identical out.json on the bench boards). Format and numbers: `docs/pcbr.md`, "Live view".

## Search

Population annealing: `--chains` annealers share one temperature schedule; after
each of `--epochs` the worst `--select` fraction restarts from copies of the best.
Moves: shift, rotate, swap identical footprints, rule-driven jump (put a cap next to its pin).
Incremental cost (only touched nets / rules / overlaps are re-evaluated): 12–36 µs
per move on the radar board vs 155–470 µs full. A greedy legalisation pass removes
any residual overlap.

Measured on the radar board (36 chains, best / median result):

| moves/chain | independent | selection 0.25 | selection 0.5 |
|---|---|---|---|
| 150 k | 701–712 / ~1015 | 580–701 / 592–706 | 677 / ~689 |
| 450 k | 656–715 / ~1024 | 594–609 / ~610 | 542–615 / 553–622 |

## Place and route, radar node (2026-09-23)

6 candidates + the committed placement (not by hand: coordinates written by Claude in `run/build_pcb.py`, 2026-09-17, routed then by Freerouting), each routed from scratch by pcbroute (GND left to the pour):

| placement | length mm | vias | bends | rules violated | rule penalty | airwire crossings |
|---|---|---|---|---|---|---|
| committed placement | 519 | 59 | 109 | 35 / 59 | 2767 | 75 |
| best candidate | **450** | **54** | **82** | 20 / 59 | 12.9 | 42 |
| range of the other 5 | 445–464 | 54–65 | 58–79 | 16–21 | 12–15 | 40–42 |

Placer cost vs routed result, rank correlation **0.86**: the fast estimate ranks
placements like the real router. Remaining violations are mostly 100 nF caps at
1.6–1.9 mm instead of 1.5 mm.

Missing before applying it to a real board: an antenna keep-out for the radar
(`keepout` rule / rule area), and a final all-nets route incl. GND stitching
(`autoplace.py --apply` does that).

## Block placement: re-arranging a proven layout (`tools/blockplace.py`)

For boards derived from a validated reference (evaluation board, previous revision) that need a new outline or a new
mechanical arrangement. Placing 260 parts flat and routing from scratch would throw away what makes the reference
good: BGA fan-outs, half-bridge hot loops, decoupling at the pins, stitching. Block placement moves whole functional
blocks **with their own copper** and leaves only the wiring between blocks to pcbr.

```
tools/blockplace.py blocks boards/<b>   parts -> blocks, regions per side   run/state/blocks.json, run/out/blocks.png
tools/blockplace.py place  boards/<b>   smallest round board                 run/place_blocks.yaml, run/out/blocks_placed.png
tools/blockplace.py build  boards/<b>   moved board + planes                 project/board.kicad_pcb  -> pcbr_flow.sh
```

Configuration: `boards/<b>/blocks.yaml` (example: `boards/board-c/blocks.yaml`)

| key | meaning |
|---|---|
| `source` | the board to take parts and copper from |
| `center` | the axis (coordinates or a part ref, e.g. the angle sensor over a motor shaft) |
| `anchors` | block -> its active parts / connectors / power parts; every other part follows the anchor pad it sits next to on a shared net in the reference (the designer's intent: the 100 nF next to "its" pin) |
| `global_nets`, `plane_nets` | a passive follows a supply / ground net only when it has no other net; plane nets carry no placement weight |
| `fixed` | blocks that stay (e.g. MCU + driver + sensor on the axis); a block holding a part the user placed (`run/user_placement.yaml`) is fixed too, and `build` refuses a pose that would move it |
| `symmetry` | rotational groups: members turned about the axis so their terminal pads sit at `step_deg` spacing on ONE radius (searched) - e.g. three phase half-bridges with their motor terminals on an equilateral triangle |
| `weights` | EMC weights of the connection length between blocks (gate drive / current sense > power > signals) |
| `island_gap` | movable blocks split into islands of parts within this gap |
| `float` | part patterns that join no block (test pads, ...): each moves on its own - a fixed block must not inherit a part that sits far out |
| `planes` | nets filled over the whole new outline at the lowest priority (e.g. GND on the plane layers); `r_min` makes it an annulus (DC link / power ground in the ring of the power stage) |
| `split_symmetric` | symmetry members split into islands too; only the island with the terminal stays in the group, the rest moves freely (weights keep it close) |
| `rot_steps` | allowed rotations of movable blocks (default 0/90/180/270; 45 deg steps pack tighter) |

| `build` | hybrid with autoplace: `move_only: [blocks]` - only these move (with their copper), every other part stays free and unplaced; `lock: true` locks them and their copper (autoplace keeps locked copper, place_export turns locked outer-layer copper into obstacles); `symmetry_pose: {theta0, rt, spin}` + `R` - the symmetry group's pose given instead of searched |

`place --start` continues from the last `run/place_blocks.yaml` (its radius is the upper bound) - longer refinement
runs without starting over.

What the build keeps per block: footprints; tracks / vias whose net has pins in the block and that lie inside the
block's region (+1 mm); copper zones cut into one piece per block. It drops the wiring between blocks, rule areas and
all board graphics (old outline, labels). Then route with `tools/pcbr_flow.sh` as usual.

### Lessons (board-c v5, 2026-10-08)

- **Footprints without courtyard** (common in Altium imports): the footprint's bounding box includes the import's
  assembly drawings on User layers and is far bigger than the part. Use pads + body outline on silk / fab
  (`place_export.py` and `blockplace.py` do).
- **Layer names are user names**: `GetLayerName()` returns "Top Courtyard" / "Top Overlay" on an imported board; test
  `GetLayer()` against `pcbnew.F_CrtYd` etc. (`place_export.py` missed every courtyard of board-c before).
- **The reference overlaps itself**: tall cans stand over low parts' pads; the overlap two blocks have in the reference
  is allowed, only overlap beyond it counts. Otherwise not even the reference's own size is "legal".
- **Rigid blocks inherit loose spots** (a connector 20 mm from its transceivers, an input filter far from its
  connector): split movable blocks into islands.
- **Search**: random restarts at a smaller radius fail; the last legal placement shrunk radially (warm start, low
  temperature, only repaired) finds it. Bisection on the radius with warm starts; overlaps evaluated incrementally
  (pairs with the moved block only, ~10x faster).
- **Blocks carry copper beyond their courtyards** (fan-outs, stitching, short tracks): keeping only the courtyards
  apart let the moved blocks' tracks and vias run into each other (first round route: 62 shorts). The block shape
  includes its own tracks / vias per copper layer (`copper_reach`, `copper_gap`); zones are refilled and stay out.
  Zone pieces get unique priorities per block (equal priorities of overlapping zones are a DRC error). THT pads count
  on every copper layer. Leave routing channels: with blocks' copper abutting (`copper_gap` 0.1) the wiring between
  two dense blocks (PMIC <-> MCU, ~20 lines) found no path; 0.4 mm (0.8 mm channels) is the board-c setting.
- **Phase blocks may turn about their own terminal** (`spin`, the same for all members of a symmetry group): an
  elongated half-bridge can lie tangentially instead of radially.
- **A fixed block must not hold a far-out part**: a test pad that joined the fixed core through its MCU net sat at
  r 44 mm and capped the board at 89 mm whatever the search did (`float`). Check each block's extent from the axis
  (`blocks.json` regions) before searching.
- **Rigid power blocks set the floor**: with the reference's elongated half-bridge arrangement as rigid blocks the
  board-c search ends at 82 mm (from 90); below that the power stage itself has to be laid out compactly.
- **Rotation sense**: shapely/our poses use x' = x cos a - y sin a on y-down board coordinates; KiCad's
  `Rotate(centre, EDA_ANGLE(+a))` turns the other way - apply `-a`.

## Layout blocks: laying out a group by hand (`tools/layoutblock.py`)

For a group the router cannot be trusted with: a switching regulator's power stage (hot loops, switch nodes, gate
drive and bootstrap caps around a fine-pitch IC), a crystal, an RF match - wherever the datasheet's layout example
says where each part goes. `blockplace.py` moves groups that are already laid out; this tool creates them. The agent
describes the group in `run/layout_blocks.yaml`; the board's `run/build_pcb.py` places it and draws its copper, and the
router only joins what leaves the group (input, output, bus, plane vias).

```
lb = layoutblock.Blocks(WS)        # in run/build_pcb.py, after the anchors are placed, before every other part
exact, loose = lb.place(fps)       # exact: placed (mark them placed); loose: wishes for the build's own search
lb.via_points()                    # [(side, x, y)]: keep other parts off the blocks' vias
lb.copper(board, nets)             # the blocks' tracks and vias (locked; the router keeps them)
dru += lb.dru(fps)                 # KiCad rule: the blocks' own courtyard overlaps are intended
tools/layoutblock.py pins    boards/<b> U7    the anchor's pads relative to its centre (to write a block)
tools/layoutblock.py check   boards/<b>       every block part on its target, its vias there    LAYOUTBLOCK_OK / _FAIL
tools/layoutblock.py waivers boards/<b>       the blocks' courtyard overlaps into erc.yaml (PLACE:<a>:<b>)
```

| key | meaning |
|---|---|
| `anchor` | the part the block is built around (the build places it first) |
| `coords` | `anchor` (default): mm relative to the anchor's centre; `board`: board mm with the anchor where the build put it. Seen from the top either way |
| `side` | the block's side (default: the anchor's) |
| `parts` | `ref: {net: [x, y]}` - where each net's pad goes; the rotation is solved. A part whose pads cannot all land (on the bottom a footprint is mirrored: a SOT-23's gate above its source on the top is below it on the bottom) is reported (`LAYOUTBLOCK_WARN`) and placed loose |
| `loose` | parts placed only near their target (the build's search), e.g. at a board edge; tracks to them are left to the router |
| `tracks` | `{net, width, layer, path}`; layer `S` = the block's side, `O` = the other outer side, or a KiCad name (`In3.Cu`); a path point is a part (its pad on the net), `REF:PIN` / `REF:PIN@x,y` (the pin's pad nearest x, y), `[x, y]` or a via's name |
| `vias`, `plane_vias` | named vias (`{V1: {net, at}}`, for tracks through an inner layer) and plane vias (`{GND: [[x, y], ...]}`) |
| `copy` | the same block around another anchor: `refs` (part map), `nets` (`{"BB_*": "AX_*"}`), `transform: auto` (the mirror / rotation that turns the source anchor's pads onto the copy's - found, or a failure when none exists), and per copy `parts` / `vias` (moved), `loose`, `drop` (parts it lacks), `drop_tracks` (`[[net, ref, ref]]`), `plane_vias` (replaced) |

Lessons (2026-10-28, two TPS55288 buck-boost stages on a crowded 6-layer board, 7-14 nets open around them in every
router run until the stages were laid out by hand; then the router had nothing left to fight over around them):
- **The vendor courtyard is not the clearance**: a VQFN land pattern with a courtyard 1.3 mm beyond its pins puts every
  bootstrap and VCC cap "inside" it. The block's own overlaps get a KiCad rule (`dru()`) and erc.yaml waivers
  (`waivers`) instead of moving the caps away from the pins.
- **Through vias land on the other side**: a block on the top with a bottom part under it - a plane or gate-drive via
  there must miss that part's pads (DRC shows it; move the via in the copy, `vias:`).
- **Copies of one stage on opposite sides** are mirror images: a bottom-side IC at 0 deg has its pin rows mirrored in
  x; with `transform: auto` the copy needs no hand-made coordinates.

## GPU placement: tried and dropped (2026-10-08)

The population annealing above, ported to the GPU (wgpu / Metal on the Mac M2 Pro: one thread per chain, the same
cost model in f32 with the same incremental evaluation, moves and schedule; selection between epochs on the host;
the best 64 chains legalised and scored by the CPU code, so both are judged by the same f64 cost). Radar board,
3 seeds each, best legal cost (lower is better):

| search | time | best cost per seed | median |
|---|---|---|---|
| CPU, 36 chains x 25 k moves | 1.3 s | 1828 / 1659 / 1618 | 1659 |
| CPU, 36 x 100 k | 3.5 s | 1061 / 1086 / 1456 | 1086 |
| CPU, 36 x 400 k | 12 s | 1076 / 1027 / 1078 | 1076 |
| GPU, 4096 chains x 500 | 6 s | 4647 / 3213 / 2834 | 3213 |
| GPU, 4096 x 2000 | 15 s | 2475 / 2085 / 2637 | 2475 |
| GPU, 4096 x 8000 | 51 s | 1699 / 1733 / 1340 | 1699 |

The GPU made 0.65 M moves/s (4096 chains; 1024 chains: 0.2 M), the CPU 1.2 M moves/s on 12 cores (4.7 us per
incremental move). A GPU thread runs this branchy, memory-bound evaluation ~1000x slower than a CPU core, so the GPU
only gets throughput from thousands of short chains - and annealing needs long chains: after 51 s the GPU's
placements are still worse than the CPU's after 3.5 s. Not kept; the code is in the git history
(the placer's GPU path, since removed).
