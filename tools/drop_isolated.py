#!/usr/bin/env python3
"""Remove the zone fill pieces KiCad's DRC reports as isolated copper (a piece of a cut corridor joined to nothing,
which the filler keeps), and save the board without refilling - the last step before export.

  $KPY tools/drop_isolated.py <board.kicad_pcb> <drc.json>     -> ISOLATED_OK <n> pieces dropped
"""
import json, re, sys

import pcbnew


def main():
    path, drc = sys.argv[1], sys.argv[2]
    d = json.load(open(drc))
    b = pcbnew.LoadBoard(path)
    n = 0
    for v in d.get("violations", []):
        if v["type"] != "isolated_copper":
            continue
        for it in v["items"]:
            m = re.match(r"Zone \[([^\]]*)\] on (\S+), priority (\d+)", it.get("description", ""))
            if not m:
                continue
            net, lname, prio = m.group(1), m.group(2), int(m.group(3))
            lay = b.GetLayerID(lname)
            items = [t for t in b.GetTracks() if t.GetNetname() == net and t.IsOnLayer(lay)] + \
                    [p for fp in b.Footprints() for p in fp.Pads() if p.GetNetname() == net and p.IsOnLayer(lay)]
            others = [z2 for z2 in b.Zones() if z2.GetNetname() == net and z2.GetAssignedPriority() != prio
                      and z2.HasFilledPolysForLayer(lay)]
            for z in b.Zones():
                if z.GetNetname() != net or z.GetAssignedPriority() != prio or not z.HasFilledPolysForLayer(lay):
                    continue
                polys = z.GetFilledPolysList(lay)
                keep = pcbnew.SHAPE_POLY_SET()
                gone = 0
                for i in range(polys.OutlineCount()):
                    o = polys.Outline(i)
                    links = sum(1 for t in items if t.GetEffectiveShape(lay).Collide(o, 0))
                    links += sum(1 for z2 in others if z2.GetFilledPolysList(lay).Collide(o, 0)) if links < 2 else 0
                    if links <= 1:  # joins nothing to anything: no path runs through it
                        gone += 1
                        continue
                    keep.AddOutline(o)
                    for h in range(polys.HoleCount(i)):
                        keep.AddHole(polys.Hole(i, h), keep.OutlineCount() - 1)
                if gone:
                    z.SetFilledPolysList(lay, keep)
                    n += gone
    pcbnew.SaveBoard(path, b)
    print(f"ISOLATED_OK {n} pieces dropped")


if __name__ == "__main__":
    main()
