---
name: new-board
description: Start a new PCB in pcb-workbench (boards/<name>) and take it from requirements to a placed board that is ready to route - reference design, pin map, part specs, netlist as code, stackup and impedance, routes.yaml, build_pcb.py. Use when asked to design, start or create a new board, module or adapter.
---

# New board

The workflow is `docs/AGENT_GUIDE.md` sections 1 and 7 (read them first: `read_doc('AGENT_GUIDE')` or the file).
`boards/board-a` is the template; its `DEVELOPMENT.md` tells how a complete board came about, mistakes included.
Nothing in a board is edited by hand in KiCad: every file under `project/` is generated, and every fix is a change to
a generator, build script or spec, then a rebuild.

## Steps (each ends with a check that passes before the next)

1. **Requirements from the other side.** What the mating board or enclosure actually uses
   (`tools/module_usage.py <carrier net.xml> --ref <U>`), mechanical limits (heights, keep-outs, connector positions
   pad by pad). Write `boards/<b>/research/` notes with sources; ask the user only for what you cannot look up or
   decide sensibly yourself - all of it at once, early, as structured questions with concrete options, the one you
   recommend and your defaults for the whole set (with your client's question tool, in Claude Code
   `AskUserQuestion`); then wait for the answers and write them into the requirements.
   A sketch from the user (on faezor.ai: `research/uploads/sketch.png`, `sketch-N.png`) is their layout intent:
   look at it (`view_image`), write down how you read it (outline, connector and part positions, labels) with the
   requirements, follow it in the placement unless it conflicts with them, and say where you deviate and why.
2. **Reference design** of the main chip: plan to reuse its circuit (`tools/refdiff.py`) and layout. Vendor files
   the user downloads go to the git-ignored `cache/<vendor>/`; never ask for or use the user's vendor credentials.
3. **Pin map** (`pinmap.yaml`) and a checker against the vendor pinmux sheet; record every swap with its reason.
4. **Parts, datasheets and specs.** JLC stock first (`tools/parts.py`, `tools/check_stock.py`). No part without its
   datasheet: every part that is not a generic passive (R, C, L, ferrite bead by value and package; plain pin headers
   and terminals; holes, fiducials, test points) - diodes, LEDs, transistors, protection parts, crystals, connectors,
   modules, every IC - needs its datasheet PDF in the board and a spec citing it, before it goes into the netlist.
   - Get it yourself: `tools/fetch_datasheet.py <C-number|MPN> --board boards/<b>` (into `research/`, prints the
     `source:` line with the sha256), the vendor's site, a web search. Check it is the full datasheet of that part
     and package (pin table, ratings, electrical characteristics), not a brief or a login page saved as .pdf. Get the
     hardware design guide too when the datasheet refers to one and the layout depends on it (RF modules and
     antennas, DDR, high-speed parts).
   - Missing: ask the user for the files, never for vendor logins: everything missing at once, in the chat, then
     wait. Never design with a part whose datasheet you lack, never guess a pinout; if the user has nothing, propose a
     replacement part you can get a datasheet for.
   - The spec: `boards/<b>/specs/<mpn>.yaml` (`docs/part-spec-format.md`): `source: {file: research/<x>.pdf, sha256,
     url}`; every limit and rule cites `{page, quote}` copied from `pdftotext -layout` of that page; guesses are
     `unverified`. Uploaded datasheets may be under NDA: specs made from them stay in that board.
   - Big pin tables: extract them by script from the PDF text, never retype them. For example:
     ```python
     import re, subprocess, yaml
     txt = subprocess.run(["pdftotext", "-layout", "-f", "9", "-l", "11", "research/x.pdf", "-"],
                          capture_output=True, text=True, check=True).stdout
     pins = {}
     for line in txt.splitlines():   # "  12   GPIO5   I/O   ADC1_CH4, TOUCH5"
         m = re.match(r"\s*(\d+)\s+([A-Z][A-Z0-9_/+-]*)\s+(I/O|I|O|P|G)\b", line)
         if m:
             pins[m[1]] = {"name": m[2], "type": {"P": "supply", "G": "ground", "I": "input", "O": "output"}.get(m[3], "io")}
     print(yaml.safe_dump({"pins": pins}, sort_keys=False))
     ```
     pymupdf (`page.find_tables()`) or pdfplumber for ruled tables; then compare a few pins with the page and the
     KiCad symbol by eye.
5. **Netlist as code**: `gen/build.py` writes `run/state/circuit_graph.json` (the only netlist), symbols, footprints,
   the schematic (`tools/schgen.py`: A4 sheets, one block per function - docs/schematic.md). Decoupling caps belong to
   the pin they serve: name it in the graph's `anchors` (`{"C5": "U1.16"}`), the placement and the schematic use it.
   Power that leaves the board through a connector pin (e.g. a 3V3 header pin) gets its load in `erc.yaml`
   `connector_loads`. Then `run/annotations.yaml` (below) and `gen/build.py` again. Check: `tools/verc.py`,
   `tools/netaudit.py`, `tools/schcheck.py`; look at the schematic (`kicad-cli sch export pdf`, then the pages).
