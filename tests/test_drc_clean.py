"""tools/drc_clean.py: a flagged (dangling) track is deleted as redundant only when KiCad would still see the net's pads
joined without it.

Seen on a wide strip that a block lays beside a pad: its east end sat on the side of the pin's trace - KiCad flags it
'track_dangling'. The clean-up made the T end-to-end, then deleted the strip as redundant: a router piece at the strip's
far end overlapped a pad's edge but its end lay outside the pad, so the overlap said 'joined' and KiCad's connectivity
(tracks join at their ends) said 'open'. The net lost a connection, the flow reverted the round and protected the net:
the strip stayed as a warning. Three faults: a tee-fixed track went on to the redundancy step; the step judged by
overlap; and it never took the track out of the 'without' set (GetTracks() gives a new Python object per call, so
`o is not t` was always true): every flagged track counted as redundant, whatever it joined.

  KPY=<KiCad's python> python3 -m unittest tests.test_drc_clean     (skipped without KiCad's python)
"""
import json
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
KPY_MAC = "/Applications/KiCad/KiCad.app/Contents/Frameworks/Python.framework/Versions/Current/bin/python3"


def kicad_python():
    for p in (os.environ.get("KPY"), KPY_MAC):
        if p and os.path.exists(p):
            return p
    return None


# runs under KiCad's python: the geometry of the case (mm), built from nothing, then the clean-up's own steps
DRIVER = r'''
import json, os, sys
sys.path.insert(0, sys.argv[1])
import pcbnew
import drc_clean as D

MM = pcbnew.FromMM
V = lambda x, y: pcbnew.VECTOR2I(MM(x), MM(y))


def board(with_trace):
    b = pcbnew.BOARD()
    net = pcbnew.NETINFO_ITEM(b, "PWR")
    b.Add(net)

    def pad(fp, num, x, y, w, h, shape):
        p = pcbnew.PAD(fp)
        p.SetNumber(num)
        p.SetAttribute(pcbnew.PAD_ATTRIB_SMD)
        ls = pcbnew.LSET()
        ls.AddLayer(pcbnew.F_Cu)
        p.SetLayerSet(ls)
        try:
            p.SetShape(pcbnew.PADSTACK.ALL_LAYERS, shape)
            p.SetSize(pcbnew.PADSTACK.ALL_LAYERS, V(w, h))
        except (AttributeError, TypeError):
            p.SetShape(shape)
            p.SetSize(V(w, h))
        if shape == pcbnew.PAD_SHAPE_ROUNDRECT:
            p.SetRoundRectRadiusRatio(0.25)
        p.SetPosition(V(x, y))
        p.SetNet(net)
        fp.Add(p)

    def part(ref, x, y, pads):
        fp = pcbnew.FOOTPRINT(b)
        fp.SetReference(ref)
        fp.SetLayer(pcbnew.F_Cu)
        fp.SetPosition(V(x, y))
        for a in pads:
            pad(fp, *a)
        b.Add(fp)

    # C1.1: a round-rect pad 0.62 wide, 0.56 high; U1.8: a pin 1.0 wide, 0.4 high; C2.1: the load
    part("C1", 3.07, 4.97, [("1", 3.07, 4.97, 0.62, 0.56, pcbnew.PAD_SHAPE_ROUNDRECT)])
    part("U1", 4.9, 4.75, [("8", 4.9, 4.75, 1.0, 0.4, pcbnew.PAD_SHAPE_RECT)])
    part("C2", 1.0, 4.95, [("1", 1.0, 4.95, 0.5, 0.5, pcbnew.PAD_SHAPE_RECT)])
    ids = {}

    def trk(name, x1, y1, x2, y2, w):
        t = pcbnew.PCB_TRACK(b)
        t.SetStart(V(x1, y1))
        t.SetEnd(V(x2, y2))
        t.SetWidth(MM(w))
        t.SetLayer(pcbnew.F_Cu)
        t.SetNet(net)
        b.Add(t)
        ids[name] = t.m_Uuid.AsString()
        return t

    if with_trace:
        trk("trace", 4.9, 4.75, 3.07, 4.8, 0.4)                # U1.8 -> C1.1, its far end inside the pad
    trk("strip", 4.1, 4.95, 2.95, 4.95, 0.6)                   # the block's copper: west end in C1.1, east end free
    # the router's piece to C2: its first end (2.7) lies on the strip's rounded end, 0.06 outside C1.1's pad edge
    # (2.76); its copper (0.2 wide) overlaps that edge
    trk("piece1", 2.7, 4.95, 2.3, 4.95, 0.2)
    trk("piece2", 2.3, 4.95, 1.0, 4.95, 0.4)
    return b, ids


def tracks(b):
    return {t.m_Uuid.AsString(): t for t in b.GetTracks() if t.GetClass() == "PCB_TRACK"}


out = {}
# 1. the T: the strip's end moves onto the trace and the strip is not deleted
b, ids = board(True)
dups, tees = D.repair_flagged(b, {ids["strip"]})
tr = tracks(b)
s = tr[ids["strip"]]
out["tee"] = {"tees": tees, "deleted": [k for k, v in ids.items() if v in dups],
              "strip_start": [round(pcbnew.ToMM(s.GetStart().x), 3), round(pcbnew.ToMM(s.GetStart().y), 3)],
              "n_tracks": len(tr)}
# 2. no trace to make a T with: the strip is flagged and 'redundant' by overlap only (piece1 over the pad's edge) - kept
b, ids = board(False)
dups = D.redundant(b, {ids["strip"]})
out["overlap_only"] = {"deleted": [k for k, v in ids.items() if v in dups]}
# 3. a flagged track that really is redundant (both ends inside C1.1, the pad is joined to the rest without it) goes
b, ids = board(True)
extra = pcbnew.PCB_TRACK(b)
extra.SetStart(V(2.95, 4.9)); extra.SetEnd(V(3.2, 4.9)); extra.SetWidth(MM(0.2))
extra.SetLayer(pcbnew.F_Cu); extra.SetNet(b.FindNet("PWR"))
b.Add(extra)
dups = D.redundant(b, {extra.m_Uuid.AsString()})
out["really_redundant"] = {"deleted_extra": extra.m_Uuid.AsString() in dups}
# 4. a flagged track that is the only link between two pads stays (the old step returned it)
b, ids = board(False)
dups = D.redundant(b, {ids["piece2"]})
out["only_link"] = {"deleted": [k for k, v in ids.items() if v in dups]}
print("RESULT " + json.dumps(out))
'''


