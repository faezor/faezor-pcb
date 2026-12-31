"""gen_cpl's per-part Mid X / Mid Y shift (cpl_rotfix.yaml dx / dy), without KiCad: the shift is given in the part's
own frame and must land where KiCad puts the same library point, at any orientation and on both sides.

  python3 -m unittest tests.test_gen_cpl
"""
import math, os, sys, types, unittest

TOOLS = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "tools")
sys.path.insert(0, TOOLS)
try:
    import pcbnew  # noqa: F401  (inside KiCad's python: the real one, see TestWithKiCad)
    HAVE_KICAD = True
except ImportError:
    HAVE_KICAD = False
    sys.modules["pcbnew"] = types.ModuleType("pcbnew")       # gen_cpl imports them at the top; not used here
    sys.modules.setdefault("pcbgeom", types.ModuleType("pcbgeom"))
import gen_cpl as C  # noqa: E402


def kicad_place(local, rot, back):
    """a library point (KiCad footprint frame: x right, y down) as KiCad places it relative to the anchor, in the CPL
    frame (y up). A footprint on the back keeps its library y reversed (FOOTPRINT::Flip mirrors top to bottom, a
    left/right flip adds 180 deg to the orientation), then RotatePoint turns it counter-clockwise on screen."""
    x, y = local[0], (-local[1] if back else local[1])
    a = math.radians(rot)
    c, s = math.cos(a), math.sin(a)
    bx, by = x * c + y * s, -x * s + y * c                 # screen frame, y down
    return bx, -by


class TestPartShift(unittest.TestCase):
    def test_identity_on_top_at_0(self):
        self.assertEqual(C.part_shift(0.3, -0.17, 0, False), (0.3, -0.17))

    def test_turns_with_the_part(self):
        x, y = C.part_shift(1.0, 0.0, 90, False)
        self.assertAlmostEqual(x, 0.0)
        self.assertAlmostEqual(y, 1.0)

    def test_back_reverses_library_y(self):
        x, y = C.part_shift(0.0, 0.17, 0, True)
        self.assertAlmostEqual(x, 0.0)
        self.assertAlmostEqual(y, -0.17)

    def test_lands_on_the_library_point_any_rotation_both_sides(self):
        # a pad of the library footprint at (0.4, -0.9) (KiCad frame, y down) is (0.4, 0.9) in the part's frame
        for back in (False, True):
            for rot in (0, 30, 90, 135, 180, 270, -90):
                want = kicad_place((0.4, -0.9), rot, back)
                got = C.part_shift(0.4, 0.9, rot, back)
                self.assertAlmostEqual(got[0], want[0], msg=(rot, back))
                self.assertAlmostEqual(got[1], want[1], msg=(rot, back))


class TestShiftOf(unittest.TestCase):
    FIXES = [{"match": "SOT-23-5$", "deg": 180, "why": "rotation only"},
             {"match": "^J9$", "dy": 0.17, "why": "land pattern towards the plug"},
             {"match": "USB_C_Receptacle", "dx": 0.05, "why": "second entry on the same part"}]

    def test_only_entries_with_dx_dy(self):
        self.assertEqual(C.shift_of("U3", "lib:SOT-23-5", 0, False, self.FIXES), (0.0, 0.0))

    def test_by_reference_turned(self):
        x, y = C.shift_of("J9", "lib:Other", 90, False, self.FIXES)
        self.assertAlmostEqual(x, -0.17)
        self.assertAlmostEqual(y, 0.0)

    def test_entries_add_up(self):
        x, y = C.shift_of("J9", "lib:USB_C_Receptacle_X", 0, False, self.FIXES)
        self.assertAlmostEqual(x, 0.05)
        self.assertAlmostEqual(y, 0.17)

    def test_reference_must_match_whole(self):
        self.assertEqual(C.shift_of("J91", "lib:Other", 0, False, self.FIXES), (0.0, 0.0))


