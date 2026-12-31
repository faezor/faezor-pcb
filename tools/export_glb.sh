#!/bin/bash
# 3D model of the board for the share page's viewer: project/board.kicad_pcb -> run/out/board.glb (outer copper,
# pads, zones, silk, mask; parts' 3D models). Run through bin/kicad (image or Mac):
#   bin/kicad boards/<b> bash /workspace/wb/export_glb.sh            # GLB_OK <size>
# GLB_BOARD (optional): the board file to export, relative to the folder. The site's preview passes a routed file
# (web/src/jobs/glb.ts); the release exports project/board.kicad_pcb.
set -e
W="${PCB_WS:-/workspace}"
BOARD="$W/${GLB_BOARD:-project/board.kicad_pcb}"
KCLI="${KCLI:-kicad-cli}"
# the footprints name KiCad 9's 3D-model folder; KiCad 10 on the Mac keeps its models elsewhere
M=""
for d in /Applications/KiCad/KiCad.app/Contents/SharedSupport/3dmodels /usr/share/kicad/3dmodels; do
  [ -d "$d" ] && { M="$d"; break; }
done
# the Flatpak (tools/kcli10, Linux): kicad-cli runs in its sandbox, whose model folder this shell cannot see - named
# as tools/models3d.py names it (2026-12-09: every part of a board exported on such a machine had no model)
[ -z "$M" ] && [ "$(basename "$KCLI")" = kcli10 ] && M=/app/extensions/Library/3dmodels
# KiCad's own messages go to run/out/glb_export.log; each part it found no model for is a GLB_WARN line (a warning:
# the order files do not depend on it; tools/models3d.py check is the gate's view of the same)
LOG="$W/run/out/glb_export.log"
# run/out/board.glb only ever holds a finished model: KiCad's raw export (tens of MB, a mesh per part and pad: 23,700
# draw calls for a 100 mm 4-layer board) and the compression (a minute or more) happen in temporary files beside it,
# then one rename - the web viewer polls run/out and loaded the raw file whenever it caught the release in between
RAW="$W/run/out/.board_raw.glb"
OPT="$W/run/out/.board_opt.glb"
trap 'rm -f "$RAW" "$OPT"' EXIT
"$KCLI" pcb export glb --force --subst-models --include-tracks --include-pads --include-zones \
  --include-silkscreen --include-soldermask ${M:+-D KICAD9_3DMODEL_DIR=$M} \
  -o "$RAW" "$BOARD" > "$LOG" 2>&1 || { cat "$LOG"; echo "GLB_FAIL: kicad-cli failed"; exit 1; }
missing="$(sed -n 's/^Could not add 3D model for \(.*\)\.$/\1/p' "$LOG")"
if [ -n "$missing" ]; then
  python3 "$(dirname "$0")/models3d.py" refs "$W/project/board.kicad_pcb" > "$LOG.refs" 2>/dev/null || : > "$LOG.refs"
  for r in $missing; do
    echo "GLB_WARN no 3D model: $r $(awk -v r="$r" '$1 == r {print $2}' "$LOG.refs")"
  done
  rm -f "$LOG.refs"
fi
grep -i -E "error|warning" "$LOG" | grep -v "^Could not add 3D model" | sed 's/^/GLB_WARN kicad-cli: /' || true
# each part's box, from the raw file where KiCad names a node per part (the compressed one joins them): the web view's
# markers and part picking (tools/parts3d.py; run/out/parts3d.json at release)
python3 "$(dirname "$0")/parts3d.py" bounds "$RAW" "$W/run/out/glb_parts.json" > /dev/null \
  || echo "GLB_WARN no part boxes (tools/parts3d.py bounds failed)"
# a routed board's tracks make it tens of MB: Draco-compressed for the web viewer (three.js decodes it), meshes joined,
# same geometry (no simplification, no instancing) - only where node is there; else the raw file is the model
# The installed gltf-transform first: `npx -y` asks the registry even for a package installed globally, and where there
# is no network (a sandboxed workbench) it failed without a word - the raw 40 MB file went out, one draw call per face
# (48,000: a 6-layer board turned at 3 frames a second in the browser). Not optimized: a GLB_WARN line, never silent.
export PATH="/opt/homebrew/bin:$PATH"
GT=""
if command -v gltf-transform > /dev/null; then GT="gltf-transform"; elif command -v npx > /dev/null; then GT="npx -y @gltf-transform/cli"; fi
if [ -n "$GT" ] && $GT optimize "$RAW" "$OPT" --compress draco \
  --simplify false --texture-compress false --instance false > "$LOG.opt" 2>&1; then
  mv -f "$OPT" "$W/run/out/board.glb"
else
  echo "GLB_WARN not optimized (${GT:-no gltf-transform, no npx}): board.glb is KiCad's raw model - tens of MB, a draw call per face, slow in the browser. $(tail -1 "$LOG.opt" 2>/dev/null)"
  mv -f "$RAW" "$W/run/out/board.glb"
fi
rm -f "$LOG.opt"
echo "GLB_OK $(du -h "$W/run/out/board.glb" | cut -f1) -> run/out/board.glb"
