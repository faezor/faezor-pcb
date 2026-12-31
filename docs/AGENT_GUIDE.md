# Agent guide: designing a full board in pcb-workbench

For a new agent (or human) picking this repo up cold. Read `README.md` first;
this file is the workflow and the lessons behind it. Every rule below cost at least one failed run, a wrong result,
or a respin.

## 0. Ground rules

- All PCB work lives in this repo. Commit + push after each coherent change (main branch). Never commit
  regenerable scratch (router rasters, `cache/`, vendor files); check `git status` before `git add -A`.
- Every tool prints one `*_OK` / `*_FAIL` line and exits non-zero on failure. Trust exit codes, not the
  presence of an output file (a crashed build leaves the previous DRC report behind).
- KiCad 10 everywhere (since 2026-10-09): `tools/ws.sh run boards/<b> '...'` gives a workspace of symlinks per board
  with `$KPY` = KiCad 10's python and `$KCLI` = its kicad-cli (the Mac's app; on Linux the Flatpak via `tools/kpy10`,
  `tools/kcli10`), here or on the remote in `.pcbw.env` (`docs/setup.md`); `bin/kicad` / `bin/check` use the same.
  The Docker image (KiCad 10.0.6, also the web site's job base) only on request (`PCB_KICAD=image`). Boards saved by
  KiCad 9 open in 10 and are saved in 10's format from then on (KiCad 9 cannot open them again).
  KiCad 10's Python API: flip a footprint with `fp.Flip(pos, pcbnew.FLIP_DIRECTION_LEFT_RIGHT)` (or `_TOP_BOTTOM`),
  module constants, no `FLIP_DIRECTION.` enum; KiCad 9's `Flip(pos, True)` means TOP_BOTTOM in 10, not left-right.
  Host python has numpy/scipy/shapely/PIL; the image has pcbnew + PIL, **no shapely**; the Mac's KiCad python has
  no PyYAML.
- Vendor design files (a chip vendor's reference design) go to git-ignored `cache/<vendor>/`; commit only derived data. Never ask
  for or use the user's vendor credentials: the user downloads, we read.
- Long jobs (routing, transplants, solver tables) run in the background with a time limit and a memory
  budget (`tools/jobs.py` or the MCP server's job tools, `docs/agents.md`: one heavy job at a time, cancel by job,
  never by process name); never poll with sleep loops. Check `free -g` before starting anything that allocates GBs.
- Before calling a board orderable: `bin/check boards/<b>` prints `CHECK_OK`, or every finding is waived in
  `erc.yaml` with a reason, or reported to the user. Say plainly what is not done.
- Fab target: JLCPCB.

## 1. Board lifecycle

```
research/   requirements, interface analysis, vendor-derived tables (cited)
gen/        generators: netlist (build.py), specs, vendor extraction
run/        build_pcb.py (placement + planes), routes.yaml (routing spec), state/ (graph, transplant), out/
project/    KiCad project (generated), <lib>.pretty footprints
erc.yaml    rails, external levels, waivers with reasons
share.yaml  share page
```

1. **Requirements / interfaces.** For a module replacement, extract what the carrier really uses:
   `tools/module_usage.py <carrier net.xml> --ref <U>` (looks through series resistors). Write a pin map
   (`pinmap.yaml`) and a checker against the vendor pinmux (a board's own `check_pinmap.py`).
2. **Parts.** `tools/parts.py` for JLC/LCSC stock and datasheets; check stock early (`check_stock.py`).
   An order number is a second name for the part, and nothing ties it to the value by itself: read the value on the
   part's page when you pick it (`parts.py <LCSC>` prints it), and `tools/valuecheck.py` (in the gate) compares every
   R / C / L value with the ordered part. In UNI-ROYAL's numbers the letter is the multiplier: `500L` = 0.5 ohm,
   `500M` = 0.05 ohm.
   Parts JLC cannot supply (big SoCs, PMICs) are consigned: list them in the report.
3. **Datasheets and specs.** No part without its datasheet: every part that is not a generic passive (R, C, L,
   ferrite beads by value and package; plain headers and terminals; holes, fiducials, test points) gets a spec
   (`specs/parts/<mpn>.yaml`, or the board's own `specs/`) whose `source` names its PDF by sha256 (a file in the board's
   research/, or url + sha256 for the git-ignored cache; PDFs never go into git: `tools/fetch_datasheet.py --fill`),
   per-pin tables and every limit and rule cited by page + verbatim quote, guesses marked `unverified`, and the part's
   rules for the board (straps, pulls, decoupling, reach, keep-outs) - docs/part-spec-format.md. `verc.py` fails pins
   driven outside their range; `speccheck.py` fails a missing or changed datasheet, a quote not in it, a broken rule.
4. **Netlist as code.** `gen/build.py` writes `run/state/circuit_graph.json` (the only netlist source),
   symbols, footprints and the schematic (`symgen.py`, `schgen.py`, `fpgen.py`). Never hand-edit nets in
   KiCad. `tools/netaudit.py` checks graph = schematic = PCB pin by pin. The schematic is drawn like an engineer's
   (docs/schematic.md): A4 sheets split by function, one framed block per function named and annotated from
   `run/annotations.yaml`, support parts at the pin in `graph["anchors"]`; `tools/schcheck.py` checks it.
5. **Reuse the vendor reference design wherever it exists** (it is validated silicon-level work):
   - circuit: `tools/refdiff.py` diffs our netlist pin by pin against the reference (follows 0-ohm links,
     drops DNP parts); adopt its values and topology unless there is a reason not to;
   - layout: `tools/gerber.py` (Gerber incl. macros/polarity), IPC-356 (pads/vias/nets), Allegro
     `pstxnet` (`tools/allegro_net.py`). The full pattern, as a board's own extract and transplant scripts do it:
     map reference nets to ours via anchors (balls, pads of parts placed at the
     reference positions), transplant DDR routes, BGA escape fan-out (clipped at the SoC window, 0.2 mm
     past it - never leave sliver stubs), plane islands and pours, then a spacing-repair pass.
   - Verify what you copied: DDR lengths vs the untouched reference (`lencheck.py` `length_ref`), footprint
     ball positions vs the reference (µm).
6. **Stackup + impedance** before routing: pick the fab stackup closest to the reference
   (`cache/jlc_stackups`, from github.com/gsuberland/jlcpcb_autogenerated_stackups), then
   `tools/zsolve.py` (2D field solver; validated within 2-4 % against a vendor's own impedance table) for
   widths/gaps per layer. Respect the fab minimum track (JLC 0.09 mm): widen and solve for the gap instead.
7. **Placement** (`run/build_pcb.py` pattern): connectors on carrier-derived positions (checked pad by
   pad), ICs from a floorplan, reference parts at reference positions, the rest near the pad they serve.
   See section 3 for the placement rules that make boards routable.
8. **Planes + stitching** in the same build; fill zones in a separate process
   (`bin/kicad <b> python3 /workspace/wb/refill_zones.py` - `ZONE_FILLER` inside the build segfaults).
9. **Routing** (section 4), then **gate** (`bin/check`), BOM/CPL (`gen_bom.py`, `gen_cpl.py` with
   `run/cpl_rotfix.yaml`, `cpl_check.py` with `run/cpl_remap.json`; parts without a JLC model / consigned parts
   are waived in `erc.yaml` as `CPL:<ref>` / `STOCK:<ref>` with a reason; JLC's pad rows symmetrically further
   out / in than ours with the pads still overlapping is a `LANDPATTERN` warning, no waiver), fab files
   (`tools/fab_export.sh` -> `run/out/gerbers_jlcpcb.zip`), 3D models (section 6), **share**.
10. **Write the board's story** while it is fresh: `boards/<b>/DEVELOPMENT.md` (task, decisions and why, what
    failed, timeline) and a lab book of runs (`ROUTING_HANDOFF.md`).

Typical rebuild (KiCad 10; `push`/`pull` do nothing when no remote is configured):
```
python3 boards/<b>/gen/build.py && python3 tools/gen_bom.py boards/<b>
tools/ws.sh push boards/<b> tools
tools/ws.sh run boards/<b> 'cd $PCB_WS && rm -f project/board.kicad_pcb && $KPY run/build_pcb.py &&
  $KPY wb/refill_zones.py project/board.kicad_pcb && cp project/board.kicad_pcb run/state/board_prerouting.kicad_pcb &&
  python3 wb/drc_rules.py --beside project/board.kicad_pcb run/state/board_prerouting.kicad_pcb'
tools/ws.sh pull boards/<b>/run/state          # a remote's board is the newer one: bring it back before committing
```

## 2. JLC facts we rely on (checked online, 2026-09)

| item | value |
|---|---|
| track / space (multilayer) | 3.5 / 3.5 mil (0.0889 mm); HDI 3/3 mil costs extra |
| via | 0.15 mm drill / 0.25 mm pad minimum; we use 0.35/0.2 under 0.5 mm-pitch BGAs |
| via-in-pad (filled, capped) | free on 6+ layers; on 2/4 layers it is a paid process |
| 8-layer 1.2 mm stackups | 12 templates; `JLC081211-1080D` = 1.24 mm (CM5 thickness), 1080 0.071 / core 0.100 / 1080+7628 0.272 |
| impedance tolerance | ±10 % |
| copper | outer 1 oz or 2 oz (35 / 70 um); inner 0.5, 1 or 2 oz; 2 oz on a multilayer board needs >= 0.15 mm track and space (fine-pitch MCUs / 0.5 mm ICs at 0.10 mm spacing rule it out - pick packages that escape at 0.15/0.15 if a power board needs 2 oz); 2 oz halves a power plane's loss; high-current paths: `tools/currentcheck.py` (erc.yaml `current_paths`) |

## 3. Placement rules that make a board routable

- Courtyard-to-courtyard packing walls pins in: keep a routing lane (0.45 mm) around IC courtyards.
- Stitching vias next to IC pads must leave a track lane (0.3 mm) unless they sit in the pad.
- Parts on the far side under a BGA must not cover balls that escape through via-in-pad (eMMC, etc.).
- AC-coupling caps of a differential pair sit side by side, same side, pitch >= pad width + 0.1 mm, in a
  reserved corridor in front of the pair's escape.
- Spatial-bin collision checks: query the 3x3 neighbourhood (a +-0.6 mm corner sample missed neighbours
  and produced most DRC errors on a 10-layer board).
- Check congestion with `pcbr model.json spec.json --congestion-gate gate.json` before a long run.
  Every walled-in pad found this way was a placement/transplant bug, not a router problem.
  `PCBROUTE_EVAL=1` with `--diag` gives the same walled-in answer in ~3 s instead of ~1-2 min (one distance
  map per layer + one component labelling per net class, exact only near each net's own copper) plus a RUDY
  congestion overflow and MST length per net: `run/state/rs/eval.json`.
- No through via in front of a fine-pitch signal pin (0.8 mm escape strip beyond a QFN/SOIC lead): it walls the
  pin in on every layer (a 10-layer board: three bottom caps' GND vias closed the PHY's MDI pins).
- Placement search: a board-specific evolution (`tools/placeopt.py`) evolves the free IC groups' positions against those checks
  with hard constraints (no new overlaps/violations, passives stay at their pins, net-length caps, power areas);
  its winner still has to be routed with the real flow.

## 4. Routing

**Whole boards: `pcbr`** - `docs/pcbr.md` (inputs, flow, phases, debugging); skills `route-board` and
`diagnose-open-net`. One command routes, applies, refills, runs KiCad's DRC and cleans up - as a job:
```
python3 tools/jobs.py start --board <b> --label 'route t1' -- tools/ws.sh run boards/<b> 'bash $R/tools/pcbr_flow.sh t1'
```
(MCP: `route_board(board, 't1')`, which also pushes and builds the router.)
What made a 10-layer BGA board route completely (each found by diagnosing an open net, none by tuning parameters):
- differential pairs first, planned as one fat net, the members routed onto the plan; nets that share the pairs'
  corridor go with them (`early_nets`), or the pairs wall them in;
- BGA escapes that end side by side get their vias first (`fanout:`), none right at the escape ends;
- no stitching via of the build in front of an escape end, none placed blind far from its pad (the router stitches
  those, seeing the routing);
- length matching measured exactly as the gate measures it (after the stub trim, through the AC caps), in rounds;
- KiCad has the last word: clean-up rounds are reverted if KiCad sees a net lose a connection, and what KiCad still
  calls unconnected gets an explicit stitch.
- DDR from a reference is not length-matched on the board alone (the reference: 5-11 mm spread per byte lane; the controller
  trains per bit). Reproduce the reference, don't "fix" it.

Other boards: a board without routing settings gets them derived from itself (layers, planes, widths, grid; `SPEC_OK`
prints them); `tools/pcbr_regress.py` routes every board in the repo from its placement and compares with the
committed DRC - run it after router changes. After a small change re-route only what changed (`PCBR_ECO_FROM`,
MCP `eco_from`). `via_in_pad: false` in routes.yaml keeps new vias off SMD pads (via-in-pad is a paid process on 2 / 4 layers at JLC).
- Always refill zones after routing, then DRC (the flow does).

For small boards, use the same pcbr flow. For a partial run, pass `--only NET1 NET2` after
the tag. Check the final board with a full run before promoting it.

## 5. KiCad / tooling pitfalls

| symptom | cause / fix |
|---|---|
| heredoc scripts do nothing in docker | use `bin/kicad` (passes `-i`) |
| bindings corrupt after deleting items | never `Remove()` via SWIG; edit s-expressions with `tools/pcbedit.py` |
| zones land on F.Cu | `ZONE.SetLayer` doesn't stick in KiCad 9 python: `SetLayerSet(LSET)` |
| build exits 139 | `ZONE_FILLER` in the build process: fill in a separate process (`refill_zones.py`) |
| DRC "passes" after a crash | stale report: check the build's exit code and the report timestamp |
| `PCB_VIA::SetWidth` assert spam | harmless in 9.0.2 (no layer argument) |
| PIL DecompressionBombError | set `Image.MAX_IMAGE_PIXELS = None` for big fab-drawing renders |
| spade `add_constraint_and_split` panics | pre-split constraint segments at all intersections, add with `try_add_constraint` |
| vendor fab drawing only as Gerber | render `fab.art` with `tools/gerber.py` + PIL and read the stackup/impedance tables |
| old code built on the Mac after a push | fixed in `tools/ws.sh push` (2026-10-09): code goes by content and arrives with the remote's time; before, `touch src/*.rs` on the Mac plus its clock running ahead made `rsync --update` skip the edited files without a word |
| KiCad 10: `GetBoardPolygonOutlines()` TypeError | needs `(outlines, True)` (handled in `pcbgeom.board_outline`) |
| KiCad 10: zone refill keeps an unconnected fill piece (DRC `isolated_copper`) | even `kicad-cli pcb drc --refill-zones` keeps it: `tools/drop_isolated.py` after the last refill |
| KiCad 10 crashes rendering after many `FootprintLoad`s in one process | render in a separate process (cpl_check does) |
| DRC "dangling" on a track whose ends both touch copper | KiCad does not count a T-junction or a track ending inside a via's copper: `drc_clean.py` bridges / drops them |
| a refill after routing leaves plane pads unconnected | the stitch-only pcbr pass in `pcbr_flow.sh` joins them (KiCad's report decides what is open) |
| silkscreen labels print as one word, yet DRC and the gate pass | KiCad's default for `silk_overlap` / `silk_over_copper` is a warning and pcbnew writes defaults whenever a build saves a new board: `tools/drc_rules.py` makes both errors in the `.kicad_pro` (`refill_zones.py` and `bin/check` apply it); look at `run/out/render_topbottom.png` after every release |
| two via drills overlap, or holes stand closer than the board setup's hole-to-hole minimum (or a fab's pad-hole rule in the `.kicad_dru`), yet DRC and the gate pass | KiCad's default for `hole_to_hole` is a warning and the gate's DRC counts errors: `tools/drc_rules.py` makes it an error in the `.kicad_pro`, as it does for the silkscreen checks. To see what else a board carries as warnings: `kicad-cli pcb drc --severity-all` on a copy |

## 6. 3D models

Every footprint with a body gets a model, listed per footprint in `boards/<b>/run/models3d.yaml` and written into
the footprints by `tools/set_models.py` (text edit, no pcbnew; called by gen/build.py and build_pcb). Sources, in
order: the vendor's reference-design STEP assembly (`tools/step_parts.py`: pulls one part out with its colours and
moves it onto our footprint by fitting its pads pin by pin - µm on BGAs), the maker's own STEP (e.g. Hirose:
product page, usually no login), KiCad's library (KiCad 10's is smaller than 9's: check the file exists), open
GitHub libraries. Vendor files stay git-ignored (`project/*.3dshapes/`); a script rebuilds them
(a board's own `gen/models3d.sh`). The web model: `tools/export_glb.sh` (Draco-compressed, ~2 MB).
Check with a render: `kicad-cli pcb render --rotate "-55,0,25" ...`.

KiCad's own library names many models it never shipped (10.0.6: about half of the footprints that name a model have
no file - e.g. the HRO TYPE-C-31-M-12 USB-C, XKB TS-1187A button, SOT-523). `tools/models3d.py check` (a gate step,
warning only) and `export_glb.sh`'s `GLB_WARN no 3D model: <ref> <footprint>` lines name every part still without
a model; mounting holes, test points, jumpers and fiducials need none. Resolve each, in this order:

1. **The workbench's stand-ins**: `specs/models3d.yaml` maps the common JLC footprints to a checked KiCad model of the
   same body; `tools/models3d.py apply` sets those (only where the footprint's own file is missing) plus the board's
   `run/models3d.yaml` (always; it wins) - `tools/release.sh` runs it before the renders and the GLB.
2. **JLC's own model**: `tools/jlc3d.py boards/<b> [REF ...]` (MCP: `jlc_3d_models`) - by default every part still
   without a model after step 1. It downloads EasyEDA's model for the part's LCSC code (`--code REF=C123456` where
   the netlist has none; STEP, else the mesh as WRL), places it on our footprint with the pad match cpl_check makes
   (JLC's footprint turned 0/90/180/270 and shifted so its pads land on ours by number; LED / diode polarity remap
   and `run/cpl_remap.json` as in cpl_check) plus EasyEDA's own placement of the model on its footprint (bounding
   box centred on `c_origin`, bottom on the board), checks it with `model_fit.py` and writes
   `ref <REF>: ${KIPRJMOD}/3d/jlc_<code>.step offset=x,y,z rotate=x,y,z  # evidence` into `run/models3d.yaml`; the
   file goes into `project/3d/`, so the board stays self-contained. Per part `JLC3D_OK` / `JLC3D_WARN` (set, with
   model_fit's numbers) / `JLC3D_FAIL` (why: no LCSC code, EasyEDA has no model, JLC's pads do not match ours -
   another package or pin 1 -, or the model does not fit), then `JLC3D_SUMMARY`. Look at
   `run/out/jlc3d_<REF>_{top,iso}.png` (the part alone: leads on pads, seated, pin-1 mark at pad 1). release.sh runs
   it after step 1 (never fatal). **Licence: JLC's models are approved by the owner for prototypes only - ask JLC
   before production use.**
3. **A stand-in you check**: a KiCad model of the same body in `run/models3d.yaml` (`<footprint name>: <model>
   [offset=x,y,z] [rotate=x,y,z]  # evidence`, or `ref <REF>: ...` for one part), checked with
   `tools/model_fit.py <Lib:Footprint> <model> [--offset x,y,z] [--rotate x,y,z]` or, for the board's own footprint,
   `tools/model_fit.py --ref <REF> <model> ...` (where KiCad runs; terminal offsets per pad, pads without a
   terminal, body vs F.Fab, the bottom against the board - `FIT_OK` / `FIT_WARN` / `FIT_FAIL`, `--render <prefix>`
   for a close-up; look at it for pin 1). A stand-in that fits for many boards goes into `specs/models3d.yaml`.

## 7. Starting a new board

(Claude Code: the `new-board` skill walks through this; MCP tools and skills: `docs/agents.md`.)

Take the most complete finished board as the template (its `DEVELOPMENT.md` tells the whole process) and go in this
order:

1. **Requirements from the other side**: what the mating board / enclosure actually uses (`module_usage.py`),
   mechanical limits (heights, keep-outs, connector positions checked pad by pad).
2. **Pick the reference design** of the main chip and plan to reuse its circuit and layout (section 1.5).
3. **Pin map** with a checker against the vendor's pinmux sheet; every swap recorded with its reason.
4. **Parts + datasheets + specs**: stock first (JLC pool); every non-passive part's datasheet (and design guide where
   the layout depends on one), a spec citing it with the part's rules; `verc` and `speccheck` pass before layout.
5. **Netlist as code** (`gen/build.py`): caps anchored to the pin they serve (by purpose, not by value - one board
   put four caps at a reference's spots 7-10 mm from their own pins), `netaudit` passes.
6. **Stackup + impedance** (`zsolve.py`), then `run/routes.yaml` (widths, pairs, planes).
7. **`run/build_pcb.py`**: outline, keep-outs, placement, planes, stitching; reachability check before routing.
8. **Route with pcbr** (`docs/pcbr.md`): first runs with `PCBR_STOP_AFTER=0/0b/0c` to check pairs, skew and
   fan-outs in seconds; then full runs; every open net diagnosed (what walls it in), fixed upstream.
9. **Release** (`docs/release.md`): `tools/release.sh boards/<b> --publish` - order files, gate, share page; write
   DEVELOPMENT.md; if the board is a good example, mirror it (`tools/publish_example.sh`).

## 8. Reporting

State what is done and verified, what is not, and why. Numbers over adjectives (DRC count, unrouted
count, skew in mm). Give the share link only after `share.py --check` succeeded. Open issues that need a
vendor or the user (consigned parts, unconfirmed silicon behaviour) go in the board README.
