"""The flow's stitch passes route a pair channel with an open member again as pairs (tools/pcbr_flow.sh): pcbr.py picks
the channels from KiCad's DRC (open-pairs, spec --stitch-only --drc), pcbedit.py takes their routed copper off (not the
placed board's), lencheck.py --pairs-only names what is still out of limits. Synthetic boards, no KiCad; the router
part runs when pcbr/target/release/pcbr is built. The case: board-a, the PCIe ref clock's N member open after
the main pass, joined as a lone net by the stitch pass, 0.6 mm over its skew."""
import json, os, subprocess, sys, tempfile, types, unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))
import pcbedit, pcbr  # noqa: E402

PCBR = os.path.join(ROOT, "pcbr", "target", "release", "pcbr")

ROUTES = """layers: [F.Cu, B.Cu]
width: 0.2
clearance: 0.127
grid: 0.05
via: {diameter: 0.45, drill: 0.25}
diffpairs:
  classes:
    usb90: {via_pitch: 0.5, max_skew: 0.1, neck: {w: 0.15, gap: 0.15, len: 0.5}, layers: [F.Cu, B.Cu],
            width: {F.Cu: 0.2, B.Cu: 0.2}, gap: {F.Cu: 0.15, B.Cu: 0.15}}
  pairs:
  - {p: CLK_P_S, n: CLK_N_S, class: usb90}
  - {p: CLK_P, n: CLK_N, class: usb90, after: CLK_P_S}
  - {p: USB_P, n: USB_N, class: usb90}
"""


def pad(ref, num, net, x, y, w=0.3, h=0.3):
    p = [[x - w / 2, y - h / 2], [x + w / 2, y - h / 2], [x + w / 2, y + h / 2], [x - w / 2, y + h / 2]]
    return {"ref": ref, "num": num, "net": net, "pos": [x, y], "layers": [0], "polys": [[[0], [p]]], "drill": None}


def model(tracks=()):
    """a 2-layer 12 x 8 mm board: USB_P/N from J1 to U1 (straight across), CLK_P_S/N_S from U2 to the series
    resistors R1/R2, CLK_P/N on from them to J2, and SIG, already routed, a wall along the bottom"""
    pads = [pad("J1", "1", "USB_P", 1.0, 2.0), pad("J1", "2", "USB_N", 1.0, 2.35),
            pad("U1", "1", "USB_P", 11.0, 2.0), pad("U1", "2", "USB_N", 11.0, 2.35),
            pad("U2", "1", "CLK_P_S", 1.0, 5.0), pad("U2", "2", "CLK_N_S", 1.0, 5.35),
            pad("R1", "1", "CLK_P_S", 4.0, 5.0), pad("R1", "2", "CLK_P", 4.6, 5.0),
            pad("R2", "1", "CLK_N_S", 4.0, 5.35), pad("R2", "2", "CLK_N", 4.6, 5.35),
            pad("J2", "1", "CLK_P", 11.0, 5.0), pad("J2", "2", "CLK_N", 11.0, 5.35),
            pad("J3", "1", "SIG", 1.0, 7.2), pad("U3", "1", "SIG", 11.0, 7.2)]
    return {"layers": ["F.Cu", "B.Cu"],
            "rules": {"clearance": 0.127, "edge_clearance": 0.3, "hole_to_hole": 0.15, "hole_clearance": 0.13},
            "outline": [[[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]]], "pads": pads,
            "tracks": [list(t) for t in tracks], "vias": [], "zones": [], "fps": []}


def drc(*open_items):
    """a KiCad DRC json whose unconnected items are (description, description) pairs"""
    return {"violations": [], "unconnected_items": [{"type": "unconnected_items", "items": [{"description": d} for d in it]}
                                                     for it in open_items]}


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = self.tmp.name
        os.makedirs(os.path.join(self.d, "run", "state"))
        open(os.path.join(self.d, "run", "routes.yaml"), "w").write(ROUTES)

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, name, obj):
        p = os.path.join(self.d, name)
        json.dump(obj, open(p, "w"))
        return p

    def spec(self, m, *args):
        mp, sp = self.write("model.json", m), os.path.join(self.d, "spec.json")
        r = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "pcbr.py"), "spec", self.d, mp, sp, *args],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.load(open(sp)), mp, sp


