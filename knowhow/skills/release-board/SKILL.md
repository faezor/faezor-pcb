---
name: release-board
description: Turn a finished pcb-workbench board into its order files (Gerbers + drill, BOM, pick & place), schematic PDF, renders, 3D model, a passed gate and a share page; optionally mirror it as an example repo. Use when asked to release, prepare an order, make the bundle / share page / website, or publish a board.
---

# Release a board

Reference: `docs/release.md`. One command does everything and stops at the first failing step:

- `release_board(board)` (CLI: `tools/release.sh boards/<b>`) - regenerates BOM, CPL, fab zip, schematic PDF,
  renders (+ `render_topbottom.png`: both sides in one picture), `board.glb`, runs the gate (`bin/check`), writes the
  web 3D view's part data `run/out/parts3d.json` (`tools/parts3d.py`: `PARTS3D_OK`) and builds the share page as a
  dry run; ends with `RELEASE_OK`.
  Follow with `job_status(job, wait_s=300)`; ~5 min for board-a.

Before calling a board orderable:
1. `gate_status(board)`: every step ok (CHECK_OK), or each remaining finding waived in `boards/<b>/erc.yaml` with a
   reason, or reported to the user. "parts the user placed" (`USER_PLACEMENT_OK` / `_FAIL`, when
   `run/user_placement.yaml` exists) is never waived: those parts are where the user put them in the browser editor -
   fix the build so it applies the file (`user_placement.apply(board, WS)` in `run/build_pcb.py`), never move them to
   make another check pass; if one blocks routing or a check, ask the user. Consigned parts (`STOCK:<ref>`) and parts without a JLC model (`CPL:<ref>`) are
   listed for the user.
2. Look at the outputs: `run/out/cpl_check.png` (JLC's footprints over ours), `render_3d(board, 'iso')`,
   `run/out/schematic.pdf`; `board_summary(board)` -> `outputs` shows nothing `stale` or `missing`.
3. **Look at both sides - required after every release**: `run/out/render_topbottom.png` (top and bottom renders in one
   picture, written by the release). Check it for irregularities: silkscreen that overlaps, runs together or is too
   small to read; labels not at the pin or part they name, over pads or past the board edge; parts touching or
   overlapping; missing 3D bodies, pin-1 or polarity marks; odd copper; anything else that looks wrong. Fix each
   through the board's scripts (`run/build_pcb.py`, `gen/`), release again, look again - the board is done only after
   a look that found nothing (or each leftover is named to the user with its reason). Silkscreen over silkscreen or
   over a pad (`silk_overlap`, `silk_over_copper`) is a DRC error in the workbench (`tools/drc_rules.py`).
4. Every body has a 3D model (AGENT_GUIDE section 6). The release sets (a) the workbench's stand-ins, then (b) JLC's
   own model for every part still without one (`tools/jlc3d.py`: `JLC3D_OK` / `JLC3D_WARN` / `JLC3D_FAIL` per part,
   `JLC3D_SUMMARY`; close-ups `run/out/jlc3d_<REF>_{top,iso}.png` - leads on pads, seated, pin 1 at pad 1). A
   `JLC3D_FAIL` for a missing LCSC code: `jlc_3d_models(board, refs=[REF], codes={REF: 'C123456'})`. (c) What still
   shows as `GLB_WARN no 3D model` / the gate's 3D-model warning: a KiCad model of the same body in
   `run/models3d.yaml`, checked with `tools/model_fit.py --ref <REF> <model>`; release again. Tell the user which parts
   carry JLC's models: approved for prototypes only, the licence for production use is to be cleared with JLC.
5. The board's `README.md` status says what is verified (numbers) and what is not.
6. The part markers on the 3D view (the web site's board view and share pages) and the blocks of the schematic:
   `run/annotations.yaml`, written by you once the netlist is final - 5-12 entries for the parts or small groups a
   newcomer asks about first (main chips, regulators, crystals, connectors, buttons, LEDs; a chip with its support
   parts is one group, one framed schematic block), each `refs: [U1]` (one side of the board), `name:` (a few words,
   at most 60 characters), `what:` (one or two plain sentences, at most 400: what it does on this board, for someone
   with no electronics background - board-a's `share.yaml` `annotations:` is the model), optional `h:` (mm above the
   board), optional `notes:` (design notes the schematic shows in the block: why a value, limits, a header's pinout and
   logic level, boot / reset, DNP or option parts, test points - plain words, a handful per board, each true to the
   design and never invented; a note about no single group: an entry `- note: ...` with optional `refs` / `block`;
   `examples/usb-uart/run/annotations.yaml` is the model, docs/schematic.md the rules). The release regenerates the
   schematic when the file is newer than it, and checks the file: `PARTS3D_FAIL` names a ref that is not on the board,
   an unknown field, a text that is too long. Without the file the markers are generated from the parts list
   (`PARTS3D_OK ... (generated)`). Look at `run/out/schematic.pdf` (A4 pages; `SCHCHECK_OK` in the release log).

Outward-facing steps - only after the user said so (the agent guard hook asks for confirmation):
- publish the share page: `release_board(board, publish=True)` / `tools/release.sh boards/<b> --publish`
  (`share.yaml` drives the page; its `token` keeps the link stable, the link is printed at the end);
- mirror the board as an example repo: `tools/publish_example.sh boards/<b> <owner>/<repo>`;
- the order at JLC itself is always the user's.

Commit and push the regenerated order files (`bom_jlc.csv`, `cpl_jlc.csv`, `gerbers_jlcpcb.zip`, `schematic.pdf`,
`render_*.png`); give the user the links and the list of what JLC cannot supply.
