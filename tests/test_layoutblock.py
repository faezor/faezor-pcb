"""Layout blocks (tools/layoutblock.py): net maps, transforms, the config's checks, and - with KiCad 10's Python - a
block placed and drawn on the example board, its copy found on a mirrored anchor, check / waivers.

  python3 -m unittest tests.test_layoutblock
"""
import json, os, shutil, subprocess, sys, tempfile, textwrap, unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))
import layoutblock  # noqa: E402

EXAMPLE = os.path.join(ROOT, "examples", "usb-uart", "project", "board.kicad_pcb")
KPY = os.path.join(ROOT, "tools", "kpy10")


def kicad_python():
    """a python that imports pcbnew (this one, else KiCad 10's), or None"""
    for exe in (sys.executable, KPY):
        try:
            r = subprocess.run([exe, "-c", "import pcbnew; print(pcbnew.Version())"], capture_output=True, text=True,
                               timeout=120)
            if r.returncode == 0 and r.stdout.strip().startswith("10."):
                return exe
        except (OSError, subprocess.TimeoutExpired):
            pass
    return None


class Plain(unittest.TestCase):
    def test_net_map(self):
        m = {"BB_*": "AX_*", "VTS_OUT": "AUX_BB", "*_N": "*_M"}
        self.assertEqual(layoutblock.map_net(m, "BB_SW1"), "AX_SW1")
        self.assertEqual(layoutblock.map_net(m, "VTS_OUT"), "AUX_BB")
        self.assertEqual(layoutblock.map_net(m, "CLK_N"), "CLK_M")
        self.assertEqual(layoutblock.map_net(m, "GND"), "GND")

    def test_transforms(self):
        p = (1.0, 2.0)
        self.assertEqual(layoutblock.xform("none", 0)(p), (1.0, 2.0))
        self.assertEqual(layoutblock.xform("x", 0)(p), (-1.0, 2.0))
        self.assertEqual(layoutblock.xform("x", 180)(p), (1.0, -2.0))       # = mirrored in y
        self.assertEqual(layoutblock.xform("none", 90)(p), (2.0, -1.0))     # KiCad's +90: right turns to up
        self.assertEqual(len(set(layoutblock.TRANSFORMS)), 8)

    def test_names_twice(self):
        with self.assertRaises(ValueError):
            layoutblock.Blocks("/nonexistent", {"blocks": [{"name": "a", "anchor": "U1"}, {"name": "a", "anchor": "U2"}]})

    def test_no_config(self):
        self.assertEqual(layoutblock.Blocks(tempfile.gettempdir() + "/no-such-board").raw, [])


SCRIPT = r'''
import json, math, os, sys
sys.path.insert(0, sys.argv[1])
import pcbnew, layoutblock
b = pcbnew.LoadBoard(sys.argv[2])
ws = sys.argv[3]
for t in list(b.GetTracks()):      # the example's own copper off (the blocks' copper is what is tested)
    b.Delete(t)
fps = {f.GetReference(): f for f in b.GetFootprints()}
u = fps["U2"]
pads = {p.GetNumber(): (pcbnew.ToMM(p.GetPosition().x), pcbnew.ToMM(p.GetPosition().y), p.GetNetname()) for p in u.Pads()}
# a copy of U2 on the bottom side, 10 mm lower: the copy's anchor (same nets: a twin stage)
twin = pcbnew.FOOTPRINT(u)
twin.SetReference("U9")
b.Add(twin)
twin.Flip(twin.GetPosition(), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
twin.SetPosition(pcbnew.VECTOR2I(u.GetPosition().x, u.GetPosition().y + pcbnew.FromMM(10)))
c9 = pcbnew.FOOTPRINT(fps["C3"]); c9.SetReference("C9"); b.Add(c9)
fps = {f.GetReference(): f for f in b.GetFootprints()}
# C3's two nets: put its pads 2 mm beside U2's pads on those nets (relative to U2's centre)
cn = [p.GetNetname() for p in fps["C3"].Pads()]
ux, uy = pcbnew.ToMM(u.GetPosition().x), pcbnew.ToMM(u.GetPosition().y)
cfg = {"blocks": [
    {"name": "ldo", "anchor": "U2", "parts": {"C3": {cn[0]: [3.0, -0.775], cn[1]: [3.0, 0.775]}},
     "tracks": [{"net": cn[0], "width": 0.3, "path": ["C3", [2.0, -0.775]]}],
     "vias": {"VA": {"net": cn[1], "at": [4.2, 0.775]}}},
    {"name": "ldo-twin", "copy": "ldo", "anchor": "U9", "refs": {"C3": "C9"}},
]}
open(os.path.join(ws, "run", "layout_blocks.yaml"), "w").write(json.dumps(cfg))
lb = layoutblock.Blocks(ws)
exact, loose = lb.place(fps)
nets = {n: b.FindNet(n) for n in set(cn)}
res = lb.copper(b, nets)
c3 = {p.GetNetname(): (pcbnew.ToMM(p.GetPosition().x) - ux, pcbnew.ToMM(p.GetPosition().y) - uy) for p in fps["C3"].Pads()}
c9 = {p.GetNetname(): (pcbnew.ToMM(p.GetPosition().x) - ux, pcbnew.ToMM(p.GetPosition().y) - uy - 10) for p in fps["C9"].Pads()}
twin_tf = lb.transform_of(u, fps["U9"])
pcbnew.SaveBoard(os.path.join(ws, "project", "board.kicad_pcb"), b)
print(json.dumps({"exact": sorted(exact), "loose": sorted(loose), "copper": res, "c3": c3, "c9": c9,
                  "side9": "B" if fps["C9"].GetLayer() == pcbnew.B_Cu else "F", "tf": twin_tf,
                  "dru": lb.dru(fps)}))
'''


