"""tools/pcbr_eco.py: what a re-route keeps of a routed board.

A connector group of a routed ten-layer board had to move 13 mm (2026-12-10). The tool's rule "a net
with a pad on a changed part is routed again" took GND and 3V3 whole - 566 + 137 vias and 355 tracks the router had
made all over the board, some of them named by the build's own tables - because the moved parts have ground pads. It
copied the old build's own vias back where the new build had none, and it had no way to take a group's routes along
with its parts.

  python3 -m unittest tests.test_pcbr_eco       (a python without pcbnew runs them under tools/kpy10 or the macOS app's)
"""
import contextlib
import glob
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))

try:
    import pcbnew
except ImportError:
    pcbnew = None
if pcbnew is not None and not hasattr(pcbnew, "FromMM"):
    # another test's stand-in (sys.modules.setdefault("pcbnew", types.ModuleType("pcbnew"))) is no KiCad: a full
    # unittest discover under a python without pcbnew met it here and stopped on pcbr_eco's pcbnew.FromMM at import
    pcbnew = None
if pcbnew:
    import pcbr_eco as E  # noqa: E402

SPOTS = ((10, 10), (30, 10), (10, 30), (30, 30))  # A, B, C, D: pad 1 a signal, pad 2 GND 1 mm below, pad 3 S3 above
OLD = {"A": (10, 10, [(1, 0, 0, "S1"), (2, 0, 1, "GND"), (3, 0, -1, "S3")]),
       "B": (30, 10, [(1, 0, 0, "S1"), (2, 0, 1, "GND")]),
       "C": (10, 30, [(1, 0, 0, "S2"), (2, 0, 1, "GND"), (3, 0, -1, "S3")]),
       "D": (30, 30, [(1, 0, 0, "S2"), (2, 0, 1, "GND")])}
S3 = [("S3", 10, 9, 8, 9), ("S3", 8, 9, 8, 29), ("S3", 8, 29, 10, 29)]
TRACKS = [("S1", 10, 10, 30, 10), ("S2", 10, 30, 30, 30)] + S3 + [("GND", x, y + 1, x, y + 2) for x, y in SPOTS]
VIAS = [("GND", x, y + 2) for x, y in SPOTS]  # the router's stitches: a 1 mm track and a via per ground pad


def make(path, parts, tracks=(), vias=()):
    """parts {ref: (x, y, [(number, dx, dy, net; None: an unplated 1 mm hole)])}, tracks (net, x0, y0, x1, y1) 0.2 mm
    on the front, vias (net, x, y) 0.6 / 0.3 mm"""
    mm, v2 = pcbnew.FromMM, pcbnew.VECTOR2I
    everywhere = pcbnew.PADSTACK.ALL_LAYERS
    b = pcbnew.BOARD()
    nets = {}

    def net(n):
        if n not in nets:
            nets[n] = pcbnew.NETINFO_ITEM(b, n)
            b.Add(nets[n])
        return nets[n]
    for ref, (x, y, pads) in parts.items():
        f = pcbnew.FOOTPRINT(b)
        f.SetReference(ref)
        f.SetFPID(pcbnew.LIB_ID("t", f"P{len(pads)}"))
        b.Add(f)
        f.SetPosition(v2(mm(x), mm(y)))
        for num, dx, dy, n in pads:
            p = pcbnew.PAD(f)
            if n is None:
                p.SetAttribute(pcbnew.PAD_ATTRIB_NPTH)
                p.SetLayerSet(p.UnplatedHoleMask())
                p.SetShape(everywhere, pcbnew.PAD_SHAPE_CIRCLE)
                p.SetSize(everywhere, v2(mm(1.0), mm(1.0)))
                p.SetDrillSize(v2(mm(1.0), mm(1.0)))
            else:
                p.SetAttribute(pcbnew.PAD_ATTRIB_SMD)
                p.SetLayerSet(p.SMDMask())
                p.SetShape(everywhere, pcbnew.PAD_SHAPE_RECTANGLE)
                p.SetSize(everywhere, v2(mm(0.6), mm(0.6)))
                p.SetNet(net(n))
            p.SetNumber(str(num))
            f.Add(p)
            p.SetPosition(v2(mm(x + dx), mm(y + dy)))
    for n, x0, y0, x1, y1 in tracks:
        t = pcbnew.PCB_TRACK(b)
        t.SetStart(v2(mm(x0), mm(y0)))
        t.SetEnd(v2(mm(x1), mm(y1)))
        t.SetWidth(mm(0.2))
        t.SetLayer(pcbnew.F_Cu)
        t.SetNet(net(n))
        b.Add(t)
    for n, x, y in vias:
        v = pcbnew.PCB_VIA(b)
        v.SetPosition(v2(mm(x), mm(y)))
        v.SetViaType(pcbnew.VIATYPE_THROUGH)
        v.SetWidth(everywhere, mm(0.6))
        v.SetDrill(mm(0.3))
        v.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
        v.SetNet(net(n))
        b.Add(v)
    pcbnew.SaveBoard(path, b)


