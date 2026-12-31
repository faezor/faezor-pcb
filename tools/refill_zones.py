#!/usr/bin/env python3
"""Refill all zones of a board and save it (run inside the KiCad image).

  bin/kicad boards/<b> python3 /workspace/wb/refill_zones.py [--filled-only] [board]

--filled-only: refill only the zones that are filled when the board is loaded; a zone left empty stays empty. A
routing input can hold a pour emptied on purpose (a plane net's pour on a routing layer, filled after the route): a
re-route's refill (tools/pcbr_flow.sh with PCBR_ECO_FROM) must keep it empty, as the first route had it.

Also sets the workbench's DRC severities in the board's .kicad_pro (tools/drc_rules.py).
Filling must happen on a board freshly loaded from disk: calling ZONE_FILLER on a board that was just
built in the same process segfaults in KiCad 9.0.2 (seen on a 10-layer board), so builders save first and call this.
"""
import os
import sys

import pcbnew

args = sys.argv[1:]
filled_only = "--filled-only" in args
args = [a for a in args if a != "--filled-only"]
path = args[0] if args else os.path.join(os.environ.get("PCB_WS", "/workspace"), "project", "board.kicad_pcb")
b = pcbnew.LoadBoard(path)
b.BuildConnectivity()  # island removal needs to know what each fill island touches
zones = list(b.Zones())
fill = [z for z in zones if z.IsFilled()] if filled_only else zones
pcbnew.ZONE_FILLER(b).Fill(fill)
pcbnew.SaveBoard(path, b)
# the workbench's DRC severities (silkscreen overlaps are errors) into the .kicad_pro next to the board: a build saves
# a new board with KiCad's defaults, and every build and routing run refills through here
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import drc_rules  # noqa: E402
ch = drc_rules.apply(path)
left = len(zones) - len(fill)
print(f"refilled {len(fill)} zones" + (f", {left} left empty as loaded (--filled-only)" if left else "")
      + (f"; DRC severities: {', '.join(f'{k} -> {n}' for k, o, n in ch)}" if ch else ""))
