# Release: order files, share page, example repo

How a finished board becomes what JLC needs, what people look at, and what other users and agents can learn from.
`boards/board-a` went through all of it; its files are the reference.

## One command

```
tools/release.sh boards/<b>              # regenerate everything + the gate; share page as a dry run
tools/release.sh boards/<b> --publish    # ... and publish the share page
```

It runs the KiCad steps through `bin/kicad` (the image, or the Mac for boards saved by KiCad 10 - detected from the
file), ends with `RELEASE_OK`, and stops at the first failing step. ~5 min for board-a.

| output (`run/out/`) | made by | for |
|---|---|---|
| `bom_jlc.csv`, `bom_full.csv` | `tools/gen_bom.py` (from `circuit_graph.json`) | JLC assembly / sourcing; parts without an LCSC number stay in (consigned) |
| `cpl_jlc.csv` | `tools/gen_cpl.py` (+ `run/cpl_rotfix.yaml`) | JLC pick & place; checked by `cpl_check.py` against JLC's own footprints |
| `gerbers_jlcpcb.zip` | `tools/fab_export.sh` | all copper layers, mask, paste, silk, outline, Excellon drill (mm, PTH/NPTH apart) |
| `schematic.pdf` | `kicad-cli sch export pdf` | people |
| `render_top.png`, `render_bottom.png`, `render_iso.png` | `tools/render3d.sh` | share page, docs |
| `render_topbottom.png` | `tools/render_topbottom.py` (from `render3d.sh`: both renders cut to the board, side by side or stacked, at most 2000 px) | the last look before a board is called done: silkscreen overlapping or unreadable, labels off their pins, over pads or past the edge, parts touching, missing bodies or marks - fixed through the scripts, then released again |
| `board.glb` | `tools/export_glb.sh` (Draco-compressed, ~2 MB; written only finished - the raw export and the compression go to temporary files beside it; `GLB_WARN no 3D model: <ref> <footprint>` per part KiCad found no model for, KiCad's log in `glb_export.log`) | the share page's 3D viewer; `tools/models3d.py apply` sets the stand-ins first, then `tools/jlc3d.py` JLC's models (below) |
| `jlc3d.json`, `jlc3d_<REF>_{top,iso}.png` | `tools/jlc3d.py` | which parts got JLC's model, with the fit numbers; a close-up per part |
| `glb_parts.json` | `tools/parts3d.py bounds` (from `export_glb.sh`, on KiCad's raw GLB: it names a node per part, the compressed file joins them) | each part's 3D box in the GLB's frame (x = KiCad x, z = KiCad y, metres, y up) |
| `parts3d.json` | `tools/parts3d.py` (after the gate: its stock check leaves JLC's part descriptions in the parts cache) | the web site's 3D view: numbered markers from `run/annotations.yaml` (the agent writes it; `tools/annotations.py`, the same entries as share.yaml's `annotations:`; without it generated from the parts), every part's box, courtyard, pins and nets for picking a part and its connections; `PARTS3D_FAIL` (a ref not on the board, a bad field) stops the release |
| `check_summary.jsonl`, `verc_report.md`, `loops.png`, `cpl_check.png`, `view.png`, `stock_check.txt` | `bin/check` | proof that the gate passed |

**3D models for parts without one** (AGENT_GUIDE section 6): after the workbench's stand-ins (`models3d.py apply`)
the release runs `tools/jlc3d.py boards/<b>` for every part still without a model. It fetches JLC's own model
(EasyEDA, by the part's LCSC code), places it on our footprint by matching JLC's footprint to ours pad by pad, checks
it with `model_fit.py` and sets it (`project/3d/jlc_<code>.step`, a `ref <REF>:` line with offset / rotation in
`run/models3d.yaml`). It prints a line per part - `JLC3D_OK`, `JLC3D_WARN` (set; model_fit's numbers: look at
`run/out/jlc3d_<REF>_iso.png`), `JLC3D_FAIL` (nothing set: no LCSC code, no JLC model, JLC's pads do not match ours,
or the model does not fit) - and `JLC3D_SUMMARY`. A failure never stops the release: the part stays a `GLB_WARN` /
the gate's 3D-model warning. Why the release does it on its own: 5 of the 6 boards on faezor.ai (2026-10-09) had
nothing left to fetch (~1 s), the radar board shipped without Q2's SOT-523 body although the agent's rules asked for
it, the tool only touches parts without a model and refuses what does not fit, and the models never change the
order files.

**Licence of JLC's models:** JLC / EasyEDA publish them for use with their service. Shipping them inside board files
(the board's `project/3d/`, the GLB, the bundle) is approved by the owner for prototypes only - **ask JLC before
production use** and until then keep them out of anything sold.

The files JLC gets are committed (`.gitignore` keeps `bom_jlc.csv`, `cpl_jlc.csv`, `gerbers_jlcpcb.zip`,
`schematic.pdf`, `render_*.png`, `verc_report.md`); the rest of `run/out/` is regenerated.

## Ordering at JLC

Upload `gerbers_jlcpcb.zip`, pick the stackup the board was designed for (board-a: JLC101211-1080, 1.2 mm; via-in-pad
filled and capped), assembly with `bom_jlc.csv` + `cpl_jlc.csv`, and check JLC's placement preview against
`cpl_check.png`. Parts JLC does not stock are consigned (listed in the BOM without an LCSC number and waived in
`erc.yaml` as `STOCK:<ref>` with the reason); parts without a JLC model are waived as `CPL:<ref>` and must be looked
at in JLC's preview. Open questions for the chip vendors go in the board README, not into the order.
