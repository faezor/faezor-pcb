#!/bin/bash
# Route a board with pcbr and check it with KiCad (run through tools/ws.sh, which sets
# PCB_WS/KPY/KCLI - here or on the remote in .pcbw.env; as a job: tools/jobs.py, or the MCP tool route_board):
#   tools/ws.sh run boards/<b> 'bash $R/tools/pcbr_flow.sh <tag> [pcbr.py spec args, e.g. --set max_iters=40]'
# (ws.sh starts the command in the checkout, $R; wb/ is the same folder seen from inside the workspace, where this
# script changes to: 'cd $PCB_WS && bash wb/pcbr_flow.sh <tag>' is the same call)
# docs/pcbr.md has the inputs (routes.yaml keys), the phases and how to debug a run.
# Inputs: run/state/board_prerouting.kicad_pcb (placed, zones filled; PCBR_INPUT: another). Outputs in run/state/: model.json,
# spec_<tag>.json, solution_<tag>.json, pcbr_<tag>.log, routed_<tag>.kicad_pcb (+ .kicad_pro, and the board's .kicad_dru),
# drc_<tag>.json.
set -e
tag="$1"; shift
R="$(cd -P "$(dirname "$0")/.." && pwd)"   # the checkout (wb/ is a symlink to its tools/)
BIN="${PCBR_BIN:-$R/pcbr/target/release/pcbr}"
cd "$PCB_WS"
S=run/state
# KiCad looks up footprint libraries beside the board under test. Give scratch
# boards the project's table too, without replacing a workspace-specific table.
if [ -f project/fp-lib-table ] && [ ! -e "$S/fp-lib-table" ]; then
  cp -n project/fp-lib-table "$S/fp-lib-table" || [ -f "$S/fp-lib-table" ]
fi
# PCBW_LIVE=1 (the web site's job image): pcbr writes the live view's step log to run/live/route-<tag>
# (docs/pcbr.md "Live view")
live() { if [ "${PCBW_LIVE:-0}" = 1 ]; then echo "$PWD/run/live/route-$1"; fi; }
IN="${PCBR_INPUT:-$S/board_prerouting.kicad_pcb}"   # PCBR_INPUT: another placed board (regression copies, re-routes)
# a missing input must stop the flow: the export failed and the run went on with an old model file of the same name
# (2026-10-11: a mistyped stitch step left no input, the route used a model from two days before)
[ -f "$IN" ] || { echo "PCBR_FLOW_FAIL no input board $IN"; exit 1; }
PLACED="$IN"   # the placed board's own copper (escapes, stitching vias): never taken off by the stitch passes
MODEL="${PCBR_MODEL:-$S/model.json}"   # PCBR_MODEL: its own model file (flows side by side: tools/autoplace.py)
# the rules live next to the board, by its name: the .kicad_pro (design rules: without it KiCad loads its defaults - 0.5 mm
# edge clearance, 0.2 mm tracks, 0.5 mm vias - a stripped regression copy walled in nets that way) and, when the board
# has them, its custom rules (.kicad_dru: what the board setup cannot say, e.g. a fab's hole spacing for plated pads).
# KiCad's DRC and zone fill read both from there, and a missing .kicad_dru is no error to KiCad - those rules are just
# left out. tools/drc_rules.py --beside puts both there (--missing: only what the input came without)
python3 wb/drc_rules.py --beside --missing project/board.kicad_pcb "$IN"
# PCBR_ECO_FROM=<routed board>: re-route only what changed against it (tools/pcbr_eco.py; PCBR_ECO_NETS: nets routed
# again in any case) - the routed copper of every other net is kept. PCBR_ECO_BASE=<the placed board that route was
# made on>: only what the router added is carried over, and what the route took off the old build stays off.
# PCBR_ECO_RIGID="REF,REF,..:dx,dy [..]": parts that moved together by (dx, dy) mm take the routes of their own nets along
if [ -n "$PCBR_ECO_FROM" ] && [ -z "$PCBR_POST_ONLY" ]; then
  # (a failed step must stop the flow: with "| tail -1" alone its ECO_FAIL line was printed and the run went on without the board)
  $KPY wb/pcbr_eco.py "$PCBR_ECO_FROM" "$IN" $S/eco_$tag.kicad_pcb ${PCBR_ECO_NETS:+--nets $PCBR_ECO_NETS} --routes run/routes.yaml \
    ${PCBR_ECO_BASE:+--base "$PCBR_ECO_BASE"} ${PCBR_ECO_RIGID:+--rigid $PCBR_ECO_RIGID} 2>/dev/null | tail -1
  [ "${PIPESTATUS[0]}" = 0 ] && [ -s $S/eco_$tag.kicad_pcb ] || { echo "PCBR_FLOW_FAIL the ECO step did not write $S/eco_$tag.kicad_pcb"; exit 1; }
  python3 wb/drc_rules.py --beside --missing "$IN" $S/eco_$tag.kicad_pcb   # the refill below reads them
  # --filled-only: a zone the routing input has empty stays empty. A board's plane pour on a routing layer is emptied
  # before the route (for example, GND on In5); refilled here it walled every via of the nets routed again (a ten-layer
  # board, 2026-12-10: "a via may stand on 0" of 2.19 M places, 4 supply and USB 3 nets with no path in round 1)
  $KPY wb/refill_zones.py --filled-only $S/eco_$tag.kicad_pcb 2>/dev/null | tail -1
  IN=$S/eco_$tag.kicad_pcb