class TestTurnOf(unittest.TestCase):
    """cpl_rotfix.yaml `face`: a turn measured on one face is its negative on the other (a mirror turns +d into -d)"""

    def test_an_entry_without_face_is_applied_as_it_is_on_either_side(self):
        for back in (False, True):
            self.assertEqual(C.turn_of(270, None, back), 270)

    def test_measured_on_the_top(self):
        self.assertEqual(C.turn_of(270, "top", False), 270)
        self.assertEqual(C.turn_of(270, "top", True), -270)

    def test_measured_on_the_back(self):
        self.assertEqual(C.turn_of(90, "back", True), 90)
        self.assertEqual(C.turn_of(90, "back", False), -90)

    def test_the_three_parts_that_changed_face_come_out_180_deg_from_the_old_file(self):
        # an oscillator and a SOIC-8 measured +270 on the top, now on the back; a flash measured +90 on the back, now on
        # the top: cpl_check found each "fits at +180 over the file's turn"
        for deg, face, back in ((270, "top", True), (270, "top", True), (90, "back", False)):
            self.assertEqual((C.turn_of(deg, face, back) - deg) % 360, 180)

    def test_a_half_turn_is_the_same_on_both_faces(self):
        for face in ("top", "back"):
            self.assertEqual({C.turn_of(180, face, b) % 360 for b in (False, True)}, {180})

    def test_another_word_for_the_face_is_an_error_not_a_guess(self):
        with self.assertRaises(ValueError):
            C.turn_of(90, "bottom", True)

    def test_rot_fixes_carries_the_face_and_the_stock_entries_have_none(self):
        old = C.board_fixes
        C.board_fixes = lambda: [{"match": "TG2520SMN", "deg": 270, "face": "top"}, {"match": "^L1$", "deg": 180}]
        try:
            fixes = C.rot_fixes()
        finally:
            C.board_fixes = old
        self.assertIn(("TG2520SMN", 270, "top"), fixes)
        self.assertIn(("^L1$", 180, None), fixes)
        self.assertTrue(all(f[2] is None for f in fixes[:len(C.ROT_FIX)]))


class TestJlcRotation(unittest.TestCase):
    """the CPL Rotation of a bottom part is 180 deg minus KiCad's orientation: with KiCad's own angle, JLC's assembly
    preview (2026-12-12) showed every bottom part at 0 / 180 deg turned round and every one at 45 / 225 deg across its
    pads, the ones at 90 / 270 deg right"""

    def test_top_is_kicads_angle(self):
        for r in (0, 45, 90, 180, 225, 270, -90, 360):
            self.assertEqual(C.jlc_rotation(r, False), r % 360)

    def test_bottom_is_180_minus_kicads_angle(self):
        want = {0: 180, 45: 135, 90: 90, 180: 0, 225: 315, 270: 270, -90: 270, 30: 150}
        self.assertEqual({r: C.jlc_rotation(r, True) for r in want}, want)

    def test_its_own_inverse_so_cpl_check_reads_back_what_gen_cpl_wrote(self):
        for bottom in (False, True):
            for r in range(0, 360, 15):
                self.assertAlmostEqual(C.jlc_rotation(C.jlc_rotation(r, bottom), bottom), r)

    def test_one_function_for_the_writer_and_the_reader(self):
        import cpl_check
        self.assertIs(C.jlc_rotation, cpl_check.jlc_rotation)

    def test_the_tantalum_of_the_preview(self):
        # a 7343 tantalum on the bottom at KiCad 180 deg with a +180 deg cpl_rotfix entry (JLC's pad 1 = + on the
        # other end at 0 deg): KiCad frame 0 deg -> the CPL needs 180; 0 put its + end on the GND pad in the preview
        self.assertEqual(C.jlc_rotation((180 + 180) % 360, True), 180)


@unittest.skipUnless(HAVE_KICAD, "needs KiCad's python (bin/kicad / tools/ws.sh)")
class TestWithKiCad(unittest.TestCase):
    """the same claim against KiCad itself: a pad's board position after Flip and SetOrientation"""

    def test_pad_after_flip_and_turn(self):
        import pcbnew
        mm = pcbnew.FromMM
        for back in (False, True):
            for rot in (0, 30, 90, 180, 270):
                b = pcbnew.BOARD()
                fp = pcbnew.FOOTPRINT(b)
                b.Add(fp)
                pad = pcbnew.PAD(fp)
                pad.SetPosition(pcbnew.VECTOR2I(mm(0.4), mm(-0.9)))   # library frame, footprint at 0 / 0
                fp.Add(pad)
                if back:
                    fp.Flip(fp.GetPosition(), pcbnew.FLIP_DIRECTION_LEFT_RIGHT)
                fp.SetOrientationDegrees(rot)
                got = C.part_shift(0.4, 0.9, rot, back)
                p = pad.GetPosition()
                self.assertAlmostEqual(got[0], pcbnew.ToMM(p.x), places=4, msg=(rot, back))
                self.assertAlmostEqual(got[1], -pcbnew.ToMM(p.y), places=4, msg=(rot, back))


if __name__ == "__main__":
    unittest.main()
