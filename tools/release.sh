#!/bin/bash
# Every order output of a finished board, regenerated from its current files, then the gate:
#   tools/release.sh boards/<b> [--skip-stock]
#   tools/release.sh boards/<b> --publish   also what the checkout's release steps publish (tools/release.d/)
#     run/out/bom_jlc.csv, bom_full.csv        BOM (gen_bom.py, from circuit_graph.json)
#     run/out/cpl_jlc.csv                       pick & place (gen_cpl.py, run/cpl_rotfix.yaml)
#     run/out/gerbers_jlcpcb.zip                Gerbers + drill (fab_export.sh)
#     run/out/schematic.pdf                     schematic, A4 sheets (regenerated first by gen/build.py when
#                                               run/annotations.yaml - its block names and notes - is newer)
#     project/board.kicad_pcb                   3D-model stand-ins set (models3d.py apply: specs/models3d.yaml +
#                                               the board's run/models3d.yaml)
#     project/3d/jlc_*.step, run/models3d.yaml  JLC's own models for the parts still without one (tools/jlc3d.py:
#                                               a line per part; a part it cannot place or fetch stays a warning)
#     run/out/render_top.png, render_bottom.png 3D renders with the parts' models
#     run/out/render_topbottom.png              both renders in one picture: look at it before calling the board done
#     run/out/board.glb                         web 3D model (export_glb.sh; GLB_WARN per part KiCad found no model for)
#     run/out/thermal_grid.bin                  the Thermal tab's copper grid (thermal_grid.sh)
#     run/out/parts3d.json                      the web 3D view's part markers, part details and connections
#                                               (parts3d.py: run/annotations.yaml, else generated from the parts)
#     run/out/cost_estimate.json                what an order costs at JLC (cost_estimate.py, specs/jlc_fees.yaml)
#     bin/check                                 gate reports (verc_report.md, loops.png, cpl_check.png, view.png, ...)
#     tools/release.d/*.sh                      the checkout's own release steps, sourced in name order at the end
#                                               ($B, $WB, $rel, $PUBLISH: 1 with --publish)
# KiCad steps go through bin/kicad (tools/kicad_backend.sh picks the Docker image or tools/ws.sh: this machine's KiCad
# or the configured remote). RELEASE_OK at the end, or the first failing step.
set -e
WB="$(cd "$(dirname "$0")/.." && pwd)"
. "$WB/tools/pyenv.sh"   # the checkout's python for every step
B="$(cd "$1" && pwd)"; shift
PUBLISH=0; CHECK_ARGS=()
for a in "$@"; do case "$a" in --publish) PUBLISH=1 ;; --skip-stock) CHECK_ARGS+=(--skip-stock) ;; esac; done
rel="$(python3 -c 'import os,sys;print(os.path.relpath(sys.argv[1],sys.argv[2]))' "$B" "$WB")"
export PCB_KICAD="${PCB_KICAD:-$("$WB/tools/kicad_backend.sh" "$B")}"
echo "KiCad steps: $PCB_KICAD ($([ "$PCB_KICAD" = ws ] && "$WB/tools/ws.sh" info | head -1 || echo "Docker image"))"
K() { "$WB/bin/kicad" "$B" "$@"; }
step() { echo "=== $1"; }
# the schematic's blocks and notes come from run/annotations.yaml: a newer file means the schematic is regenerated
# (the board's netlist script writes it - tools/schgen.py)
if [ -f "$B/run/annotations.yaml" ] && [ -f "$B/gen/build.py" ] && [ "$B/run/annotations.yaml" -nt "$B/project/board.kicad_sch" ]; then
  step "schematic (run/annotations.yaml changed)"; python3 "$B/gen/build.py" | tail -1
fi
step "BOM";   python3 "$WB/tools/gen_bom.py" "$B" | tail -1
[ "$PCB_KICAD" = ws ] && "$WB/tools/ws.sh" push "$rel/project" "$rel/run" "$rel/erc.yaml" tools specs > /dev/null
step "CPL";   K python3 /workspace/wb/gen_cpl.py 2>&1 | grep -v -i "wxapp\|debug" | tail -1
step "fab";   K bash /workspace/wb/fab_export.sh | tail -1
step "schematic"; K kicad-cli sch export pdf -o /workspace/run/out/schematic.pdf /workspace/project/board.kicad_sch | tail -1
python3 "$WB/tools/schcheck.py" "$B" | tail -1 || true   # A4 sheets, connectivity, overlaps (tools/schgen.py writes it so)
step "3D models"; K python3 /workspace/wb/models3d.py apply | tail -12
# parts the stand-ins do not cover: JLC's model, placed by the pad match and checked by model_fit (refused if it
# does not fit); never fatal - EasyEDA down or a part without a JLC model is a JLC3D_FAIL line and the release goes on
step "JLC 3D models"; python3 "$WB/tools/jlc3d.py" "$B" 2>&1 | grep -E "^JLC3D_|MODELS3D_SET|JLC3D_FAIL" || true
step "renders"; K bash /workspace/wb/render3d.sh | grep -E "RENDER_(OK|WARN)"
step "3D model"; K bash /workspace/wb/export_glb.sh | grep -E "GLB_(OK|WARN)"
step "thermal grid"; bash "$WB/tools/thermal_grid.sh" "$B" | grep -E "^THERMAL_GRID_" || echo "THERMAL_GRID_WARN the thermal grid failed (the Thermal tab has none)"
[ "$PCB_KICAD" = ws ] && "$WB/tools/ws.sh" pull "$rel/run/out" > /dev/null
step "gate";  "$WB/bin/check" "$B" "${CHECK_ARGS[@]}" | grep -E "^===|_OK|_FAIL|^CHECK_" || true
# after the gate: its stock check has JLC's part descriptions in the parts cache; a bad run/annotations.yaml stops here
step "part markers"; python3 "$WB/tools/parts3d.py" "$B" | grep -E "^PARTS3D_"; [ "${PIPESTATUS[0]}" = 0 ]
# what an order costs at JLC (tools/cost_estimate.py, run/out/cost_estimate.json): off since 2026-10-26, its estimates
# were wrong (web/src/jobs/stages.ts COST_ESTIMATE)
for x in "$WB"/tools/release.d/*.sh; do [ -f "$x" ] && . "$x"; done
echo "RELEASE_OK $rel"