fi
if [ -z "$PCBR_POST_ONLY" ]; then  # PCBR_POST_ONLY=1: from the existing solution_<tag>.json on (apply, DRC, clean)
$KPY wb/board_export.py $IN $MODEL 2>/dev/null | tail -1
$KPY wb/pcbr.py spec . $MODEL $S/spec_$tag.json "$@"
PCBR_LIVE="$(live "$tag")" "$BIN" $MODEL $S/spec_$tag.json $S/solution_$tag.json 2> $S/pcbr_$tag.log || { tail -5 $S/pcbr_$tag.log; exit 3; }
fi
grep -E "PCBR_DONE|pair .*skew|NOT" $S/pcbr_$tag.log | cut -c1-300
# PCBR_ROUTE_ONLY=1: the router's own result is all that is wanted (tools/autoplace.py --quick ranks placements so)
if [ -n "$PCBR_ROUTE_ONLY" ]; then exit 0; fi
planes=$(python3 -c "import json; print(' '.join(json.load(open('$S/spec_$tag.json')).get('planes', [])))")
$KPY wb/pcbr_apply.py --trim --planes $planes -- $IN $S/solution_$tag.json $S/routed_$tag.kicad_pcb 2>/dev/null | tail -1
# before the first refill and DRC of the routed board: both read the rules from next to it
python3 wb/drc_rules.py --beside project/board.kicad_pcb $S/routed_$tag.kicad_pcb
$KPY wb/refill_zones.py $S/routed_$tag.kicad_pcb 2>/dev/null | tail -1
$KCLI pcb drc --format json --severity-all -o $S/drc_$tag.json $S/routed_$tag.kicad_pcb > /dev/null
# what the DRC flags as dangling (reference-design stubs of plane nets, unused fan-out vias): trimmed, refilled, checked again,
# until nothing changes (a dropped via or stub can leave the piece before it dangling)
# KiCad decides: a round that leaves any net with more unconnected items is reverted, those nets are protected
clean() {
  for round in 1 2 3 4 5 6 7 8; do
    cp $S/routed_$tag.kicad_pcb /tmp/pre_$tag.kicad_pcb; cp $S/drc_$tag.json /tmp/pre_$tag.json
    out="$($KPY wb/drc_clean.py $S/routed_$tag.kicad_pcb $S/drc_$tag.json --protect $S/protect_$tag.txt 2>/dev/null | tail -1)"; echo "$out"
    case "$out" in "DRCCLEAN_OK 0 "*) break ;; esac
    $KPY wb/refill_zones.py $S/routed_$tag.kicad_pcb 2>/dev/null | tail -1
    $KCLI pcb drc --format json --severity-all -o $S/drc_$tag.json $S/routed_$tag.kicad_pcb > /dev/null
    worse="$($KPY wb/drc_clean.py --worse /tmp/pre_$tag.json $S/drc_$tag.json 2>/dev/null)"
    if [ -n "$worse" ]; then
      echo "  reverted: lost connections on $(echo $worse)"
      echo "$worse" >> $S/protect_$tag.txt
      cp /tmp/pre_$tag.kicad_pcb $S/routed_$tag.kicad_pcb; cp /tmp/pre_$tag.json $S/drc_$tag.json
    fi
  done
}
: > $S/protect_$tag.txt
clean
# still unconnected (the refill changed the pours: a plane-net island lost its way): a second pcbr pass on the routed,
# refilled board joins what is open (stitch-only: no fan-outs), then the same clean-up
for pass in 2 3; do
  unc=$(python3 -c "import json; print(len(json.load(open('$S/drc_$tag.json')).get('unconnected_items', [])))")
  [ "$unc" = 0 ] && break
  # PCBR_NO_STITCH=1: the routed board and its DRC are all that is wanted (a board that goes on into a re-route)
  [ -n "$PCBR_NO_STITCH" ] && { echo "pass $pass: $unc unconnected - stitch passes skipped (PCBR_NO_STITCH)"; break; }
  T2=${tag}s$pass
  echo "pass $pass: $unc unconnected -> pcbr --stitch-only ($T2)"
  # a pair channel with a member open is routed again as pairs: the routed copper of all its members (what the placed
  # board does not have) comes off, and the pass routes them together under the pair rules (spacing, coupling, skew),
  # the rest of the board their walls (pcbr.py open-pairs / spec --stitch-only --drc). Joined as a lone net the
  # member missed the skew (a 10-layer board: the PCIe ref clock 0.6 mm over, a USB3 RX member 10.8 mm). No refill: the room the
  # copper took stays free for the pair.
  $KPY wb/board_export.py $S/routed_$tag.kicad_pcb $S/model_$T2.json 2>/dev/null | tail -1
  rip=$($KPY wb/pcbr.py open-pairs . $S/model_$T2.json $S/drc_$tag.json)
  if [ -n "$rip" ]; then
    echo "pass $pass: a pair member is open -> its channel routed again as pairs: $rip"
    python3 wb/pcbedit.py $S/routed_$tag.kicad_pcb --strip-nets $rip --new-vs "$PLACED"
    $KPY wb/board_export.py $S/routed_$tag.kicad_pcb $S/model_$T2.json 2>/dev/null | tail -1
  fi
  $KPY wb/pcbr.py spec . $S/model_$T2.json $S/spec_$T2.json --stitch-only --drc $S/drc_$tag.json "$@" | tail -1
  PCBR_LIVE="$(live "$T2")" "$BIN" $S/model_$T2.json $S/spec_$T2.json $S/solution_$T2.json 2> $S/pcbr_$T2.log || { tail -5 $S/pcbr_$T2.log; exit 3; }
  grep -E "PCBR_DONE|plane stitches|channel .* mm \(max|routed as two nets" $S/pcbr_$T2.log | cut -c1-300
  # nothing joined (no copper, no pair channel taken off): applying, refilling and checking it again - and a next pass on
  # the very same board - would only repeat this one (about a minute each on a big board)
  if [ -z "$rip" ] && grep -qE "PCBR_DONE .*, 0\.0 mm, 0 vias" $S/pcbr_$T2.log; then
    echo "pass $pass: nothing joined - no further pass"
    break
  fi
  $KPY wb/pcbr_apply.py --trim --planes $planes -- $S/routed_$tag.kicad_pcb $S/solution_$T2.json $S/routed_$tag.kicad_pcb 2>/dev/null | tail -1
  $KPY wb/refill_zones.py $S/routed_$tag.kicad_pcb 2>/dev/null | tail -1
  $KCLI pcb drc --format json --severity-all -o $S/drc_$tag.json $S/routed_$tag.kicad_pcb > /dev/null
  clean
