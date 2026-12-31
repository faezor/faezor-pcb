"""tools/pcbr_why.py: the router's WHY lines (PCBR_WHY=1) read into neck proposals and contested groups."""
import io, os, sys, tempfile, unittest
from contextlib import redirect_stdout

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "tools"))
import pcbr_why  # noqa: E402

LOG = """\
[  10.00s] phase 0b: 3 early nets
WHY RAIL_A w 1.8 wn 0.2 r_full 1.009 r_neck 0.209 via_r 0.334 via_hole 0.384 gap_steps 10 lmask 1111 nl 4 tree_cells 9 expanded 5 groups 3 joined 1
WHY RAIL_A open group 0 at (10.00, 20.00) mm, layers {0}, 12 cells (12 on allowed layers): centre line fits at full width on 0
WHY RAIL_A NEED group 0 neck 1.80 mm: no way at this neck width, however long the neck
WHY RAIL_A NEED group 0 neck 0.60 mm: neck_len >= 2.83 mm (farthest narrow spot at (11.20, 21.35) routing layer 2, room there for a 0.63 mm track)
WHY RAIL_A NEED group 0 neck 0.40 mm: neck_len >= 1.21 mm (farthest narrow spot at (10.50, 20.40) routing layer 0, room there for a 0.44 mm track)
WHY RAIL_A NEED group 1 neck 1.80 mm: no way at this neck width, however long the neck
WHY RAIL_A NEED group 1 neck 0.60 mm: no way at this neck width, however long the neck
WHY RAIL_A NEED group 1 neck 0.40 mm: neck_len >= 3.96 mm (farthest narrow spot at (14.00, 25.00) routing layer 3, room there for a 0.41 mm track)
WHY RAIL_B w 0.5 wn 0.5 r_full 0.359 r_neck 0.359 via_r 0.334 via_hole 0.384 gap_steps 10 lmask 1 nl 4 tree_cells 9 expanded 5 groups 2 joined 1
WHY RAIL_B NEED group 0 neck 0.50 mm: no way at this neck width, however long the neck
WHY RAIL_B NEED group 0 neck 0.20 mm: no way at this neck width, however long the neck
WHY RAIL_C w 0.5 wn 0.3 r_full 0.359 r_neck 0.259 via_r 0.334 via_hole 0.384 gap_steps 10 lmask 1 nl 4 tree_cells 9 expanded 5 groups 2 joined 1
WHY RAIL_C NEED group 0 neck 0.50 mm: no way at this neck width, however long the neck
WHY RAIL_C NEED group 0 neck 0.30 mm: neck_len >= 2.00 mm (farthest narrow spot at (1.00, 2.00) routing layer 1, room there for a 0.33 mm track)
WHY RAIL_E w 0.6 wn 0.4 r_full 0.398 r_neck 0.298 via_r 0.248 via_hole 0.283 gap_steps 15 lmask 1111 nl 4 tree_cells 9 expanded 5 groups 3 joined 2
WHY RAIL_E NEED group 2 neck 0.60 mm: no way at this neck width, however long the neck
WHY RAIL_E NEED group 2 neck 0.50 mm: neck_len >= 7.08 mm (farthest narrow spot at (108.15, 76.02) routing layer 3, room there for a 0.55 mm track)
WHY RAIL_E NEED group 2 neck 0.40 mm: neck_len >= 2.81 mm (farthest narrow spot at (107.00, 75.00) routing layer 3, room there for a 0.41 mm track)
WHY RAIL_E NEED group 2 neck 0.30 mm: neck_len >= 2.78 mm (farthest narrow spot at (107.00, 75.00) routing layer 3, room there for a 0.41 mm track)
[  90.00s] WHY S1 CONTESTED with ["S2"]: 40 cells in (5.00, 6.00)-(7.00, 6.50) mm, routing layers [2]
[  90.00s] WHY S2 CONTESTED with ["S1", "S3"]: 55 cells in (5.50, 6.00)-(9.00, 8.00) mm, routing layers [2, 3]
[  90.00s] WHY S3 CONTESTED with ["S2"]: 15 cells in (8.00, 7.00)-(9.00, 8.00) mm, routing layers [3]
[  90.00s] WHY T1 CONTESTED with ["T2"]: 7 cells in (50.00, 60.00)-(50.20, 60.10) mm, routing layers [0]
[  90.00s] WHY T2 CONTESTED with ["T1"]: 7 cells in (50.00, 60.00)-(50.20, 60.10) mm, routing layers [0]
[  90.00s] WHY HOT (4.0, 6.0)-(6.0, 8.0) mm routing layer 2: 60 of the 124 cells in conflict, 2 nets ["S1", "S2"]
[  90.00s] WHY HOT (8.0, 6.0)-(10.0, 8.0) mm routing layer 3: 30 of the 124 cells in conflict, 2 nets ["S2", "S3"]
[  90.01s] negotiation end: conflicting ["S1", "S2", "S3", "T1", "T2"], no path ["RAIL_A", "RAIL_B", "RAIL_C", "RAIL_E"]
WHY S3 w 1 wn 0.4 r_full 0.598 r_neck 0.298 via_r 0.248 via_hole 0.283 gap_steps 15 lmask 1111 nl 4 tree_cells 9 expanded 5 groups 4 joined 2
WHY S3 search: with walls - other nets' routes of this run block like fixed copper (the clean-up after a negotiation)
WHY S3 ALONE group 2: joins on the fixed copper alone at the net's own width and neck - other nets' routes close its way (see BLOCKED by)
WHY S3 ALONE group 3: joins on the fixed copper alone at the net's own width and neck - other nets' routes close its way (see BLOCKED by)
[  95.00s] legalize: 5 conflicting nets, 4 re-routed clean, 1 left unrouted (2 rounds)
[  95.10s] WHY S3 BLOCKED by S2: 310 of the 420 steps a route refused the search, nearest (8.50, 7.25) routing layer 3, 0.40 mm from open group 2
[  95.10s] WHY S3 BLOCKED by S1: 12 of the 420 steps a route refused the search, nearest (6.00, 6.25) routing layer 2, 2.10 mm from open group 3
"""


