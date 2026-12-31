"""tools/board_export.py: the same board built twice gives the same router model. KiCad writes a board's items in the
order of their random ids; the router's result for one seed depends on the order it gets them in. Skipped without pcbnew."""
import json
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
TOOL = os.path.join(ROOT, "tools", "board_export.py")


def build(path):
    mm = pcbnew.FromMM
    b = pcbnew.BOARD()
    for i in range(12):
        fp = pcbnew.FOOTPRINT(b)
        fp.SetReference(f"R{i + 1}")
        for k in range(2):
            p = pcbnew.PAD(fp)
            p.SetNumber(str(k + 1))
            p.SetShape(pcbnew.PAD_SHAPE_RECT)
            p.SetAttribute(pcbnew.PAD_ATTRIB_SMD)
            p.SetLayerSet(pcbnew.PAD.SMDMask())
            p.SetSize(pcbnew.VECTOR2I(mm(0.8), mm(0.9)))
            p.SetPosition(pcbnew.VECTOR2I(mm(1.6 * k), 0))
            fp.Add(p)
        b.Add(fp)
        fp.SetPosition(pcbnew.VECTOR2I(mm(3 * i), mm(5)))
        t = pcbnew.PCB_TRACK(b)
        t.SetStart(pcbnew.VECTOR2I(mm(3 * i), mm(5)))
        t.SetEnd(pcbnew.VECTOR2I(mm(3 * i), mm(9)))
        t.SetWidth(mm(0.2))
        t.SetLayer(pcbnew.F_Cu)
        b.Add(t)
    pcbnew.SaveBoard(path, b)


@unittest.skipUnless(pcbnew, "needs KiCad's pcbnew")
class TestBoardExportOrder(unittest.TestCase):
    def test_two_builds_one_model(self):
        with tempfile.TemporaryDirectory() as d:
            models = []
            for name in ("a", "b"):
                src, dst = os.path.join(d, name + ".kicad_pcb"), os.path.join(d, name + ".json")
                build(src)
                subprocess.run([sys.executable, TOOL, src, dst], check=True, capture_output=True)
                m = json.load(open(dst))
                m.pop("source")
                models.append(m)
            self.assertEqual(len(models[0]["fps"]), 12)
            self.assertEqual(models[0], models[1])


if __name__ == "__main__":
    unittest.main()