done
# fill pieces KiCad keeps although they join nothing (a cut corridor): dropped, the board saved without a refill
if grep -q '"isolated_copper"' $S/drc_$tag.json; then
  $KPY wb/drop_isolated.py $S/routed_$tag.kicad_pcb $S/drc_$tag.json 2>/dev/null | tail -1
  $KCLI pcb drc --format json --severity-all -o $S/drc_$tag.json $S/routed_$tag.kicad_pcb > /dev/null
  # a track that only reached a dropped piece dangles now (seen on a 10-layer board): one more clean-up, no refill (it would
  # bring the piece back); reverted if KiCad then sees any net lose a connection
  if grep -q '"track_dangling"\|"via_dangling"' $S/drc_$tag.json; then
    cp $S/routed_$tag.kicad_pcb /tmp/pre_$tag.kicad_pcb; cp $S/drc_$tag.json /tmp/pre_$tag.json
    # no protected nets here: the piece a protected net's track reached is gone (seen on a 10-layer board's 1.8 V rail), and the
    # revert below guards every connection
    $KPY wb/drc_clean.py $S/routed_$tag.kicad_pcb $S/drc_$tag.json 2>/dev/null | tail -1
    $KCLI pcb drc --format json --severity-all -o $S/drc_$tag.json $S/routed_$tag.kicad_pcb > /dev/null
    if [ -n "$($KPY wb/drc_clean.py --worse /tmp/pre_$tag.json $S/drc_$tag.json 2>/dev/null)" ]; then
      echo "  reverted: the last clean-up cost a connection"
      cp /tmp/pre_$tag.kicad_pcb $S/routed_$tag.kicad_pcb; cp /tmp/pre_$tag.json $S/drc_$tag.json
    fi
  fi