def copper(path):
    """{(net, "via", x, y)} and {(net, "track", end, end)} of a board"""
    out = set()
    for t in pcbnew.LoadBoard(path).GetTracks():
        if t.GetClass() == "PCB_VIA":
            p = t.GetPosition()
            out.add((t.GetNetname(), "via", round(pcbnew.ToMM(p.x), 3), round(pcbnew.ToMM(p.y), 3)))
        else:
            ends = sorted((round(pcbnew.ToMM(e.x), 3), round(pcbnew.ToMM(e.y), 3)) for e in (t.GetStart(), t.GetEnd()))
            out.add((t.GetNetname(), "track", ends[0], ends[1]))
    return out


def vias(cu, net="GND"):
    return sorted((x, y) for n, k, x, y in cu if k == "via" and n == net)


def has_track(cu, net):
    return any(n == net and k == "track" for n, k, _, _ in cu)


@unittest.skipUnless(pcbnew, "needs KiCad's python (pcbnew)")
class Eco(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = self.tmp.name
        self.routes = os.path.join(self.d, "routes.yaml")
        with open(self.routes, "w") as f:
            f.write("planes: [GND]\n")
        self.routed = self.board("routed", OLD, TRACKS, VIAS)

    def tearDown(self):
        self.tmp.cleanup()

    def board(self, name, parts, tracks=(), vias=()):
        path = os.path.join(self.d, name + ".kicad_pcb")
        make(path, parts, tracks, vias)
        return path

    def eco(self, placed, *more):
        """-> exit code, the tool's last line, the result's copper, the nets to route again"""
        out = os.path.join(self.d, "out.kicad_pcb")
        for p in (out, out[:-10] + ".txt"):
            if os.path.exists(p):
                os.remove(p)
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            try:
                code = E.main([self.routed, placed, out, "--routes", self.routes, "--clearance", "0.1", *more])
            except SystemExit as e:
                code = e.code
        line = buf.getvalue().strip().splitlines()[-1]
        if code:
            return code, line, None, None
        with open(out[:-10] + ".txt") as f:
            again = [ln for ln in f if ln.startswith("nets to route again")][0]
        return code, line, copper(out), set(again.split(":", 1)[1].split())

    def test_the_boards_are_what_the_tests_take_them_for(self):
        b = pcbnew.LoadBoard(self.routed)
        pads = {(f.GetReference(), p.GetNumber()): (round(pcbnew.ToMM(p.GetPosition().x), 3),
                                                    round(pcbnew.ToMM(p.GetPosition().y), 3), p.GetNetname())
                for f in b.Footprints() for p in f.Pads()}
        self.assertEqual(pads[("A", "2")], (10.0, 11.0, "GND"))
        self.assertEqual(pads[("C", "3")], (10.0, 29.0, "S3"))
        self.assertEqual(pads[("D", "1")], (30.0, 30.0, "S2"))
        self.assertEqual(b.GetDesignSettings().m_HoleClearance, pcbnew.FromMM(0.25))  # the hole test below needs it

    def test_nothing_changed_nothing_routed_again(self):
        code, line, cu, again = self.eco(self.board("same", OLD))
        self.assertEqual(code, 0, line)
        self.assertTrue(line.startswith("ECO_OK 0 parts changed"), line)
        self.assertEqual(again, set())
        self.assertEqual(cu, copper(self.routed))

    def test_a_moved_part_costs_its_net_and_its_own_stitch(self):
        new = dict(OLD, D=(30, 34, OLD["D"][2]))
        code, line, cu, again = self.eco(self.board("moved", new))
        self.assertEqual(code, 0, line)
        self.assertEqual(again, {"S2"})                                  # GND is not on the list: its planes join it
        self.assertFalse(has_track(cu, "S2"))
        self.assertTrue(has_track(cu, "S1") and has_track(cu, "S3"))
        self.assertEqual(vias(cu), [(10.0, 12.0), (10.0, 32.0), (30.0, 12.0)])   # D's stitch only is gone
        self.assertIn("planes by piece: GND 6 of 8 items kept, 1 of 4 pieces at changed parts", line)
        # the old way on request, and for a plane net that is named
        for more in (["--whole-planes"], ["--nets", "GND"]):
            code, line, cu, again = self.eco(self.board("moved", new), *more)
            self.assertEqual(again, {"S2", "GND"}, more)
            self.assertEqual(vias(cu), [], more)
            self.assertTrue(has_track(cu, "S1"), more)

    def test_the_old_build_s_copper_is_not_carried_over(self):
        base = self.board("base", OLD, vias=[("GND", 20, 20)])           # a via the old build laid
        self.routed = self.board("routed", OLD, TRACKS, VIAS + [("GND", 20, 20)])
        new = self.board("new", OLD, vias=[("GND", 22, 20)])             # the new build lays it 2 mm on
        code, line, cu, again = self.eco(new, "--base", base)
        self.assertEqual(again, set())
        self.assertNotIn((20.0, 20.0), vias(cu))
        self.assertIn((22.0, 20.0), vias(cu))
        self.assertEqual(len(vias(cu)), 5)
        self.assertTrue(has_track(cu, "S1") and has_track(cu, "S2") and has_track(cu, "S3"))
        code, line, cu, again = self.eco(new)                            # without the base it counts as routed
        self.assertIn((20.0, 20.0), vias(cu))

    def test_what_the_route_took_off_stays_off(self):
        # the old build had a via of S9 where S1's route runs now and one of S8 off to the side; the route took both off
        # (their nets have pads: KiCad gives a via of a net without pads the net of the track it touches, on loading)
        own = [("S9", 20, 10), ("S8", 20, 20)]
        parts = dict(OLD, E=(40, 20, [(1, 0, 0, "S9"), (2, 0, 1, "S8")]))
        other = lambda cu: sorted((n, x, y) for n, k, x, y in cu if k == "via" and n != "GND")   # noqa: E731
        base = self.board("base", parts, vias=own)
        self.routed = self.board("routed", parts, TRACKS, VIAS)
        new = self.board("new", parts, vias=own)                         # the new build lays them again
        code, line, cu, again = self.eco(new, "--base", base)
        self.assertEqual(code, 0, line)
        self.assertEqual(again, set())
        self.assertEqual(cu, copper(self.routed))                        # the board comes back as it was routed
        self.assertIn("2 of the build's items off again", line)
        code, line, cu, again = self.eco(new, "--base", base, "--nets", "S8", "S9")
        self.assertEqual(again, {"S8", "S9"})
        self.assertEqual(other(cu), [("S8", 20.0, 20.0)])                # S9's: kept copper lies across it; S8's: the
        self.assertTrue(has_track(cu, "S1"))                             # router may want it
        code, line, cu, again = self.eco(new)                            # without the base it is new copper
        self.assertEqual(again, {"S1"})
        self.assertEqual(other(cu), [("S8", 20.0, 20.0), ("S9", 20.0, 10.0)])

    def test_a_net_that_lost_the_build_s_copper_is_routed_again(self):
        stub = [("S2", 10, 30, 15, 30)]                                  # the build's escape; the route starts there
        base = self.board("base", OLD, stub)
        self.routed = self.board("routed", OLD, [t for t in TRACKS if t[0] != "S2"] + stub + [("S2", 15, 30, 30, 30)],
                                 VIAS)
        code, line, cu, again = self.eco(self.board("same", OLD, stub), "--base", base)
        self.assertEqual(again, set())
        self.assertEqual(cu, copper(self.routed))
        code, line, cu, again = self.eco(self.board("new", OLD), "--base", base)
        self.assertEqual(again, {"S2"})
        self.assertFalse(has_track(cu, "S2"))
        # with its group the escape moves too; a group whose escape did not come along is routed again
        moved = dict(OLD, C=(5, 33, OLD["C"][2]), D=(25, 33, OLD["D"][2]))
        code, line, cu, again = self.eco(self.board("moved", moved, [("S2", 5, 33, 10, 33)]), "--base", base,
                                         "--rigid", "C,D:-5,3")
        self.assertEqual(again, {"S3"})
        self.assertIn(("S2", "track", (5.0, 33.0), (10.0, 33.0)), cu)
        self.assertIn(("S2", "track", (10.0, 33.0), (25.0, 33.0)), cu)
        self.assertEqual(sum(1 for n, k, _, _ in cu if n == "S2" and k == "track"), 2)
        code, line, cu, again = self.eco(self.board("moved", moved, stub), "--base", base, "--rigid", "C,D:-5,3")
        self.assertEqual(again, {"S2", "S3"})

    def test_a_group_that_moved_takes_its_routes_along(self):
        new = dict(OLD, C=(5, 33, OLD["C"][2]), D=(25, 33, OLD["D"][2]))
        placed = self.board("group", new)
        code, line, cu, again = self.eco(placed, "--rigid", "C,D:-5,3")
        self.assertEqual(code, 0, line)
        self.assertEqual(again, {"S3"})                                  # S3 has a pad on A: routed again
        self.assertIn(("S2", "track", (5.0, 33.0), (25.0, 33.0)), cu)
        self.assertFalse(has_track(cu, "S3"))
        self.assertEqual(vias(cu), [(5.0, 35.0), (10.0, 12.0), (25.0, 35.0), (30.0, 12.0)])
        self.assertIn(("GND", "track", (5.0, 34.0), (5.0, 35.0)), cu)
        self.assertIn("moved with their parts (1 nets ['S2'])", line)
        # without the option the group's nets are routed again and its stitches go
        code, line, cu, again = self.eco(placed)
        self.assertEqual(again, {"S2", "S3"})
        self.assertEqual(vias(cu), [(10.0, 12.0), (30.0, 12.0)])

    def test_a_group_must_have_moved_as_it_is_said(self):
        placed = self.board("group", dict(OLD, C=(5, 33, OLD["C"][2]), D=(25, 33, OLD["D"][2])))
        for spec, word in (("C,D:-5,0", "not by (-5, 0) mm alone"), ("C,X:-5,3", "X is not on both boards"),
                           ("C,D", "is the form"), ("C,C:-5,3", "named twice")):
            code, line, cu, again = self.eco(placed, "--rigid", spec)
            self.assertEqual(code, 1, spec)
            self.assertTrue(line.startswith("ECO_FAIL") and word in line, line)
            self.assertFalse(os.path.exists(os.path.join(self.d, "out.kicad_pcb")), spec)
        turned = dict(OLD, C=(5, 33, OLD["C"][2]), D=(25, 33, OLD["D"][2] + [(3, 0, -1, "S2")]))   # another footprint
        code, line, cu, again = self.eco(self.board("turned", turned), "--rigid", "C,D:-5,3")
        self.assertEqual(code, 1, line)

    def test_moved_copper_that_lands_on_another_net_is_routed_again(self):
        new = dict(OLD, C=(5, 33, OLD["C"][2]), D=(25, 33, OLD["D"][2]), E=(15, 33, [(1, 0, 0, "S9")]))
        code, line, cu, again = self.eco(self.board("landing", new), "--rigid", "C,D:-5,3")
        self.assertEqual(code, 0, line)
        self.assertEqual(again, {"S2", "S3", "S9"})
        self.assertFalse(has_track(cu, "S2"))
        self.assertEqual(vias(cu), [(5.0, 35.0), (10.0, 12.0), (25.0, 35.0), (30.0, 12.0)])   # the stitches still move
        with open(os.path.join(self.d, "out.txt")) as f:
            report = f.read()
        self.assertIn("S2: routed again: moved by (-5,3) its track at (15.000, 33.000) would touch pad E.1 (S9)",
                      report)

    def test_a_gap_a_nanometre_short_is_not_a_touch(self):
        # a router writes mm, the board holds nm: D's ground via at y 30.499999 is 1 nm nearer to S2's track than the
        # clearances ask (copper 0.1, hole 0.25 mm). KiCad's DRC passes that (its epsilon); so must what moves together
        def routed(y):
            return self.board("routed_nm", OLD,
                              [t for t in TRACKS if t != ("GND", 30, 31, 30, 32)]
                              + [("GND", 30, 31, 28, 31), ("GND", 28, 31, 28, y)],
                              [v for v in VIAS if v != ("GND", 30, 32)] + [("GND", 28, y)])
        placed = self.board("group_nm", dict(OLD, C=(5, 33, OLD["C"][2]), D=(25, 33, OLD["D"][2])))
        self.routed = routed(30.499999)
        code, line, cu, again = self.eco(placed, "--rigid", "C,D:-5,3")
        self.assertEqual(code, 0, line)
        self.assertEqual(again, {"S3"})
        self.assertIn(("S2", "track", (5.0, 33.0), (25.0, 33.0)), cu)
        self.assertEqual(vias(cu), [(5.0, 35.0), (10.0, 12.0), (23.0, 33.5), (30.0, 12.0)])
        self.assertNotIn("in the way", line)
        self.routed = routed(30.49)                                      # 10 um short: a touch
        code, line, cu, again = self.eco(placed, "--rigid", "C,D:-5,3")
        self.assertEqual(code, 0, line)
        self.assertTrue("S2" in again or "1 in the way" in line, line)

    def test_the_report_names_the_rules_it_tested_with(self):
        placed = self.board("rules", OLD)
        if os.path.exists(placed[:-10] + ".kicad_pro"):                 # some builds of pcbnew save one with a board
            os.remove(placed[:-10] + ".kicad_pro")
        code, line, cu, again = self.eco(placed)
        with open(os.path.join(self.d, "out.txt")) as f:
            self.assertIn("rules: clearance 0.1 mm (--clearance), hole clearance 0.25 mm, hole to hole 0.25 mm (0.25 mm "
                          "with a pad), KiCad's defaults (no rules.kicad_pro beside the placed board)\n", f.read())
        self.assertIn(", rules: KiCad's defaults (no rules.kicad_pro beside the placed board) -> ", line)
        # the project file beside the board, by its name, holds the rules (a copy without it was tested with 0.25)
        with open(placed[:-10] + ".kicad_pro", "w") as f:
            json.dump({"board": {"design_settings": {"rules": {"min_clearance": 0.09, "min_hole_clearance": 0.2,
                                                                "min_hole_to_hole": 0.2}}}}, f)
        out, buf = os.path.join(self.d, "out.kicad_pcb"), io.StringIO()
        with contextlib.redirect_stdout(buf):
            self.assertEqual(E.main([self.routed, placed, out, "--routes", self.routes]), 0)
        with open(os.path.join(self.d, "out.txt")) as f:
            self.assertIn("rules: clearance 0.09 mm, hole clearance 0.2 mm, hole to hole 0.2 mm (0.2 mm with a pad), "
                          "the placed board's rules.kicad_pro\n", f.read())
        self.assertNotIn("KiCad's defaults", buf.getvalue())

    def test_kept_copper_gives_way_to_what_the_new_board_brings(self):
        # the new build's own copper: a via of S9 on S1's track and one on A's ground stitch; a part with an unplated
        # hole 0.15 mm from S2's track (copper clears 0.1, the hole wants 0.25)
        new = dict(OLD, H=(20, 30.75, [(1, 0, 0, None)]))
        placed = self.board("brings", new, vias=[("S9", 20, 10), ("S9", 10, 12.5)])
        code, line, cu, again = self.eco(placed)
        self.assertEqual(code, 0, line)
        self.assertEqual(again, {"S1", "S2"})
        self.assertFalse(has_track(cu, "S1") or has_track(cu, "S2"))
        self.assertTrue(has_track(cu, "S3"))
        self.assertEqual(vias(cu), [(10.0, 32.0), (30.0, 12.0), (30.0, 32.0)])     # A's stitch piece is left out
        self.assertNotIn(("GND", "track", (10.0, 11.0), (10.0, 12.0)), cu)
        self.assertIn("1 in the way", line)

    def test_a_hole_too_near_a_hole_of_the_new_board_gives_way_whatever_the_net(self):
        # a router's GND via was kept 0.27 mm from a GND via the new board lays: the same net, so no copper test fires,
        # but the DRC's hole-to-hole distance (0.25 mm here) does: 0.45 mm between the centres of two 0.3 mm holes is
        # 0.15 mm between the holes
        placed = self.board("near", OLD, vias=[("GND", 10.45, 12)])
        code, line, cu, again = self.eco(placed)
        self.assertEqual(code, 0, line)
        self.assertEqual(again, set())                                   # a plane net: its piece is left out, no re-route
        self.assertEqual(vias(cu), [(10.0, 32.0), (10.45, 12.0), (30.0, 12.0), (30.0, 32.0)])
        self.assertNotIn(("GND", "track", (10.0, 11.0), (10.0, 12.0)), cu)      # the piece of A's stitch goes whole
        self.assertIn("1 in the way", line)
        with open(os.path.join(self.d, "out.txt")) as f:
            self.assertIn("GND: the piece at (10.000, 11.500) (2 items) is left out: its via at (10.000, 12.000) would "
                          "touch the via of GND at (10.450, 12.000) (hole to hole under 0.25 mm)", f.read())
        # 0.6 mm between the centres is 0.3 mm between the holes: both stay
        code, line, cu, again = self.eco(self.board("far", OLD, vias=[("GND", 10.6, 12)]))
        self.assertEqual(vias(cu), [(10.0, 12.0), (10.0, 32.0), (10.6, 12.0), (30.0, 12.0), (30.0, 32.0)])
        self.assertNotIn("in the way", line)

    def test_a_signal_net_with_a_via_too_near_a_new_via_is_routed_again(self):
        self.routed = self.board("routed", OLD, TRACKS, VIAS + [("S1", 20, 10)])
        code, line, cu, again = self.eco(self.board("near_s1", OLD, vias=[("S1", 20.4, 10)]))
        self.assertEqual(code, 0, line)
        self.assertEqual(again, {"S1"})
        self.assertFalse(has_track(cu, "S1"))
        self.assertTrue(has_track(cu, "S2") and has_track(cu, "S3"))
        self.assertEqual(vias(cu, "S1"), [(20.4, 10.0)])                 # the new build's own via, the old one is gone
        self.assertEqual(vias(cu), [(10.0, 12.0), (10.0, 32.0), (30.0, 12.0), (30.0, 32.0)])

    def test_a_pad_hole_asks_what_the_boards_custom_rule_asks(self):
        # a fab's custom rule as a board's <board>.kicad_dru holds it: "Pad Hole-to-Hole Spacing 0.45mm". An unplated 1 mm
        # hole 1.06 mm from A's ground via: 0.41 mm between the holes (the board's 0.25 holds), 0.26 mm to the via's copper
        # (hole clearance 0.25 holds): only the custom rule says no
        new = dict(OLD, H=(11.06, 12, [(1, 0, 0, None)]))
        placed = self.board("padhole", new)
        code, line, cu, again = self.eco(placed)
        self.assertEqual(code, 0, line)
        self.assertEqual(vias(cu), [(10.0, 12.0), (10.0, 32.0), (30.0, 12.0), (30.0, 32.0)])
        self.assertNotIn("in the way", line)
        with open(placed[:-10] + ".kicad_dru", "w") as f:
            f.write("(version 1)\n(rule \"Pad Hole-to-Hole Spacing 0.45mm\"\n  (constraint hole_to_hole (min 0.45mm))\n"
                    "  (condition \"A.Type == 'Pad' || B.Type == 'Pad'\"))\n")
        code, line, cu, again = self.eco(placed)
        self.assertEqual(vias(cu), [(10.0, 32.0), (30.0, 12.0), (30.0, 32.0)])
        self.assertIn("1 in the way", line)
        with open(os.path.join(self.d, "out.txt")) as f:
            report = f.read()
        self.assertIn("would touch pad H. (no net) (hole to hole under 0.45 mm)", report)
        self.assertIn("hole to hole 0.25 mm (0.45 mm with a pad)", report)

    def test_a_channel_goes_one_way(self):
        with open(self.routes, "w") as f:
            f.write("planes: [GND]\ndiffpairs:\n  pairs:\n    - {p: S2, n: S1}\n")
        new = dict(OLD, C=(5, 33, OLD["C"][2]), D=(25, 33, OLD["D"][2]))
        code, line, cu, again = self.eco(self.board("channel", new), "--rigid", "C,D:-5,3")
        self.assertEqual(again, {"S1", "S2", "S3"})                      # S2 could move, its partner S1 stays: both
        self.assertFalse(has_track(cu, "S1") or has_track(cu, "S2"))


def kicad_python():
    """a python that imports pcbnew 10 (tools/kpy10, the macOS app's), or None"""
    apps = sorted(glob.glob("/Applications/KiCad/KiCad.app/Contents/Frameworks/Python.framework/Versions/*/bin/"
                            "python3"))
    for exe in [os.path.join(ROOT, "tools", "kpy10")] + apps:
        try:
            r = subprocess.run([exe, "-c", "import pcbnew; print(pcbnew.Version())"], capture_output=True, text=True,
                               timeout=120)
            if r.returncode == 0 and r.stdout.strip().startswith("10."):
                return exe
        except (OSError, subprocess.TimeoutExpired):
            pass
    return None


@unittest.skipIf(pcbnew, "this python has pcbnew: the tests above ran in it")
class UnderKicad(unittest.TestCase):
    """a python without pcbnew (the test bundle's) skips every test above; here they run under KiCad's python instead,
    so a bundle never says OK about tests that did not run"""

    def test_the_tests_above_under_kicads_python(self):
        kpy = kicad_python()
        if not kpy:
            self.skipTest("no python with pcbnew 10 here (tools/kpy10, the macOS app)")
        r = subprocess.run([kpy, "-m", "unittest", "tests.test_pcbr_eco.Eco"], cwd=ROOT, capture_output=True, text=True,
                           timeout=900)
        ran = re.search(r"^Ran (\d+) tests?", r.stderr, re.M)
        self.assertEqual(r.returncode, 0, r.stderr[-3000:])
        self.assertTrue(ran and int(ran.group(1)) > 0, r.stderr[-1500:])
        last = r.stderr.strip().splitlines()[-1]
        self.assertNotIn("skipped", last, "KiCad's python skipped them: " + r.stderr[-800:])


if __name__ == "__main__":
    unittest.main()