6. **Stackup and impedance**: the fab stackup closest to the reference, widths and gaps from `tools/zsolve.py`
   (JLC minimum track 0.09 mm). Write `run/routes.yaml` (`docs/pcbr.md` has every key). 2 layers: GND is never in
   `planes` - `planes: []`, `yield_nets: [GND]`, GND poured on both layers (`examples/usb-uart/run/routes.yaml`);
   `planes` is only for nets with their own plane layer outside `layers` (4+ layers). Otherwise the route flow's spec
   step stops with `SPEC_FAIL PLANE_ON_ROUTING_LAYER <net>`.
7. **Placement** in `run/build_pcb.py`: outline, keep-outs, connectors on derived positions, ICs from a floorplan,
   parts near the pin they serve, planes and stitching; fill zones in a separate step (`tools/refill_zones.py`).
   Parts go on top and bottom only where the user allows it. Right before `SaveBoard`, apply the places the user
   fixed by hand in the browser editor: `import user_placement` + `user_placement.apply(board, WS)`
   (`tools/user_placement.py`; a no-op while `run/user_placement.yaml` does not exist, so put it in from the start).
   Never move a part listed there unless the user asks; `bin/check` fails when one is not where the user put it.
   Save the result as `run/state/board_prerouting.kicad_pcb` (+ `.kicad_pro`) - the router's input.
   A group whose datasheet gives a layout example the router would not keep - a switching regulator's power stage
   (hot loops, switch nodes, gate drive, bootstrap caps), a crystal, an RF match - is laid out by hand as a layout
   block (`run/layout_blocks.yaml`, `tools/layoutblock.py`, docs/placement.md): exact places and its own copper, the
   router joins only what leaves it.
8. **Check the placement before routing**: `bin/kicad boards/<b> python3 /workspace/wb/place_check.py` (the derived
   placement rules: decoupling distances, regulator and buck caps - `run/out/place_check.md`, `place_anchors.png`) and
   `bin/kicad boards/<b> python3 /workspace/wb/loopcheck.py` (power loops, nearest cap per supply pin - `loops.png`).
   Fix what they flag in `run/build_pcb.py` and rebuild until both are clean or each finding has a reason: the gate
   runs them again after routing, and a placement change then means a full re-route.
9. **Look at it**: `board_summary`, `render_board` (whole board, then boxes around the dense parts),
   `find_parts`; `run/out/*.png` from the build. Then route: the `route-board` skill.
10. **Release and look at both sides** (the `release-board` skill): after every release, look at
    `run/out/render_topbottom.png` (top and bottom renders in one picture) for overlapping or unreadable silkscreen,
    labels off their pins / over pads / past the board edge, parts touching, missing bodies or pin-1 / polarity marks,
    odd copper; fix through the scripts, release again, look again. Only then is the board done. Silkscreen over
    silkscreen or over a pad is a DRC error in the workbench (`tools/drc_rules.py`).
11. **3D models** (any time after placement; the release does it too): every body gets one (AGENT_GUIDE section 6),
    in this order - (a) the workbench's stand-ins (`specs/models3d.yaml`, set by `tools/models3d.py apply`);
    (b) JLC's own model for the parts still without one: `jlc_3d_models(board)` (CLI: `tools/jlc3d.py boards/<b>
    [REF ...] [--code REF=C123456]`; set only when model_fit says FIT_OK / FIT_WARN, look at
    `run/out/jlc3d_<REF>_iso.png`; JLC's models are for prototypes - ask JLC before production use); (c) a KiCad
    model of the same body in `run/models3d.yaml`, checked with `tools/model_fit.py --ref <REF> <model>` (or
    `<Lib:Footprint> <model>`; `--offset` / `--rotate` as in the map). `tools/models3d.py check` names what is left.

## Where things run

KiCad steps go through `bin/kicad boards/<b> <cmd>` (this machine's KiCad 10, or the Docker image
`pcb-agent-kicad` with KiCad 10.0.6 when `PCB_KICAD=image` - `tools/kicad_backend.sh` picks) or `tools/ws.sh run boards/<b> '<cmd>'` (a workspace with
`$PCB_WS`, `$KPY` = KiCad's python, `$KCLI`; on another machine when `.pcbw.env` sets `PCB_REMOTE`). As a job:
`run_in_workspace(board, command)` or `python3 tools/jobs.py start --board <b> -- <cmd>`.

## As you go

- Write `boards/<b>/DEVELOPMENT.md` (task, decisions and why, what failed) and `README.md` (`## Status`).
- Once the netlist is final, `boards/<b>/run/annotations.yaml`: the schematic's blocks and the 3D view's numbered
  markers for the 5-12 parts or groups a newcomer asks about first, each `refs` (one side), `name` (a few words),
  `what` (what it does on this board, in plain words) and optional `notes` - design notes in plain words (why a value,
  limits, pinout and logic level, boot / reset, DNP or option parts, test points), a handful per board, true to the
  design, never invented (`examples/usb-uart/run/annotations.yaml`; release-board skill, step 6). Rerun `gen/build.py`.
- Commit and push after each coherent step.
- Ask the user before anything costly, outward-facing or irreversible (orders, public pages, deleting work).