class TestSpec(Base):
    def test_open_member_keeps_its_whole_channel(self):
        # CLK_N open (the downstream pair of the CLK channel): both CLK pairs come back, USB stays a pair of lone nets
        dp = self.write("drc.json", drc(("Pad 2 [CLK_N] of R2 on F.Cu", "Pad 2 [CLK_N] of J2 on F.Cu")))
        rs = pcbr.yaml.safe_load(ROUTES)
        self.assertEqual([p["p"] for p in pcbr.open_pairs(rs, dp)], ["CLK_P_S", "CLK_P"])
        sp, mp, _ = self.spec(model(), "--stitch-only", "--drc", dp)
        self.assertEqual([(p["p"], p["n"], p["after"]) for p in sp["pairs"]],
                         [("CLK_P_S", "CLK_N_S", None), ("CLK_P", "CLK_N", "CLK_P_S")])
        self.assertTrue({"CLK_P", "CLK_N", "CLK_P_S", "CLK_N_S", "USB_P", "USB_N"} <= {n["name"] for n in sp["nets"]})
        r = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "pcbr.py"), "open-pairs", self.d, mp, dp],
                           capture_output=True, text=True)
        self.assertEqual(r.stdout.split(), ["CLK_P_S", "CLK_N_S", "CLK_P", "CLK_N"])

    def test_stations_keep_multi_pad_channel_in_stitch_pass(self):
        pair = {"p": "USB_P", "n": "USB_N", "stations": ["J1", "U1"]}
        dp = self.write("drc.json", drc(("Pad 2 [USB_N] of J1", "Pad 2 [USB_N] of U1")))
        self.assertEqual(pcbr.open_pairs({"diffpairs": {"pairs": [pair]}}, dp, {"USB_P": 3, "USB_N": 3}), [pair])

    def test_members_with_more_pads_stay_lone_nets(self):
        # USB-C: D+ on A6 and B6 (and an ESD part): pcbr routes such a pair as two nets in every pass, so its
        # partner is not taken off for it
        m = model()
        m["pads"] += [pad("J1", "B6", "USB_P", 1.0, 1.5), pad("J1", "B7", "USB_N", 1.0, 1.15)]
        dp = self.write("drc.json", drc(("Pad 2 [USB_N] of J1 on F.Cu", "Pad 2 [USB_N] of U1 on F.Cu")))
        sp, mp, _ = self.spec(m, "--stitch-only", "--drc", dp)
        self.assertEqual(sp["pairs"], [])
        r = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "pcbr.py"), "open-pairs", self.d, mp, dp],
                           capture_output=True, text=True)
        self.assertEqual((r.returncode, r.stdout.strip()), (0, ""))

    def test_upstream_member_or_a_track_end_counts_too(self):
        dp = self.write("drc.json", drc(("Track [CLK_P_S] on F.Cu, length 0.5 mm", "Pad 1 [CLK_P_S] of R1 on F.Cu")))
        self.assertEqual([p["p"] for p in pcbr.open_pairs(pcbr.yaml.safe_load(ROUTES), dp)], ["CLK_P_S", "CLK_P"])

    def test_no_open_member_no_pairs(self):
        # only other nets open: the stitch pass routes no pair (as before), the main spec all of them
        dp = self.write("drc.json", drc(("Pad 1 [SIG] of J3 on F.Cu", "Pad 1 [SIG] of U3 on F.Cu")))
        sp, _, _ = self.spec(model(), "--stitch-only", "--drc", dp)
        self.assertEqual(sp["pairs"], [])
        sp, _, _ = self.spec(model(), "--stitch-only")
        self.assertEqual(sp["pairs"], [])
        sp, _, _ = self.spec(model())
        self.assertEqual([p["p"] for p in sp["pairs"]], ["CLK_P_S", "CLK_P", "USB_P"])

    def test_board_without_pairs(self):
        open(os.path.join(self.d, "run", "routes.yaml"), "w").write("layers: [F.Cu, B.Cu]\n")
        dp = self.write("drc.json", drc(("Pad 1 [USB_P] of J1 on F.Cu", "Pad 1 [USB_P] of U1 on F.Cu")))
        self.assertEqual(pcbr.open_pairs({}, dp), [])
        sp, _, _ = self.spec(model(), "--stitch-only", "--drc", dp)
        self.assertEqual(sp["pairs"], [])


BOARD = """(kicad_pcb
\t(version 20260206)
\t(footprint "R"
\t\t(pad "1" smd rect (at 0 0) (size 0.3 0.3) (layers "F.Cu") (net "CLK_P_S"))
\t\t(pad "2" smd rect (at 0.6 0) (size 0.3 0.3) (layers "F.Cu") (net "CLK_P"))
\t\t(pad "3" smd rect (at 0 0.35) (size 0.3 0.3) (layers "F.Cu") (net "CLK_N_S"))
\t\t(pad "4" smd rect (at 0.6 0.35) (size 0.3 0.3) (layers "F.Cu") (net "CLK_N"))
\t)
\t(segment
\t\t(start 1 5)
\t\t(end 1.5 5)
\t\t(width 0.2)
\t\t(locked yes)
\t\t(layer "F.Cu")
\t\t(net "CLK_P_S")
\t\t(uuid "aaaa-escape")
\t)
%s)
"""
ROUTED = """\t(segment
\t\t(start 1.5 5)
\t\t(end 4 5)
\t\t(width 0.2)
\t\t(layer "F.Cu")
\t\t(net "CLK_P_S")
\t\t(uuid "bbbb-router")
\t)
\t(via
\t\t(at 2 5.35)
\t\t(size 0.45)
\t\t(drill 0.25)
\t\t(layers "F.Cu" "B.Cu")
\t\t(net "CLK_N_S")
\t\t(uuid "cccc-router")
\t)
\t(segment
\t\t(start 1 7.2)
\t\t(end 11 7.2)
\t\t(width 0.2)
\t\t(layer "F.Cu")
\t\t(net "SIG")
\t\t(uuid "dddd-other")
\t)
"""


