#!/bin/bash
# 3D renders of the board with its parts' models: run/out/render_top.png, render_bottom.png (+ render_iso.png), and
# both sides in one picture, render_topbottom.png (tools/render_topbottom.py; with "all").
# Run through bin/kicad:   bin/kicad boards/<b> bash /workspace/wb/render3d.sh [all|top|bottom|iso] [name]   # RENDER_OK
# name: the files' prefix (default render; the MCP server's look-only renders use mcp_render, not committed)
set -e
VIEW="${1:-all}"
PFX="${2:-render}"
W="${PCB_WS:-/workspace}"
KCLI="${KCLI:-kicad-cli}"
M=""   # the footprints name KiCad 9's 3D-model folder; KiCad 10 on the Mac keeps its models elsewhere
for d in /Applications/KiCad/KiCad.app/Contents/SharedSupport/3dmodels /usr/share/kicad/3dmodels; do
  [ -d "$d" ] && { M="$d"; break; }
done
# the Flatpak (tools/kcli10, Linux): kicad-cli runs in its sandbox, whose model folder this shell cannot see - named
# as tools/models3d.py names it (2026-12-09: every part of a board exported on such a machine had no model)
[ -z "$M" ] && [ "$(basename "$KCLI")" = kcli10 ] && M=/app/extensions/Library/3dmodels
# KiCad's messages go to run/out/<name>.log; errors and warnings in them are RENDER_WARN lines (the renderer does not
# name parts without a model - tools/models3d.py check does)
LOG="$W/run/out/${PFX}.log"; : > "$LOG"
for side in top bottom; do
  [ "$VIEW" = all ] || [ "$VIEW" = $side ] || continue
  "$KCLI" pcb render --side $side --width 1600 --height 1400 --quality basic ${M:+-D KICAD9_3DMODEL_DIR=$M} \
    -o "$W/run/out/${PFX}_$side.png" "$W/project/board.kicad_pcb" >> "$LOG" 2>&1 || { tail -5 "$LOG"; echo "RENDER_FAIL $side"; exit 1; }
done
if [ "$VIEW" = all ] || [ "$VIEW" = iso ]; then
  "$KCLI" pcb render --width 1600 --height 1200 --quality basic --rotate "-55,0,25" --zoom 1.1 \
    ${M:+-D KICAD9_3DMODEL_DIR=$M} -o "$W/run/out/${PFX}_iso.png" "$W/project/board.kicad_pcb" >> "$LOG" 2>&1 \
    || { tail -5 "$LOG"; echo "RENDER_FAIL iso"; exit 1; }
fi
grep -i -E "error|warning|could not|not found" "$LOG" | sort -u | sed 's/^/RENDER_WARN kicad-cli: /' || true
# both sides in one picture for the final look at the board (tools/render_topbottom.py): run/out/<name>_topbottom.png
if [ "$VIEW" = all ]; then
  "${KPY:-python3}" "$(dirname "$0")/render_topbottom.py" "$W/run/out" "$PFX" || { echo "RENDER_FAIL topbottom"; exit 1; }
fi
echo "RENDER_OK run/out/${PFX}_$([ "$VIEW" = all ] && echo "{top,bottom,iso,topbottom}" || echo "$VIEW").png"