def run(args):
    out = io.StringIO()
    with redirect_stdout(out):
        rc = pcbr_why.main(args)
    return rc, out.getvalue()


class TestWhy(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.log = os.path.join(self.dir.name, "pcbr.log")
        with open(self.log, "w") as f:
            f.write(LOG)

    def tearDown(self):
        self.dir.cleanup()

    def test_the_neck_is_the_widest_that_joins_every_open_group(self):
        _rc, out = run([self.log])
        # group 0 would join at 0.6, group 1 only at 0.4: one neck per net -> 0.4, as long as its farthest spot needs
        line = next(l for l in out.splitlines() if l.startswith("WHY_NECK RAIL_A"))
        self.assertIn("(width 1.8, neck 0.2): neck 0.4 mm with neck_len 4.05 mm joins its 2 open group(s)", line)
        self.assertIn("fewest squares (10.1:", line)
        self.assertIn("farthest narrow spot (14, 25) routing layer 3", line)
        # wider than the net's present neck: the groups joined so far were joined at 0.2 - said, not assumed
        self.assertIn("wider than the present neck 0.2", line)

    def test_a_neck_not_wider_than_the_present_one_carries_no_caveat(self):
        _rc, out = run([self.log])
        line = next(l for l in out.splitlines() if l.startswith("WHY_NECK RAIL_C"))
        self.assertIn("neck 0.3 mm with neck_len 2.05 mm", line)
        self.assertNotIn("wider than the present neck", line)

    def test_among_the_necks_that_join_the_one_with_the_fewest_squares_wins(self):
        # 0.5 mm joins too, but only with a 7.15 mm neck (14.3 squares); 0.4 mm needs 2.9 mm (7.2), 0.3 mm 2.85 (9.5)
        _rc, out = run([self.log])
        line = next(l for l in out.splitlines() if l.startswith("WHY_NECK RAIL_E"))
        self.assertIn("neck 0.4 mm with neck_len 2.9 mm", line)
        self.assertIn("other necks that join: 0.3 / 2.85 (9.5 sq), 0.5 / 7.15 (14.3 sq)", line)
        self.assertNotIn("wider than the present neck", line)

    def test_no_way_at_any_width_is_a_wall_and_gets_no_neck(self):
        _rc, out = run([self.log])
        self.assertIn("WHY_WALL RAIL_B: open group(s) [0] have no way at any neck width", out)
        self.assertNotIn("WHY_NECK RAIL_B", out)

    def test_contested_nets_come_as_connected_groups(self):
        _rc, out = run([self.log])
        self.assertIn("WHY_CONTESTED 90 s ['S1', 'S2', 'S3']: up to 55 cells in (5, 6)-(9, 8) mm, routing layers [2, 3]", out)
        self.assertIn("WHY_CONTESTED 90 s ['T1', 'T2']: up to 7 cells in (50, 60)-(50.2, 60.1) mm, routing layers [0]", out)
        self.assertIn("WHY_DONE 3 necks proposed, 1 walls, 1 blocked by other routes, 2 contested groups in 1 "
                      "negotiation(s), 2 hot tiles", out)

    def test_the_tiles_where_the_conflicts_sit_come_with_their_share(self):
        _rc, out = run([self.log])
        self.assertIn("WHY_HOT 90 s (4, 6)-(6, 8) mm routing layer 2: 60 cells in conflict (48 % of the negotiation's "
                      "124), 2 nets ['S1', 'S2']", out)
        self.assertIn("WHY_HOT 90 s (8, 6)-(10, 8) mm routing layer 3: 30 cells in conflict (24 %", out)
        self.assertLess(out.index("(4, 6)-(6, 8)"), out.index("(8, 6)-(10, 8)"))

    def test_a_solutions_conflict_cells_are_counted_per_layer_region_and_tile(self):
        import json
        sol = {"nets": [
            {"name": "A", "conf": [[0, 1.0, 1.0], [0, 1.5, 1.2], [7, 5.1, 5.1]]},
            {"name": "B", "conf": [[0, 1.2, 1.9], [7, 5.2, 5.3]]},
            {"name": "C", "conf": []},
            {"name": "D"}]}
        path = os.path.join(self.dir.name, "solution.json")
        with open(path, "w") as f:
            json.dump(sol, f)
        _rc, out = run([self.log, "--solution", path, "--region", "foot=0,0,2,2", "--region", "far=10,10,12,12"])
        self.assertIn("WHY_CELLS 5 conflict cells, 2 nets in conflict; per board layer {0: 3, 7: 2}", out)
        self.assertIn("WHY_REGION foot (0, 0)-(2, 2): 3 cells (60 %), 2 nets", out)
        self.assertIn("WHY_REGION far (10, 10)-(12, 12): 0 cells (0 %), 0 nets", out)
        self.assertIn("WHY_TILE (0, 0)-(2, 2) mm: 3 cells (60 %), 2 nets, per board layer {0: 3}", out)
        self.assertLess(out.index("WHY_TILE (0, 0)"), out.index("WHY_TILE (4, 4)-(6, 6) mm: 2 cells (40 %)"))

    def test_a_net_other_routes_block_gets_their_names_and_no_neck(self):
        _rc, out = run([self.log])
        line = next(l for l in out.splitlines() if l.startswith("WHY_BLOCKED S3"))
        self.assertIn("2 open group(s) join on the fixed copper alone", line)
        self.assertIn("S2 (310 of 420 refused steps, nearest (8.5, 7.25) routing layer 3), S1 (12 of 420", line)
        self.assertNotIn("WHY_NECK S3", out)

    def test_yaml_has_the_shape_necks_from_reads(self):
        import yaml
        y = os.path.join(self.dir.name, "rail_necks.yaml")
        _rc, out = run([self.log, "--yaml", y, "--margin", "0.2"])
        self.assertIn("WHY_YAML 3 nets", out)
        with open(y) as f:
            d = yaml.safe_load(f)
        self.assertEqual(d, {"necks": {"RAIL_A": {"neck": 0.4, "neck_len": 4.2}, "RAIL_C": {"neck": 0.3, "neck_len": 2.2},
                                       "RAIL_E": {"neck": 0.4, "neck_len": 3.05}}})


if __name__ == "__main__":
    unittest.main()
