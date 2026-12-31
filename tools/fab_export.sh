#!/bin/bash
# Fab outputs for JLCPCB from project/board.kicad_pcb: Gerbers (all copper layers, mask, paste, silk, outline) and
# Excellon drill (mm, plated / non-plated apart) -> run/out/gerbers_jlcpcb.zip. Run through bin/kicad (image or Mac):
#   bin/kicad boards/<b> bash /workspace/wb/fab_export.sh            # FAB_OK <zip>
set -e
W="${PCB_WS:-/workspace}"
KCLI="${KCLI:-kicad-cli}"
PCB="$W/project/board.kicad_pcb"
OUT="$W/run/out/gerbers"
rm -rf "$OUT"; mkdir -p "$OUT"
inner=$(grep -o '"In[0-9]*\.Cu"' "$PCB" | sort -u -V | tr -d '"' | paste -sd, -)
layers="F.Cu${inner:+,$inner},B.Cu,F.Paste,B.Paste,F.SilkS,B.SilkS,F.Mask,B.Mask,Edge.Cuts"
"$KCLI" pcb export gerbers --output "$OUT" --layers "$layers" --subtract-soldermask "$PCB" > /dev/null
"$KCLI" pcb export drill --output "$OUT/" --format excellon --excellon-units mm --excellon-separate-th \
  --generate-map --map-format gerberx2 "$PCB" > /dev/null
setup_blk=$(awk '/\(setup([[:space:]]|$)/{in_s=1} in_s{print} in_s && /^\t\)$/{exit}' "$PCB")
[ -n "$setup_blk" ] || setup_blk=$(cat "$PCB")
via_fill=0; via_cap=0
echo "$setup_blk" | grep -qE '\(filling[[:space:]]+yes\)' && via_fill=1 || true
echo "$setup_blk" | grep -qE '\(capping[[:space:]]+yes\)' && via_cap=1 || true
via_note=""
if [ "$via_fill" -eq 1 ] && [ "$via_cap" -eq 1 ]; then
  cat > "$OUT/VIA_PROCESS.txt" <<'EOF'
Via covering: Epoxy Filled & Capped (IPC-4761 Type VII / POFV)
Board setup flags: (filling yes) (capping yes)
Scope: Fill and cap all vias (non-conductive epoxy resin fill, copper-plated cap).
EOF
  via_note=" + VIA_PROCESS.txt (filled & capped)"
elif [ "$via_fill" -eq 1 ]; then
  cat > "$OUT/VIA_PROCESS.txt" <<'EOF'
Via covering: Epoxy Filled (IPC-4761 Type V / VI)
Board setup flags: (filling yes) (capping no)
Scope: Fill all vias (non-conductive epoxy resin fill).
EOF
  via_note=" + VIA_PROCESS.txt (filled)"
fi
(cd "$OUT" && rm -f ../gerbers_jlcpcb.zip && zip -q ../gerbers_jlcpcb.zip ./*)
echo "FAB_OK $(ls "$OUT" | wc -l | tr -d ' ') files ($layers + drill$via_note) -> run/out/gerbers_jlcpcb.zip"
