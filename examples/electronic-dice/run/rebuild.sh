#!/bin/bash
# The whole board from its scripts, in the board's workspace (tools/ws.sh sets PCB_WS, KPY, KCLI):
#   tools/ws.sh run boards/<b> 'bash $PCB_WS/run/rebuild.sh place'      netlist + schematic, placement, zones,
#                                                                       the router's input, placement checks
#   tools/ws.sh run boards/<b> 'bash $PCB_WS/run/rebuild.sh all [tag]'  ... then routing (pcbr, tools/pcbr_flow.sh)
#                                                                       and the routed board into project/
# (in the web app the agent routes with the MCP route_board and promote_run instead of `all`)
set -e
what="${1:-all}"; tag="${2:-r1}"
cd "$PCB_WS"
B="$(cd -P run/.. && pwd)"            # the board folder (run/ is a link to it)
python3 "$B/gen/build.py"             # circuit_graph.json, symbols, schematic; the part specs into specs/parts
$KPY run/build_pcb.py | tail -1       # placement -> project/board.kicad_pcb (+ .kicad_pro)
$KPY wb/refill_zones.py project/board.kicad_pcb | tail -1
cp project/board.kicad_pcb run/state/board_prerouting.kicad_pcb
cp project/board.kicad_pro run/state/board_prerouting.kicad_pro
# placement checks BEFORE routing: decoupling distances, regulator caps, power loops (the gate repeats them)
$KPY wb/place_check.py | tail -3
$KPY wb/loopcheck.py | tail -2
[ "$what" = all ] || exit 0
bash wb/pcbr_flow.sh "$tag" | tail -4
cp run/state/routed_$tag.kicad_pcb project/board.kicad_pcb
cp run/state/routed_$tag.kicad_pro project/board.kicad_pro
$KPY wb/models3d.py apply | tail -1