@unittest.skipUnless(kicad_python(), "KiCad 10's Python is not installed")
class WithKiCad(unittest.TestCase):
    def setUp(self):
        self.ws = tempfile.mkdtemp(prefix="layoutblock-")
        self.addCleanup(shutil.rmtree, self.ws, True)
        for d in ("project", "run"):
            os.makedirs(os.path.join(self.ws, d))
        shutil.copy(EXAMPLE, os.path.join(self.ws, "project", "board.kicad_pcb"))
        r = subprocess.run([kicad_python(), "-c", SCRIPT, os.path.join(ROOT, "tools"), EXAMPLE, self.ws],
                           capture_output=True, text=True, timeout=300)
        self.assertEqual(r.returncode, 0, r.stdout[-2000:] + r.stderr[-2000:])
        self.out = json.loads([l for l in r.stdout.splitlines() if l.startswith("{")][-1])
        self.log = r.stdout

    def near(self, got, want):
        for (x, y), (wx, wy) in zip(sorted(got), sorted(want)):
            self.assertAlmostEqual(x, wx, delta=0.01)
            self.assertAlmostEqual(y, wy, delta=0.01)

    def test_block_and_copy(self):
        o = self.out
        self.assertEqual(o["exact"], ["C3", "C9"])
        self.assertEqual(o["loose"], [])
        # C3's pads on their targets (within the tool's tolerance)
        self.near(o["c3"].values(), [(3.0, -0.775), (3.0, 0.775)])
        # the copy: U9 is U2 flipped to the bottom (left-right) -> mirrored in x, on the bottom side
        self.assertEqual(o["tf"][:2], ["x", 0])
        self.assertLess(o["tf"][2], 0.01)
        self.assertEqual(o["side9"], "B")
        self.near(o["c9"].values(), [(-3.0, -0.775), (-3.0, 0.775)])
        self.assertEqual(o["copper"]["ldo"], [1, 1, 0])
        self.assertEqual(o["copper"]["ldo-twin"], [1, 1, 0])
        self.assertIn("copy of ldo turned x/0 deg onto U9", self.log)

    def test_check_cli(self):
        r = subprocess.run([kicad_python(), os.path.join(ROOT, "tools", "layoutblock.py"), "check", self.ws],
                           capture_output=True, text=True, timeout=300)
        self.assertIn("LAYOUTBLOCK_OK 2 block(s)", r.stdout, r.stdout + r.stderr)

    def test_check_finds_a_moved_part(self):
        cfg = json.load(open(os.path.join(self.ws, "run", "layout_blocks.yaml")))
        t = cfg["blocks"][0]["parts"]["C3"]
        k = next(iter(t))
        t[k] = [t[k][0] + 1.0, t[k][1]]
        open(os.path.join(self.ws, "run", "layout_blocks.yaml"), "w").write(json.dumps(cfg))
        r = subprocess.run([kicad_python(), os.path.join(ROOT, "tools", "layoutblock.py"), "check", self.ws],
                           capture_output=True, text=True, timeout=300)
        self.assertIn("LAYOUTBLOCK_FAIL", r.stdout, r.stdout + r.stderr)
        self.assertNotEqual(r.returncode, 0)

    def test_waivers_idempotent(self):
        with open(os.path.join(self.ws, "erc.yaml"), "w") as f:
            f.write(textwrap.dedent("""\
                rails: {}
                waive:
                  - {id: "STOCK:U6", why: "consigned"}
                """))
        for _ in range(2):
            r = subprocess.run([kicad_python(), os.path.join(ROOT, "tools", "layoutblock.py"), "waivers", self.ws],
                               capture_output=True, text=True, timeout=300)
            self.assertIn("LAYOUTBLOCK_OK", r.stdout, r.stdout + r.stderr)
        with open(os.path.join(self.ws, "erc.yaml")) as f:
            text = f.read()
        self.assertIn('"STOCK:U6"', text)
        n = text.count("layout block ")
        self.assertEqual(n, len([l for l in self.out["dru"].split("||") if "A.Reference" in l]) // 2)


if __name__ == "__main__":
    unittest.main()