fi
$KPY wb/drc_summary.py $S/drc_$tag.json --show clearance hole_clearance hole_to_hole shorting_items tracks_crossing --limit 12
# >>> flow verdicts
flow_fails=()
unc_final=$(python3 -c "import json,sys; print(len(json.load(open(sys.argv[1])).get('unconnected_items', [])))" "$S/drc_$tag.json" 2>/dev/null) || unc_final="?"
if [ "$unc_final" != "0" ]; then
  flow_fails+=("unconnected:$unc_final")
fi
# the DRC's own errors on the final board: every type but courtyards_overlap (a placement matter that a board may accept)
# is a failure, whatever it is (a hole_to_hole error between a router via and a fixed via once ended a flow without a
# word: the verdict below named other checks only). Warnings are not counted (track_dangling and the like). The items
# are printed by drc_summary above; here the count per type.
drc_err="$(python3 -c 'import collections, json, sys
c = collections.Counter(v.get("type") for v in json.load(open(sys.argv[1])).get("violations", [])
                        if v.get("severity") == "error" and v.get("type") != "courtyards_overlap")
print(",".join(f"{t}:{n}" for t, n in sorted(c.items())))' "$S/drc_$tag.json" 2>/dev/null)" || drc_err="?"
if [ "$drc_err" = "?" ]; then
  echo "DRC_ERRORS_FAIL the DRC report $S/drc_$tag.json could not be read"
  flow_fails+=("DRC_ERRORS:?")
elif [ -n "$drc_err" ]; then
  echo "DRC_ERRORS_FAIL error-severity DRC violations other than courtyards_overlap: $drc_err"
  flow_fails+=("DRC_ERRORS:$drc_err")
fi
# the pair channels on the final board (tools/lencheck.py, as the gate measures them): PAIRS_OK, or a PAIR_FAIL line per
# channel over its skew or with a member open, and PAIRS_FAIL - a pair out of its limits is never passed over silently
if grep -q '^diffpairs:' run/routes.yaml 2>/dev/null; then
  pst_rc=0
  pst="$($KPY wb/lencheck.py --board $S/routed_$tag.kicad_pcb --spec run/routes.yaml --pairs-only --drc $S/drc_$tag.json)" || pst_rc=$?
  [ -n "$pst" ] && echo "$pst"
  echo "$pst" | grep -q '^PAIRS_' || echo "PAIRS_FAIL the pair check did not run (tools/lencheck.py --pairs-only: its error above)"
  if [ "$pst_rc" -ne 0 ] || ! echo "$pst" | grep -q '^PAIRS_OK' || echo "$pst" | grep -q '^PAIRS_FAIL'; then
    flow_fails+=("PAIRS_FAIL")
  fi
fi
# the length groups, the length reference and the reference planes on the final board, as the gate measures them (the
# whole of tools/lencheck.py): its BAD lines and LENCHECK_OK / LENCHECK_FAIL - a group over its limit is never passed
# over silently (a 10-layer board's first whole route ended "PCBR_FLOW_OK" with three bus groups over their spread;
# only the router's own log said so)
if grep -qE '^(length_groups|length_ref|diffpairs):' run/routes.yaml 2>/dev/null; then
  lst_rc=0
  lst="$($KPY wb/lencheck.py --board $S/routed_$tag.kicad_pcb --spec run/routes.yaml)" || lst_rc=$?
  echo "$lst" | grep -E '^  BAD |^LENCHECK_' | cut -c1-400 || true
  echo "$lst" | grep -q '^LENCHECK_' || echo "LENCHECK_FAIL the length check did not run (tools/lencheck.py: its error above)"
  if [ "$lst_rc" -ne 0 ] || ! echo "$lst" | grep -q '^LENCHECK_OK' || echo "$lst" | grep -q '^LENCHECK_FAIL'; then
    flow_fails+=("LENCHECK_FAIL")
  fi