@unittest.skipUnless(kicad_python(), "no KiCad python (KPY, or the Mac's KiCad)")
class RedundantTracks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with tempfile.TemporaryDirectory(prefix="drc_clean_") as td:
            r = subprocess.run([kicad_python(), "-c", DRIVER, os.path.join(ROOT, "tools")], capture_output=True,
                               text=True, timeout=300, cwd=td)
        lines = [ln for ln in r.stdout.splitlines() if ln.startswith("RESULT ")]
        assert r.returncode == 0 and lines, r.stdout[-2000:] + r.stderr[-2000:]
        cls.res = json.loads(lines[-1][len("RESULT "):])

    def test_a_track_joined_to_a_trace_s_side_is_not_deleted_afterwards(self):
        r = self.res["tee"]
        self.assertEqual(r["tees"], 1)
        self.assertEqual(r["deleted"], [])
        # the strip's east end now sits on the pin's trace (y 4.75 -> 4.80 along it), no longer at 4.95
        self.assertEqual(r["strip_start"][0], 4.095)
        self.assertAlmostEqual(r["strip_start"][1], 4.772, places=3)
        self.assertEqual(r["n_tracks"], 5)          # trace split in two, strip, two pieces

    def test_copper_that_only_overlaps_does_not_make_a_track_redundant(self):
        self.assertEqual(self.res["overlap_only"]["deleted"], [])

    def test_the_only_link_between_two_pads_is_not_redundant(self):
        self.assertEqual(self.res["only_link"]["deleted"], [])

    def test_a_flagged_track_whose_pads_stay_joined_without_it_is_still_deleted(self):
        self.assertTrue(self.res["really_redundant"]["deleted_extra"])


if __name__ == "__main__":
    unittest.main()