class TestRipUp(Base):
    def test_router_copper_of_the_channel_only(self):
        placed, routed = os.path.join(self.d, "placed.kicad_pcb"), os.path.join(self.d, "routed.kicad_pcb")
        open(placed, "w").write(BOARD % "")
        open(routed, "w").write(BOARD % ROUTED)
        r = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "pcbedit.py"), routed, "--strip-nets",
                            "CLK_P_S", "CLK_N_S", "CLK_P", "CLK_N", "--new-vs", placed], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        t = open(routed).read()
        self.assertIn("aaaa-escape", t)      # the placed board's escape stays
        self.assertIn("dddd-other", t)       # other nets stay
        self.assertNotIn("bbbb-router", t)   # the routed partner's copper is gone
        self.assertNotIn("cccc-router", t)
        self.assertEqual(len(list(pcbedit.nodes(t, ["segment", "via"]))), 2)


class TestStatus(unittest.TestCase):
    def test_pair_status_lines(self):
        sys.modules.setdefault("pcbnew", types.ModuleType("pcbnew"))  # pair_status needs no KiCad
        import lencheck
        pairs = {p["p"]: p for p in pcbr.yaml.safe_load(ROUTES)["diffpairs"]["pairs"]}
        ch = [{"channel": "CLK_P_S/CLK_N_S + CLK_P/CLK_N", "p_mm": 10.6, "n_mm": 10.0, "skew_mm": 0.6, "max_skew_mm": 0.1, "ok": False},
              {"channel": "USB_P/USB_N", "p_mm": 10.0, "n_mm": 10.02, "skew_mm": 0.02, "max_skew_mm": 0.1, "ok": True}]
        with tempfile.TemporaryDirectory() as d:
            dp = os.path.join(d, "drc.json")
            json.dump(drc(("Pad 2 [CLK_N] of R2 on F.Cu", "Pad 2 [CLK_N] of J2 on F.Cu")), open(dp, "w"))
            from io import StringIO
            from contextlib import redirect_stdout
            out = StringIO()
            with redirect_stdout(out):
                rc = lencheck.pair_status(ch, pairs, dp)
            self.assertEqual(rc, 1)
            lines = out.getvalue().splitlines()
            self.assertEqual(lines[0], "PAIR_FAIL CLK_P_S/CLK_N_S + CLK_P/CLK_N: P 10.600 N 10.000 mm, skew 0.600 mm (max 0.1), open: CLK_N")
            self.assertTrue(lines[1].startswith("PAIRS_FAIL 1 of 2 pair channels"))
            out = StringIO()
            with redirect_stdout(out):
                rc = lencheck.pair_status(ch[1:], pairs, None)
            self.assertEqual((rc, out.getvalue().strip()), (0, "PAIRS_OK 1 pair channels within their skew limits"))


@unittest.skipUnless(os.path.exists(PCBR), "pcbr not built (cd pcbr && cargo build --release)")
class TestStitchPassRoutesThePair(Base):
    def test_open_channel_routed_as_pairs_within_skew(self):
        # after the rip-up: the CLK channel's members have no copper, USB is routed (fixed copper, complete), SIG too
        usb = [("USB_P", 0, 1.0, 2.0, 11.0, 2.0, 0.2), ("USB_N", 0, 1.0, 2.35, 11.0, 2.35, 0.2)]
        sig = [("SIG", 0, 1.0, 7.2, 11.0, 7.2, 0.2)]
        dp = self.write("drc.json", drc(("Pad 2 [CLK_N] of R2 on F.Cu", "Pad 2 [CLK_N] of J2 on F.Cu")))
        sp, mp, spp = self.spec(model(usb + sig), "--stitch-only", "--drc", dp)
        self.assertEqual(len(sp["pairs"]), 2)
        sol = os.path.join(self.d, "solution.json")
        r = subprocess.run([PCBR, mp, spp, sol], capture_output=True, text=True, env=dict(os.environ, RAYON_NUM_THREADS="2"))
        self.assertEqual(r.returncode, 0, r.stderr[-3000:])
        self.assertIn("PCBR_DONE", r.stderr)
        solution = json.load(open(sol))
        channels = [c for c in solution["pairs"] if set(c["channel"]) == {"CLK_P_S/CLK_N_S", "CLK_P/CLK_N"}]
        self.assertEqual(len(channels), 1, r.stderr[-3000:])
        self.assertLessEqual(channels[0]["skew"], 0.1)
        nets = {n["name"]: n for n in solution["nets"]}
        self.assertTrue(all(nets[n]["routed"] and nets[n]["segments"] for n in ("CLK_P_S", "CLK_N_S", "CLK_P", "CLK_N")), nets)
        # the complete pair and the wall keep their copper: nothing new on them
        self.assertFalse(any(nets.get(n, {}).get("segments") for n in ("USB_P", "USB_N", "SIG")))


if __name__ == "__main__":
    unittest.main()
