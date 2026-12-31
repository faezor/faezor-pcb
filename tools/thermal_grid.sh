#!/usr/bin/env bash
# The thermal simulation's copper grid (the web site's Thermal tab, web/static/js/thermal/): the board's copper model
# (board_export.py, through KiCad) on a grid by pcbr-thermal-grid (pcbr/src/thermal.rs).
#   tools/thermal_grid.sh boards/<b> [cell mm, default 0.25]   -> run/out/thermal_grid.bin, THERMAL_GRID_OK
# tools/release.sh runs it. KiCad through bin/kicad; pcbr-thermal-grid from beside pcbr (PCBR, PCBR_BIN, or the
# checkout's pcbr/target/release/pcbr - cargo builds both).
set -e
WB="$(cd "$(dirname "$0")/.." && pwd)"
B="$(cd "$1" && pwd)"
PCBR="${PCBR:-${PCBR_BIN:-$WB/pcbr/target/release/pcbr}}"
GRID="$(dirname "$PCBR")/pcbr-thermal-grid"
[ -x "$GRID" ] || { echo "THERMAL_GRID_FAIL no pcbr-thermal-grid at $GRID (cargo build --release in pcbr/)"; exit 1; }
mkdir -p "$B/run/state" "$B/run/out"
"$WB/bin/kicad" "$B" python3 /workspace/wb/board_export.py /workspace/project/board.kicad_pcb \
  /workspace/run/state/model_thermal.json 2>&1 | grep -E "EXPORT_OK|Error|error" | tail -1
# KiCad may have run on the remote (tools/ws.sh): pcbr runs here, so the model comes back first (a no-op when local)
if [ "${PCB_KICAD:-$("$WB/tools/kicad_backend.sh" "$B")}" = ws ]; then
  "$WB/tools/ws.sh" pull "$(python3 -c 'import os,sys;print(os.path.relpath(sys.argv[1],sys.argv[2]))' "$B" "$WB")/run/state/model_thermal.json" > /dev/null
fi
"$GRID" "$B/run/state/model_thermal.json" "$B/run/out/thermal_grid.bin" "${2:-0.25}"
