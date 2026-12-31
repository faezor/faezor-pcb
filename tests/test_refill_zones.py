"""tools/refill_zones.py under KiCad's pcbnew: --filled-only refills the filled zones and leaves an emptied one empty
(a re-route's refill must keep a routing input's emptied pour empty - tools/pcbr_flow.sh). Skipped without pcbnew."""
import os
import subprocess
import sys
import tempfile
import unittest

try:
    import pcbnew
except ImportError:
    pcbnew = None
if pcbnew is not None and not hasattr(pcbnew, "FromMM"):
    pcbnew = None  # another test's stand-in module, no KiCad

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOL = os.path.join(ROOT, "tools", "refill_zones.py")


def rect(z, x0, y0, x1, y1):
    o = z.Outline()
    o.NewOutline()
    for x, y in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
        o.Append(pcbnew.FromMM(x), pcbnew.FromMM(y))


@unittest.skipUnless(pcbnew, "needs KiCad's pcbnew")
class TestRefillFilledOnly(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.path = os.path.join(self.d, "board.kicad_pcb")
        b = pcbnew.BOARD()
        edge = pcbnew.PCB_SHAPE(b)
        edge.SetShape(pcbnew.SHAPE_T_RECT)
        edge.SetLayer(pcbnew.Edge_Cuts)
        edge.SetStart(pcbnew.VECTOR2I(pcbnew.FromMM(0), pcbnew.FromMM(0)))
        edge.SetEnd(pcbnew.VECTOR2I(pcbnew.FromMM(20), pcbnew.FromMM(10)))
        b.Add(edge)
        for layer, x0 in ((pcbnew.F_Cu, 1), (pcbnew.B_Cu, 11)):
            z = pcbnew.ZONE(b)
            z.SetLayer(layer)
            rect(z, x0, 1, x0 + 8, 9)
            b.Add(z)
        pcbnew.SaveBoard(self.path, b)

    def run_tool(self, *flags):
        r = subprocess.run([sys.executable, TOOL, *flags, self.path], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout

    def fills(self):
        b = pcbnew.LoadBoard(self.path)
        return {b.GetLayerName(z.GetLayer()): (z.IsFilled(), z.GetFilledPolysList(z.GetLayer()).OutlineCount())
                for z in b.Zones()}

    def test_all_zones_without_the_flag(self):
        self.run_tool()
        f = self.fills()
        self.assertTrue(f["F.Cu"][0] and f["F.Cu"][1] > 0, f)
        self.assertTrue(f["B.Cu"][0] and f["B.Cu"][1] > 0, f)

    def test_filled_only_keeps_an_emptied_zone_empty(self):
        self.run_tool()
        b = pcbnew.LoadBoard(self.path)
        for z in b.Zones():
            z.UnFill()  # both lose their copper; F.Cu's stays marked filled, B.Cu's is emptied as a build empties it
            z.SetIsFilled(b.GetLayerName(z.GetLayer()) == "F.Cu")
        pcbnew.SaveBoard(self.path, b)
        out = self.run_tool("--filled-only")
        f = self.fills()
        self.assertTrue(f["F.Cu"][0] and f["F.Cu"][1] > 0, f)  # refilled
        self.assertEqual(f["B.Cu"], (False, 0), f)  # left empty
        self.assertIn("refilled 1 zones, 1 left empty as loaded (--filled-only)", out)
        out = self.run_tool()  # without the flag the emptied zone is filled again (the routed board's refill)
        self.assertTrue(self.fills()["B.Cu"][1] > 0)
        self.assertIn("refilled 2 zones", out)


if __name__ == "__main__":
    unittest.main()