fi
# >>> gate verdicts
# the gate's other verdicts that hang on the route, on the final board - so that a flow's lines and bin/check's do not
# part ways (a ten-layer board's first whole route: every line above fine, the gate SAMENET_FAIL 3, the board's own
# DELAYCHECK_FAIL 7 and one supply path over its drop): the fab's same-net spacing (tools/samenet.py, run/routes.yaml
# same_net_spacing), the board's own delay check (gen/delaycheck.py) and its field solve of the supply copper (erc.yaml
# field_check). They need the checkout's Python (shapely, numpy - KiCad's has neither): tools/pyenv.sh. The workspace
# holds links to the board's run/ and project/ only: the board's own scripts are in its folder, BD (where the workspace
# is a copy on another machine that folder has no gen/ - the board's own checks then run with the gate, on the host)
WB="$R"; . "$R/tools/pyenv.sh"
BD="$(cd -P run 2>/dev/null && cd .. && pwd)" || BD="$PWD"
declare -p flow_fails >/dev/null 2>&1 || flow_fails=()
gate_model() {
  [ -s $S/gate_model_$tag.json ] || $KPY wb/board_export.py $S/routed_$tag.kicad_pcb $S/gate_model_$tag.json > /dev/null 2>&1 || true
  [ -s $S/gate_model_$tag.json ]
}
rm -f $S/gate_model_$tag.json
if grep -qE '^same_net_spacing:' run/routes.yaml 2>/dev/null; then
  if gate_model; then
    sn_rc=0
    sn="$(python3 wb/samenet.py $S/gate_model_$tag.json --routes run/routes.yaml 2>&1)" || sn_rc=$?
    echo "$sn" | grep -E '^  BAD |^SAMENET_' | cut -c1-300 || true
    echo "$sn" | grep -q '^SAMENET_' || echo "SAMENET_FAIL the same-net check did not run (tools/samenet.py: $(echo "$sn" | tail -1 | cut -c1-200))"
    if [ "$sn_rc" -ne 0 ] || ! echo "$sn" | grep -q '^SAMENET_OK' || echo "$sn" | grep -q '^SAMENET_FAIL'; then
      flow_fails+=("SAMENET_FAIL")
    fi
  else
    echo "SAMENET_FAIL the routed board could not be exported (tools/board_export.py)"
    flow_fails+=("SAMENET_FAIL")
  fi
fi
if [ -f "$BD/gen/delaycheck.py" ]; then
  if gate_model; then
    dl_rc=0
    dl="$(python3 "$BD/gen/delaycheck.py" $S/gate_model_$tag.json 2>&1)" || dl_rc=$?
    echo "$dl" | grep -E '^  FAIL |^DELAYCHECK_' | cut -c1-300 || true
    echo "$dl" | grep -q '^DELAYCHECK_' || echo "DELAYCHECK_FAIL the board's delay check did not run (gen/delaycheck.py: $(echo "$dl" | tail -1 | cut -c1-200))"
    if [ "$dl_rc" -ne 0 ] || ! echo "$dl" | grep -q '^DELAYCHECK_OK' || echo "$dl" | grep -q '^DELAYCHECK_FAIL'; then
      flow_fails+=("DELAYCHECK_FAIL")
    fi
  else
    echo "DELAYCHECK_FAIL the routed board could not be exported (tools/board_export.py)"
    flow_fails+=("DELAYCHECK_FAIL")
  fi
fi
fc="$(python3 -c 'import sys, yaml; print((yaml.safe_load(open(sys.argv[1])) or {}).get("field_check") or "")' erc.yaml 2>/dev/null)" || fc="?"
case "$fc" in
  "?") if grep -q '^field_check:' erc.yaml 2>/dev/null; then
         echo "FIELD_CHECK_FAIL erc.yaml names a field_check and this Python could not read the file (python3: $(command -v python3))"
         flow_fails+=("FIELD_CHECK_FAIL")
       fi ;;
  ""|/*|*..*) ;;
  *) fo_rc=0
     fo="$(bash "$BD/$fc" "$BD/$S/routed_$tag.kicad_pcb" 2>&1)" || fo_rc=$?
     echo "$fo" | grep -E '^FAIL |_(OK|FAIL)\b' | cut -c1-300 || true
     if ! echo "$fo" | grep -qE '_(OK|FAIL)\b'; then
       echo "FIELD_CHECK_FAIL the board's field solve did not run ($fc: $(echo "$fo" | tail -1 | cut -c1-200))"
       flow_fails+=("FIELD_CHECK_FAIL")
     elif [ "$fo_rc" -ne 0 ] || echo "$fo" | grep -qE '[A-Z0-9_]+_FAIL\b'; then
       fc_tok=$(echo "$fo" | grep -oE '[A-Z0-9_]+_FAIL\b' | awk '!seen[$0]++' | paste -sd, - || true)
       flow_fails+=("${fc_tok:-FIELD_CHECK_FAIL}")
     fi ;;
esac
# <<< gate verdicts
if [ "${#flow_fails[@]}" -eq 0 ]; then
  echo "PCBR_FLOW_OK $tag"
else
  echo "PCBR_FLOW_FAIL $tag: ${flow_fails[*]}"
  exit 1
fi
